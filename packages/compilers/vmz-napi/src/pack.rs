//! N-API bridge for the `vmz-pack` packing chain (frozen contract `v0`).
//!
//! Two string-in / string-out functions: `packPlan` (plan only) and
//! `packWrite` (plan + emit to `outDir`). The request/response JSON shapes
//! are defined by the wire structs below; every conversion is a plain Rust
//! function independent of napi so it is unit-testable without a Node host.
//!
//! `plan.styles` carries one entry per aggregated CSS artifact
//! (`fileName` / `url` / `modules` / `sourcePaths`); the CSS text itself
//! stays Rust-side and only `packWrite` materializes it on disk.
//!
//! Error posture: JSON parse failure, missing fields, unknown fields,
//! invalid `target` or `uses` not covering every entry logical all collapse
//! into a single `{ ok: false }` response carrying
//! `vmz::napi::pack::invalid_request`. `plan_emit` / `write_emit` error
//! diagnostics are forwarded verbatim with `ok: false`; a successful
//! `plan_emit` with non-empty diagnostics (warnings) returns `ok: true`
//! with the plan. Nothing here panics and nothing throws through N-API.
//! Graph-level diagnostics (entry canonicalization / read failures) mean a
//! requested entry is absent from the plan, so they are surfaced as
//! `ok: false` instead of silently producing a partial plan. Link-level
//! diagnostics split the same way: `vmz::pack::link::unknown_export` and
//! failed-resolution edges (`vmz::pack::resolve::*`, except the supported
//! `node_builtin_external` and `dynamic_url_external` forms) are `ok: false`
//! — silently shipping them would defer the failure to a browser SyntaxError
//! or a runtime 404.

use std::path::{Path, PathBuf};

#[cfg(not(test))]
use binding_node::napi;
use data_model::{FromData, ToData};
use vmz_pack::diag::PackDiagnostic;
use vmz_pack::emit::{EmitCache, EmitOptions, EmitPlan};
use vmz_pack::link::{EntryExecution, EntryExports, EntryUse};
use vmz_pack::resolve::Target;

/// Stable diagnostic code for every request-shape rejection at this boundary.
const INVALID_REQUEST: &str = "vmz::napi::pack::invalid_request";

// ---------------------------------------------------------------------------
// Request wire
// ---------------------------------------------------------------------------

/// Packed request: entries + target + root + per-entry link demands + public base.
/// `origins`（可缺省 = 空）把 canonical 产物路径映射回 canonical 源文件路径：
/// 编译投影（`dist/**.client.js` ← `src/**.vmz`，含依赖包组件）的裸说明符
/// 包发现以源位置上溯，语义等同 Node 对符号链接包取 realpath。
/// `outRoot`（可缺省）是本轮产物输出目录：落在其下的模块按输出根相对
/// 路径命名 chunk id，使 id 不随 `--out-dir` 位置或机器变化。
#[derive(Debug, FromData)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestWire {
    entries: Vec<EntryWire>,
    target: String,
    root: String,
    uses: Vec<UseWire>,
    public_base: String,
    #[serde(default)]
    origins: std::collections::HashMap<String, String>,
    #[serde(default)]
    out_root: Option<String>,
}

/// One logical entry with its absolute file path.
#[derive(Debug, FromData)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EntryWire {
    logical: String,
    path: String,
}

/// Execution dimension, mirroring `vmz_pack::link::EntryExecution`.
#[derive(Debug, FromData)]
#[serde(rename_all = "kebab-case")]
enum ExecutionWire {
    Full,
    SideEffects,
}

/// Export demand dimension, mirroring `vmz_pack::link::EntryExports`.
#[derive(Debug, FromData)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
enum ExportsWire {
    All,
    Named { names: Vec<String> },
    Unconsumed,
}

/// Link demand for one logical entry: two composable dimensions mirroring
/// [`EntryUse`]. Unknown spellings collapse into `invalid_request` through
/// serde rejection — no defaults, no guessing.
#[derive(Debug, FromData)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UseWire {
    logical: String,
    execution: ExecutionWire,
    exports: ExportsWire,
}

// ---------------------------------------------------------------------------
// Response wire (mirrors `EmitPlan` field-for-field, no new semantics)
// ---------------------------------------------------------------------------

/// Unified response for `packPlan` / `packWrite`.
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct ResponseWire {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<PlanWire>,
    diagnostics: Vec<DiagnosticWire>,
}

