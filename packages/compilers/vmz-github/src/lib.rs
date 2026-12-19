//! GitHub Actions monitoring over the GitHub REST API. Never spawns `gh`.

#![deny(missing_docs)]

use std::time::{Duration, Instant};

use boost_net::Url;
use boost_net::http::{HttpTransport, Method, Request, Transport};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Whether the monitor returns as soon as it resolves a run or waits for completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitorMode {
    /// Report the resolved run immediately.
    Status,
    /// Poll until the run reports a conclusion or the timeout expires.
    Wait,
}

/// One monitor invocation: repository identity, target run selection, and wait policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorRequest {
    /// Repository owner, for example an organization or user name.
    pub owner: String,
    /// Repository name without the owner prefix.
    pub repo: String,
    /// GitHub token used for authenticated requests. Anonymous access is rate limited.
    #[serde(default)]
    pub token: Option<String>,
    /// Monitor behaviour for this request.
    pub mode: MonitorMode,
    /// Workflow file name or id used when selecting the newest matching run.
    #[serde(default)]
    pub workflow: Option<String>,
    /// Exact run id. Takes precedence over every other selector.
    #[serde(default)]
    pub run_id: Option<u64>,
    /// Commit SHA filter (`head_sha`) when listing runs.
    #[serde(default)]
    pub head_sha: Option<String>,
    /// Branch filter when listing runs.
    #[serde(default)]
    pub branch: Option<String>,
    /// Total wait budget in seconds for `wait` mode.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Poll interval in seconds for `wait` mode.
    #[serde(default = "default_interval_secs")]
    pub interval_secs: u64,
    /// Conclusion that `wait` mode treats as success.
    #[serde(default = "default_required_conclusion")]
    pub required_conclusion: String,
}

fn default_timeout_secs() -> u64 {
    45 * 60
}

fn default_interval_secs() -> u64 {
    15
}

fn default_required_conclusion() -> String {
    "success".into()
}

/// Snapshot of the resolved run reported back to the caller.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorResult {
    /// GitHub Actions run id.
    pub run_id: u64,
    /// Raw run status such as `queued`, `in_progress` or `completed`.
    pub status: String,
    /// Conclusion once the run completed (`success`, `failure`, …).
    #[serde(default)]
    pub conclusion: Option<String>,
    /// Browser URL for the run.
    pub html_url: String,
    /// Workflow display name when GitHub reports one.
    #[serde(default)]
    pub name: Option<String>,
}

/// Failure modes of a monitor call.
#[derive(Debug)]
pub enum MonitorError {
    /// Caller-facing message, including a missing token or an unmatched run.
    Message(String),
    /// Transport-level request failure.
    Request(boost_net::NetError),
    /// Response body that did not match the expected REST shape.
    Json(String),
}

impl std::fmt::Display for MonitorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::Request(error) => error.fmt(f),
            Self::Json(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for MonitorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Request(error) => Some(error),
            Self::Json(_) | Self::Message(_) => None,
        }
    }
}

impl From<boost_net::NetError> for MonitorError {
    fn from(error: boost_net::NetError) -> Self {
        Self::Request(error)
    }
}

impl MonitorError {
    /// Build a message error from anything string-like.
    pub fn msg(s: impl Into<String>) -> Self {
        Self::Message(s.into())
    }
}

/// Run monitor on the calling thread.
pub fn monitor_blocking(request: MonitorRequest) -> Result<MonitorResult, MonitorError> {
    let transport = HttpTransport::new();
    let mut run = resolve_run(&transport, &request)?;

    if request.mode == MonitorMode::Status {
        return Ok(run);
    }

    let timeout = Duration::from_secs(request.timeout_secs.max(1));
    let interval = Duration::from_secs(request.interval_secs.max(1));
    let deadline = Instant::now() + timeout;

    while !status_completed(&run.status) {
        if Instant::now() >= deadline {
            return Err(MonitorError::msg(format!(
                "timed out after {}s waiting for run {} (last status={})",
                request.timeout_secs, run.run_id, run.status
            )));
        }
        std::thread::sleep(interval);
        run = fetch_run(&transport, &request, run.run_id)?;
    }

    let required = request.required_conclusion.trim().to_ascii_lowercase();
    let actual = run.conclusion.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    if actual != required {
        return Err(MonitorError::msg(format!(
            "run {} conclusion={:?} (required {:?}) — {}",
            run.run_id, run.conclusion, request.required_conclusion, run.html_url
        )));
    }
    Ok(run)
}

