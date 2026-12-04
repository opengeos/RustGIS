use super::{TempDir, command};
use serde_json::{Value, json};
use std::io::Write;
use std::process::Stdio;

#[test]
fn mcp_saves_the_project_on_eof() {
    let dir = TempDir::new("mcp-save");
    std::fs::write(
        dir.0.join("records.geojson"),
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
    )
    .unwrap();
    let mut child = command(&dir, &["mcp", "--data", "records.geojson", "--save", "out.rgis"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"run_command","arguments":{"command":"layer.rename","params":{"layer":"records","name":"Renamed records"}}
        }}),
    ] {
        writeln!(stdin, "{message}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let replies: Vec<Value> = std::str::from_utf8(&out.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(replies[0]["result"]["protocolVersion"].is_string(), "{replies:?}");
    assert_eq!(replies[1]["id"], 2, "{replies:?}");
    assert_eq!(replies[1]["result"]["isError"], false, "{replies:?}");
    assert!(err.contains("Saved out.rgis"), "{err}");

    let project = rustgis_engine::Project::load(&dir.0.join("out.rgis")).unwrap();
    assert_eq!(project.map().layers[0].name, "Renamed records");
}

#[test]
fn mcp_save_without_requests_reports_success_or_failure() {
    let dir = TempDir::new("mcp-save-idle");
    let out = command(&dir, &["mcp", "--save", "idle.rgis"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("Saved idle.rgis"), "{err}");
    assert!(out.stdout.is_empty());
    assert!(dir.0.join("idle.rgis").is_file());

    let out = command(&dir, &["mcp", "--save", "out.csv"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("project.saveAs:") && err.contains("a project saves to a .rgis file"), "{err}");
    assert!(out.stdout.is_empty());
}

#[test]
fn mcp_save_refuses_attach() {
    let dir = TempDir::new("mcp-save-attach");
    let out = command(&dir, &["mcp", "--attach", "--save", "out.rgis"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("cannot be combined with --save"), "{err}");
    assert!(!dir.0.join("out.rgis").exists());
}
