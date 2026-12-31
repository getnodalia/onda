// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::panic)]
//! The tools as a model or an agent would use them.

use nodalia_assistant::mcp::{Server, serve};
use nodalia_assistant::{Host, Lang};
use onda_assistant::{Desk, FileDesk};
use onda_session::Session;
use serde_json::{Value, json};

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.demo", &json!({})).unwrap();
    s
}

fn tracks(s: &Session) -> usize {
    s.project().tracks.len()
}

#[test]
fn a_batch_builds_a_part_in_one_undo_step() {
    let mut s = demo();
    let before = tracks(&s);
    let mut desk = Desk::new(&mut s);
    let depth = desk.undo_depth();
    let out = desk
        .call(
            "run_commands",
            &json!({ "steps": [
                { "command": "track.add", "params": { "kind": "instrument", "name": "Bass" } },
                { "command": "clip.add_midi",
                  "params": { "track": { "$ref": "1.track" }, "at": 0, "length": 4 } },
                { "command": "note.add",
                  "params": { "clip": { "$ref": "2.clip" }, "at": 0, "length": 1, "pitch": 36 } },
            ]}),
        )
        .unwrap();
    assert_eq!(out["done"], 3);
    assert_eq!(desk.undo_depth(), depth + 1);
    let clip = out["results"][1]["clip"].clone();
    let notes = desk.call("list_notes", &json!({ "clip": clip })).unwrap();
    assert_eq!(notes["notes"][0]["pitch"], 36);
    desk.undo(1).unwrap();
    assert_eq!(tracks(&s), before);
}

#[test]
fn files_and_the_history_are_out_of_reach() {
    let mut s = demo();
    let mut desk = Desk::new(&mut s);
    let dir = std::env::temp_dir().join(format!("onda-assistant-{}", std::process::id()));
    for (command, params) in [
        ("file.save", json!({ "path": dir.join("x.ond") })),
        ("file.export", json!({ "path": dir.join("x.wav") })),
        ("media.import", json!({ "path": "/etc/passwd", "at": 0 })),
        ("edit.undo", json!({})),
        ("file.new", json!({})),
    ] {
        let input = json!({ "command": command, "params": params });
        assert!(desk.call("run_command", &input).is_err(), "{command}");
        let batch = json!({ "steps": [input] });
        assert!(desk.call("run_commands", &batch).is_err(), "{command}");
    }
    assert!(!dir.exists());
    let listed = desk
        .call("list_commands", &json!({ "query": "file" }))
        .unwrap();
    for c in listed["commands"].as_array().unwrap() {
        assert!(!c["id"].as_str().unwrap().starts_with("file."), "{c}");
    }
}

#[test]
fn every_tool_is_answered_or_refused_and_never_panics() {
    let mut s = demo();
    let mut desk = Desk::new(&mut s);
    let tools = desk.tools();
    assert!(tools.iter().filter(|t| t.read_only).count() >= 6);
    for tool in &tools {
        for input in [
            json!(null),
            json!({}),
            json!({ "clip": -1, "track": "x", "query": 3 }),
            json!({ "steps": [{ "command": 1 }] }),
            json!([1]),
        ] {
            let _ = desk.call(&tool.name, &input);
            let _ = desk.describe(&tool.name, &input);
        }
    }
    assert!(desk.call("nothing", &json!({})).is_err());
    assert!(desk.context().unwrap()["project"]["tracks"].is_array());
}

#[test]
fn the_approval_line_names_the_changes() {
    let mut s = demo();
    let mut desk = Desk::new(&mut s);
    desk.lang = Lang::Spanish;
    let line = desk
        .describe(
            "run_commands",
            &json!({ "steps": [{ "command": "track.add" }, { "command": "tempo.set" }] }),
        )
        .unwrap();
    assert_eq!(line, "2 cambios: Add track, Set tempo");
}

#[test]
fn an_agent_works_on_a_file_over_mcp_and_the_work_is_saved() {
    let dir = std::env::temp_dir().join(format!("onda-mcp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("song.ond");
    let mut s = demo();
    s.execute("file.save", &json!({ "path": path })).unwrap();
    let (mut host, warnings) = FileDesk::open(&path).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let lines = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "run_command",
            "arguments": {"command": "tempo.set", "params": {"bpm": 99}},
        }}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
            "name": "describe_project",
        }}),
    ];
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let mut output = Vec::new();
    serve(
        &Server::new("onda", "0.1.0"),
        &mut host,
        input.as_bytes(),
        &mut output,
    )
    .unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 4);
    assert!(replies[1]["result"]["tools"].as_array().unwrap().len() >= 8);
    assert!(replies[3]["result"].to_string().contains("99"));
    let mut saved = Session::default();
    saved
        .execute("file.open", &json!({ "path": path }))
        .unwrap();
    assert_eq!(saved.project().tempo.milli_bpm_at(0), 99_000);
    std::fs::remove_dir_all(&dir).unwrap();
}
