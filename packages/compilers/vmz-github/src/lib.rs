//! GitHub Actions monitoring over the GitHub REST API. Never spawns `gh`.

#![deny(missing_docs)]

use std::time::{Duration, Instant};

use boost_net::Url;
use boost_net::http::{HttpTransport, Method, Request, Transport};

/// Whether the monitor returns as soon as it resolves a run or waits for completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorMode {
    /// Report the resolved run immediately.
    Status,
    /// Poll until the run reports a conclusion or the timeout expires.
    Wait,
}

/// One monitor invocation: repository identity, target run selection, and wait policy.
#[derive(Debug, Clone)]
pub struct MonitorRequest {
    /// Repository owner, for example an organization or user name.
    pub owner: String,
    /// Repository name without the owner prefix.
    pub repo: String,
    /// GitHub token used for authenticated requests. Anonymous access is rate limited.
    pub token: Option<String>,
    /// Monitor behaviour for this request.
    pub mode: MonitorMode,
    /// Workflow file name or id used when selecting the newest matching run.
    pub workflow: Option<String>,
    /// Exact run id. Takes precedence over every other selector.
    pub run_id: Option<u64>,
    /// Commit SHA filter (`head_sha`) when listing runs.
    pub head_sha: Option<String>,
    /// Branch filter when listing runs.
    pub branch: Option<String>,
    /// Total wait budget in seconds for `wait` mode.
    pub timeout_secs: u64,
    /// Poll interval in seconds for `wait` mode.
    pub interval_secs: u64,
    /// Conclusion that `wait` mode treats as success.
    pub required_conclusion: String,
}

const DEFAULT_TIMEOUT_SECS: u64 = 45 * 60;
const DEFAULT_INTERVAL_SECS: u64 = 15;
const DEFAULT_REQUIRED_CONCLUSION: &str = "success";

/// Snapshot of the resolved run reported back to the caller.
#[derive(Debug, Clone)]
pub struct MonitorResult {
    /// GitHub Actions run id.
    pub run_id: u64,
    /// Raw run status such as `queued`, `in_progress` or `completed`.
    pub status: String,
    /// Conclusion once the run completed (`success`, `failure`, …).
    pub conclusion: Option<String>,
    /// Browser URL for the run.
    pub html_url: String,
    /// Workflow display name when GitHub reports one.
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

#[derive(Debug)]
struct RunJson {
    id: u64,
    status: String,
    conclusion: Option<String>,
    html_url: String,
    name: String,
    head_sha: String,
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

