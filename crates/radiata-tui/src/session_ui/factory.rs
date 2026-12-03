//! The run page's session surface: the page open (the machines page's
//! run rows), the view's key loop, the refresh cadence, and the daemon
//! `factory_activity` lane the page's actions ride.

use std::time::Duration;

use anyhow::Result;
use serde_json::{Map, Value};

use radiata_types::daemon::DaemonCommand;

use super::{AgentView, Overlay};

use crate::factory_view::{
    factory_reply_lists_runs, live_run_count, parse_factory_runs, CaptainRunOrigin, FactoryRow,
    FactoryView, FactoryViewAction, FACTORY_WATCH_TICK_MS,
};
use crate::interactive::{SelectionOrigin, SessionPanel, SessionSelection};
use crate::session_ui::{picker_viewport_rows, UI_REQUEST_TIMEOUT_MS};
use crate::subagents::{descendant_entries_with_depth, SessionIdentity};

/// One background factory refresh's delivery: the session the request
/// asked about (a late reply from a previous session never repaints the
/// newly attached one), the epoch it was issued under (an older response
/// never overwrites a newer snapshot), and the graph list (or the error
/// that replaced it).
pub(crate) enum FactoryUpdate {
    Snapshot {
        session: String,
        epoch: u64,
        data: Value,
    },
    Error {
        session: String,
        epoch: u64,
        message: String,
    },
    ChildStop {
        session: String,
        message: String,
        tone: crate::agents_view::StatusTone,
    },
    /// One `node` action reply (the node view's document): the run and
    /// state it answers, the request epoch that rejects older selector
    /// replies, and the reply payload or its request error.
    Node {
        run_id: String,
        state_id: String,
        request_epoch: u64,
        result: Result<Value, String>,
    },
    /// The node view's template-files fetch (the machine's `library`
    /// payload): the run and state whose node view is open, and the
    /// payload (or its independent files-fetch error).
    NodeFiles {
        session: String,
        run_id: String,
        state_id: String,
        result: Result<Value, String>,
    },
}

/// The daemon sockets whose factory lane `/fsm` turned on after the hello:
/// the daemon and the kernel read `factory.enabled` per request, so the lane
/// answers on the live connection even though its hello hid the capability.
static HOT_ENABLED_FACTORY_LANES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The capability every daemon that ships the factory lane advertises
/// whatever `factory.enabled` reads (the hello hides only the factory pair).
const FACTORY_ERA_CAPABILITY: &str = "kernel_bash_activity";

