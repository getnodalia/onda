// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::panic)]
//! `onda-cli` as a person or an agent runs it.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("onda-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_onda-cli"))
        .args(args)
        .output()
        .unwrap()
}

fn info(project: &str) -> serde_json::Value {
    let out = cli(&["info", project]);
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_script_is_saved_only_when_every_step_works() {
    let dir = folder("script");
    let project = dir.join("song.ond");
    let project = project.to_str().unwrap();
    assert!(cli(&["demo", project]).status.success());
    let before = info(project);

    let script = dir.join("part.json");
    let script_path = script.to_str().unwrap();
    std::fs::write(
        &script,
        r#"{"steps": [
            {"command": "tempo.set", "params": {"bpm": 77}},
            {"command": "track.add", "params": {"kind": "nothing"}}
        ]}"#,
    )
    .unwrap();
    let out = cli(&["script", project, script_path]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("step 2"),
        "{out:?}"
    );
    assert_eq!(info(project), before);

    std::fs::write(
        &script,
        r#"[{"command": "tempo.set", "params": {"bpm": 77}}]"#,
    )
    .unwrap();
    assert!(cli(&["script", project, script_path]).status.success());
    assert_eq!(info(project)["bpm"], 77.0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_agent_drives_a_project_over_mcp() {
    let dir = folder("mcp");
    let project = dir.join("song.ond");
    let project = project.to_str().unwrap();
    assert!(cli(&["demo", project]).status.success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_onda-cli"))
        .args(["mcp", project])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"tempo.set","params":{"bpm":84}}}}"#,
                "\n",
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let lines: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "only protocol lines on stdout");
    assert_eq!(lines[1]["result"]["isError"], false, "{}", lines[1]);
    assert_eq!(info(project)["bpm"], 84.0);
    std::fs::remove_dir_all(&dir).unwrap();
}
