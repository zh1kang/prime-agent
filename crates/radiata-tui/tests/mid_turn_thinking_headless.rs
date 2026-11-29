//! Headless e2e: a chat opened while its turn still streams shows the turn's live thinking.
#![cfg(unix)]
#![warn(clippy::allow_attributes_without_reason)]

mod support;

use std::os::unix::net::UnixListener;

use crossterm::event::KeyCode;
use radiata_tui::interactive::{
    run_interactive, HeadlessPlan, HeadlessStep, InteractiveOptions, UiMode,
};
use serde_json::{json, Value};

use support::{
    accept_within_idle_window, attach_response, create_response, options, serve_connection,
    write_json, Request,
};

const MARKER: &str = "▸ run_command cargo test --workspace";

fn attach_data(id: &str) -> Value {
    let mut response = attach_response(id, "mid-turn thinking session");
    response["data"]["snapshot"]["state"]["isStreaming"] = json!(true);
    response["data"]["snapshot"]["messages"] = json!([
        { "role": "user", "content": [{ "type": "text", "text": "continue" }] },
    ]);
    response["data"]["snapshot"]["streamingMessage"] = json!({
        "role": "assistant",
        "content": [{ "type": "thinking", "thinking": format!("checking the tests\n{MARKER}\n") }],
        "api": "antigravity-cli",
        "provider": "antigravity",
        "model": "gemini-4-neon",
        "usage": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
                   "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0 } },
        "stopReason": "stop",
        "timestamp": 0,
    });
    response
}

#[test]
fn a_chat_opened_mid_turn_shows_the_live_thinking() {
    std::env::remove_var("TMUX");
    let dir = tempfile::TempDir::new().expect("temp dir");
    let socket = dir.path().join("tui.sock");
    let listener = UnixListener::bind(&socket).expect("bind mock socket");
    let handle = std::thread::spawn(move || {
        let Some(stream) = accept_within_idle_window(&listener) else {
            return;
        };
        serve_connection(stream, &[], |writer, Request { id, kind, .. }| {
            match kind {
                "create" => write_json(writer, &create_response(id)),
                "attach" => {
                    write_json(writer, &attach_data(id));
                    let mut event_writer = writer.try_clone().expect("clone event socket");
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(2000));
                        for event_type in ["turn_end", "agent_end"] {
                            write_json(
                                &mut event_writer,
                                &json!({
                                    "type": "session_event",
                                    "activeSessionId": "s1",
                                    "event": { "type": event_type },
                                }),
                            );
                        }
                    });
                }
                _ => return false,
            }
            true
        });
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let plan = HeadlessPlan {
        steps: vec![
            HeadlessStep::WaitMs(700),
            HeadlessStep::Key(crossterm::event::KeyEvent::new(
                KeyCode::Char(' '),
                crossterm::event::KeyModifiers::NONE,
            )),
            HeadlessStep::WaitMs(400),
        ],
        width: 100,
        height: 40,
    };
    let outcome = runtime
        .block_on(run_interactive(
            InteractiveOptions {
                fullscreen_mouse: false,
                ..options(socket)
            },
            UiMode::Headless(plan),
        ))
        .expect("interactive run");
    handle.join().expect("mock supervisor finished");
    let last = outcome.frames.last().cloned().unwrap_or_default();
    assert!(
        last.contains("run_command cargo test"),
        "the live thinking renders after a mid-turn open:\n{last}"
    );
}