fn hot_enabled_lanes() -> std::sync::MutexGuard<'static, Vec<String>> {
    HOT_ENABLED_FACTORY_LANES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl super::SessionUi {
    /// The daemon active session id the Factory page queries (`factory_activity`):
    /// when viewing a Captain-started factory run in-place, this points at the run's
    /// dedicated host session rather than the Captain's lead chat.
    pub(crate) fn factory_activity_session_id(&self) -> String {
        self.factory_target_session_id
            .clone()
            .unwrap_or_else(|| self.active_session_id.clone())
    }

    /// Session identity of the host session currently displayed in the Factory page,
    /// used to locate direct child step sessions in `self.roster`.
    fn factory_session_identity(&self) -> SessionIdentity {
        if let Some(target_id) = &self.factory_target_session_id {
            if let Some(summary) = self
                .roster
                .iter()
                .filter_map(|entry| entry.get("summary"))
                .find(|s| {
                    s.get("activeSessionId").and_then(Value::as_str) == Some(target_id.as_str())
                })
            {
                return SessionIdentity::new(
                    Some(target_id.clone()),
                    summary
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    summary
                        .get("sessionFile")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                );
            }
            return SessionIdentity::new(Some(target_id.clone()), None, None);
        }
        self.session_identity()
    }

    /// Whether the daemon advertises the factory lane (older daemons never
    /// see the command), or `/fsm` turned it on for this daemon since the
    /// hello: the open and every refresh tick key on the same gate, so an
    /// unsupported daemon spends no wakeups.
    pub(crate) fn factory_activity_supported(&self) -> bool {
        self.hello_advertises("factory_activity")
            || self
                .factory_lane_key()
                .is_some_and(|key| hot_enabled_lanes().contains(&key))
    }

    fn hello_advertises(&self, capability: &str) -> bool {
        self.client
            .hello()
            .get("serverCapabilities")
            .and_then(Value::as_array)
            .is_some_and(|caps| caps.iter().any(|cap| cap.as_str() == Some(capability)))
    }

    /// The hot-enable registry's key for this connection's daemon.
    fn factory_lane_key(&self) -> Option<String> {
        self.client
            .hello()
            .get("socketPath")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
    }

    /// Turn the factory lane on without a client restart (`/fsm` while
    /// `factory.enabled` is off): persist the setting, then mark this
    /// daemon's lane live. Returns whether the lane is now usable.
    pub(crate) fn hot_enable_factory_lane(&mut self) -> Result<bool> {
        if self.factory_activity_supported() {
            return Ok(true);
        }
        let Some(settings) = &self.client_settings else {
            return Ok(false);
        };
        let Some(key) = self.factory_lane_key() else {
            return Ok(false);
        };
        if !self.hello_advertises(FACTORY_ERA_CAPABILITY) {
            return Ok(false);
        }
        if !settings.factory_enabled() {
            settings.set_factory_enabled(true)?;
        }
        let mut lanes = hot_enabled_lanes();
        if !lanes.contains(&key) {
            lanes.push(key);
        }
        Ok(true)
    }

    /// Forget a hot-enabled lane (`/factory off`): the gate falls back to the hello.
    pub(crate) fn hot_disable_factory_lane(&self) {
        if let Some(key) = self.factory_lane_key() {
            hot_enabled_lanes().retain(|lane| *lane != key);
        }
    }

    /// `/fsm`: open the live run page, turning the factory lane on first
    /// when `factory.enabled` is off (no `/factory on` plus restart needed).
    pub(crate) fn open_fsm_page(&mut self, view: &mut AgentView) {
        let was_supported = self.factory_activity_supported();
        match self.hot_enable_factory_lane() {
            Ok(true) if !was_supported => {
                self.note("The factory is enabled for this daemon.", view);
                self.spawn_factory_refresh();
            }
            Ok(_) => {}
            Err(error) => self.error_row(&format!("{error:#}"), view),
        }
        self.open_factory_run_page(view);
    }

    /// Open the run page from the Captain panel: the panel parks, and the
    /// page's close returns to it. `run` names the Captain run it opened on.
    pub(crate) fn open_factory_page_from_captain(
        &mut self,
        view: &mut AgentView,
        run: Option<CaptainRunOrigin>,
    ) {
        if let Some(Overlay::Captain(panel)) = view.overlay.take() {
            self.captain_parked = Some(panel);
        }
        self.open_factory_run_page(view);
        if let Some(page) = view.run_page_mut() {
            page.set_captain_origin(run);
        }
    }

    /// Close the run page to where it came from: the machines page under
    /// it, the parked Captain panel, the agents view that requested it, the
    /// dock, or the editor.
    fn close_factory_page(&mut self, view: &mut AgentView) {
        let returns_to_captain = view.run_page().is_some_and(FactoryView::returns_to_captain);
        self.factory_selected_run = None;
        self.factory_view_session = None;
        self.factory_target_session_id = None;
        if returns_to_captain {
            if let Some(panel) = self.captain_parked.take() {
                view.overlay = Some(Overlay::Captain(panel));
                self.refresh_captain();
                self.dirty = true;
                return;
            }
        }
        // The run page opened from the machines page closes back to it.
        if matches!(view.overlay, Some(Overlay::Factory { page: Some(_), .. })) {
            if let Some(Overlay::Factory {
                page: Some(page), ..
            }) = view.overlay.take()
            {
                view.overlay = Some(Overlay::Library(*page));
            }
            self.dirty = true;
            return;
        }
        if self.close_panel_to_agents_view() {
            view.overlay = None;
            self.dirty = true;
            return;
        }
        self.close_overlay_to_origin(view);
    }

    /// Resume a paused run with a reviewer note: a Captain run answers
    /// through the Captain (the retried step gets the note), a session run
    /// through the lane's resume.
    async fn resume_factory_run_with_note(
        &mut self,
        view: &mut AgentView,
        run_id: String,
        note: String,
    ) -> Result<()> {
        let captain_member = view
            .run_page()
            .and_then(FactoryView::captain_run)
            .and_then(|run| {
                run.member
                    .clone()
                    .map(|member| (run.project.clone(), member))
            });
        if let Some((project, member)) = captain_member {
            let text = if note.is_empty() {
                "resume".to_string()
            } else {
                note
            };
            self.run_captain_action(
                crate::captain_view::CaptainAction::Act {
                    op: "answer".into(),
                    args: serde_json::json!({
                        "project": project,
                        "member": member,
                        "text": text,
                        "decision": "resume",
                    }),
                    done: "Answer sent. The run resumes.".into(),
                },
                view,
            );
            return Ok(());
        }
        let mut rest = Map::default();
        if !note.is_empty() {
            rest.insert("note".into(), Value::String(note));
        }
        self.factory_control_with(view, "resume", run_id, rest)
            .await
    }

    /// Open the run page directly (`/fsm`, the Captain panel): unlike
    /// [`Self::open_factory_runs`] it mounts without the factory lane too,
    /// and from a Captain chat whose own session has no local runs it
    /// routes to the active Captain project's live or paused run.
    pub(crate) fn open_factory_run_page(&mut self, view: &mut AgentView) {
        Self::mark_opened_directly(view);
        if !self.factory_activity_supported() {
            let mut run = FactoryView::new(Vec::new(), picker_viewport_rows(view.terminal_rows()));
            run.set_error(Some(
                "Live runs require /factory on and a client restart. Press e to edit machines."
                    .into(),
            ));
            self.factory_view_session = Some(self.session_id.clone());
            view.overlay = Some(Overlay::Factory { run, page: None });
            self.dirty = true;
            return;
        }
        // When opened from a Captain chat whose own session has no local runs, route
        // directly to the active Captain project's live/paused factory run instead of
        // showing a misleading "No live factory runs." on the Captain's lead chat.
        let mut auto_origin: Option<CaptainRunOrigin> = None;
        let mut auto_select_run: Option<String> = None;
        let mut starting_notice: Option<String> = None;
        if self.factory_target_session_id.is_none() && live_run_count(&self.factory_graph) == 0 {
            if let Some(found) = self.resolve_active_captain_factory_run() {
                if let Some(active_id) = found.active_session_id {
                    self.factory_target_session_id = Some(active_id);
                    auto_origin = Some(CaptainRunOrigin {
                        project: found.project,
                        member: Some(found.member),
                    });
                    auto_select_run = found.run_id;
                } else if found.starting {
                    auto_origin = Some(CaptainRunOrigin {
                        project: found.project,
                        member: Some(found.member),
                    });
                    starting_notice = Some(format!(
                        "Factory {} is starting — waiting for host kernel…",
                        found.label
                    ));
                } else if let Some(path) = found.session_file {
                    self.open_captain_target(
                        crate::captain_view::OpenTarget::Session {
                            path,
                            factory: true,
                            draft: None,
                        },
                        view,
                    );
                    return;
                }
            }
        }
        // The mounted view belongs to this durable session: a later
        // rebind fold keeps it only across the SAME session's reattach.
        self.factory_view_session = Some(self.session_id.clone());
        let initial_graph = if self.factory_target_session_id.is_some() {
            serde_json::json!({"runs": []})
        } else {
            self.factory_graph.clone()
        };
        let mut run =
            FactoryView::from_reply(&initial_graph, picker_viewport_rows(view.terminal_rows()));
        if auto_origin.is_some() {
            run.set_captain_origin(auto_origin);
        }
        if let Some(run_id) = auto_select_run {
            run.select(FactoryRow::header(&run_id));
        }
        if let Some(notice) = starting_notice {
            run.set_error(Some(notice));
        }
        view.overlay = Some(Overlay::Factory { run, page: None });
        self.sync_factory_selection(view);
        self.dirty = true;
        self.spawn_factory_refresh();
    }

    /// Open the run page (the machines page's run rows, and a return from
    /// a state's child session), on `row` when given. The keypress never
    /// waits on the daemon (the heartbeats/bash page pattern): the poll
    /// cycle's cached graph mounts at once and the refresh cadence keeps
    /// it current; a daemon without the lane reports exactly that instead
    /// of mounting nothing silently.
    pub(crate) fn open_factory_runs(&mut self, view: &mut AgentView, row: Option<FactoryRow>) {
        if !self.factory_activity_supported() {
            self.note(
                "The run page needs a daemon that advertises the factory lane",
                view,
            );
            return;
        }
        // The mounted view belongs to this durable session: a later
        // rebind fold keeps it only across the SAME session's reattach.
        self.factory_view_session = Some(self.session_id.clone());
        // The mount holds the fold's malformed-reply contract: a cached
        // malformed lane mounts with its error line, never as a silent
        // fake empty state waiting for the first fold.
        // The run page sits over the machines page it opens from, so its close returns there.
        let run = FactoryView::from_reply(
            &self.factory_graph,
            picker_viewport_rows(view.terminal_rows()),
        );
        let page = match view.overlay.take() {
            Some(Overlay::Library(page)) => Some(Box::new(page)),
            Some(Overlay::Factory { page, .. }) => page,
            _ => None,
        };
        view.overlay = Some(Overlay::Factory { run, page });
        if let (Some(row), Some(run)) = (row, view.run_page_mut()) {
            run.select(row);
        }
        self.sync_factory_selection(view);
        self.dirty = true;
        self.spawn_factory_refresh();
    }

    /// Open the node view on one state: mount the (loading) view and
    /// fetch the node document (the realized prompt, the inputs, the
    /// answer, the instance list) through the `node` action. The
    /// selectors pick one instance when the walk moves (`entry` +
    /// `instance`, both or neither).
    pub(crate) fn open_factory_node(
        &mut self,
        view: &mut AgentView,
        run_id: &str,
        state_id: &str,
        selector: Option<(u64, u64)>,
    ) {
        if !self.factory_activity_supported() {
            let text = "The node view needs a daemon that advertises the factory lane";
            self.note(text, view);
            // The factory page covers the transcript, so the status row alone
            // would be invisible: the toast overlay sits above the page.
            self.toast(text, view);
            return;
        }
        self.factory_node_epoch += 1;
        let request_epoch = self.factory_node_epoch;
        let mut fetch_files = false;
        let mut spec_id = None;
        // Whether the focused run is listed with no spec id: only then is
        // there no machine to read files from (a run the cache does not
        // list yet keeps the fetch for a later refresh).
        let mut listed_without_spec = false;
        if let Some(factory_view) = view.run_page_mut() {
            let new_mount = !factory_view
                .node
                .as_ref()
                .is_some_and(|node| node.run_id == run_id && node.state_id == state_id);
            if new_mount {
                factory_view.node = Some(crate::factory_view::node::NodeView::loading(
                    run_id, state_id,
                ));
            }
            fetch_files = factory_view
                .node
                .as_ref()
                .is_some_and(|node| node.wants_files(&self.active_session_id));
            if fetch_files {
                // The machine's spec id rides the focused run: the node's
                // template files fetch (the library payload) needs it.
                let focused = factory_view.focused_run();
                listed_without_spec = focused.is_some_and(|run| run.spec_id.is_empty());
                spec_id = focused
                    .map(|run| run.spec_id.clone())
                    .filter(|spec| !spec.is_empty());
            }
        }
        if let Some(node) = view
            .run_page_mut()
            .and_then(|factory_view| factory_view.node.as_mut())
        {
            node.set_request_epoch(request_epoch, selector);
            if fetch_files && spec_id.is_some() {
                node.mark_files_requested(&self.active_session_id);
            } else if fetch_files && listed_without_spec {
                // A run with no spec id has no machine to read files from:
                // the files document reports none instead of loading forever.
                node.set_files(crate::factory_view::node::NodeFiles::default());
            }
        }
        let client = self.client.clone();
        let active_session_id = self.factory_activity_session_id();
        let run_id = run_id.to_string();
        let state_id = state_id.to_string();
        let tx = self.factory_updates.clone();
        // The files fetch's own copies (the node fetch's spawn below
        // moves the originals).
        let files_run_id = run_id.clone();
        let files_state_id = state_id.clone();
        tokio::spawn(async move {
            let mut rest = Map::default();
            if let Some((entry, instance)) = selector {
                rest.insert("entry".to_string(), Value::from(entry));
                rest.insert("instance".to_string(), Value::from(instance));
            }
            let fetched = tokio::time::timeout(
                Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                client.request_ok(DaemonCommand::FactoryActivity {
                    id: None,
                    active_session_id,
                    action: "node".to_string(),
                    run_id: Some(run_id.clone()),
                    spec_id: Some(state_id.clone()),
                    timeout_ms: None,
                    rest,
                }),
            )
            .await;
            let result = match fetched {
                Ok(Ok(data)) => Ok(data),
                Ok(Err(error)) => Err(format!("{error:#}")),
                Err(_) => Err("the node request timed out".to_string()),
            };
            let _ = tx.send(FactoryUpdate::Node {
                run_id,
                state_id,
                request_epoch,
                result,
            });
        });
        // The node's template files (the machine's library payload) are
        // fetched until a snapshot lands; this also retries a request lost
        // when a same-session reattach replaced its active worker.
        if let Some(spec_id) = spec_id.filter(|_| fetch_files) {
            let client = self.client.clone();
            let session = self.active_session_id.clone();
            let run_id = files_run_id;
            let state_id = files_state_id;
            let tx = self.factory_updates.clone();
            tokio::spawn(async move {
                let request = DaemonCommand::FactoryActivity {
                    id: None,
                    active_session_id: session.clone(),
                    action: "library".to_string(),
                    run_id: None,
                    spec_id: Some(spec_id),
                    timeout_ms: None,
                    rest: Map::default(),
                };
                // The read may boot the session's kernel, which can outlast
                // the UI request bound; it runs off the key loop, so it takes
                // the long-running class like the machines page's drill-in.
                let result = client
                    .request_ok_with_timeout(
                        request,
                        crate::daemon_client::LONG_RUNNING_REQUEST_TIMEOUT_MS,
                    )
                    .await
                    .map_err(|error| format!("{error:#}"));
                let _ = tx.send(FactoryUpdate::NodeFiles {
                    session,
                    run_id,
                    state_id,
                    result,
                });
            });
        }
        self.dirty = true;
    }

    /// One key press while the view is open: the view resolves the key;
    /// Open hands off to the child's session, the run stop/resume ride the
    /// daemon lane and the child stop rides `cancel_rlm_child` (bounded,
    /// with the outcome reported), and Close closes.
    pub(crate) async fn handle_factory_view_key(
        &mut self,
        key: crossterm::event::KeyEvent,
        view: &mut AgentView,
    ) -> Result<()> {
        let Some(id) = super::key_event_to_id(&key) else {
            return Ok(());
        };
        let action = match view.overlay.as_mut() {
            Some(Overlay::Factory { run, .. }) => {
                Some(run.handle_key(&id, view.editor.keybindings()))
            }
            _ => None,
        };
        self.sync_factory_selection(view);
        match action {
            Some(FactoryViewAction::None) | None => {}
            Some(FactoryViewAction::New) => {
                if self.factory_activity_supported() {
                    self.open_factory_launch(view);
                } else if let Some(page) = view.run_page_mut() {
                    page.set_error(Some(
                        "Enable Factory in /settings > Agents, then restart radiata to launch a run."
                            .into(),
                    ));
                }
            }
            Some(FactoryViewAction::Edit(name)) => {
                self.open_workspace(crate::workspace_view::WorkspaceView::machines(&name), view);
            }
            Some(FactoryViewAction::Close) => self.close_factory_page(view),
            Some(FactoryViewAction::Open { child_id }) => self.open_factory_child(view, &child_id),
            Some(FactoryViewAction::OpenNode {
                run_id,
                state_id,
                selector,
            }) => {
                self.open_factory_node(view, &run_id, &state_id, selector);
            }
            Some(FactoryViewAction::Stop { run_id }) => {
                self.factory_control(view, "stop", run_id).await?;
            }
            Some(FactoryViewAction::StopChild { child_id, label }) => {
                self.stop_factory_child(child_id, label);
            }
            Some(FactoryViewAction::Resume { run_id }) => {
                self.factory_control(view, "resume", run_id).await?;
            }
            Some(FactoryViewAction::ResumeWithNote { run_id, note }) => {
                self.resume_factory_run_with_note(view, run_id, note)
                    .await?;
            }
        }
        Ok(())
    }

    /// Open a state's child session: hand off like `/resume <session>`
    /// (the selection plus the leave-now signal), with the child's depth
    /// and this page on its selected row as the origin leaving the child
    /// returns to. A child the roster cannot open yet reports on the
    /// page's error line.
    fn open_factory_child(&mut self, view: &mut AgentView, child_id: &str) {
        if let Some((selection, rlm_depth)) =
            factory_child_selection(&self.roster, &self.factory_session_identity(), child_id)
        {
            self.pending_selection = Some(selection);
            self.pending_selection_rlm_depth = rlm_depth;
            self.pending_selection_origin = Some(SelectionOrigin {
                panel: SessionPanel::FactoryRuns {
                    row: view.run_page().and_then(FactoryView::selected_row).cloned(),
                    // A jump from the node view returns to the node view,
                    // on the instance it jumped from.
                    node: view
                        .run_page()
                        .and_then(|factory_view| factory_view.node.as_ref())
                        .map(super::super::factory_view::node::NodeView::target),
                },
                closes_to_agents_view: self.panel_returns_to_agents_view,
            });
            self.exit_requested = true;
        } else if let Some(factory_view) = view.run_page_mut() {
            factory_view.set_error(Some(format!(
                "cannot open {child_id}: no live runtime or saved session yet"
            )));
        }
        self.dirty = true;
    }

    /// Stop a state's running child through the agents view's stop
    /// (`cancel_rlm_child` on this session, its parent). The kernel
    /// treats the cancel as a failed attempt under the state's retries
    /// and failure policy. Success toasts; a no-effect or failed stop
    /// lands on the page's error line.
    fn stop_factory_child(&mut self, child_id: String, label: String) {
        let session = self.factory_activity_session_id();
        let action = crate::agents_view::DeleteAction::StopSubagent {
            active_session_id: session.clone(),
            child_id,
            name: label,
        };
        let client = self.client.clone();
        let tx = self.factory_updates.clone();
        tokio::spawn(async move {
            let (message, tone) = match tokio::time::timeout(
                Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                crate::agents_view::execute_delete_action(&client, &action),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => (
                    "timed out waiting for the Prime Agent daemon response".to_string(),
                    crate::agents_view::StatusTone::Error,
                ),
            };
            let _ = tx.send(FactoryUpdate::ChildStop {
                session,
                message,
                tone,
            });
        });
    }

    /// One orchestration action (stop/resume): bounded request, the
    /// outcome reported on the view's error line, then an immediate
    /// refresh (the state change repaints without waiting a full cycle).
    async fn factory_control(
        &mut self,
        view: &mut AgentView,
        action: &str,
        run_id: String,
    ) -> Result<()> {
        self.factory_control_with(view, action, run_id, Map::default())
            .await
    }

    async fn factory_control_with(
        &mut self,
        view: &mut AgentView,
        action: &str,
        run_id: String,
        rest: Map<String, Value>,
    ) -> Result<()> {
        let target_session_id = self.factory_activity_session_id();
        match self
            .bounded_request(
                Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                DaemonCommand::FactoryActivity {
                    id: None,
                    active_session_id: target_session_id,
                    action: action.to_string(),
                    run_id: Some(run_id.clone()),
                    spec_id: None,
                    timeout_ms: None,
                    rest,
                },
            )
            .await
        {
            Ok(data) => {
                // The reply's state is daemon-provided text painted by
                // the toast, so it scrubs (`scrub_controls`, the factory
                // view's parse-seam rule): a control byte can never ride
                // the toast to the terminal.
                let state = data
                    .get("state")
                    .and_then(Value::as_str)
                    .map_or_else(|| action.to_string(), crate::menu_panel::scrub_controls);
                self.toast(&format!("Factory run {run_id} is now {state}"), view);
            }
            Err(error) => {
                if let Some(factory_view) = view.run_page_mut() {
                    factory_view.set_error(Some(format!("{error:#}")));
                } else {
                    self.error_row(&format!("{error:#}"), view);
                }
            }
        }
        self.spawn_factory_refresh();
        Ok(())
    }

    /// The session's live factory-run count, the `/factory off` lifecycle
    /// guard's read: the same lane request and the same liveness rule the
    /// dock's count reads (`is_live` — a live state, or children still in
    /// flight), so the refusal names exactly what the dock shows. The
    /// request rides regardless of the hello's advertisement: a client
    /// started before `/factory on` keeps its unadvertised hello, but the
    /// kernel gate reads the settings live, so runs started after the
    /// toggle are live in that same client — the guard must see them.
    /// `Some(0)` also answers the kernel-not-running refusal: the lane
    /// never builds a kernel, and the kernel owns its run registry in
    /// memory, so a session without a kernel cannot host live runs — a
    /// definitive zero, never an unreadable count (the lane answers the
    /// same refusal until some other action boots the kernel, so leaving
    /// it unreadable would pin the lane-advertised client's off behind a
    /// retry that never resolves). `None` when the count cannot be read:
    /// the request failed (an older daemon answers the unknown command
    /// with a failure), or the reply is not the runs list.
    pub(crate) async fn live_factory_runs(&mut self) -> Option<usize> {
        let reply = match self
            .bounded_request(
                Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                DaemonCommand::FactoryActivity {
                    id: None,
                    active_session_id: self.active_session_id.clone(),
                    action: "graph".to_string(),
                    run_id: None,
                    spec_id: None,
                    timeout_ms: None,
                    rest: Map::default(),
                },
            )
            .await
        {
            Ok(reply) => reply,
            // The no-kernel class: the count is exactly zero (nothing
            // can host live runs), so the guard proceeds.
            Err(error) if crate::daemon_client::is_kernel_not_running(&error) => {
                return Some(0);
            }
            // Every other failure class stays unreadable: a timed-out or
            // malformed lane reply cannot prove zero live runs, and the
            // lane-advertised client fails closed on it.
            Err(_) => return None,
        };
        if !factory_reply_lists_runs(&reply) {
            return None;
        }
        Some(live_run_count(&reply))
    }

    /// The refresh cadence (the run's collect cycle): a bounded watch on
    /// the selected run — the kernel returns as soon as it changed —
    /// then the full graph list. The cycle runs on the bash poll's
    /// always-on 2-second cadence (the dock's factory count stays live
    /// while the page is closed); an open page adds its selected run's
    /// watch ahead of the graph. At most one refresh runs in flight with
    /// one queued trailing refresh (the heartbeat refresh's
    /// serialization): a tick that fires while the watch/graph pair is
    /// still in flight queues behind it instead of minting a newer epoch
    /// the in-flight reply could never match (the watch alone can span a
    /// whole tick, so overlapping cycles would leave the view
    /// permanently stale). Every request stamps the epoch it was issued
    /// under, and only the latest issued request's response lands.
    pub(crate) fn spawn_factory_refresh(&mut self) {
        if !self.factory_activity_supported() {
            return;
        }
        if self.factory_refresh_in_flight {
            self.factory_refresh_queued = true;
            return;
        }
        self.factory_refresh_in_flight = true;
        self.factory_list_epoch += 1;
        let epoch = self.factory_list_epoch;
        let client = self.client.clone();
        let active_session_id = self.factory_activity_session_id();
        let selected_run = self.factory_selected_run.clone();
        let tx = self.factory_updates.clone();
        tokio::spawn(async move {
            // The watch first: the selected run's change wakes the refresh
            // at the run's own pace instead of a fixed poll interval; a
            // failed or unsupported watch degrades to the plain cadence.
            // The whole cycle sits inside the shared request bound so the
            // refresh slot always frees (a hung request must never pin
            // the cadence), exactly like the heartbeat refresh.
            let cycle = async {
                if let Some(run_id) = selected_run {
                    let _ = client
                        .request_ok(DaemonCommand::FactoryActivity {
                            id: None,
                            active_session_id: active_session_id.clone(),
                            action: "watch".to_string(),
                            run_id: Some(run_id),
                            spec_id: None,
                            timeout_ms: Some(FACTORY_WATCH_TICK_MS),
                            rest: Map::default(),
                        })
                        .await;
                }
                client
                    .request_ok(DaemonCommand::FactoryActivity {
                        id: None,
                        active_session_id: active_session_id.clone(),
                        action: "graph".to_string(),
                        run_id: None,
                        spec_id: None,
                        timeout_ms: None,
                        rest: Map::default(),
                    })
                    .await
            };
            let fetched =
                tokio::time::timeout(Duration::from_millis(UI_REQUEST_TIMEOUT_MS), cycle).await;
            match fetched {
                Ok(Ok(data)) => {
                    let _ = tx.send(FactoryUpdate::Snapshot {
                        session: active_session_id,
                        epoch,
                        data,
                    });
                }
                Ok(Err(error)) => {
                    let _ = tx.send(FactoryUpdate::Error {
                        session: active_session_id,
                        epoch,
                        message: format!("{error:#}"),
                    });
                }
                Err(_) => {
                    let _ = tx.send(FactoryUpdate::Error {
                        session: active_session_id,
                        epoch,
                        message: "timed out waiting for the Prime Agent daemon response"
                            .to_string(),
                    });
                }
            }
        });
    }

    /// The fold's cache decision (the Cursor review finding: a malformed
    /// batch used to clobber the dock's cached reply anyway): a
    /// well-formed batch replaces the cache and parses; a malformed one
    /// keeps the last good reply, so the dock's live-run count and a
    /// later remount never paint a fake empty state (the malformed
    /// contract the view's mount already carries).
    fn fold_factory_reply(
        cache: &mut Value,
        incoming: Value,
    ) -> Option<Vec<crate::factory_view::FactoryRunSnapshot>> {
        if !crate::factory_view::factory_reply_lists_runs(&incoming) {
            return None;
        }
        let runs = parse_factory_runs(&incoming);
        *cache = incoming;
        Some(runs)
    }

    /// Fold one refresh delivery into the session: the dock's count
    /// cache always absorbs the snapshot, the open view applies it, and
    /// a stale epoch (a newer request already landed) or a foreign
    /// session drops. The refresh slot frees whether the response
    /// landed, failed, or timed out, and a tick's queued refresh runs
    /// next (the heartbeat fold's shape). The changed markers land with
    /// the snapshot (the repaint hysteresis — only a notice-worthy
    /// run-shape change repaints the diagram). A reply without the
    /// runs list is a malformed lane, not zero runs: the open view
    /// reports it on its error line instead of painting a fake empty
    /// state (the emptiness the view shows is real).
    pub(crate) fn apply_factory_update(&mut self, update: FactoryUpdate, view: &mut AgentView) {
        let update = match update {
            // The epoch alone names a node request: it is unique per session UI, and a
            // cross-session switch unmounts the page. A reply addressed to the active id a
            // same-session reattach replaced still settles its request, so the run refresh
            // keeps refetching the node.
            FactoryUpdate::Node {
                run_id,
                state_id,
                request_epoch,
                result,
            } => {
                let node = view
                    .run_page_mut()
                    .and_then(|factory_view| factory_view.node.as_mut())
                    .filter(|node| node.run_id == run_id && node.state_id == state_id);
                self.dirty |=
                    node.is_some_and(|node| node.apply_request_result(request_epoch, result));
                return;
            }
            FactoryUpdate::NodeFiles {
                session,
                run_id,
                state_id,
                result,
            } => {
                if session == self.active_session_id {
                    let node = view
                        .run_page_mut()
                        .and_then(|factory_view| factory_view.node.as_mut())
                        .filter(|node| node.run_id == run_id && node.state_id == state_id);
                    if let Some(node) = node {
                        match result {
                            Ok(data) => {
                                node.set_files(crate::factory_view::node::NodeFiles::parse(&data));
                            }
                            Err(message) => node.set_files_error(&message),
                        }
                    }
                    self.dirty = true;
                }
                return;
            }
            other => other,
        };
        let (session, epoch, payload) = match update {
            FactoryUpdate::Snapshot {
                session,
                epoch,
                data,
            } => (session, epoch, Ok(data)),
            FactoryUpdate::Error {
                session,
                epoch,
                message,
            } => (session, epoch, Err(message)),
            FactoryUpdate::Node { .. } | FactoryUpdate::NodeFiles { .. } => {
                // Handled above (the node documents' early return); the
                // arm exists so this match stays exhaustive.
                return;
            }
            FactoryUpdate::ChildStop {
                session,
                message,
                tone,
            } => {
                if session == self.factory_activity_session_id() {
                    match tone {
                        crate::agents_view::StatusTone::Muted => self.toast(&message, view),
                        crate::agents_view::StatusTone::Warning
                        | crate::agents_view::StatusTone::Error => {
                            if let Some(factory_view) = view.run_page_mut() {
                                factory_view.set_error(Some(message));
                            } else {
                                self.toast(&message, view);
                            }
                        }
                    }
                    self.dirty = true;
                    self.spawn_factory_refresh();
                }
                return;
            }
        };
        // Only refresh deliveries release the refresh slot; child-stop
        // results are independent of any snapshot currently in flight.
        self.factory_refresh_in_flight = false;
        let queued = std::mem::take(&mut self.factory_refresh_queued);
        if session != self.factory_activity_session_id() || epoch != self.factory_list_epoch {
            if queued {
                self.spawn_factory_refresh();
            }
            return;
        }
        match payload {
            // A Captain run's host session is not this session: its graph feeds
            // the open page alone and never replaces the dock's own cache.
            Ok(data) => match if self.factory_target_session_id.is_some() {
                factory_reply_lists_runs(&data).then(|| parse_factory_runs(&data))
            } else {
                Self::fold_factory_reply(&mut self.factory_graph, data)
            } {
                Some(runs) => {
                    // The scoped graph feeds the local run detail and
                    // the dock; the machines page reads the same cache
                    // only through its own seams (the mount seed's
                    // merge, the overview fold's uncarried-row fill, and
                    // the version-skew fallback's rows), never through this
                    // fold — this seam never repaints the page (a late
                    // scoped graph must not erase the all-session rows
                    // with the attached session's own list).
                    if let Some(factory_view) = view.run_page_mut() {
                        factory_view.set_error(None);
                        factory_view.apply_runs(runs);
                    }
                    // A mounted node view refreshes with the run: its
                    // instance list and document follow the live state.
                    let target = view
                        .run_page()
                        .and_then(|factory_view| factory_view.node.as_ref())
                        .filter(|node| !node.request_in_flight())
                        .map(crate::factory_view::node::NodeView::target);
                    if let Some(target) = target {
                        self.open_factory_node(
                            view,
                            &target.run_id,
                            &target.state_id,
                            target.instance,
                        );
                    }
                }
                None => {
                    if let Some(factory_view) = view.run_page_mut() {
                        factory_view.set_error(Some(
                            crate::factory_view::MALFORMED_REPLY_ERROR.to_string(),
                        ));
                    }
                }
            },
            Err(message) => {
                if let Some(factory_view) = view.run_page_mut() {
                    factory_view.set_error(Some(message));
                }
            }
        }
        self.sync_factory_selection(view);
        self.sync_activity_dock(view);
        self.dirty = true;
        if queued {
            self.spawn_factory_refresh();
        }
    }

    /// Record the view's selected run id (the watch target for the next
    /// refresh tick): the view owns the selection, the session UI owns
    /// the spawned refresh.
    pub(crate) fn sync_factory_selection(&mut self, view: &AgentView) {
        self.factory_selected_run = view
            .run_page()
            .and_then(FactoryView::selected_run)
            .map(|run| run.run_id.clone())
            .filter(|run_id| !run_id.is_empty());
    }
}