    let body = get_body(transport, request.token.as_deref(), url)?;
    let document = data_text_json::json5::parse(&body)
        .map_err(|error| MonitorError::Json(error.to_string()))?;
    let raw_runs =
        document.get("workflow_runs").and_then(|value| value.as_array()).ok_or_else(|| {
            MonitorError::Json("GitHub response missing `workflow_runs` array".into())
        })?;
    let mut runs = Vec::with_capacity(raw_runs.elements.len());
    for item in &raw_runs.elements {
        let id = item
            .get("id")
            .and_then(|value| value.as_u64())
            .ok_or_else(|| MonitorError::Json("workflow run missing numeric `id`".into()))?;
        let status = item
            .get("status")
            .and_then(|value| value.as_str())
            .ok_or_else(|| MonitorError::Json("workflow run missing string `status`".into()))?
            .to_string();
        let conclusion = match item.get("conclusion") {
            None => None,
            Some(value) if is_json_null(value) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or_else(|| {
                        MonitorError::Json("workflow run `conclusion` must be a string".into())
                    })?
                    .to_string(),
            ),
        };
        let html_url = item
            .get("html_url")
            .and_then(|value| value.as_str())
            .ok_or_else(|| MonitorError::Json("workflow run missing string `html_url`".into()))?
            .to_string();
        let name = item
            .get("name")
            .and_then(|value| value.as_str())
            .ok_or_else(|| MonitorError::Json("workflow run missing string `name`".into()))?
            .to_string();
        let head_sha = match item.get("head_sha") {
            None => String::new(),
            Some(value) if is_json_null(value) => {
                return Err(MonitorError::Json("workflow run `head_sha` must be a string".into()));
            }
            Some(value) => value
                .as_str()
                .ok_or_else(|| {
                    MonitorError::Json("workflow run `head_sha` must be a string".into())
                })?
                .to_string(),
        };
        runs.push(RunJson { id, status, conclusion, html_url, name, head_sha });
    }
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
    let body = get_body(transport, request.token.as_deref(), url)?;
    let document = data_text_json::json5::parse(&body)
        .map_err(|error| MonitorError::Json(error.to_string()))?;
    let id = document
        .get("id")
        .and_then(|value| value.as_u64())
        .ok_or_else(|| MonitorError::Json("workflow run missing numeric `id`".into()))?;
    let status = document
        .get("status")
        .and_then(|value| value.as_str())
        .ok_or_else(|| MonitorError::Json("workflow run missing string `status`".into()))?
        .to_string();
    let conclusion = match document.get("conclusion") {
        None => None,
        Some(value) if is_json_null(value) => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| {
                    MonitorError::Json("workflow run `conclusion` must be a string".into())
                })?
                .to_string(),
        ),
    };
    let html_url = document
        .get("html_url")
        .and_then(|value| value.as_str())
        .ok_or_else(|| MonitorError::Json("workflow run missing string `html_url`".into()))?
        .to_string();
    let name = document
        .get("name")
        .and_then(|value| value.as_str())
        .ok_or_else(|| MonitorError::Json("workflow run missing string `name`".into()))?
        .to_string();
    let run = RunJson { id, status, conclusion, html_url, name, head_sha: String::new() };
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

fn get_body(
    transport: &HttpTransport,
    token: Option<&str>,
    url: Url,
) -> Result<String, MonitorError> {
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
    std::str::from_utf8(&response.body)
        .map(str::to_string)
        .map_err(|error| MonitorError::Json(format!("response is not UTF-8: {error}")))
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
    let request = parse_request(request_json)?;
    let result = monitor_blocking(request).map_err(|error| error.to_string())?;
    Ok(serialize_result(&result))
}

fn parse_request(request_json: &str) -> Result<MonitorRequest, String> {
    let document = data_text_json::json5::parse(request_json)
        .map_err(|error| format!("request JSON: {error}"))?;
    let object =
        document.as_object().ok_or_else(|| "request JSON must be an object".to_string())?;
    let required_string = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("`{key}` must be a string"))
    };
    let optional_string = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None => Ok(None),
            Some(value) if is_json_null(value) => Ok(None),
            Some(value) => value
                .as_str()
                .map(|text| Some(text.to_string()))
                .ok_or_else(|| format!("`{key}` must be a string")),
        }
    };
    let optional_u64 = |key: &str| -> Result<Option<u64>, String> {
        match object.get(key) {
            None => Ok(None),
            Some(value) if is_json_null(value) => Ok(None),
            Some(value) => value
                .as_u64()
                .map(Some)
                .ok_or_else(|| format!("`{key}` must be an unsigned integer")),
        }
    };
    let owner = required_string("owner")?;
    let repo = required_string("repo")?;
    let token = optional_string("token")?;
    let mode = match required_string("mode")?.as_str() {
        "status" => MonitorMode::Status,
        "wait" => MonitorMode::Wait,
        other => return Err(format!("`mode` must be `status` or `wait`, got `{other}`")),
    };
    let workflow = optional_string("workflow")?;
    let run_id = optional_u64("runId")?;
    let head_sha = optional_string("headSha")?;
    let branch = optional_string("branch")?;
    let timeout_secs = match object.get("timeoutSecs") {
        None => DEFAULT_TIMEOUT_SECS,
        Some(value) => {
            value.as_u64().ok_or_else(|| "`timeoutSecs` must be an unsigned integer".to_string())?
        }
    };
    let interval_secs = match object.get("intervalSecs") {
        None => DEFAULT_INTERVAL_SECS,
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "`intervalSecs` must be an unsigned integer".to_string())?,
    };
    let required_conclusion = match optional_string("requiredConclusion")? {
        Some(value) => value,
        None => DEFAULT_REQUIRED_CONCLUSION.to_string(),
    };
    Ok(MonitorRequest {
        owner,
        repo,
        token,
        mode,
        workflow,
        run_id,
        head_sha,
        branch,
        timeout_secs,
        interval_secs,
        required_conclusion,
    })
}