/// Serialized `vmz_pack::emit::EmitPlan` minus its diagnostics field
/// (those go to the top-level `diagnostics` array).
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct PlanWire {
    artifacts: Vec<ArtifactWire>,
    styles: Vec<StyleWire>,
    assets: Vec<AssetWire>,
    entry_files: Vec<EntryFileWire>,
    dynamic_files: Vec<DynamicFileWire>,
    manifest_json: String,
    /// 本次输入的摘要（图结构 + 源字节 + emit 选项）。
    input_digest: String,
    /// 图结构摘要：变化即整体失效，不允许部分 chunk 复用。
    graph_digest: String,
}

/// One chunk artifact (`ChunkArtifact`). The source map JSON itself stays
/// Rust-side (like `StyleWire::content`); the wire only carries the map
/// file name `<fileName>.map`, which `packWrite` materializes on disk.
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct ArtifactWire {
    chunk_id: String,
    file_name: String,
    code: String,
    modules: Vec<String>,
    imports: Vec<String>,
    dynamic: Vec<String>,
    source_map_file_name: String,
}

/// One aggregated CSS artifact (`StyleArtifact`). `content` stays Rust-side:
/// the wire carries identity and provenance, `packWrite` writes the file.
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct StyleWire {
    file_name: String,
    url: String,
    modules: Vec<String>,
    source_paths: Vec<String>,
}

/// One asset artifact (`AssetArtifact`).
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct AssetWire {
    module_path: String,
    specifier: String,
    file_name: String,
    url: String,
    source_path: String,
}

/// Logical entry → emitted file (`EmitPlan::entry_files` tuple pair).
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct EntryFileWire {
    logical: String,
    file: String,
}

/// Dynamic import edge file mapping (`EmitPlan::dynamic_files` tuple pair).
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct DynamicFileWire {
    from: String,
    to: String,
}

/// `PackDiagnostic` with `path` / `span` omitted when absent.
#[derive(Debug, ToData)]
#[serde(rename_all = "camelCase")]
struct DiagnosticWire {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<(usize, usize)>,
}

// ---------------------------------------------------------------------------
// Pure conversions (no napi dependency)
// ---------------------------------------------------------------------------

fn diagnostic_to_wire(diagnostic: &PackDiagnostic) -> DiagnosticWire {
    DiagnosticWire {
        code: diagnostic.code.clone(),
        message: diagnostic.message.clone(),
        path: diagnostic.path.clone(),
        span: diagnostic.span,
    }
}

fn diagnostics_to_wire(diagnostics: &[PackDiagnostic]) -> Vec<DiagnosticWire> {
    diagnostics.iter().map(diagnostic_to_wire).collect()
}

fn plan_to_wire(plan: &EmitPlan) -> PlanWire {
    PlanWire {
        artifacts: plan
            .artifacts
            .iter()
            .map(|artifact| ArtifactWire {
                chunk_id: artifact.chunk_id.clone(),
                file_name: artifact.file_name.clone(),
                code: artifact.code.clone(),
                modules: artifact.modules.clone(),
                imports: artifact.imports.clone(),
                dynamic: artifact.dynamic.clone(),
                source_map_file_name: format!("{}.map", artifact.file_name),
            })
            .collect(),
        styles: plan
            .styles
            .iter()
            .map(|style| StyleWire {
                file_name: style.file_name.clone(),
                url: style.url.clone(),
                modules: style.modules.clone(),
                source_paths: style.source_paths.clone(),
            })
            .collect(),
        assets: plan
            .assets
            .iter()
            .map(|asset| AssetWire {
                module_path: asset.module_path.clone(),
                specifier: asset.specifier.clone(),
                file_name: asset.file_name.clone(),
                url: asset.url.clone(),
                source_path: asset.source_path.clone(),
            })
            .collect(),
        entry_files: plan
            .entry_files
            .iter()
            .map(|(logical, file)| EntryFileWire { logical: logical.clone(), file: file.clone() })
            .collect(),
        dynamic_files: plan
            .dynamic_files
            .iter()
            .map(|(from, to)| DynamicFileWire { from: from.clone(), to: to.clone() })
            .collect(),
        manifest_json: plan.manifest_json.clone(),
        input_digest: plan.input_digest.clone(),
        graph_digest: plan.graph_digest.clone(),
    }
}

/// Strict `target` spelling → `vmz_pack::resolve::Target`; anything else is
/// rejected (no default, no guessing).
fn target_from_str(raw: &str) -> Option<Target> {
    match raw {
        "browser" => Some(Target::Browser),
        "node" => Some(Target::Node),
        _ => None,
    }
}

fn invalid_request(message: String) -> ResponseWire {
    ResponseWire {
        ok: false,
        plan: None,
        diagnostics: vec![DiagnosticWire {
            code: INVALID_REQUEST.to_string(),
            message,
            path: None,
            span: None,
        }],
    }
}

