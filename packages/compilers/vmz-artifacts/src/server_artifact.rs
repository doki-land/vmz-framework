//! ServerArtifact normalize — route decision tree, HTTP contract digests, adapters.
//!
//! Mirrors the historical TS assembler in `@vmz/vmz` (`emitServerArtifact`); hosts
//! only read / write files and call N-API.

use data_model::{DataValue, FromData, ToData};

use crate::error::ArtifactError;

/// Wire schema for `server-artifact.json`.
pub const SERVER_ARTIFACT_SCHEMA: &str = "vmz.server.artifact.v0";
/// Wire schema for the embedded HTTP contract digest payload.
pub const HTTP_CONTRACT_SCHEMA: &str = "vmz.http.contract.v0";
/// Wire schema for projected runtime adapter documents.
pub const SERVER_RUNTIME_ADAPTER_SCHEMA: &str = "vmz.server.runtime_adapter.v0";

const DEFAULT_RPC_PATH: &str = "/__vmz/rpc";

/// Closed server runtime whitelist (parity with TS `SERVER_RUNTIMES`).
pub const SERVER_RUNTIMES: &[&str] = &["node", "worker", "deno", "bun", "rust-host"];

/// Optional fields when normalizing a ServerArtifact.
#[derive(Debug, Clone, Default)]
pub struct ServerArtifactOpts {
    /// Delivery profile id.
    pub profile_id: Option<String>,
    /// Assembly id under the profile.
    pub assembly: Option<String>,
    /// Selected server runtime (`node` / `worker` / …).
    pub server_runtime: Option<String>,
    /// Optional pack digest from release packing.
    pub pack_digest: Option<String>,
}

fn text(value: &str) -> DataValue {
    DataValue::String(value.to_owned())
}

fn number(value: usize) -> DataValue {
    DataValue::Integer(value as i128)
}

/// 构造按键字典序排列的对象，保持与原有无类型 JSON 值一致的输出顺序。
fn json_obj(entries: &[(&str, DataValue)]) -> DataValue {
    let mut fields: Vec<(String, DataValue)> =
        entries.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    DataValue::Object(fields.into_iter().collect())
}

/// 解析无类型 JSON 值，并按字典序排列对象键（对齐既有 `Value` 行为）。
fn parse_value(text_input: &str) -> Option<DataValue> {
    data_text_json::data::parse_data(text_input).ok().map(|value| sort_keys(&value))
}