fn resolve_run(
    transport: &HttpTransport,
    request: &MonitorRequest,
) -> Result<MonitorResult, MonitorError> {
    if let Some(id) = request.run_id {
        return fetch_run(transport, request, id);
    }

    let workflow = request
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| MonitorError::msg("provide workflow (file name or id) or runId"))?;

    let mut url = api_url(&[
        "repos",
        &request.owner,
        &request.repo,
        "actions",
        "workflows",
        workflow,
        "runs",
    ])?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("per_page", "30");
        if let Some(branch) = request.branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            query.append_pair("branch", branch);
        }
    }

    let page: RunsJson = get_json(transport, request.token.as_deref(), url)?;
    let mut runs = page.workflow_runs;
    if let Some(sha) = request.head_sha.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let sha_lower = sha.to_ascii_lowercase();
        runs.retain(|run| {
            run.head_sha.to_ascii_lowercase().starts_with(&sha_lower)
                || sha_lower.starts_with(&run.head_sha.to_ascii_lowercase())
        });
    }

    let first = runs
        .into_iter()
        .next()
        .ok_or_else(|| MonitorError::msg("no matching workflow run found"))?;
    Ok(map_workflow_run(&first))
}

fn fetch_run(
    transport: &HttpTransport,
    request: &MonitorRequest,
    run_id: u64,
) -> Result<MonitorResult, MonitorError> {
    let run_id = run_id.to_string();
    let url = api_url(&["repos", &request.owner, &request.repo, "actions", "runs", &run_id])?;
    let run: RunJson = get_json(transport, request.token.as_deref(), url)?;
    Ok(map_workflow_run(&run))
}

fn api_url(segments: &[&str]) -> Result<Url, MonitorError> {
    let mut url =
        Url::parse("https://api.github.com/").map_err(|err| MonitorError::msg(err.to_string()))?;
    url.path_segments_mut()
        .map_err(|_| MonitorError::msg("GitHub API base URL cannot carry path segments"))?
        .extend(segments);
    Ok(url)
}

fn get_json<T: DeserializeOwned>(
    transport: &HttpTransport,
    token: Option<&str>,
    url: Url,
) -> Result<T, MonitorError> {
    let mut request = Request::new(Method::Get, url)
        .with_header("Accept", "application/vnd.github+json")
        .with_header("User-Agent", "vmz-github");
    if let Some(token) = token.map(str::trim).filter(|token| !token.is_empty()) {
        request.set_header("Authorization", format!("Bearer {token}"));
    }
    let response = transport.send(&request)?;
    if !response.is_success() {
        return Err(MonitorError::msg(format!(
            "GitHub API {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )));
    }
    let body = std::str::from_utf8(&response.body)
        .map_err(|error| MonitorError::Json(format!("response is not UTF-8: {error}")))?;
    data_text_json::from_str(body).map_err(|error| MonitorError::Json(error.to_string()))
}

#[derive(Debug, Deserialize)]
struct RunsJson {
    workflow_runs: Vec<RunJson>,
}

#[derive(Debug, Deserialize)]
struct RunJson {
    id: u64,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    html_url: String,
    name: String,
    #[serde(default)]
    head_sha: String,
}

fn map_workflow_run(run: &RunJson) -> MonitorResult {
    MonitorResult {
        run_id: run.id,
        status: run.status.clone(),
        conclusion: run.conclusion.clone(),
        html_url: run.html_url.clone(),
        name: Some(run.name.clone()),
    }
}

fn status_completed(status: &str) -> bool {
    status.eq_ignore_ascii_case("completed")
}

/// Run the monitor from a JSON request and return the JSON result string.
pub fn monitor_from_json(request_json: &str) -> Result<String, String> {
    let request: MonitorRequest =
        data_text_json::from_str(request_json).map_err(|error| error.to_string())?;
    let result = monitor_blocking(request).map_err(|error| error.to_string())?;
    data_text_json::to_string(&result).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_json() {
        let req = MonitorRequest {
            owner: "doki-land".into(),
            repo: "vmz-framework".into(),
            token: None,
            mode: MonitorMode::Status,
            workflow: Some("ci.yml".into()),
            run_id: None,
            head_sha: Some("abc".into()),
            branch: Some("dev".into()),
            timeout_secs: 60,
            interval_secs: 5,
            required_conclusion: "success".into(),
        };
        let s = data_text_json::to_string(&req).unwrap();
        let back: MonitorRequest = data_text_json::from_str(&s).unwrap();
        assert_eq!(back.mode, MonitorMode::Status);
        assert_eq!(back.workflow.as_deref(), Some("ci.yml"));
        assert_eq!(back.timeout_secs, 60);
    }

    #[test]
    fn maps_a_workflow_run_payload() {
        let run: RunJson = data_text_json::from_str(
            r#"{"id":7,"status":"completed","conclusion":"success","html_url":"https://github.com/o/r/actions/runs/7","name":"CI","head_sha":"abc"}"#,
        )
        .unwrap();
        let result = map_workflow_run(&run);
        assert_eq!(result.run_id, 7);
        assert_eq!(result.conclusion.as_deref(), Some("success"));
        assert_eq!(result.name.as_deref(), Some("CI"));
    }

    #[test]
    fn status_completed_match() {
        assert!(status_completed("completed"));
        assert!(status_completed("Completed"));
        assert!(!status_completed("in_progress"));
    }
}