/// How a factory child opens: its roster row among this session's DIRECT
/// children (child ids are only unique among siblings), opened like an
/// agents-view row ([`SessionSelection::open_summary`], with the row's
/// `rlmDepth`).
fn factory_child_selection(
    roster: &[Value],
    session: &SessionIdentity,
    child_id: &str,
) -> Option<(SessionSelection, Option<u32>)> {
    let summary = descendant_entries_with_depth(roster, session)
        .into_iter()
        .filter(|(_, depth)| *depth == 1)
        .filter_map(|(entry, _)| entry.get("summary"))
        .find(|summary| summary.get("rlmChildId").and_then(Value::as_str) == Some(child_id))?;
    let rlm_depth = summary
        .get("rlmDepth")
        .and_then(Value::as_u64)
        .map(|depth| depth as u32);
    Some((SessionSelection::open_summary(summary)?, rlm_depth))
}

#[cfg(test)]
mod fold_tests {
    use super::super::SessionUi;
    use super::{factory_child_selection, SessionIdentity, SessionSelection};
    use serde_json::json;

    /// A factory child opens through the roster: among this session's
    /// direct children, a live runtime attaches and a saved-only child
    /// resumes its file, each with its row's depth; a deeper descendant reusing the id (child ids
    /// are only unique among siblings) and an unknown id resolve nothing.
    #[test]
    fn a_factory_child_resolves_to_attach_or_resume_via_the_roster() {
        let child = |agent: &str, child_id: &str, parent: &str, extra: serde_json::Value| {
            let mut summary = json!({
                "runtimeKind": "subagent",
                "rlmChildId": child_id,
                "parentActiveSessionId": parent,
            });
            summary
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({ "agentId": agent, "summary": summary })
        };
        let roster = vec![
            child(
                "a",
                "review-1",
                "root",
                json!({ "activeSessionId": "live-a", "rlmDepth": 1 }),
            ),
            child("b", "fix-1", "root", json!({ "sessionFile": "/s/b.jsonl" })),
            child(
                "c",
                "deep-1",
                "live-a",
                json!({ "activeSessionId": "live-c" }),
            ),
        ];
        let root = SessionIdentity::new(Some("root".to_string()), None, None);
        assert_eq!(
            factory_child_selection(&roster, &root, "review-1"),
            Some((SessionSelection::Attach("live-a".to_string()), Some(1)))
        );
        assert_eq!(
            factory_child_selection(&roster, &root, "fix-1"),
            Some((SessionSelection::Resume("/s/b.jsonl".into()), None))
        );
        assert_eq!(factory_child_selection(&roster, &root, "deep-1"), None);
        assert_eq!(factory_child_selection(&roster, &root, "missing"), None);
    }

    /// The malformed fold keeps the dock's cached reply (the Cursor
    /// review finding): a bad batch never replaces the last good reply,
    /// so the dock's live-run count and a later remount keep reading it
    /// instead of painting a fake empty state.
    #[test]
    fn a_malformed_batch_never_replaces_the_cached_reply() {
        let mut cache = json!({"runs": [{"runId": "r1", "machine": {}}]});
        let taken = SessionUi::fold_factory_reply(&mut cache, json!({"boom": true}));
        assert!(
            taken.is_none(),
            "a reply without the runs list is not taken"
        );
        assert_eq!(
            cache["runs"][0]["runId"], "r1",
            "the last good reply survives the malformed fold"
        );
        // ...and a well-formed batch replaces the cache and parses.
        let taken = SessionUi::fold_factory_reply(
            &mut cache,
            json!({"runs": [{"runId": "r2", "machine": {}}]}),
        );
        let runs = taken.expect("the well-formed batch is taken");
        assert_eq!(runs.len(), 1);
        assert_eq!(cache["runs"][0]["runId"], "r2");
    }
}