fn failed(diagnostics: Vec<PackDiagnostic>) -> ResponseWire {
    ResponseWire { ok: false, plan: None, diagnostics: diagnostics_to_wire(&diagnostics) }
}

fn succeeded(plan: &EmitPlan) -> ResponseWire {
    ResponseWire {
        ok: true,
        plan: Some(plan_to_wire(plan)),
        diagnostics: diagnostics_to_wire(&plan.diagnostics),
    }
}

/// Serialize a response; the shape is String/Vec only, so failure is
/// structurally impossible — degrade to an explicit `invalid_request`
/// rather than panicking across the N-API boundary.
fn serialize(response: &ResponseWire) -> String {
    match data_text_json::data::to_json_string(&response.to_data()) {
        Ok(json) => json,
        Err(err) => data_text_json::data::to_json_string(
            &invalid_request(format!("response serialization failed: {err}")).to_data(),
        )
        .expect("static string-only response shape cannot fail serialization"),
    }
}

/// Outcome of running the pack chain on a parsed request.
enum Chain {
    /// Request rejected before the chain (or graph-level entry failure).
    Failed(Vec<PackDiagnostic>),
    /// `plan_emit` produced a complete plan plus whether the graph structure
    /// changed relative to the previous build (any change forbids reuse).
    Planned(EmitPlan, bool),
}

/// `origins` wire map → canonical 路径对。两端都 canonicalize（pnpm 符号链接
/// 由此并入 realpath 口径，与图节点身份一致）；任一端不落盘即请求级拒绝，
/// 不静默丢 provenance。
fn canonicalize_origins(
    origins: &std::collections::HashMap<String, String>,
) -> Result<std::collections::HashMap<PathBuf, PathBuf>, ResponseWire> {
    let mut out = std::collections::HashMap::with_capacity(origins.len());
    for (emitted, source) in origins {
        let emitted_canon = std::fs::canonicalize(emitted).map_err(|err| {
            invalid_request(format!("origins key `{emitted}` cannot canonicalize: {err}"))
        })?;
        let source_canon = std::fs::canonicalize(source).map_err(|err| {
            invalid_request(format!("origins value `{source}` cannot canonicalize: {err}"))
        })?;
        out.insert(emitted_canon, source_canon);
    }
    Ok(out)
}

/// Parse + validate the request, then run graph → link → chunks → plan_emit.
/// Never panics; every failure is a diagnostic vector for the response.
fn run_chain(request_json: &str, cache: &mut EmitCache) -> Result<Chain, ResponseWire> {
    let request: RequestWire = match data_text_json::data::parse_data(request_json)
        .and_then(|value| RequestWire::from_data(&value))
    {
        Ok(request) => request,
        Err(err) => return Err(invalid_request(err.to_string())),
    };
    let Some(target) = target_from_str(&request.target) else {
        return Err(invalid_request(format!(
            "invalid target `{}`: expected \"browser\" or \"node\"",
            request.target
        )));
    };
    let missing: Vec<&str> = request
        .entries
        .iter()
        .map(|entry| entry.logical.as_str())
        .filter(|logical| !request.uses.iter().any(|use_wire| &use_wire.logical == *logical))
        .collect();
    if !missing.is_empty() {
        return Err(invalid_request(format!(
            "uses must cover every entry logical; missing: {}",
            missing.join(", ")
        )));
    }

    let entries: Vec<(String, PathBuf)> = request
        .entries
        .iter()
        .map(|entry| (entry.logical.clone(), PathBuf::from(&entry.path)))
        .collect();
    let entry_uses: Vec<EntryUse> = request
        .uses
        .iter()
        .map(|use_wire| EntryUse {
            entry_logical: use_wire.logical.clone(),
            execution: match use_wire.execution {
                ExecutionWire::Full => EntryExecution::Full,
                ExecutionWire::SideEffects => EntryExecution::SideEffects,
            },
            exports: match &use_wire.exports {
                ExportsWire::All => EntryExports::All,
                ExportsWire::Named { names } => EntryExports::Named(names.clone()),
                ExportsWire::Unconsumed => EntryExports::Unconsumed,
            },
        })
        .collect();

    let origins = match canonicalize_origins(&request.origins) {
        Ok(origins) => origins,
        Err(response) => return Err(response),
    };
    let out_root = match request.out_root.as_deref() {
        None => None,
        Some(raw) => {
            if !Path::new(raw).is_absolute() {
                return Err(invalid_request(format!("outRoot must be an absolute path: {raw}")));
            }
            Some(Path::new(raw))
        }
    };
    let graph = vmz_pack::graph::build_graph_with_roots(
        &entries,
        target,
        Path::new(&request.root),
        out_root,
        &origins,
    );
    if !graph.diagnostics.is_empty() {
        return Ok(Chain::Failed(graph.diagnostics.clone()));
    }
    let link_plan = vmz_pack::link::link(&graph, &entry_uses);
    // 链接诊断里的两类必须升级构建失败，不静默放行：未知导出（否则浏览器
    // 实例化时 SyntaxError）与解析失败边（否则产物留下悬空 import，运行时
    // 404 / ReferenceError）。`node:` 内建外部模块与根绝对 URL 动态 import
    // 维持原文保留的支持形态；事实不完整模块维持保守隔离路径，都不是本层
    // 拦截对象。
    let fatal: Vec<PackDiagnostic> = link_plan
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == "vmz::pack::link::unknown_export"
                || (diagnostic.code.starts_with("vmz::pack::resolve::")
                    && diagnostic.code != vmz_pack::resolve::CODE_NODE_BUILTIN
                    && diagnostic.code != vmz_pack::resolve::CODE_DYNAMIC_URL_EXTERNAL)
        })
        .cloned()
        .collect();
    if !fatal.is_empty() {
        return Ok(Chain::Failed(fatal));
    }
    let chunk_plan = vmz_pack::chunk::plan_chunks(&graph, &link_plan);
    let options = EmitOptions { public_base: request.public_base.clone(), minify: true };
    match vmz_pack::emit::plan_emit_with_cache(&graph, &link_plan, &chunk_plan, &options, cache) {
        Err(diagnostics) => Ok(Chain::Failed(diagnostics)),
        Ok(plan) => {
            let graph_changed = cache.graph_changed();
            Ok(Chain::Planned(plan, graph_changed))
        }
    }
}