/// Normalize deployment + routes JSON into a ServerArtifact document value.
pub fn normalize_server_artifact(
    deployment_json: &str,
    routes_json: &str,
    opts: &ServerArtifactOpts,
) -> Result<DataValue, ArtifactError> {
    let deployment: DataValue = if deployment_json.trim().is_empty() {
        DataValue::Null
    } else {
        parse_value(deployment_json).unwrap_or(DataValue::Null)
    };
    let routes: DataValue = if routes_json.trim().is_empty() {
        DataValue::Array(vec![])
    } else {
        parse_value(routes_json).unwrap_or(DataValue::Array(vec![]))
    };

    let deployment_obj = match &deployment {
        DataValue::Object(m) => m.clone(),
        _ => match json_obj(&[
            ("schema", DataValue::Null),
            ("units", DataValue::Array(vec![])),
        ]) {
            DataValue::Object(m) => m,
            _ => unreachable!(),
        },
    };

    let route_rows = match &routes {
        DataValue::Array(a) => a.clone(),
        _ => vec![],
    };

    let selected_runtime = normalize_runtime(opts.server_runtime.as_deref());
    let units = match deployment_obj.get("units") {
        Some(DataValue::Array(a)) => a.clone(),
        _ => vec![],
    };

    let mut public_routes: Vec<DataValue> = Vec::new();
    for r in &route_rows {
        let verb = str_field(r, "verb", "GET").to_uppercase();
        let path = str_field(r, "path", "");
        let module_id = str_field(r, "moduleId", "");
        let method = str_field(r, "method", "");
        let class_name = match r.get("className") {
            Some(DataValue::Null) | None => DataValue::Null,
            Some(v) => text(v.as_str().unwrap_or("")),
        };
        public_routes.push(json_obj(&[
            ("verb", text(&verb)),
            ("path", text(&path)),
            ("moduleId", text(&module_id)),
            ("method", text(&method)),
            ("className", class_name),
            ("visibility", text("public")),
            ("kind", text("server-route")),
        ]));
    }

    let public_keys: std::collections::HashSet<String> = public_routes
        .iter()
        .map(|r| format!("{}::{}", str_field(r, "moduleId", ""), str_field(r, "method", "")))
        .collect();

    let mut internal_capabilities: Vec<DataValue> = Vec::new();
    for u in &units {
        let module_id = match u.get("serverModuleId") {
            Some(DataValue::Null) | None => String::new(),
            Some(v) => v.as_str().unwrap_or("").to_string(),
        };
        if module_id.is_empty() {
            continue;
        }
        let caps: Vec<String> = match u.get("capabilities") {
            Some(DataValue::Array(a)) => {
                a.iter().map(|c| c.as_str().unwrap_or("").to_string()).collect()
            }
            _ => vec![],
        };
        let chunk_id = str_field(u, "chunkId", "");
        for method in caps {
            let key = format!("{module_id}::{method}");
            if public_keys.contains(&key) {
                continue;
            }
            internal_capabilities.push(json_obj(&[
                ("chunkId", text(&chunk_id)),
                ("moduleId", text(&module_id)),
                ("method", text(&method)),
                ("visibility", text("internal")),
                ("kind", text("capability")),
            ]));
        }
    }

    let mut route_decision_tree: Vec<DataValue> = vec![json_obj(&[
        ("id", text("rpc")),
        (
            "match",
            json_obj(&[("method", text("POST")), ("path", text(DEFAULT_RPC_PATH))]),
        ),
        ("action", text("invoke-rpc")),
        ("visibility", text("internal-transport")),
    ])];
    for (i, r) in public_routes.iter().enumerate() {
        route_decision_tree.push(json_obj(&[
            ("id", text(&format!("public-route-{i}"))),
            (
                "match",
                json_obj(&[
                    ("method", text(&str_field(r, "verb", "GET"))),
                    ("path", text(&str_field(r, "path", ""))),
                ]),
            ),
            ("action", text("invoke-server-route")),
            (
                "target",
                json_obj(&[
                    ("moduleId", text(&str_field(r, "moduleId", ""))),
                    ("method", text(&str_field(r, "method", ""))),
                ]),
            ),
            ("visibility", text("public")),
        ]));
    }

    let http_public: Vec<DataValue> = public_routes
        .iter()
        .map(|r| {
            json_obj(&[
                ("verb", text(&str_field(r, "verb", "GET"))),
                ("path", text(&str_field(r, "path", ""))),
                ("moduleId", text(&str_field(r, "moduleId", ""))),
                ("method", text(&str_field(r, "method", ""))),
            ])
        })
        .collect();

    let http_contract_body = json_obj(&[
        ("schema", text(HTTP_CONTRACT_SCHEMA)),
        ("rpcPath", text(DEFAULT_RPC_PATH)),
        ("publicRoutes", DataValue::Array(http_public)),
        ("internalCapabilityCount", number(internal_capabilities.len())),
        ("entry", text("fetch")),
    ]);
    let http_contract_digest = sha256_hex(&canonical_json(&http_contract_body));

    let adapters = json_obj(&[
        (
            "node",
            json_obj(&[
                ("kind", text("node-http")),
                ("status", text("runtime")),
                ("entry", text("handleNodeRequest")),
            ]),
        ),
        (
            "worker",
            json_obj(&[
                ("kind", text("fetch")),
                ("status", text("runtime")),
                ("entry", text("handleFetchRequest")),
            ]),
        ),
        (
            "deno",
            json_obj(&[
                ("kind", text("fetch")),
                ("status", text("projected")),
                ("entry", text("handleFetchRequest")),
            ]),
        ),
        (
            "bun",
            json_obj(&[
                ("kind", text("fetch")),
                ("status", text("projected")),
                ("entry", text("handleFetchRequest")),
            ]),
        ),
        (
            "rust-host",
            json_obj(&[
                ("kind", text("contract-projection")),
                ("status", text("projected")),
                ("entry", text("fetch")),
            ]),
        ),
    ]);

    let deployment_schema = deployment_obj.get("schema").cloned().unwrap_or(DataValue::Null);

    let mut artifact = json_obj(&[
        ("schema", text(SERVER_ARTIFACT_SCHEMA)),
        ("profileId", opt_string_or_null(opts.profile_id.as_deref())),
        ("assembly", opt_string_or_null(opts.assembly.as_deref())),
        ("selectedRuntime", text(&selected_runtime)),
        (
            "entry",
            json_obj(&[
                ("kind", text("fetch")),
                (
                    "standards",
                    DataValue::Array(vec![
                        text("Request"),
                        text("Response"),
                        text("Streams"),
                        text("AbortSignal"),
                    ]),
                ),
                ("rpcPath", text(DEFAULT_RPC_PATH)),
            ]),
        ),
        (
            "httpContract",
            json_obj(&[
                ("schema", text(HTTP_CONTRACT_SCHEMA)),
                ("digest", text(&http_contract_digest)),
            ]),
        ),
        ("publicRoutes", DataValue::Array(public_routes)),
        ("internalCapabilities", DataValue::Array(internal_capabilities)),
        ("middlewareUnits", DataValue::Array(vec![])),
        ("routeDecisionTree", DataValue::Array(route_decision_tree)),
        ("deploymentSchema", deployment_schema),
        ("packDigest", opt_string_or_null(opts.pack_digest.as_deref())),
        ("adapters", adapters),
    ]);

    let artifact_digest = sha256_hex(&canonical_json(&artifact));
    if let DataValue::Object(ref mut m) = artifact {
        m.insert("artifactDigest", text(&artifact_digest));
    }
    let artifact = sort_keys(&artifact);

    Ok(artifact)
}

