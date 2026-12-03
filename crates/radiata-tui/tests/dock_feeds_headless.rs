//! Headless e2e for the dock's live feeds. Shells: a running kernel bash row shows in the shells
//! group, and it leaves the group when the registry reports it finished or the session's kernel is
//! gone. Heartbeats: the group follows the catalog after each `heartbeats_changed` broadcast.
#![cfg(unix)]
#![warn(clippy::allow_attributes_without_reason)]

mod support;

use radiata_tui::interactive::{HeadlessPlan, HeadlessStep};
use serde_json::{json, Value};

use support::{
    attach_response, create_response, detach_response, options, respond, respond_failure,
    run_headless, serve_connection, session_stats_response, write_json, MockSupervisor, Request,
};

/// The registry row of one background `sleep` in `status`.
fn shell_row(status: &str) -> Value {
    let mut row = json!({
        "id": "b1",
        "command": "sleep 300",
        "pid": 4321,
        "startedAt": "2024-01-01T00:00:00Z",
        "durationMs": 1500,
        "status": status,
    });
    if status == "finished" {
        row["exitCode"] = json!(0);
    }
    row
}

/// What the registry answers once the shell no longer runs.
#[derive(Clone, Copy)]
enum Ending {
    /// The kernel lists the shell as finished.
    Finished,
    /// The session's kernel is gone: the daemon refuses the list.
    KernelGone,
}

/// The dock's frames for a shell that runs for the first two registry reads and then ends.
fn frames_for(ending: Ending) -> Vec<String> {
    let plan = HeadlessPlan {
        steps: vec![
            HeadlessStep::WaitRender {
                needle: "\u{25b8} 1 shell".to_string(),
                timeout_ms: 20_000,
            },
            HeadlessStep::WaitRender {
                needle: "\u{25b8} 0 shells".to_string(),
                timeout_ms: 20_000,
            },
        ],
        width: 120,
        height: 30,
    };
    let outcome = run_headless(plan, options, |socket| {
        let supervisor = MockSupervisor::bind(socket);
        move || {
            let (stream, _) = supervisor.listener.accept().expect("accept");
            let mut lists = 0;
            serve_connection(
                stream,
                &["kernel_bash_activity"],
                |writer, Request { id, kind, .. }| {
                    match kind {
                        "create" => write_json(writer, &create_response(id)),
                        "attach" => write_json(writer, &attach_response(id, "shells feed")),
                        "get_session_stats" => write_json(writer, &session_stats_response(id)),
                        "detach" => write_json(writer, &detach_response(id)),
                        "list_kernel_bash" => {
                            lists += 1;
                            match (lists > 2, ending) {
                                (false, _) => respond(
                                    writer,
                                    id,
                                    kind,
                                    &json!({ "activities": [shell_row("running")] }),
                                ),
                                (true, Ending::Finished) => respond(
                                    writer,
                                    id,
                                    kind,
                                    &json!({ "activities": [shell_row("finished")] }),
                                ),
                                (true, Ending::KernelGone) => {
                                    respond_failure(writer, id, kind, "Kernel is not running");
                                }
                            }
                        }
                        _ => return false,
                    }
                    true
                },
            );
        }
    });
    outcome.frames
}

fn dock_line(frame: &str) -> &str {
    frame
        .lines()
        .find(|line| line.contains('\u{25f7}') && line.contains('\u{25b8}'))
        .unwrap_or_default()
}

fn assert_shell_shows_then_leaves(frames: &[String]) {
    let shown = frames
        .iter()
        .position(|frame| dock_line(frame).contains("\u{25b8} 1 shell"))
        .unwrap_or_else(|| panic!("the dock counted the running shell:\n{}", frames.join("\n")));
    let last = frames.last().expect("frames");
    assert!(
        dock_line(last).contains("\u{25b8} 0 shells"),
        "the dock dropped the ended shell; last dock: {:?}",
        dock_line(last)
    );
    assert!(shown < frames.len() - 1);
}

/// The catalog reply holding this session's heartbeat in `status`, or no heartbeat.
fn heartbeat_catalog(status: Option<&str>) -> Value {
    let heartbeats: Vec<Value> = status
        .map(|status| {
            json!({
                "job": {
                    "id": "hb-1",
                    "status": status,
                    "source": "heartbeat",
                    "activeSessionId": "s1",
                    "sessionId": "sess-1",
                    "label": "watch the fleet",
                    "schedule": { "expression": "*/5 * * * *" },
                },
            })
        })
        .into_iter()
        .collect();
    json!({ "heartbeats": heartbeats })
}

#[test]
fn the_heartbeats_group_follows_a_created_paused_and_deleted_heartbeat() {
    let wait = |needle: &str| HeadlessStep::WaitRender {
        needle: needle.to_string(),
        timeout_ms: 20_000,
    };
    let plan = HeadlessPlan {
        steps: vec![
            wait("\u{25f7} 1 heartbeat  "),
            wait("\u{25f7} 1 heartbeat \u{b7} \u{25d0} 1 paused"),
            wait("\u{25f7} 0 heartbeats"),
        ],
        width: 120,
        height: 30,
    };
    let outcome = run_headless(plan, options, |socket| {
        let supervisor = MockSupervisor::bind(socket);
        move || {
            let (stream, _) = supervisor.listener.accept().expect("accept");
            // The catalog at each read: empty at the open, then created, paused, deleted.
            let mut reads = 0;
            serve_connection(
                stream,
                &["kernel_bash_activity"],
                |writer, Request { id, kind, .. }| {
                    match kind {
                        "create" => write_json(writer, &create_response(id)),
                        "attach" => write_json(writer, &attach_response(id, "heartbeats feed")),
                        "get_session_stats" => write_json(writer, &session_stats_response(id)),
                        "detach" => write_json(writer, &detach_response(id)),
                        "heartbeats_list" => {
                            reads += 1;
                            let status = match reads {
                                2 => Some("active"),
                                3 => Some("paused"),
                                _ => None,
                            };
                            respond(writer, id, kind, &heartbeat_catalog(status));
                        }
                        // Each registry poll is one catalog change in the daemon.
                        "list_kernel_bash" => {
                            respond(writer, id, kind, &json!({ "activities": [] }));
                            write_json(writer, &json!({ "type": "heartbeats_changed" }));
                        }
                        _ => return false,
                    }
                    true
                },
            );
        }
    });
    let docks: Vec<&str> = outcome
        .frames
        .iter()
        .map(|frame| dock_line(frame))
        .collect();
    let position = |needle: &str| {
        docks
            .iter()
            .position(|dock| dock.contains(needle))
            .unwrap_or_else(|| panic!("the dock showed {needle:?}: {docks:#?}"))
    };
    let created = position("\u{25f7} 1 heartbeat  ");
    let paused = position("\u{25d0} 1 paused");
    assert!(created < paused, "{docks:#?}");
    assert!(
        docks
            .last()
            .is_some_and(|dock| dock.contains("\u{25f7} 0 heartbeats")),
        "the deleted heartbeat left the dock: {docks:#?}"
    );
}

#[test]
fn a_running_shell_shows_in_the_dock_and_leaves_when_it_finishes() {
    assert_shell_shows_then_leaves(&frames_for(Ending::Finished));
}

#[test]
fn a_running_shell_leaves_the_dock_when_the_kernel_is_gone() {
    assert_shell_shows_then_leaves(&frames_for(Ending::KernelGone));
}