/// `packPlan` core: request JSON in, response JSON out.
fn pack_plan_core(request_json: &str) -> String {
    let mut cache = EmitCache::disabled();
    match run_chain(request_json, &mut cache) {
        Err(response) => serialize(&response),
        Ok(Chain::Failed(diagnostics)) => serialize(&failed(diagnostics)),
        Ok(Chain::Planned(plan, _)) => serialize(&succeeded(&plan)),
    }
}

/// `packWrite` core: same chain, then the incremental writer into `out_dir`.
fn pack_write_core(request_json: &str, out_dir: &str) -> String {
    let mut cache = EmitCache::load(Path::new(out_dir));
    match run_chain(request_json, &mut cache) {
        Err(response) => serialize(&response),
        Ok(Chain::Failed(diagnostics)) => serialize(&failed(diagnostics)),
        Ok(Chain::Planned(plan, graph_changed)) => {
            let result =
                vmz_pack::emit::write_emit_incremental(&plan, Path::new(out_dir), !graph_changed);
            match result {
                Ok(()) => {
                    // 写盘成功后才回写缓存：失败的产物集不允许污染下一次复用。
                    if let Err(error) = cache.store() {
                        return serialize(&failed(vec![PackDiagnostic::new(
                            "vmz::pack::emit::cache_failed",
                            format!("cannot store pack cache: {error}"),
                        )]));
                    }
                    serialize(&succeeded(&plan))
                }
                Err(diagnostics) => serialize(&failed(diagnostics)),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// N-API surface (string in / string out, never throws)
// ---------------------------------------------------------------------------

/// vmz-pack plan-only entry (`v0` contract). Request and response are JSON
/// strings; failures are reported in-band as `ok: false` diagnostics.
#[cfg(not(test))]
#[napi]
pub fn pack_plan(request_json: String) -> String {
    pack_plan_core(&request_json)
}

/// vmz-pack plan + write entry (`v0` contract). Same JSON shapes as
/// [`pack_plan`]; artifacts are written under `out_dir` on success.
#[cfg(not(test))]
#[napi]
pub fn pack_write(request_json: String, out_dir: String) -> String {
    pack_write_core(&request_json, &out_dir)
}

// ---------------------------------------------------------------------------
// Tests (pure functions, no Node host)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use data_model::{DataValue as Value, data_json as json};
    use std::fs;

    fn wire(value: Value) -> String {
        data_text_json::data::to_json_string(&value).expect("test json must serialize")
    }

    /// Minimal three-file project: entry.js → lib.js → util.js.
    fn temp_tree(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("vmz-napi-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/util.js"), "export const VALUE = 1;\n").unwrap();
        fs::write(
            root.join("src/lib.js"),
            "import { VALUE } from \"./util.js\";\nexport function greet() { return VALUE; }\n",
        )
        .unwrap();
        fs::write(
            root.join("src/entry.js"),
            "import { greet } from \"./lib.js\";\nexport function main() { return greet(); }\n",
        )
        .unwrap();
        root
    }

    fn request(root: &Path, target: &str, uses: Value) -> String {
        wire(json!({
            "entries": [{ "logical": "main", "path": root.join("src").join("entry.js").display().to_string() }],
            "target": target,
            "root": root.display().to_string(),
            "uses": uses,
            "publicBase": "/_vmz/"
        }))
    }

    fn full_uses() -> Value {
        json!([{ "logical": "main", "execution": "full", "exports": { "kind": "all" } }])
    }

    fn parse(json: &str) -> Value {
        data_text_json::data::parse_data(json).expect("response must always be valid JSON")
    }

    #[test]
    fn pack_plan_success_shape() {
        let root = temp_tree("plan");
        let response = parse(&pack_plan_core(&request(&root, "browser", full_uses())));
        assert_eq!(response["ok"], Value::Bool(true));
        let artifacts = response["plan"]["artifacts"].as_array().unwrap();
        assert!(!artifacts.is_empty(), "entry chunk expected");
        let entry = artifacts
            .iter()
            .find(|artifact| {
                artifact["chunkId"].as_str().is_some_and(|id| id.starts_with("entry/"))
            })
            .expect("entry artifact");
        // File name shape: `<slug>-<hash8>.js` (hash from the emit layer, not hardcoded).
        let file_name = entry["fileName"].as_str().unwrap();
        let stem = file_name.strip_suffix(".js").expect("js suffix");
        let hash = stem.rsplit('-').next().expect("hash segment");
        assert_eq!(hash.len(), 8);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()), "hex fingerprint: {hash}");
        assert!(
            stem[..stem.len() - hash.len() - 1].starts_with("entry-"),
            "slug from entry chunk id: {stem}"
        );
        // entryFiles maps the logical name onto that file.
        let entry_files = response["plan"]["entryFiles"].as_array().unwrap();
        assert!(
            entry_files
                .iter()
                .any(|ef| ef["logical"] == "main" && ef["file"] == Value::String(file_name.into()))
        );
        // Chunk members carry the normalized module paths.
        let modules = entry["modules"].as_array().unwrap();
        assert!(modules.iter().any(|m| m.as_str().unwrap().ends_with("src/lib.js")
            || m.as_str().unwrap().replace('\\', "/").ends_with("src/lib.js")));
        // The wire carries the map file name only, never the map JSON.
        assert_eq!(entry["sourceMapFileName"].as_str(), Some(&format!("{file_name}.map")[..]));
        // manifestJson is a JSON string under the frozen `v0` namespace.
        let manifest: Value =
            data_text_json::data::parse_data(response["plan"]["manifestJson"].as_str().unwrap())
                .unwrap();
        assert_eq!(manifest["version"], "v0");
    }

    #[test]
    fn pack_write_emits_files() {
        let root = temp_tree("write");
        let out = root.join("dist");
        let response = parse(&pack_write_core(
            &request(&root, "browser", full_uses()),
            &out.to_string_lossy(),
        ));
        assert_eq!(response["ok"], Value::Bool(true));
        let artifacts = response["plan"]["artifacts"].as_array().unwrap();
        assert!(!artifacts.is_empty());
        for artifact in artifacts {
            let path = out.join(artifact["fileName"].as_str().unwrap());
            assert!(path.is_file(), "artifact written: {}", path.display());
            // The map file lands next to the chunk and the chunk text ends
            // with the `sourceMappingURL` comment naming it.
            let map_name = artifact["sourceMapFileName"].as_str().unwrap();
            let map_path = out.join(map_name);
            assert!(map_path.is_file(), "source map written: {}", map_path.display());
            let js = fs::read_to_string(&path).unwrap();
            assert!(js.ends_with(&format!("//# sourceMappingURL={map_name}\n")), "{js}");
        }
        assert!(out.join("manifest.json").is_file());
    }

    /// CSS 项目：entry → theme.css + lib.js；lib → base.css + theme.css。
    /// 执行序 lib 先于 entry，去重先到先得 → 级联 base 在前、theme 在后。
    fn temp_tree_css(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("vmz-napi-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/theme.css"), "body { color: red; }\n").unwrap();
        fs::write(root.join("src/base.css"), "body { color: blue; }\n").unwrap();
        fs::write(
            root.join("src/lib.js"),
            "import \"./base.css\";\nimport \"./theme.css\";\nexport const L = 1;\n",
        )
        .unwrap();
        fs::write(
            root.join("src/entry.js"),
            "import \"./theme.css\";\nimport { L } from \"./lib.js\";\nexport function main() { return L; }\n",
        )
        .unwrap();
        root
    }

    fn forward(value: &str) -> String {
        value.replace('\\', "/")
    }

    #[test]
    fn pack_plan_styles_wire_shape() {
        let root = temp_tree_css("styles-plan");
        let response = parse(&pack_plan_core(&request(&root, "browser", full_uses())));
        assert_eq!(response["ok"], Value::Bool(true));
        let styles = response["plan"]["styles"].as_array().unwrap();
        // 同一 chunk 聚合为一个 CSS 产物；同身份去重先到先得。
        assert_eq!(styles.len(), 1);
        let style = &styles[0];
        let file_name = style["fileName"].as_str().unwrap();
        let stem = file_name.strip_suffix(".css").expect("css suffix");
        let hash = stem.strip_prefix("style-").expect("style- prefix");
        assert_eq!(hash.len(), 8);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()), "hex fingerprint: {hash}");
        assert_eq!(style["url"], Value::String(format!("/_vmz/{file_name}")));
        // sourcePaths 按执行序去重：lib 的边先跑，base 在前、theme 在后。
        let source_paths: Vec<String> = style["sourcePaths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| forward(p.as_str().unwrap()))
            .collect();
        assert_eq!(source_paths.len(), 2);
        assert!(source_paths[0].ends_with("src/base.css"));
        assert!(source_paths[1].ends_with("src/theme.css"));
        // modules 为贡献级联的来源模块路径（有序）。
        let modules = style["modules"].as_array().unwrap();
        assert!(!modules.is_empty());
        assert!(modules.iter().any(|m| forward(m.as_str().unwrap()).ends_with("src/lib.js")));
        // content 不上 wire：文本只走 packWrite。
        assert!(style.get("content").is_none());
    }

    #[test]
    fn pack_write_materializes_css() {
        let root = temp_tree_css("styles-write");
        let out = root.join("dist");
        let response = parse(&pack_write_core(
            &request(&root, "browser", full_uses()),
            &out.to_string_lossy(),
        ));
        assert_eq!(response["ok"], Value::Bool(true));
        let styles = response["plan"]["styles"].as_array().unwrap();
        assert_eq!(styles.len(), 1);
        let path = out.join(styles[0]["fileName"].as_str().unwrap());
        assert!(path.is_file(), "css artifact written: {}", path.display());
        let css = fs::read_to_string(&path).unwrap();
        // 级联顺序是合同：base（蓝）先于 theme（红）。
        let blue = css.find("color: blue").expect("base.css inlined");
        let red = css.find("color: red").expect("theme.css inlined");
        assert!(blue < red, "cascade order: {css}");
        // theme.css 去重：两个模块都引用，只拼接一次。
        assert_eq!(css.matches("color: red").count(), 1);
        // JS 产物不含 CSS import 文本。
        for artifact in response["plan"]["artifacts"].as_array().unwrap() {
            let code =
                fs::read_to_string(out.join(artifact["fileName"].as_str().unwrap())).unwrap();
            assert!(!code.contains(".css"), "css import removed from js: {code}");
        }
    }

    #[test]
    fn invalid_json_is_invalid_request() {
        let response = parse(&pack_plan_core("{not json"));
        assert_eq!(response["ok"], Value::Bool(false));
        assert!(response.get("plan").is_none());
        assert_eq!(response["diagnostics"][0]["code"], INVALID_REQUEST);
    }

    /// 未知具名导出必须 `ok: false` 并携带 `unknown_export`：静默成功会把
    /// 失败推迟到浏览器实例化时的 SyntaxError。
    #[test]
    fn pack_plan_unknown_named_export_fails_loudly() {
        let root = std::env::temp_dir()
            .join(format!("vmz-napi-pack-unknown-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/real.js"), "export const known = 1;\n").unwrap();
        fs::write(
            root.join("src/entry.js"),
            "import { ghost } from \"./real.js\";\nexport function main() { return ghost; }\n",
        )
        .unwrap();
        let uses = json!([{ "logical": "main", "execution": "side-effects", "exports": { "kind": "named", "names": ["main"] } }]);
        let response = parse(&pack_plan_core(&request(&root, "browser", uses)));
        assert_eq!(response["ok"], Value::Bool(false), "{response:?}");
        assert!(response.get("plan").is_none(), "{response:?}");
        let codes: Vec<&str> = response["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert!(codes.contains(&"vmz::pack::link::unknown_export"), "{codes:?}");
        let message = response["diagnostics"][0]["message"].as_str().unwrap();
        assert!(message.contains("ghost"), "{message}");
        let _ = fs::remove_dir_all(&root);
    }

    /// 静态导入指向不存在的模块必须 `ok: false` 并携带解析诊断：静默成功
    /// 会在产物里留下悬空 import（运行时 404 / ReferenceError）。
    #[test]
    fn pack_plan_missing_import_target_fails_loudly() {
        let root = std::env::temp_dir()
            .join(format!("vmz-napi-pack-missing-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("src/entry.js"),
            "import { ghost } from \"./ghost.js\";\nexport function main() { return ghost; }\n",
        )
        .unwrap();
        let uses = json!([{ "logical": "main", "execution": "side-effects", "exports": { "kind": "named", "names": ["main"] } }]);
        let response = parse(&pack_plan_core(&request(&root, "browser", uses)));
        assert_eq!(response["ok"], Value::Bool(false), "{response:?}");
        assert!(response.get("plan").is_none(), "{response:?}");
        let codes: Vec<&str> = response["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert!(codes.iter().any(|code| code.starts_with("vmz::pack::resolve::")), "{codes:?}");
        let message = response["diagnostics"][0]["message"].as_str().unwrap();
        assert!(message.contains("ghost"), "{message}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_uses_is_invalid_request() {
        let root = temp_tree("missing-uses");
        // `uses` present but not covering the entry logical.
        let response = parse(&pack_plan_core(&request(&root, "browser", json!([]))));
        assert_eq!(response["ok"], Value::Bool(false));
        assert_eq!(response["diagnostics"][0]["code"], INVALID_REQUEST);
        // `uses` field absent entirely.
        let json = wire(json!({
            "entries": [{ "logical": "main", "path": root.join("src").join("entry.js").display().to_string() }],
            "target": "browser",
            "root": root.display().to_string(),
            "publicBase": "/_vmz/"
        }));
        let response = parse(&pack_plan_core(&json));
        assert_eq!(response["ok"], Value::Bool(false));
        assert_eq!(response["diagnostics"][0]["code"], INVALID_REQUEST);
    }

    #[test]
    fn invalid_target_is_invalid_request() {
        let root = temp_tree("bad-target");
        let response = parse(&pack_plan_core(&request(&root, "deno", full_uses())));
        assert_eq!(response["ok"], Value::Bool(false));
        assert_eq!(response["diagnostics"][0]["code"], INVALID_REQUEST);
    }

    /// 投影 provenance 端到端：entry → dist 产物模块（裸导入只在源树可见）。
    /// `origins` 缺省行为不变；提供时按源位置上溯；键非绝对路径即请求级拒绝。
    #[test]
    fn origins_wire_projects_bare_resolution_to_source_tree() {
        let root =
            std::env::temp_dir().join(format!("vmz-napi-pack-origins-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("app/dist/components")).unwrap();
        fs::create_dir_all(root.join("pkg/src/components")).unwrap();
        fs::create_dir_all(root.join("pkg/node_modules/core-x/dist")).unwrap();
        fs::write(root.join("app/package.json"), r#"{"name":"app","version":"0.0.0"}"#).unwrap();
        fs::write(
            root.join("app/dist/entry.js"),
            "import label from './components/Widget.client.js';\nexport const run = label;\n",
        )
        .unwrap();
        fs::write(
            root.join("app/dist/components/Widget.client.js"),
            "import { marker } from 'core-x';\nexport default marker;\n",
        )
        .unwrap();
        fs::write(root.join("pkg/src/components/Widget.vmz"), "<template><span /></template>\n")
            .unwrap();
        fs::write(
            root.join("pkg/node_modules/core-x/package.json"),
            r#"{"name":"core-x","version":"0.0.0","type":"module","exports":{".":"./dist/index.js"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("pkg/node_modules/core-x/dist/index.js"),
            "export const marker = 'vendored';\n",
        )
        .unwrap();

        let entry = root.join("app/dist/entry.js");
        let emitted = fs::canonicalize(root.join("app/dist/components/Widget.client.js")).unwrap();
        let source = fs::canonicalize(root.join("pkg/src/components/Widget.vmz")).unwrap();
        let uses = json!([{ "logical": "main", "execution": "side-effects", "exports": { "kind": "named", "names": ["run"] } }]);

        // 无 origins：解析失败（包只在源树可见），响应为结构化拒绝。
        let without = wire(json!({
            "entries": [{ "logical": "main", "path": entry.display().to_string() }],
            "target": "browser",
            "root": root.join("app").display().to_string(),
            "uses": uses,
            "publicBase": "/_vmz/"
        }));
        let response = parse(&pack_plan_core(&without));
        assert_eq!(response["ok"], Value::Bool(false));
        let message = response["diagnostics"][0]["message"].as_str().unwrap();
        assert!(message.contains("core-x"), "{message}");

        // 有 origins：裸导入从源树解析并 vendor 进 chunk。
        let mut origins = data_model::DataObject::new();
        origins.insert(emitted.display().to_string(), Value::String(source.display().to_string()));
        let with = wire(json!({
            "entries": [{ "logical": "main", "path": entry.display().to_string() }],
            "target": "browser",
            "root": root.join("app").display().to_string(),
            "uses": uses,
            "publicBase": "/_vmz/",
            "origins": Value::Object(origins)
        }));
        let response = parse(&pack_plan_core(&with));
        assert_eq!(response["ok"], Value::Bool(true), "{response:?}");
        let artifacts = response["plan"]["artifacts"].as_array().unwrap();
        assert!(
            artifacts.iter().any(|a| a["code"].as_str().unwrap().contains("vendored")),
            "{artifacts:?}"
        );
        for artifact in artifacts {
            assert!(!artifact["code"].as_str().unwrap().contains("core-x'"), "{artifact:?}");
        }

        // origins 键必须绝对路径。
        let bad = wire(json!({
            "entries": [{ "logical": "main", "path": entry.display().to_string() }],
            "target": "browser",
            "root": root.join("app").display().to_string(),
            "uses": uses,
            "publicBase": "/_vmz/",
            "origins": { "dist/components/Widget.client.js": source.display().to_string() }
        }));
        let response = parse(&pack_plan_core(&bad));
        assert_eq!(response["ok"], Value::Bool(false));
        assert_eq!(response["diagnostics"][0]["code"], INVALID_REQUEST);

        let _ = fs::remove_dir_all(&root);
    }

    /// Pack wire 回归：根绝对 URL 动态 import 是发射层原样保留的支持形态
    /// （`vmz::pack::emit::dynamic_url_kept`），链接诊断升级过滤不得把它当成
    /// 未解析文件边打成 `ok: false`。
    #[test]
    fn root_absolute_dynamic_import_kept_verbatim_on_the_wire() {
        let root =
            std::env::temp_dir().join(format!("vmz-napi-pack-url-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("package.json"), r#"{"name":"app","version":"0.0.0"}"#).unwrap();
        fs::write(
            root.join("src/entry.js"),
            "const face = () => import(/* @vite-ignore */ '/dom.browser.js');\nexport const load = face;\n",
        )
        .unwrap();
        let root = fs::canonicalize(root).unwrap();
        let wire = wire(json!({
            "entries": [{ "logical": "main", "path": root.join("src/entry.js").display().to_string() }],
            "target": "browser",
            "root": root.display().to_string(),
            "uses": [{ "logical": "main", "execution": "full", "exports": { "kind": "all" } }],
            "publicBase": "/"
        }));
        let response = parse(&pack_plan_core(&wire));
        assert_eq!(response["ok"], Value::Bool(true), "{response:?}");

        let artifacts = response["plan"]["artifacts"].as_array().unwrap();
        assert!(
            artifacts.iter().any(|a| a["code"].as_str().unwrap().contains("'/dom.browser.js'")),
            "URL 原文必须保留在产物里：{artifacts:?}"
        );
        let codes: Vec<&str> = response["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert!(codes.iter().any(|code| *code == "vmz::pack::emit::dynamic_url_kept"), "{codes:?}");
        assert!(
            !codes.iter().any(|code| code.starts_with("vmz::pack::resolve::not_found")),
            "{codes:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// 对照：静态根绝对说明符指向缺失文件仍是构建失败（悬空 import 不得放行）。
    #[test]
    fn root_absolute_static_import_missing_target_still_fails() {
        let root = std::env::temp_dir()
            .join(format!("vmz-napi-pack-url-staticmissing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("package.json"), r#"{"name":"app","version":"0.0.0"}"#).unwrap();
        fs::write(
            root.join("src/entry.js"),
            "import { missing } from '/ghost.js';\nexport const x = missing;\n",
        )
        .unwrap();
        let root = fs::canonicalize(root).unwrap();
        let wire = wire(json!({
            "entries": [{ "logical": "main", "path": root.join("src/entry.js").display().to_string() }],
            "target": "browser",
            "root": root.display().to_string(),
            "uses": [{ "logical": "main", "execution": "full", "exports": { "kind": "all" } }],
            "publicBase": "/"
        }));
        let response = parse(&pack_plan_core(&wire));
        assert_eq!(response["ok"], Value::Bool(false), "{response:?}");
        assert!(response.get("plan").is_none(), "{response:?}");
        let codes: Vec<&str> = response["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert!(codes.iter().any(|code| *code == "vmz::pack::resolve::not_found"), "{codes:?}");
        let _ = fs::remove_dir_all(&root);
    }
}