/// Normalize and serialize ServerArtifact as a JSON string.
pub fn normalize_server_artifact_json(
    deployment_json: &str,
    routes_json: &str,
    opts: &ServerArtifactOpts,
) -> Result<String, ArtifactError> {
    let artifact = normalize_server_artifact(deployment_json, routes_json, opts)?;
    Ok(data_text_json::data::to_json_string(&artifact)?)
}

/// 按 JSON Pointer 读取嵌套值。
fn pointer<'a>(value: &'a DataValue, path: &str) -> Option<&'a DataValue> {
    let mut current = value;
    for segment in path.split('/').skip(1) {
        current = current.get(segment)?;
    }
    Some(current)
}

/// Project a runtime adapter document from a normalized ServerArtifact value.
pub fn project_server_runtime_adapter(
    artifact: &DataValue,
    adapter_id: &str,
) -> Result<DataValue, ArtifactError> {
    let id = adapter_id.trim();
    if !SERVER_RUNTIMES.contains(&id) && id != "worker" {
        return Err(ArtifactError::Message(format!(
            "projectServerRuntimeAdapter: unknown adapter {id}"
        )));
    }

    let artifact_digest = artifact.get("artifactDigest").cloned().unwrap_or(DataValue::Null);
    let http_digest = pointer(artifact, "/httpContract/digest").cloned().unwrap_or(DataValue::Null);
    let public_count = match artifact.get("publicRoutes") {
        Some(DataValue::Array(a)) => a.len(),
        _ => 0,
    };
    let internal_count = match artifact.get("internalCapabilities") {
        Some(DataValue::Array(a)) => a.len(),
        _ => 0,
    };
    let entry = artifact.get("entry").cloned().unwrap_or(DataValue::Null);

    let mut base = json_obj(&[
        ("schema", text(SERVER_RUNTIME_ADAPTER_SCHEMA)),
        ("adapterId", text(id)),
        ("artifactDigest", artifact_digest),
        ("httpContractDigest", http_digest),
        ("spaFallback", DataValue::Bool(false)),
        ("entry", entry),
        ("publicRouteCount", number(public_count)),
        ("internalCapabilityCount", number(internal_count)),
    ]);

    let extra = if id == "node" {
        json_obj(&[
            ("host", text("node:http")),
            ("invoke", text("handleNodeRequest")),
            ("status", text("runtime")),
        ])
    } else if id == "worker" || id == "deno" || id == "bun" {
        let note = if id == "worker" {
            "Fetch entry; live thin gated via worker-shaped subprocess host"
        } else {
            "Fetch contract projection; live runtime not gated"
        };
        let status = if id == "worker" { "runtime" } else { "projected" };
        json_obj(&[
            ("host", text("fetch")),
            ("invoke", text("handleFetchRequest")),
            ("status", text(status)),
            ("note", text(note)),
        ])
    } else {
        // rust-host
        json_obj(&[
            ("host", text("rust-fetch-consumer")),
            ("invoke", text("fetch")),
            ("status", text("projected")),
            (
                "note",
                text("contract projection only — live Rust host binary parity not gated"),
            ),
            (
                "consumes",
                DataValue::Array(vec![
                    text("server-artifact.json"),
                    text("vmz-routes.json"),
                    text("vmz-deployment.json"),
                ]),
            ),
        ])
    };

    if let (DataValue::Object(base_m), DataValue::Object(extra_m)) = (&mut base, extra) {
        for (k, v) in extra_m.into_fields() {
            base_m.insert(k, v);
        }
    }

    Ok(sort_keys(&base))
}