fn is_json_null(value: &data_text_json::ast::JsonValueNode) -> bool {
    matches!(value, data_text_json::ast::JsonValueNode::Null(_))
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn serialize_result(result: &MonitorResult) -> String {
    let mut out = String::from("{\"runId\":");
    out.push_str(&result.run_id.to_string());
    out.push_str(",\"status\":");
    push_json_string(&mut out, &result.status);
    out.push_str(",\"conclusion\":");
    match &result.conclusion {
        Some(conclusion) => push_json_string(&mut out, conclusion),
        None => out.push_str("null"),
    }
    out.push_str(",\"htmlUrl\":");
    push_json_string(&mut out, &result.html_url);
    out.push_str(",\"name\":");
    match &result.name {
        Some(name) => push_json_string(&mut out, name),
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_json() {
        let back = parse_request(
            r#"{"owner":"doki-land","repo":"vmz-framework","mode":"status","workflow":"ci.yml","headSha":"abc","branch":"dev","timeoutSecs":60,"intervalSecs":5}"#,
        )
        .unwrap();
        assert_eq!(back.owner, "doki-land");
        assert_eq!(back.repo, "vmz-framework");
        assert_eq!(back.mode, MonitorMode::Status);
        assert_eq!(back.workflow.as_deref(), Some("ci.yml"));
        assert_eq!(back.head_sha.as_deref(), Some("abc"));
        assert_eq!(back.branch.as_deref(), Some("dev"));
        assert_eq!(back.timeout_secs, 60);
        assert_eq!(back.interval_secs, 5);
        assert_eq!(back.required_conclusion, "success");
    }

    #[test]
    fn request_defaults_and_validation() {
        let back = parse_request(r#"{"owner":"o","repo":"r","mode":"wait"}"#).unwrap();
        assert_eq!(back.mode, MonitorMode::Wait);
        assert_eq!(back.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert_eq!(back.interval_secs, DEFAULT_INTERVAL_SECS);
        assert!(back.token.is_none());
        assert!(parse_request(r#"{"owner":"o","repo":"r","mode":"later"}"#).is_err());
        assert!(parse_request(r#"{"owner":"o","repo":"r"}"#).is_err());
    }

    #[test]
    fn maps_a_workflow_run_payload() {
        let run = RunJson {
            id: 7,
            status: "completed".into(),
            conclusion: Some("success".into()),
            html_url: "https://github.com/o/r/actions/runs/7".into(),
            name: "CI".into(),
            head_sha: "abc".into(),
        };
        let result = map_workflow_run(&run);
        assert_eq!(result.run_id, 7);
        assert_eq!(result.conclusion.as_deref(), Some("success"));
        assert_eq!(result.name.as_deref(), Some("CI"));
    }

    #[test]
    fn serializes_result_camel_case_and_escapes() {
        let json = serialize_result(&MonitorResult {
            run_id: 9,
            status: "completed".into(),
            conclusion: None,
            html_url: "https://github.com/o/r/actions/runs/9?x=\"y\"".into(),
            name: None,
        });
        assert_eq!(
            json,
            r#"{"runId":9,"status":"completed","conclusion":null,"htmlUrl":"https://github.com/o/r/actions/runs/9?x=\"y\"","name":null}"#
        );
    }

    #[test]
    fn status_completed_match() {
        assert!(status_completed("completed"));
        assert!(status_completed("Completed"));
        assert!(!status_completed("in_progress"));
    }
}
