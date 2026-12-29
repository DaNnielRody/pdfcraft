//! Plain `pdfcraft-cli mcp`: it looks for the open window the person lets agents into (with the
//! suite's AI-MCP flag the ArtCraft Launcher's switch, without it PdfCraft's own consent), and
//! works without one when there is none.
#![cfg(feature = "mcp")]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_pdfcraft-cli");

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cli-live-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("settings")).unwrap();
    std::fs::create_dir_all(dir.join("launcher")).unwrap();
    dir
}

/// `mcp <flags>` with AI-MCP on, its settings in `base/settings` and a launcher that lists no app
/// (the switch off for PdfCraft); sends `requests` and returns the replies.
fn session(base: &Path, flags: &[&str], requests: &[Value]) -> Vec<Value> {
    session_with(base, "AI-MCP", flags, requests)
}

/// [`session`] with the suite's flags set to `suite_flags` (`-AI-MCP` turns the flag off).
fn session_with(base: &Path, suite_flags: &str, flags: &[&str], requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .args(flags)
        .env("HOME", base)
        .env("USERPROFILE", base)
        .env("CRAFT_FLAGS", suite_flags)
        .env("CRAFT_MCP_DIR", base.join("launcher"))
        .env("PDFCRAFT_CONFIG_DIR", base.join("settings"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn tool_names(reply: &Value) -> Vec<String> {
    reply["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
}

// Plain `mcp` offers the window tools and the folders tool; with the switch off they say what to
// do, and the document tools work in a session without a window.
#[test]
fn plain_mcp_offers_the_window_and_works_without_it() {
    let base = temp("plain");
    let call = |id: u64, name: &str| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": {}}});
    let replies = session(&base, &[], &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), call(2, "ui_state"), call(3, "doc_inspect")]);
    let names = tool_names(&replies[0]);
    assert!(names.iter().any(|n| n == "ui_state") && names.iter().any(|n| n == "agent_folders"), "{names:?}");
    assert_eq!(replies[1]["result"]["isError"], true);
    assert!(replies[1]["result"]["content"][0]["text"].as_str().unwrap().contains("no agent folder"), "{}", replies[1]);
    assert_eq!(replies[2]["result"]["isError"], true, "consent is off and no scoped mode was configured: {}", replies[2]);
    let _ = std::fs::remove_dir_all(base);
}

// `--headless` never looks for the window: the tool list is the document tools alone.
#[test]
fn headless_mcp_has_no_window_tools() {
    let base = temp("headless");
    let replies = session(&base, &["--headless"], &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})]);
    let names = tool_names(&replies[0]);
    assert!(!names.iter().any(|n| n.starts_with("ui_") || n == "agent_folders"), "{names:?}");
    let _ = std::fs::remove_dir_all(base);
}

// `--when-closed` without a value stops the command instead of falling back to the saved choice.
#[test]
fn when_closed_needs_a_value() {
    let out = Command::new(BIN).args(["mcp", "--when-closed"]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success(), "a bare --when-closed must not start a server");
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--when-closed"), "{}", String::from_utf8_lossy(&out.stderr));
}

// The normal entry keeps one permission boundary across absent, granted, revoked and older
// preferences. These requests inspect permission state only; no document or filesystem tool runs.
#[test]
fn own_consent_without_the_flag_never_falls_back_to_unconfined() {
    let base = temp("own-consent");
    let unavailable =
        Command::new(BIN).arg("mcp").env("CRAFT_FLAGS", "-AI-MCP").env("PDFCRAFT_CONFIG_DIR", "").stdin(Stdio::null()).output().unwrap();
    assert!(!unavailable.status.success() && unavailable.stdout.is_empty(), "missing settings cannot start an unscoped normal session");
    let call = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "agent_folders", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "doc_inspect", "arguments": {}}}),
    ];
    let closed = ["--when-closed", "headless"];
    for prefs in [json!({}), json!({"connectAgents": true}), json!({"connectAgents": false}), json!({"controlPort": 7878})] {
        std::fs::write(base.join("settings").join("agents.json"), prefs.to_string()).unwrap();
        let replies = session_with(&base, "-AI-MCP", &closed, &call);
        let result = &replies[0]["result"];
        assert_eq!(replies[1]["result"]["isError"], prefs["connectAgents"] != true, "document permission follows consent: {replies:?}");
        if prefs["connectAgents"] == true {
            assert_eq!(result["isError"], false, "{result}");
            let folders: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(folders["confined"], true);
        } else {
            assert_eq!(result["isError"], true, "no consent must not widen access: {result}");
        }
    }
    // An explicitly configured read-only scope remains available without window consent.
    let scope = base.join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    let scope = scope.to_str().unwrap();
    let replies = session_with(&base, "-AI-MCP", &["--when-closed", "headless", "--automation-read-root", scope], &call);
    assert_eq!(replies[0]["result"]["isError"], false);
    let folders: Value = serde_json::from_str(replies[0]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(folders["confined"], true);
    assert!(folders["write_folder"].is_null(), "read-only scope must stay read-only");
    let common = session_with(&base, "-AI-MCP", &["--when-closed", "headless", "--root", scope], &call);
    assert_eq!(common[1]["result"]["isError"], false, "the existing common root remains an explicit scope");
    let _ = std::fs::remove_dir_all(base);
}