/// Project adapter and serialize as JSON string.
pub fn project_server_runtime_adapter_json(
    artifact_json: &str,
    adapter_id: &str,
) -> Result<String, ArtifactError> {
    let artifact: DataValue = data_text_json::data::parse_data(artifact_json)?;
    let artifact = sort_keys(&artifact);
    let projection = project_server_runtime_adapter(&artifact, adapter_id)?;
    Ok(data_text_json::data::to_json_string(&projection)?)
}

fn normalize_runtime(raw: Option<&str>) -> String {
    let v = raw.unwrap_or("node").trim();
    if SERVER_RUNTIMES.contains(&v) { v.to_string() } else { "node".into() }
}

fn str_field(v: &DataValue, key: &str, default: &str) -> String {
    match v.get(key) {
        Some(DataValue::String(s)) => s.clone(),
        Some(other) => other.as_str().unwrap_or(default).to_string(),
        None => default.to_string(),
    }
}

fn opt_string_or_null(v: Option<&str>) -> DataValue {
    match v {
        Some(s) if !s.is_empty() => text(s),
        _ => DataValue::Null,
    }
}

/// Recursively sort object keys (parity with TS `sortKeys` + `JSON.stringify`).
pub fn sort_keys(value: &DataValue) -> DataValue {
    match value {
        DataValue::Object(object) => {
            let mut fields: Vec<(String, DataValue)> = object
                .iter()
                .map(|(key, value)| (key.to_owned(), sort_keys(value)))
                .collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            DataValue::Object(fields.into_iter().collect())
        }
        DataValue::Array(arr) => DataValue::Array(arr.iter().map(sort_keys).collect()),
        other => other.clone(),
    }
}

/// Compact JSON with recursively sorted object keys.
pub fn canonical_json(value: &DataValue) -> String {
    data_text_json::data::to_json_string(&sort_keys(value)).expect("canonical json serialize")
}

fn sha256_hex(text_input: &str) -> String {
    let dig = boost_crypto::hash::sha256(text_input.as_bytes());
    let mut out = String::with_capacity(dig.len() * 2);
    for b in dig {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Typed public-route row (documentation / tests).
#[derive(Debug, Clone, ToData, FromData, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublicRouteWire {
    /// HTTP verb.
    pub verb: String,
    /// Route path.
    pub path: String,
    /// Server module id.
    pub module_id: String,
    /// Method name.
    pub method: String,
    /// Optional class name.
    pub class_name: Option<String>,
    /// Always `public`.
    pub visibility: String,
    /// Always `server-route`.
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(value: &'a DataValue, key: &str) -> &'a DataValue {
        value.get(key).unwrap_or_else(|| panic!("missing field {key}"))
    }

    #[test]
    fn empty_inputs_produce_artifact_digest() {
        let art =
            normalize_server_artifact("{}", "[]", &ServerArtifactOpts::default()).expect("ok");
        assert_eq!(field(&art, "schema").as_str(), Some(SERVER_ARTIFACT_SCHEMA));
        assert_eq!(field(&art, "selectedRuntime").as_str(), Some("node"));
        assert!(field(&art, "artifactDigest").as_str().unwrap().len() == 64);
        assert_eq!(field(&art, "routeDecisionTree").as_array().unwrap().len(), 1);
    }

    #[test]
    fn public_and_internal_split() {
        let deployment = r##"{
          "schema": "vmz.deployment.v0",
          "units": [{
            "chunkId": "pages/x",
            "kind": "page",
            "serverModuleId": "#server/pages/x",
            "capabilities": ["publicFn", "secretFn"]
          }]
        }"##;
        let routes = r##"[{
          "verb": "get",
          "path": "/api/x",
          "moduleId": "#server/pages/x",
          "method": "publicFn"
        }]"##;
        let art = normalize_server_artifact(deployment, routes, &ServerArtifactOpts::default())
            .expect("ok");
        assert_eq!(field(&art, "publicRoutes").as_array().unwrap().len(), 1);
        let internals = field(&art, "internalCapabilities").as_array().unwrap();
        assert_eq!(internals.len(), 1);
        assert_eq!(field(&internals[0], "method").as_str(), Some("secretFn"));
    }

    #[test]
    fn adapter_projection_worker() {
        let art =
            normalize_server_artifact("{}", "[]", &ServerArtifactOpts::default()).expect("ok");
        let proj = project_server_runtime_adapter(&art, "worker").expect("proj");
        assert_eq!(field(&proj, "schema").as_str(), Some(SERVER_RUNTIME_ADAPTER_SCHEMA));
        assert_eq!(field(&proj, "host").as_str(), Some("fetch"));
        assert_eq!(field(&proj, "status").as_str(), Some("runtime"));
    }
}
