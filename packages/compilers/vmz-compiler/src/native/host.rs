//! native: NativeAppHost / WebView deployment contract .
//!
//! Algebraic first version: freeze WebViewDeploymentProfile + NativeCapability +
//! typed bridge protocol + application identity; reject arbitrary JS bridges.
//! WebView reuses Browser lowering — no second View IR.

use std::fs;
use std::path::Path;

use vmz_protocol::{
    AssetMode, BridgeMode, CapabilityClass, DIAG_ARBITRARY_BRIDGE, DIAG_INVALID_PROFILE,
    DIAG_MISSING_ALLOWLIST, DIAG_MISSING_IDENTITY, DIAG_REMOTE_URL_DEFAULT,
    DIAG_UNSUPPORTED_CAPABILITY, FORBIDDEN_BRIDGE_PATTERNS, NATIVE_HOST_CHECK_SCHEMA,
    NativeCapability, NativeHostCheckReport, NativeHostDiagnostic, NativeHostProtocolCatalog,
    WebViewDeploymentProfile,
};

fn diag(
    path: &str,
    severity: vmz_protocol::Severity,
    message: impl Into<String>,
    code: &str,
) -> NativeHostDiagnostic {
    NativeHostDiagnostic::with_severity(path, severity, message).with_code(code)
}

/// Scan bridge / profile JSON text for forbidden arbitrary-injection patterns.
pub fn scan_bridge_text_for_arbitrary(path: &str, text: &str, out: &mut Vec<NativeHostDiagnostic>) {
    for pat in FORBIDDEN_BRIDGE_PATTERNS {
        if text.contains(pat) {
            out.push(diag(
                path,
                vmz_protocol::Severity::Error,
                format!(
                    "forbidden arbitrary bridge pattern `{pat}` — use versioned NativeCapability calls only"
                ),
                DIAG_ARBITRARY_BRIDGE,
            ));
        }
    }
}

fn validate_profile(profile: &WebViewDeploymentProfile, out: &mut Vec<NativeHostDiagnostic>) {
    if profile.identity.application_id.trim().is_empty()
        || profile.identity.origin.trim().is_empty()
    {
        out.push(diag(
            "identity",
            vmz_protocol::Severity::Error,
            "WebViewDeploymentProfile requires applicationId + origin",
            DIAG_MISSING_IDENTITY,
        ));
    }
    if !profile.reuses_browser_lowering {
        out.push(diag(
            "reusesBrowserLowering",
            vmz_protocol::Severity::Error,
            "WebView must reuse Browser lowering (no second View IR)",
            DIAG_INVALID_PROFILE,
        ));
    }
    if profile.asset_mode == AssetMode::Remote {
        out.push(diag(
            "assetMode",
            vmz_protocol::Severity::Error,
            "assetMode=remote must not be the silent default for native; use local/hybrid with integrity",
            DIAG_REMOTE_URL_DEFAULT,
        ));
    }
    if !profile.bridge.require_allowlist || profile.bridge.capability_ids.is_empty() {
        out.push(diag(
            "bridge",
            vmz_protocol::Severity::Error,
            "typed bridge requires non-empty capability allowlist",
            DIAG_MISSING_ALLOWLIST,
        ));
    }
    if profile.bridge.mode != BridgeMode::TypedCapability {
        out.push(diag(
            "bridge.mode",
            vmz_protocol::Severity::Error,
            "bridge.mode must be typed-capability",
            DIAG_ARBITRARY_BRIDGE,
        ));
    }
    for cap in &profile.capabilities {
        if cap.capability_class == CapabilityClass::Unsupported {
            out.push(diag(
                &cap.id,
                vmz_protocol::Severity::Error,
                format!("capability `{}` is Unsupported on this profile", cap.id),
                DIAG_UNSUPPORTED_CAPABILITY,
            ));
        }
        if !profile.bridge.capability_ids.iter().any(|id| id == &cap.id) {
            out.push(diag(
                &cap.id,
                vmz_protocol::Severity::Error,
                format!("capability `{}` not in bridge allowlist", cap.id),
                DIAG_MISSING_ALLOWLIST,
            ));
        }
    }
    // Serialize profile and scan for forbidden patterns.
    scan_bridge_text_for_arbitrary("webviewDeployment", &profile.to_json(), out);
}

/// native check for a workspace root.
///
/// Optional `native-host.json` under root overrides the example profile.
pub fn check_native_host_contract(root: &Path) -> NativeHostCheckReport {
    let mut diagnostics = Vec::new();
    let catalog = NativeHostProtocolCatalog::v0();

    let profile = load_or_example_profile(root, &mut diagnostics);
    validate_profile(&profile, &mut diagnostics);

    // Optional foul fixture: native-host.bridge.foul.json must fail.
    let foul = root.join("native-host.bridge.foul.json");
    if foul.is_file() {
        if let Ok(text) = fs::read_to_string(&foul) {
            scan_bridge_text_for_arbitrary("native-host.bridge.foul.json", &text, &mut diagnostics);
        }
    }

    let failed = diagnostics.iter().any(|d| d.is_error());
    let status = vmz_protocol::CheckReportStatus::from_failed(failed);

    NativeHostCheckReport {
        schema: NATIVE_HOST_CHECK_SCHEMA.into(),
        catalog,
        webview_deployment: profile,
        diagnostics,
        status,
    }
}

fn load_or_example_profile(
    root: &Path,
    diags: &mut Vec<NativeHostDiagnostic>,
) -> WebViewDeploymentProfile {
    let path = root.join("native-host.json");
    if path.is_file() {
        match fs::read_to_string(&path) {
            Ok(text) => match data_text_json::data::parse_data(&text).and_then(|value| {
                <WebViewDeploymentProfile as data_model::FromData>::from_data(&value)
            }) {
                Ok(p) => return p,
                Err(e) => diags.push(diag(
                    "native-host.json",
                    vmz_protocol::Severity::Error,
                    format!("invalid WebViewDeploymentProfile JSON: {e}"),
                    DIAG_INVALID_PROFILE,
                )),
            },
            Err(e) => diags.push(diag(
                "native-host.json",
                vmz_protocol::Severity::Error,
                format!("cannot read native-host.json: {e}"),
                DIAG_INVALID_PROFILE,
            )),
        }
    }
    WebViewDeploymentProfile::local_bundled_example(
        vec![NativeCapability::camera_capture_example()],
    )
}

/// Validate an arbitrary JSON bridge candidate (gate foul injection).
pub fn check_bridge_candidate_json(text: &str) -> Vec<NativeHostDiagnostic> {
    let mut out = Vec::new();
    scan_bridge_text_for_arbitrary("bridge_candidate", text, &mut out);
    if let Ok(v) = data_text_json::data::parse_data(text) {
        if v.get("window.native").is_some()
            || v.get("mode").and_then(|m| m.as_str()) == Some("arbitrary")
        {
            out.push(diag(
                "bridge_candidate",
                vmz_protocol::Severity::Error,
                "bridge candidate uses arbitrary injection mode",
                DIAG_ARBITRARY_BRIDGE,
            ));
        }
    }
    out
}
