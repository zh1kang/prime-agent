//! The `/factory` view: one panel per live factory run — the machine
//! diagram with live highlighting, the run's state, the instances
//! running and queued, the budget consumed, and the milestone tail. The
//! panels read NEWEST-FIRST (a run created after an existing one renders
//! above it). The arrows walk run headers and states across panels.
//! Enter inspects the selected state. Right/o open its latest child
//! session; Left/Esc close the page. Navigation never acts on a run:
//! the stop rides the agents view's two-press `app.agents.delete`
//! grammar (a header stops its run, a state stops its running child),
//! and `r` resumes a paused run.
//!
//! The view is pure presentation and selection: the session UI owns the
//! refresh cadence (the run's collect cycle: a bounded watch on the
//! selected run, then the graph list), executes the actions (run
//! stop/resume on the daemon's `factory_activity` lane, a child stop on
//! `cancel_rlm_child`, the open through the session's roster), and
//! repaints on the snapshot signatures' hysteresis (a per-transition
//! repaint never spams: only a notice-worthy run-shape change flips the
//! changed marker).
//!
//! The diagram is the honest in-terminal machine graph: every state as a
//! status-glyphed row in the machine's declared order — the row's label
//! carrying the stage's agent occupancy (`reviewing (3 run · 2 queued)`:
//! how many agents run at the node, how many queue behind them) — its
//! outgoing transitions as connector rows underneath (joins rendered
//! once, back edges marked), active nodes bright, pending nodes dim, and
//! the last-fired edges marked.

use serde_json::Value;

use crate::keybindings::{format_key_text, KeybindingsManager};
use crate::theme::{Theme, ThemeColor};
use crate::width::truncate_line;
use crate::{Line, Span};

mod blocks;
mod diagram;
mod library;
mod mermaid;
pub(crate) mod node;
#[cfg(test)]
mod tests;

pub(crate) use blocks::{BlockDiagram, DiagramRenderOptions};
pub use library::{
    library_reply_lists_machines, parse_library_machines, LibraryMachine, LibraryView,
    LibraryViewAction, MALFORMED_LIBRARY_REPLY_ERROR,
};

use diagram::{
    edge_marker, node_glyph, run_state_color, FactoryEdge, FactoryNodeState, FactoryState,
    FactoryTransition, FactoryUsage,
};

/// Render an executable machine spec using the same boxes and wires as a live run.
pub fn machine_graph(spec: &Value) -> Option<String> {
    let theme = Theme::builtin("prime", crate::theme::ColorMode::TrueColor);
    Some(
        machine_graph_lines(&theme, spec)?
            .iter()
            .map(|row| {
                row.iter()
                    .map(|span| span.content.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// The static diagram of a machine spec (`pa factory compile`): a thin adapter over
/// `blocks::block_diagram_with_options`. `None` when the spec has no states or transitions.
pub(crate) fn machine_graph_lines(theme: &Theme, spec: &Value) -> Option<Vec<Line>> {
    Some(machine_block_diagram(theme, spec, &DiagramRenderOptions::default())?.lines)
}

/// Parse a compiled machine spec and render it through the shared block diagram
/// renderer (`blocks.rs`) with selection highlight, live overlay, and width fitting.
pub(crate) fn machine_block_diagram(
    theme: &Theme,
    spec: &Value,
    options: &DiagramRenderOptions<'_>,
) -> Option<BlockDiagram> {
    let states: Vec<_> = spec
        .get("states")?
        .as_array()?
        .iter()
        .map(|row| {
            let mut state = FactoryState::parse(row)?;
            state.model = scrubbed_string(row.pointer("/subagent/model"))
                .or_else(|| scrubbed_string(row.pointer("/subagent/role")));
            if state.model.is_none() && row.get("python").is_none() {
                state.model = options.inherit_model.map(inherit_label);
            }
            // The thinking level rides the model badge: the state's own, else its role's.
            let thinking = scrubbed_string(row.pointer("/subagent/thinking")).or_else(|| {
                let role = scrubbed_string(row.pointer("/subagent/role"))?;
                scrubbed_string(spec.get("roles")?.get(role.as_str())?.get("thinking"))
            });
            if let (Some(model), Some(thinking)) = (state.model.as_mut(), thinking) {
                model.push_str(" \u{b7} ");
                model.push_str(&thinking);
            }
            // A compiled python state names its node as {import, callable, path}.
            if let (Some(module), Some(callable)) = (
                scrubbed_string(row.pointer("/python/import")),
                scrubbed_string(row.pointer("/python/callable")),
            ) {
                state.python = Some(format!("{module}.{callable}"));
            }
            Some(state)
        })
        .collect::<Option<_>>()?;
    let edges: Vec<_> = spec
        .get("transitions")?
        .as_array()?
        .iter()
        .map(FactoryTransition::parse)
        .collect::<Option<_>>()?;
    Some(blocks::block_diagram_with_options(
        theme, &states, &edges, options,
    ))
}

/// How a step that names no model or role shows the model it inherits.
pub(crate) fn inherit_label(model: &str) -> String {
    let model = crate::menu_panel::scrub_controls(model);
    let short = model.rsplit('/').next().unwrap_or(&model);
    if short.is_empty() {
        "inherit (radiata default)".to_string()
    } else {
        format!("inherit ({short})")
    }
}

/// Format the machine header (`machine: <name> — <desc>`) and `params:` line
/// shown above the diagram.
pub(crate) fn machine_header_lines(
    theme: &Theme,
    width: usize,
    name: &str,
    description: &str,
    params: &[Value],
) -> Vec<Line> {
    let scrub = |s: &str| crate::menu_panel::scrub_controls(s);
    let mut head: Line = vec![
        Span::raw(" "),
        theme.fg_span(ThemeColor::ToolTitle, "machine: ".to_string()),
        theme.bold(theme.fg_span(ThemeColor::Text, scrub(name))),
    ];
    let desc = scrub(description);
    if !desc.trim().is_empty() {
        head.push(theme.fg_span(ThemeColor::Muted, format!(" — {}", desc.trim())));
    }
    let mut lines = vec![truncate_line(&head, width, "…")];
    if !params.is_empty() {
        let formatted: Vec<String> = params
            .iter()
            .filter_map(|p| {
                let pname = scrub(p.get("name")?.as_str()?);
                let ptype = scrub(p.get("type").and_then(Value::as_str).unwrap_or("text"));
                let required = p.get("required").and_then(Value::as_bool).unwrap_or(false);
                if required {
                    Some(format!("{pname}: {ptype} (required)"))
                } else if let Some(default) = p.get("default") {
                    let rendered = match default {
                        Value::String(s) => format!("{:?}", scrub(s)),
                        other => scrub(&other.to_string()),
                    };
                    Some(format!("{pname}: {ptype} = {rendered}"))
                } else {
                    Some(format!("{pname}: {ptype}"))
                }
            })
            .collect();
        if !formatted.is_empty() {
            let params_line = vec![
                Span::raw(" "),
                theme.fg_span(ThemeColor::ToolTitle, "params: ".to_string()),
                theme.fg_span(ThemeColor::Muted, formatted.join(", ")),
            ];
            lines.push(truncate_line(&params_line, width, "…"));
        }
    }
    lines
}

/// Render one static node's detail view (kind, model/role/thinking, budget,
/// inputs, outputs, route/next, and source files) for `Enter files`.
pub(crate) fn render_node_detail_lines(
    theme: &Theme,
    width: usize,
    state_id: &str,
    detail: &Value,
) -> Vec<Line> {
    let scrub = |s: &str| crate::menu_panel::scrub_controls(s);
    let mut out: Vec<Line> = Vec::new();
    let kind = scrub(
        detail
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("agent"),
    );
    let mut title = vec![
        Span::raw(" "),
        theme.fg_span(ThemeColor::ToolTitle, "node: ".to_string()),
        theme.bold(theme.fg_span(ThemeColor::Accent, scrub(state_id))),
        theme.fg_span(ThemeColor::Muted, format!("  ({kind})")),
    ];
    if detail
        .get("entry")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        title.push(theme.fg_span(ThemeColor::Warning, "  entry".to_string()));
    }
    out.push(truncate_line(&title, width, "…"));

    let mut meta_parts: Vec<String> = Vec::new();
    if kind == "python" {
        if let Some(run) = detail
            .get("run")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            meta_parts.push(format!("run: {}", scrub(run)));
        }
    } else {
        let model = detail.get("model").and_then(Value::as_str).unwrap_or("");
        let role = detail.get("role").and_then(Value::as_str).unwrap_or("");
        let thinking = detail.get("thinking").and_then(Value::as_str).unwrap_or("");
        let model_desc = match (model.is_empty(), role.is_empty()) {
            (false, false) => format!("{} (role: {})", scrub(model), scrub(role)),
            (false, true) => scrub(model),
            (true, false) => format!("role: {}", scrub(role)),
            (true, true) => inherit_label(
                detail
                    .get("inherit_model")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
        };
        meta_parts.push(format!("model: {model_desc}"));
        if !thinking.is_empty() {
            meta_parts.push(format!("thinking: {}", scrub(thinking)));
        }
    }
    if let Some(budget) = detail
        .get("budget")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        meta_parts.push(format!("budget: {}", scrub(budget)));
    }
    if let Some(max_e) = detail.get("max_entries").and_then(Value::as_u64) {
        meta_parts.push(format!("max_entries: {max_e}"));
    }
    if let Some(retries) = detail.get("retries").and_then(Value::as_u64) {
        meta_parts.push(format!("retries: {retries}"));
    }
    if !meta_parts.is_empty() {
        out.push(truncate_line(
            &vec![
                Span::raw(" "),
                theme.fg_span(ThemeColor::Muted, meta_parts.join(" · ")),
            ],
            width,
            "…",
        ));
    }

    if let Some(inputs) = detail.get("inputs").and_then(Value::as_object) {
        if !inputs.is_empty() {
            out.push(Vec::new());
            out.push(vec![
                Span::raw(" "),
                theme.fg_span(ThemeColor::ToolTitle, "inputs".to_string()),
            ]);
            for (k, v) in inputs {
                let src = v
                    .as_str()
                    .map(scrub)
                    .unwrap_or_else(|| scrub(&v.to_string()));
                out.push(truncate_line(
                    &vec![
                        Span::raw("   "),
                        theme.fg_span(ThemeColor::Text, scrub(k)),
                        theme.fg_span(ThemeColor::Dim, " <- ".to_string()),
                        theme.fg_span(ThemeColor::Muted, src),
                    ],
                    width,
                    "…",
                ));
            }
        }
    }

    if let Some(outputs) = detail.get("outputs").and_then(Value::as_object) {
        if !outputs.is_empty() {
            out.push(Vec::new());
            out.push(vec![
                Span::raw(" "),
                theme.fg_span(ThemeColor::ToolTitle, "outputs".to_string()),
            ]);
            for (k, v) in outputs {
                let ty = v
                    .as_str()
                    .map(scrub)
                    .unwrap_or_else(|| scrub(&v.to_string()));
                out.push(truncate_line(
                    &vec![
                        Span::raw("   "),
                        theme.fg_span(ThemeColor::Text, scrub(k)),
                        theme.fg_span(ThemeColor::Dim, ": ".to_string()),
                        theme.fg_span(ThemeColor::Muted, ty),
                    ],
                    width,
                    "…",
                ));
            }
        }
    }

    let has_route = detail.get("route").is_some_and(Value::is_object);
    let has_next = detail.get("next").is_some_and(|v| !v.is_null());
    let has_join = detail.get("join").is_some_and(Value::is_array);
    if has_route || has_next || has_join {
        out.push(Vec::new());
        out.push(vec![
            Span::raw(" "),
            theme.fg_span(ThemeColor::ToolTitle, "transitions".to_string()),
        ]);
        if let Some(join) = detail.get("join").and_then(Value::as_array) {
            let names: Vec<String> = join.iter().filter_map(Value::as_str).map(scrub).collect();
            out.push(truncate_line(
                &vec![
                    Span::raw("   "),
                    theme.fg_span(ThemeColor::Warning, "join: ".to_string()),
                    theme.fg_span(ThemeColor::Muted, names.join(", ")),
                ],
                width,
                "…",
            ));
        }
        if let Some(next) = detail.get("next") {
            let targets = match next {
                Value::String(s) => scrub(s),
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(scrub)
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            if !targets.is_empty() {
                out.push(truncate_line(
                    &vec![
                        Span::raw("   "),
                        theme.fg_span(ThemeColor::Dim, "next -> ".to_string()),
                        theme.fg_span(ThemeColor::Text, targets),
                    ],
                    width,
                    "…",
                ));
            }
        }
        if let Some(route) = detail.get("route").and_then(Value::as_object) {
            let on = route
                .get("on")
                .and_then(Value::as_str)
                .map(scrub)
                .unwrap_or_default();
            out.push(truncate_line(
                &vec![
                    Span::raw("   "),
                    theme.fg_span(ThemeColor::Dim, "route on ".to_string()),
                    theme.fg_span(ThemeColor::Text, on),
                ],
                width,
                "…",
            ));
            for (k, v) in route {
                if k == "on" {
                    continue;
                }
                if let Some(target) = v.as_str() {
                    out.push(truncate_line(
                        &vec![
                            Span::raw("     "),
                            theme.fg_span(ThemeColor::Warning, scrub(k)),
                            theme.fg_span(ThemeColor::Dim, " -> ".to_string()),
                            theme.fg_span(ThemeColor::Text, scrub(target)),
                        ],
                        width,
                        "…",
                    ));
                }
            }
        }
    }

    if let Some(files) = detail.get("files").and_then(Value::as_array) {
        for file in files {
            let label = scrub(file.get("label").and_then(Value::as_str).unwrap_or("file"));
            let content = scrub(file.get("content").and_then(Value::as_str).unwrap_or(""));
            let truncated = file
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            out.push(Vec::new());
            out.push(truncate_line(
                &vec![Span::raw(" "), theme.fg_span(ThemeColor::ToolTitle, label)],
                width,
                "…",
            ));
            for line in content.lines() {
                let row = vec![
                    Span::raw("   "),
                    theme.fg_span(ThemeColor::MdCodeBlock, line.to_string()),
                ];
                out.extend(crate::width::wrap_line(&row, width));
            }
            if truncated {
                out.push(vec![
                    Span::raw("   "),
                    theme.fg_span(ThemeColor::Warning, "[truncated at 64 KiB]".to_string()),
                ]);
            }
        }
    }
    out
}

/// Keep the selected node's `[top, bottom)` span inside `[scroll, scroll + visible)`.
pub(crate) fn scroll_to_span(
    scroll: usize,
    top: usize,
    bottom: usize,
    visible: usize,
    total: usize,
) -> usize {
    let max_scroll = total.saturating_sub(visible);
    let mut next = scroll.min(max_scroll);
    if top < next {
        next = top;
    } else if bottom > next + visible {
        next = bottom.saturating_sub(visible);
    }
    next.min(max_scroll)
}

/// Render one run's fused snapshot (the kernel `factory.graph` shape) as the
/// factory view's panel text, without the page's key hint line.
#[must_use]
pub fn run_view_text(snapshot: &Value, width: usize, rows: usize) -> Option<String> {
    let view = FactoryView::new(vec![parse_run(snapshot)?], rows);
    let theme = Theme::builtin("prime", crate::theme::ColorMode::TrueColor);
    let mut lines = view.render(&theme, width, &KeybindingsManager::new());
    lines.pop();
    Some(
        lines
            .iter()
            .map(|row| {
                row.iter()
                    .map(|span| span.content.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// The refresh cadence's watch bound (ms): the kernel's own collect poll
/// slice (`POLL_TIMEOUT_MS`), so a change repaints at the run's pace.
pub const FACTORY_WATCH_TICK_MS: u64 = 2_000;

/// How many trailing milestone labels a panel shows.
pub const MILESTONE_TAIL: usize = 3;

/// One run's fused snapshot (the kernel `factory.graph` shape).
#[derive(Debug, Clone, PartialEq)]
pub struct FactoryRunSnapshot {
    pub run_id: String,
    pub spec_id: String,
    pub name: Option<String>,
    pub state: Option<String>,
    pub elapsed_ms: u64,
    pub budget_limit_ms: Option<u64>,
    pub usage: Option<FactoryUsage>,
    pub states: Vec<FactoryState>,
    pub transitions: Vec<FactoryTransition>,
    pub last_fired: Vec<FactoryEdge>,
    pub milestones: Vec<String>,
    pub nodes: std::collections::HashMap<String, FactoryNodeState>,
    /// Human names and elapsed milliseconds of the instances' children, by child id, when
    /// the graph carries them.
    pub child_names: std::collections::HashMap<String, String>,
    pub child_elapsed: std::collections::HashMap<String, u64>,
}

impl FactoryRunSnapshot {
    /// The panel header's display name: the run's name, else the spec id,
    /// else the run id's head.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| self.spec_id.clone())
    }

    /// The hysteresis signature: the run's notice-worthy shape (the run
    /// state, every node's entry/instance statuses, and the fired-edge
    /// set). Two snapshots with the same signature paint the same panel.
    /// The clock never trips the signature: `elapsed_ms` advances on every
    /// poll, so including it would light the changed marker on every
    /// refresh and the marker would never decay (the elapsed display
    /// repaints on the refresh cadence; only a run-shape change is
    /// notice-worthy).
    #[must_use]
    pub fn signature(&self) -> String {
        let mut parts = vec![self.state.clone().unwrap_or_default()];
        for state in &self.states {
            let node = self.nodes.get(&state.id);
            parts.push(state.id.clone());
            parts.push(node.map_or_else(|| "pending".to_string(), FactoryNodeState::signature));
        }
        for edge in &self.last_fired {
            parts.push(format!("{}->{}", edge.edge_label(), edge.to));
        }
        parts.join("|")
    }

    /// The states with an in-flight entry or live instances (the
    /// diagram's bright rows).
    #[must_use]
    pub fn active_state_ids(&self) -> Vec<String> {
        self.states
            .iter()
            .filter(|state| {
                self.nodes
                    .get(&state.id)
                    .is_some_and(FactoryNodeState::is_active)
            })
            .map(|state| state.id.clone())
            .collect()
    }

    /// Whether the run still holds running children (admitted residents,
    /// or any in-flight instance a terminal state can carry — a `done`
    /// run whose residents still run stays actionable).
    #[must_use]
    pub fn children_in_flight(&self) -> bool {
        self.usage.as_ref().is_some_and(|usage| usage.running > 0)
    }

    /// Whether the run is LIVE in the dock/page sense: a live state
    /// (running/stopping/paused), or children still in flight — the
    /// kernel's own unscoped-list liveness rule (`state in live_states
    /// or running > 0`): a `done`/`failed` run whose resident children
    /// still run keeps its panel, its dock count, and its stop control
    /// while any child runs, and a fully terminal run offers nothing.
    #[must_use]
    pub fn is_live(&self) -> bool {
        matches!(
            self.state.as_deref(),
            Some("running" | "stopping" | "paused")
        ) || self.children_in_flight()
    }

    /// Whether the run is paused (an escalate, budget, or max-* pause
    /// waiting for resume): live, but not running. Every count splits the
    /// live runs on this one predicate.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.state.as_deref() == Some("paused")
    }
}

/// The live runs split on [`FactoryRunSnapshot::is_paused`]: the dock and
/// the agents view show the running runs apart from the paused ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FactoryRunCounts {
    pub running: usize,
    pub paused: usize,
}

impl FactoryRunCounts {
    /// Count the live runs of one parsed reply.
    #[must_use]
    pub fn of(runs: &[FactoryRunSnapshot]) -> Self {
        let mut counts = Self::default();
        for run in runs.iter().filter(|run| run.is_live()) {
            if run.is_paused() {
                counts.paused += 1;
            } else {
                counts.running += 1;
            }
        }
        counts
    }
}

/// The activity dock's factory row: the live runs (the dock count's own
/// set), paused first, each `<name> <state>`.
#[must_use]
pub fn dock_factory_items(runs: &[FactoryRunSnapshot]) -> Vec<String> {
    let mut live: Vec<&FactoryRunSnapshot> = runs.iter().filter(|run| run.is_live()).collect();
    live.sort_by_key(|run| !run.is_paused());
    live.iter()
        .map(|run| match &run.state {
            Some(state) => format!("{} {state}", run.display_name()),
            None => run.display_name(),
        })
        .collect()
}

/// One run-level action the page offers on a live run: the stop that
/// tears the run and its children down, and the pause complement's
/// resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactoryAction {
    Stop,
    Resume,
}

/// Parse the daemon `factory_activity` graph reply: `{"runs": [...]}` in
/// the kernel's compact snapshot shape. Malformed rows drop (a truncated
/// panel never renders), and an unknown shape answers an empty view.
///
/// The reply carries the registry's start order, oldest run first (the
/// kernel's documented polling order — `FactoryExecutor.graph` in
/// `rlm/factory.py`); the view reads NEWEST-FIRST, like a live activity
/// feed, so this seam reverses the list exactly once and every view path
/// (the mount and the refresh fold) receives the same reading order. The
/// wire contract stays stable: the kernel reply and the agent
/// conversation API keep their oldest-first order — the reading order is
/// presentation. Reversal, never an `elapsedMs` sort: the elapsed clock
/// grows live, truncates to whole milliseconds, and each row snapshots
/// at its own tick, so two close-start runs could flip between
/// refreshes; the reply's start order is total and stable.
#[must_use]
pub fn parse_factory_runs(data: &Value) -> Vec<FactoryRunSnapshot> {
    let Some(runs) = data.get("runs").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut parsed: Vec<FactoryRunSnapshot> = runs.iter().filter_map(parse_run).collect();
    parsed.reverse();
    parsed
}

/// Whether a reply is the graph list shape at all: a reply without the
/// `runs` LIST (absent, or present but not an array) is a malformed
/// lane, not zero runs — the session UI reports it on the open page's
/// error line instead of painting a fake empty state (the emptiness the
/// view shows is real).
#[must_use]
pub fn factory_reply_lists_runs(data: &Value) -> bool {
    data.get("runs").is_some_and(Value::is_array)
}

/// The live runs in a graph reply ([`FactoryRunSnapshot::is_live`]).
#[must_use]
pub fn live_run_count(data: &Value) -> usize {
    parse_factory_runs(data)
        .iter()
        .filter(|run| run.is_live())
        .count()
}

/// A session's stored factory specs: the host's `factorySpecs` count, carried by the unscoped
/// graph reply and by an inactive session's catalog row (absent reads zero).
#[must_use]
pub fn stored_spec_count(data: &Value) -> usize {
    data.get("factorySpecs")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or_default()
}

/// A session's stored factory specs (durable) and its live runs, the paused ones apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FactoryCounts {
    pub specs: usize,
    pub runs: FactoryRunCounts,
}

impl FactoryCounts {
    /// The counts of an unscoped graph reply.
    #[must_use]
    pub fn of(data: &Value) -> Self {
        Self {
            specs: stored_spec_count(data),
            runs: FactoryRunCounts::of(&parse_factory_runs(data)),
        }
    }

    /// `N factories · M running[ · K paused]`, or `None` while the session has neither specs nor
    /// live runs: the agents view's factory line and the expanded dock's factory row show exactly
    /// then.
    #[must_use]
    pub fn label(self) -> Option<String> {
        let FactoryRunCounts { running, paused } = self.runs;
        (self.specs > 0 || running + paused > 0).then(|| {
            let noun = if self.specs == 1 {
                "factory"
            } else {
                "factories"
            };
            let paused = if paused > 0 {
                format!(" \u{b7} {paused} paused")
            } else {
                String::new()
            };
            format!("{} {noun} \u{b7} {running} running{paused}", self.specs)
        })
    }
}

/// The malformed-lane error line (one message for the mount and the
/// fold): a reply without the runs list is a malformed lane, never
/// zero runs.
pub const MALFORMED_REPLY_ERROR: &str = "malformed factory reply (no runs list)";

fn opt_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.is_empty())
}

/// One daemon-provided DISPLAY string, scrubbed: control bytes never
/// reach a styled span (`scrub_controls`, the bash activity lane's
/// rule — a run name or milestone carrying an OSC sequence can never
/// drive the terminal, e.g. overwrite the operator's clipboard via
/// OSC 52). The scrub lands at this parse seam, so every paint path
/// (the panel header, the diagram rows, the milestone tail, the
/// Mermaid copy) sees terminal-safe text; the run id stays raw — it
/// never reaches a span and must round-trip the kernel's registry as
/// the stop/resume/watch identity.
fn scrubbed_string(value: Option<&Value>) -> Option<String> {
    opt_string(value).map(|text| crate::menu_panel::scrub_controls(&text))
}

/// One field read that tolerates both spellings: the kernel's
/// conversation shape (`snake_case`) and the activity lane's wire shape
/// (`camelCase` — `_wire_payload` re-keys the reply before it travels).
/// The two spellings never coexist in one reply; either resolves.
fn get_either<'a>(value: &'a Value, snake: &str, camel: &str) -> Option<&'a Value> {
    value.get(snake).or_else(|| value.get(camel))
}

/// Parse one run row: the kernel's compact snapshot shape
/// (`_graph_snapshot` in `rlm/factory.py`) with `run_id`/`spec_id`
/// carrying the identity, `elapsed_ms`/`budget.limit_ms` the clock and
/// budget, `usage` the counters, and `machine`/`nodes`/`last_fired`/
/// `events` the fused structure and live overlay. Every key read
/// tolerates both spellings: the activity wire carries the `camelCase`
/// form (`_wire_payload` converts the reply before it travels) and the
/// kernel's conversation shape stays `snake_case`. Every DISPLAY string
/// scrubs its control bytes ([`scrubbed_string`]) — daemon-provided
/// text never drives the terminal — and the run id stays raw (the
/// stop/resume/watch identity must round-trip the kernel's registry).
fn parse_run(run: &Value) -> Option<FactoryRunSnapshot> {
    let run_id = opt_string(get_either(run, "run_id", "runId")).unwrap_or_default();
    let spec_id = scrubbed_string(get_either(run, "spec_id", "specId")).unwrap_or_default();
    if run_id.is_empty() && spec_id.is_empty() {
        return None;
    }
    let machine = run.get("machine")?;
    let states = machine
        .get("states")
        .and_then(Value::as_array)
        .map(|states| states.iter().filter_map(FactoryState::parse).collect())
        .unwrap_or_default();
    let transitions = machine
        .get("transitions")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(FactoryTransition::parse).collect())
        .unwrap_or_default();
    let last_fired = get_either(run, "last_fired", "lastFired")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(FactoryEdge::parse).collect())
        .unwrap_or_default();
    let mut nodes = std::collections::HashMap::new();
    let mut child_names = std::collections::HashMap::new();
    let mut child_elapsed = std::collections::HashMap::new();
    for node in run
        .get("nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for instance in node
            .get("instances")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(child) = opt_string(instance.get("child")) else {
                continue;
            };
            if let Some(name) = scrubbed_string(get_either(instance, "child_name", "childName"))
                .filter(|name| !name.trim().is_empty())
            {
                child_names.insert(child.clone(), name);
            }
            if let Some(ms) =
                get_either(instance, "duration_ms", "durationMs").and_then(Value::as_u64)
            {
                child_elapsed.insert(child, ms);
            }
        }
        if let (Some(id), Some(node)) = (
            scrubbed_string(node.get("id")),
            FactoryNodeState::parse(node),
        ) {
            nodes.insert(id, node);
        }
    }
    let milestones = run
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|event| event.get("kind").and_then(Value::as_str) == Some("milestone"))
        .filter_map(|event| scrubbed_string(event.get("milestone")))
        .collect();
    Some(FactoryRunSnapshot {
        run_id,
        spec_id,
        name: scrubbed_string(run.get("name")),
        state: scrubbed_string(run.get("state")),
        elapsed_ms: get_either(run, "elapsed_ms", "elapsedMs")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        budget_limit_ms: run
            .get("budget")
            .and_then(|budget| get_either(budget, "limit_ms", "limitMs"))
            .and_then(Value::as_u64),
        usage: FactoryUsage::parse(run.get("usage")),
        states,
        transitions,
        last_fired,
        milestones,
        nodes,
        child_names,
        child_elapsed,
    })
}

/// One key press while the `/factory` view is open, resolved by the view's
/// own key loop (the session UI executes the returned action).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactoryViewAction {
    None,
    New,
    Edit(String),
    /// Open the selected state's latest child session.
    Open {
        child_id: String,
    },
    /// Open the selected state's node inspection view.
    OpenNode {
        run_id: String,
        state_id: String,
        selector: Option<(u64, u64)>,
    },
    /// Stop the selected run (a confirmed stop on its header).
    Stop {
        run_id: String,
    },
    /// Stop the selected state's running child (a confirmed stop on its
    /// state row); `label` names the row (`<run>/<state>`).
    StopChild {
        child_id: String,
        label: String,
    },
    /// Resume the selected (paused) run.
    Resume {
        run_id: String,
    },
    /// Resume the selected (paused) run with a reviewer note for the retried step.
    ResumeWithNote {
        run_id: String,
        note: String,
    },
    Close,
}

/// The Captain run a factory page was opened on from the Captain panel: its
/// close returns to the parked panel, and a resume note rides the Captain's
/// own answer path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptainRunOrigin {
    pub project: String,
    pub member: Option<String>,
}

/// One selectable row, by identity: a run's header (`state_id` `None`)
/// or one of its states with a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryRow {
    pub run_id: String,
    pub state_id: Option<String>,
}

impl FactoryRow {
    fn header(run_id: &str) -> Self {
        Self {
            run_id: run_id.to_string(),
            state_id: None,
        }
    }
}

/// The `/factory` view's state: the parsed run panels, the selected row,
/// the armed stop, and the hysteresis bookkeeping.
#[derive(Debug)]
pub struct FactoryView {
    runs: Vec<FactoryRunSnapshot>,
    graph_offset: Option<usize>,
    /// Per-run recent-change markers: set by [`Self::apply_runs`] when the
    /// signature changed, decayed on the next cycle (no per-transition
    /// repaint spam — one marker per notice-worthy change).
    recent_change: Vec<bool>,
    selected: Option<FactoryRow>,
    /// The row a first stop press armed, with the stop it armed: the next
    /// stop press on the same row confirms exactly that stop (a child a
    /// retry replaced in between is a different stop), any other key
    /// disarms.
    armed: Option<(FactoryRow, FactoryViewAction)>,
    error: Option<String>,
    viewport_rows: usize,
    /// The open node inspection view, if the selected run state is open.
    pub node: Option<node::NodeView>,
    /// The page was opened from the Captain panel: its close returns there.
    returns_to_captain: bool,
    /// The Captain run this page was opened on, when it came from the panel.
    captain_run: Option<CaptainRunOrigin>,
    /// The reviewer note being typed for the selected paused run (`m`, then Other).
    resume_note: Option<String>,
    /// The paused-run answer list (`m`): Resume, Stop, or Other.
    answer_choice: Option<usize>,
}

impl FactoryView {
    /// Build the view from the first snapshot batch. The batch arrives
    /// newest-first ([`parse_factory_runs`]'s reading order), so the
    /// default selection — the first row — is the newest run's header.
    #[must_use]
    pub fn new(runs: Vec<FactoryRunSnapshot>, viewport_rows: usize) -> Self {
        let recent_change = vec![false; runs.len()];
        let mut view = Self {
            runs,
            graph_offset: None,
            recent_change,
            selected: None,
            armed: None,
            error: None,
            viewport_rows,
            node: None,
            returns_to_captain: false,
            captain_run: None,
            resume_note: None,
            answer_choice: None,
        };
        view.selected = view.rows().into_iter().next();
        view
    }

    /// Mark the page as opened from the Captain panel, optionally on one
    /// Captain run: `Esc`/`←` then return to the parked panel.
    pub fn set_captain_origin(&mut self, run: Option<CaptainRunOrigin>) {
        self.returns_to_captain = true;
        self.captain_run = run;
    }

    /// Whether closing the page returns to the parked Captain panel.
    #[must_use]
    pub fn returns_to_captain(&self) -> bool {
        self.returns_to_captain
    }

    /// The Captain run this page was opened on, if any.
    #[must_use]
    pub fn captain_run(&self) -> Option<&CaptainRunOrigin> {
        self.captain_run.as_ref()
    }

    /// The reviewer note being typed, while the note prompt is open.
    #[must_use]
    pub fn resume_note(&self) -> Option<&str> {
        self.resume_note.as_deref()
    }

    /// The note prompt owns every key: text edits the note, Enter resumes
    /// the selected run with it, Esc cancels the prompt.
    fn handle_note_key(&mut self, key: &str, kb: &KeybindingsManager) -> FactoryViewAction {
        if key == "ctrl+c" || kb.matches(key, "tui.select.cancel") {
            self.resume_note = None;
            self.answer_choice = None;
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.confirm") {
            let note = self.resume_note.take().unwrap_or_default();
            return match self.selected_run() {
                Some(run) if Self::available_actions(run).contains(&FactoryAction::Resume) => {
                    FactoryViewAction::ResumeWithNote {
                        run_id: run.run_id.clone(),
                        note: note.trim().to_string(),
                    }
                }
                _ => FactoryViewAction::None,
            };
        }
        let Some(note) = self.resume_note.as_mut() else {
            return FactoryViewAction::None;
        };
        if key == "backspace" {
            note.pop();
        } else if key == "space" {
            note.push(' ');
        } else if let Some(ch) = single_char(key) {
            note.push(ch);
        }
        FactoryViewAction::None
    }

    /// Resume, Stop, and a typed note. Enter on a row is the same resume or
    /// stop the page already sends; Other opens the note line.
    fn gate_choices(&self) -> Vec<(&'static str, &'static str)> {
        let mut choices = Vec::new();
        if self
            .selected_run()
            .is_some_and(|run| Self::available_actions(run).contains(&FactoryAction::Resume))
        {
            choices.push(("Resume", "continue the run"));
        }
        if self
            .selected_run()
            .is_some_and(|run| Self::available_actions(run).contains(&FactoryAction::Stop))
        {
            choices.push(("Stop", "stop the run"));
        }
        choices.push(("Other", "type a different note"));
        choices
    }

    /// The answer list belongs to a paused run. Once the selected run is no
    /// longer paused the rows would shift, so the list closes.
    fn gate_is_current(&self) -> bool {
        self.selected_run()
            .is_some_and(|run| Self::available_actions(run).contains(&FactoryAction::Resume))
    }

    fn handle_gate_key(&mut self, key: &str, kb: &KeybindingsManager) -> FactoryViewAction {
        if !self.gate_is_current() {
            self.answer_choice = None;
            return FactoryViewAction::None;
        }
        let choices = self.gate_choices();
        let mut index = self.answer_choice.unwrap_or(0).min(choices.len() - 1);
        if key == "ctrl+c" || kb.matches(key, "tui.select.cancel") {
            self.answer_choice = None;
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.up") {
            index = index.saturating_sub(1);
            self.answer_choice = Some(index);
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.down") {
            index = (index + 1).min(choices.len() - 1);
            self.answer_choice = Some(index);
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.confirm") {
            let label = choices[index].0;
            self.answer_choice = None;
            let Some(run_id) = self.selected_run().map(|run| run.run_id.clone()) else {
                return FactoryViewAction::None;
            };
            return match label {
                // The note route, with no note: a Captain run resumes through
                // the Captain's answer, which keeps its pause count in step.
                "Resume" => FactoryViewAction::ResumeWithNote {
                    run_id,
                    note: String::new(),
                },
                "Stop" => FactoryViewAction::Stop { run_id },
                "Other" => {
                    self.resume_note = Some(String::new());
                    FactoryViewAction::None
                }
                _ => FactoryViewAction::None,
            };
        }
        self.answer_choice = Some(index);
        FactoryViewAction::None
    }

    /// The run-level actions the page offers on one run: resume on a
    /// paused run, then stop exactly while the run is live (a `done` run
    /// with residents still in flight keeps its stop; a fully terminal
    /// run offers nothing). Always read from the run's CURRENT snapshot,
    /// so a fold's state change never leaves a stale action offered.
    #[must_use]
    pub fn available_actions(run: &FactoryRunSnapshot) -> Vec<FactoryAction> {
        let mut actions = Vec::with_capacity(2);
        if run.run_id.is_empty() {
            return actions;
        }
        if run.is_paused() {
            actions.push(FactoryAction::Resume);
        }
        if run.is_live() {
            actions.push(FactoryAction::Stop);
        }
        actions
    }

    /// Mount the view from the poll cache (the open path's builder): the
    /// parsed panels, and — when the cached reply is a malformed lane (no
    /// runs list) — the malformed-reply error set at once. A malformed
    /// cache can never mount as a silent fake empty state: the fold's
    /// malformed-reply contract holds at mount too, so the page's first
    /// frame already says why the list is empty instead of waiting a
    /// poll cycle for the fold to say it.
    #[must_use]
    pub fn from_reply(data: &Value, viewport_rows: usize) -> Self {
        let mut view = Self::new(parse_factory_runs(data), viewport_rows);
        if !factory_reply_lists_runs(data) {
            view.set_error(Some(MALFORMED_REPLY_ERROR.to_string()));
        }
        view
    }

    /// The selectable rows in display order, flattened across panels:
    /// each run's header, then its states whose node has a session
    /// ([`FactoryNodeState::latest_child`]).
    fn rows(&self) -> Vec<FactoryRow> {
        let mut rows = Vec::new();
        for run in &self.runs {
            rows.push(FactoryRow::header(&run.run_id));
            rows.extend(run.states.iter().map(|state| FactoryRow {
                run_id: run.run_id.clone(),
                state_id: Some(state.id.clone()),
            }));
        }
        rows
    }

    /// Apply one refreshed snapshot batch: keep the selection on the same
    /// row, and light the changed marker exactly on the runs whose
    /// signature changed this cycle (the marker decays when the run goes
    /// quiet — the repaint hysteresis, no per-transition spam). Returns
    /// whether any run changed.
    pub fn apply_runs(&mut self, runs: Vec<FactoryRunSnapshot>) -> bool {
        let mut changed = false;
        let mut recent_change = Vec::with_capacity(runs.len());
        for run in &runs {
            let is_new = self
                .runs
                .iter()
                .find(|old| old.run_id == run.run_id)
                .is_some_and(|old| old.signature() != run.signature());
            recent_change.push(is_new);
            if is_new {
                changed = true;
            }
        }
        self.runs = runs;
        self.recent_change = recent_change;
        // The selection rides the row's identity, never its index (the
        // feed reads newest-first, so a newer run folding in shifts every
        // index): a vanished state falls back to its run's header, a
        // vanished run to the first row.
        let rows = self.rows();
        self.selected = match self.selected.take() {
            Some(row) if rows.contains(&row) => Some(row),
            Some(row) if rows.contains(&FactoryRow::header(&row.run_id)) => {
                Some(FactoryRow::header(&row.run_id))
            }
            _ => rows.into_iter().next(),
        };
        if self.answer_choice.is_some() && !self.gate_is_current() {
            self.answer_choice = None;
        }
        // An armed stop the row no longer offers (the run left the batch
        // or stopped offering stop, the child settled or a retry replaced
        // it) disarms.
        if self
            .armed
            .as_ref()
            .is_some_and(|(row, stop)| self.stop_action(row).as_ref() != Some(stop))
        {
            self.armed = None;
        }
        changed
    }

    /// The run that owns the selected row (the watch target and the run
    /// actions' target).
    #[must_use]
    pub fn selected_run(&self) -> Option<&FactoryRunSnapshot> {
        let selected = self.selected.as_ref()?;
        self.runs.iter().find(|run| run.run_id == selected.run_id)
    }

    #[must_use]
    pub fn selected_row(&self) -> Option<&FactoryRow> {
        self.selected.as_ref()
    }

    /// Select `row` by identity. A row the batch does not list yet stays
    /// selected until the refresh that lists it lands ([`Self::apply_runs`]
    /// keeps a listed selection).
    pub fn select(&mut self, row: FactoryRow) {
        self.selected = Some(row);
    }

    /// Record one fetch/error line from the session UI's refresh. The
    /// message is daemon-provided text painted on the chrome line, so it
    /// scrubs — an OSC sequence in a reply's error reason can never
    /// drive the terminal.
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error.map(|text| crate::menu_panel::scrub_controls(&text));
    }

    /// One key press. Navigation never acts on a run: the arrows (the
    /// `tui.select.up`/`down` bindings) walk the rows. Enter inspects the
    /// selected state; →/o open its session (inert on a header). ←/Esc/ctrl+c
    /// close the page. The stop rides the agents view's two-press grammar on
    /// `app.agents.delete`: the first press arms the selected row, a
    /// second press on it stops (the run on a header, the child on a
    /// state), and any other key only disarms. `r` resumes a paused run.
    #[must_use]
    pub fn handle_key(&mut self, key: &str, kb: &KeybindingsManager) -> FactoryViewAction {
        if self.resume_note.is_some() {
            return self.handle_note_key(key, kb);
        }
        if self.answer_choice.is_some() {
            return self.handle_gate_key(key, kb);
        }
        if kb.matches(key, "app.factory.toggle") {
            return FactoryViewAction::Close;
        }
        if let Some(node) = self.node.as_mut() {
            if key == "ctrl+c" || kb.matches(key, "tui.select.cancel") {
                if !node.step_back() {
                    self.node = None;
                }
                return FactoryViewAction::None;
            }
            let viewport_rows = self
                .viewport_rows
                .saturating_sub(usize::from(self.error.is_some()));
            let previous_selector = node.selected_selector();
            if node.handle_key(key, kb, viewport_rows) {
                let selected = node.selected_selector();
                let fetched = node.document_selector();
                if selected.is_some() && selected != previous_selector && selected != fetched {
                    return FactoryViewAction::OpenNode {
                        run_id: node.run_id.clone(),
                        state_id: node.state_id.clone(),
                        selector: selected,
                    };
                }
                return FactoryViewAction::None;
            }
            if key == "left" {
                if !node.step_back() {
                    self.node = None;
                }
                return FactoryViewAction::None;
            }
            if key == "o" || key == "right" {
                return node
                    .selected_child()
                    .map_or(FactoryViewAction::None, |child_id| {
                        FactoryViewAction::Open {
                            child_id: child_id.to_string(),
                        }
                    });
            }
            return FactoryViewAction::None;
        }
        if let Some(offset) = self.graph_offset {
            if key == "g" || key == "q" || key == "left" || kb.matches(key, "tui.select.cancel") {
                self.graph_offset = None;
                return FactoryViewAction::None;
            }
            if kb.matches(key, "tui.select.confirm") {
                return self.open_selected_node();
            }
            if key == "o" || key == "right" {
                return self.open_selected();
            }
            if key == "e" {
                return FactoryViewAction::Edit(
                    self.selected_run()
                        .map(|run| run.spec_id.clone())
                        .unwrap_or_default(),
                );
            }
            let Some(run) = self.selected_run().cloned() else {
                return FactoryViewAction::None;
            };
            let diagram = blocks::block_diagram(
                &Theme::builtin("prime", crate::theme::ColorMode::TrueColor),
                &run.states,
                &run.transitions,
            );
            let visible = self.viewport_rows.saturating_sub(3).max(1);
            let total = diagram.lines.len();
            if kb.matches(key, "tui.select.down") || key == "j" {
                if !diagram.node_spans.is_empty() {
                    let cur = self
                        .selected
                        .as_ref()
                        .and_then(|r| r.state_id.as_deref())
                        .and_then(|id| diagram.node_spans.iter().position(|(s, _, _)| s == id));
                    let next_idx = cur.map_or(0, |i| (i + 1).min(diagram.node_spans.len() - 1));
                    let (ref id, top, bottom) = diagram.node_spans[next_idx];
                    self.selected = Some(FactoryRow {
                        run_id: run.run_id.clone(),
                        state_id: Some(id.clone()),
                    });
                    self.graph_offset = Some(scroll_to_span(offset, top, bottom, visible, total));
                }
                return FactoryViewAction::None;
            }
            if kb.matches(key, "tui.select.up") || key == "k" {
                if !diagram.node_spans.is_empty() {
                    let cur = self
                        .selected
                        .as_ref()
                        .and_then(|r| r.state_id.as_deref())
                        .and_then(|id| diagram.node_spans.iter().position(|(s, _, _)| s == id));
                    let next_idx = cur.map_or(0, |i| i.saturating_sub(1));
                    let (ref id, top, bottom) = diagram.node_spans[next_idx];
                    self.selected = Some(FactoryRow {
                        run_id: run.run_id.clone(),
                        state_id: Some(id.clone()),
                    });
                    self.graph_offset = Some(scroll_to_span(offset, top, bottom, visible, total));
                }
                return FactoryViewAction::None;
            }
            if key == "pagedown" || kb.matches(key, "tui.select.pageDown") {
                let step = visible.max(1);
                self.graph_offset = Some(
                    offset
                        .saturating_add(step)
                        .min(total.saturating_sub(visible)),
                );
            } else if key == "pageup" || kb.matches(key, "tui.select.pageUp") {
                let step = visible.max(1);
                self.graph_offset = Some(offset.saturating_sub(step));
            }
            return FactoryViewAction::None;
        }
        let armed = self.armed.take();
        if kb.matches(key, "app.agents.delete") {
            let Some(row) = self.selected.clone() else {
                return FactoryViewAction::None;
            };
            let Some(stop) = self.stop_action(&row) else {
                return FactoryViewAction::None;
            };
            if armed
                .as_ref()
                .is_some_and(|(armed_row, armed_stop)| *armed_row == row && *armed_stop == stop)
            {
                return stop;
            }
            self.armed = Some((row, stop));
            return FactoryViewAction::None;
        }
        if armed.is_some() {
            return FactoryViewAction::None;
        }
        if key == "ctrl+c" || kb.matches(key, "tui.select.cancel") {
            return FactoryViewAction::Close;
        }
        if kb.matches(key, "tui.select.up") {
            self.move_selection(-1);
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.down") {
            self.move_selection(1);
            return FactoryViewAction::None;
        }
        if kb.matches(key, "tui.select.confirm") {
            return self.open_selected_node();
        }
        if key == "o" {
            return self.open_selected();
        }
        // The horizontal arrows are fallbacks after the configured
        // bindings, so a rebound Left/Right keeps its configured action.
        match key {
            "left" => FactoryViewAction::Close,
            "n" => FactoryViewAction::New,
            "g" if self.selected_run().is_some() => {
                self.graph_offset = Some(0);
                FactoryViewAction::None
            }
            "right" => self.open_selected(),
            "e" => FactoryViewAction::Edit(
                self.selected_run()
                    .map(|run| run.spec_id.clone())
                    .unwrap_or_default(),
            ),
            "r" => match self.selected_run() {
                Some(run) if Self::available_actions(run).contains(&FactoryAction::Resume) => {
                    FactoryViewAction::Resume {
                        run_id: run.run_id.clone(),
                    }
                }
                _ => FactoryViewAction::None,
            },
            "m" => {
                if self.selected_run().is_some_and(|run| {
                    Self::available_actions(run).contains(&FactoryAction::Resume)
                }) {
                    self.answer_choice = Some(0);
                }
                FactoryViewAction::None
            }
            _ => FactoryViewAction::None,
        }
    }

    /// One arrow step over the flattened rows; both ends clamp.
    fn move_selection(&mut self, delta: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| rows.iter().position(|row| row == selected))
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, rows.len() as isize - 1) as usize;
        self.selected = Some(rows[next].clone());
    }

    /// Inspect the selected state; a run header opens nothing.
    fn open_selected_node(&self) -> FactoryViewAction {
        self.selected
            .as_ref()
            .and_then(|row| row.state_id.as_ref().map(|state_id| (row, state_id)))
            .map_or(FactoryViewAction::None, |(row, state_id)| {
                FactoryViewAction::OpenNode {
                    run_id: row.run_id.clone(),
                    state_id: state_id.clone(),
                    selector: None,
                }
            })
    }

    /// Open the selected state's latest child; a run header opens nothing.
    fn open_selected(&self) -> FactoryViewAction {
        self.selected
            .as_ref()
            .and_then(|row| self.row_child(row))
            .map_or(FactoryViewAction::None, |(child_id, _)| {
                FactoryViewAction::Open {
                    child_id: child_id.to_string(),
                }
            })
    }

    /// A state row's latest child and its instance row.
    fn row_child(&self, row: &FactoryRow) -> Option<(&str, &diagram::FactoryInstance)> {
        let run = self.runs.iter().find(|run| run.run_id == row.run_id)?;
        run.nodes.get(row.state_id.as_ref()?)?.latest_child()
    }

    /// The row's display label: the run's name, `<run>/<state>` for a
    /// state.
    fn row_label(&self, row: &FactoryRow) -> String {
        let run = self
            .runs
            .iter()
            .find(|run| run.run_id == row.run_id)
            .map_or_else(|| row.run_id.clone(), FactoryRunSnapshot::display_name);
        match &row.state_id {
            Some(state_id) => format!("{run}/{state_id}"),
            None => run,
        }
    }

    /// What a confirmed stop on the row does, when the row can be stopped
    /// now: a header stops its run while the run offers stop; a state
    /// stops its latest child while that child runs.
    fn stop_action(&self, row: &FactoryRow) -> Option<FactoryViewAction> {
        if row.state_id.is_some() {
            let (child_id, instance) = self.row_child(row)?;
            return (instance.status == "running").then(|| FactoryViewAction::StopChild {
                child_id: child_id.to_string(),
                label: self.row_label(row),
            });
        }
        let run = self.runs.iter().find(|run| run.run_id == row.run_id)?;
        Self::available_actions(run)
            .contains(&FactoryAction::Stop)
            .then(|| FactoryViewAction::Stop {
                run_id: run.run_id.clone(),
            })
    }

    /// Render the view: one panel per live run (the machine diagram with
    /// live highlighting), the empty state when nothing runs, and the
    /// trailing key hint.
    #[must_use]
    pub fn render(&self, theme: &Theme, width: usize, kb: &KeybindingsManager) -> Vec<Line> {
        if let Some(node) = &self.node {
            let viewport_rows = self
                .viewport_rows
                .saturating_sub(usize::from(self.error.is_some()));
            let mut rows = node.render(theme, width, kb, viewport_rows);
            if let Some(error) = &self.error {
                rows.insert(
                    rows.len().saturating_sub(2),
                    truncate_line(
                        &vec![
                            Span::raw("  "),
                            theme.fg_span(ThemeColor::Error, format!("Error: {error}")),
                        ],
                        width,
                        "",
                    ),
                );
            }
            if rows.len() > self.viewport_rows {
                rows.drain(..rows.len() - self.viewport_rows);
            }
            return rows;
        }
        if let (Some(offset), Some(run)) = (self.graph_offset, self.selected_run()) {
            let selected_state = self
                .selected
                .as_ref()
                .and_then(|row| row.state_id.as_deref())
                .or_else(|| run.states.first().map(|s| s.id.as_str()));
            let graph = blocks::block_diagram_with_options(
                theme,
                &run.states,
                &run.transitions,
                &DiagramRenderOptions {
                    selected_state,
                    live_nodes: Some(&run.nodes),
                    max_width: Some(width.saturating_sub(2)),
                    inherit_model: None,
                },
            );
            let mut header = vec![
                Span::raw(" "),
                theme.fg_span(ThemeColor::ToolTitle, "machine: ".to_string()),
                theme.bold(theme.fg_span(ThemeColor::Text, run.display_name())),
            ];
            if let Some(state) = &run.state {
                header.push(
                    theme.fg_span(run_state_color(Some(state.as_str())), format!(" — {state}")),
                );
            }
            let mut lines = vec![truncate_line(&header, width, "…"), Vec::new()];
            let visible = self.viewport_rows.saturating_sub(lines.len() + 1).max(1);
            let start = offset.min(graph.lines.len().saturating_sub(visible));
            lines.extend(
                graph
                    .lines
                    .into_iter()
                    .skip(start)
                    .take(visible)
                    .map(|line| {
                        let mut row = vec![Span::raw(" ")];
                        row.extend(line);
                        truncate_line(&row, width, "…")
                    }),
            );
            lines.push(truncate_line(
                &vec![
                    Span::raw(" "),
                    theme.fg_span(
                        ThemeColor::Dim,
                        "↑/↓ node · PageUp/PageDown scroll · Enter inspect · →/o session · e edit · Esc back",
                    ),
                ],
                width,
                "…",
            ));
            return lines;
        }
        // The panel area: one panel per run; the selected row's line (and
        // its panel's start) is recorded for the budget window below.
        let mut panels: Vec<Line> = Vec::new();
        let mut focus: Option<(usize, usize)> = None;
        if self.runs.is_empty() {
            panels.push(vec![Span::raw("")]);
            panels.push(vec![
                Span::raw("  "),
                theme.fg_span(ThemeColor::Text, "No live factory runs."),
            ]);
            panels.push(vec![
                Span::raw("  "),
                theme.fg_span(
                    ThemeColor::Muted,
                    "Press Esc to return to chat, or n to choose a machine for this project.",
                ),
            ]);
        }
        for (index, run) in self.runs.iter().enumerate() {
            if index > 0 {
                panels.push(vec![Span::raw("")]);
            }
            let panel_start = panels.len();
            if let Some(line) = self.render_panel(theme, width, run, index, &mut panels) {
                focus = Some((panel_start, line));
            }
        }
        // The chrome area: the error line from the last failed refresh
        // and the trailing key hint (the view's only key legend).
        let mut chrome_rows = 2;
        if self.error.is_some() {
            chrome_rows += 2;
        }
        // The dock's frame budget owns the final trim; the view never
        // renders more rows than the viewport asked for. A tall view
        // windows over the panel area: the leading window keeps the top
        // of the feed (the newest panels — the oldest panels drop
        // first), and when the selected row falls below it the window
        // slides: to the row's panel header when the row fits under it,
        // else just far enough to show the row (an open or stop target
        // never hides behind the budget); the chrome stays pinned at the
        // end.
        let budget = self.viewport_rows.max(1);
        let panel_budget = budget.saturating_sub(chrome_rows);
        if panels.len() > panel_budget {
            let start = match focus {
                Some((panel_start, line)) if line >= panel_budget => {
                    if line - panel_start < panel_budget {
                        panel_start
                    } else {
                        line + 1 - panel_budget
                    }
                }
                _ => 0,
            };
            panels.drain(..start);
            panels.truncate(panel_budget);
        }
        let mut rows = panels;
        if let Some(error) = &self.error {
            rows.push(vec![Span::raw("")]);
            rows.push(vec![
                Span::raw("  "),
                theme.fg_span(ThemeColor::Error, format!("Error: {error}")),
            ]);
        }
        if let Some(index) = self.answer_choice {
            let choices = self.gate_choices();
            rows.push(vec![Span::raw("")]);
            rows.push(vec![
                Span::raw("  "),
                theme.fg_span(ThemeColor::Warning, "The run is paused"),
            ]);
            for (row, (label, detail)) in choices.iter().enumerate() {
                let mark = if row == index { ">" } else { " " };
                rows.push(vec![
                    Span::raw(format!("  {mark} {label}  ")),
                    theme.fg_span(ThemeColor::Dim, (*detail).to_string()),
                ]);
            }
        }
        rows.push(vec![Span::raw("")]);
        let (hint, hint_color) = self.hint(kb);
        rows.push(vec![Span::raw("  "), theme.fg_span(hint_color, hint)]);
        // A degenerate budget (a sub-chrome viewport on a short terminal)
        // tail-clips: the hint is the chrome's last row and always survives.
        if rows.len() > budget {
            rows.drain(..rows.len() - budget);
        }
        rows.into_iter()
            .map(|row| truncate_line(&row, width, ""))
            .collect()
    }

    /// The bottom hint line: the confirm prompt while a stop is armed,
    /// else the keys, with stop/resume only when the selected row offers
    /// them.
    fn hint(&self, kb: &KeybindingsManager) -> (String, ThemeColor) {
        let key = |binding: &str, fallback: &str| {
            kb.first_key(binding)
                .map_or_else(|| fallback.to_string(), |key| format_key_text(&key))
        };
        let stop_key = key("app.agents.delete", "ctrl+x");
        if let Some(note) = &self.resume_note {
            return (
                format!(
                    "resume note: {note}\u{2588}  {} resume \u{b7} {} cancel",
                    key("tui.select.confirm", "Enter"),
                    key("tui.select.cancel", "Esc"),
                ),
                ThemeColor::Warning,
            );
        }
        if self.answer_choice.is_some() {
            return (
                format!(
                    "{}/{} choose \u{b7} {} send \u{b7} {} cancel",
                    key("tui.select.up", "\u{2191}"),
                    key("tui.select.down", "\u{2193}"),
                    key("tui.select.confirm", "Enter"),
                    key("tui.select.cancel", "Esc"),
                ),
                ThemeColor::Warning,
            );
        }
        if let Some((armed, _)) = &self.armed {
            return (
                format!(
                    "stop {}? {stop_key} again to confirm, any other key cancels",
                    self.row_label(armed)
                ),
                ThemeColor::Warning,
            );
        }
        let mut parts = vec![
            format!(
                "{}/{} move",
                key("tui.select.up", "\u{2191}"),
                key("tui.select.down", "\u{2193}"),
            ),
            format!("{} inspect", key("tui.select.confirm", "Enter")),
            "\u{2192}/o open session".to_string(),
            "n new · g graph · e edit".to_string(),
            "\u{2190} back".to_string(),
        ];
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| self.stop_action(selected).is_some())
        {
            parts.push(format!("{stop_key} stop"));
        }
        if self
            .selected_run()
            .is_some_and(|run| Self::available_actions(run).contains(&FactoryAction::Resume))
        {
            parts.push("r resume · m answer".to_string());
        }
        (parts.join(" \u{b7} "), ThemeColor::Dim)
    }

    /// One run panel: the header (name, state, changed marker), the stats
    /// line (budget consumed, parallel, instances), the machine diagram,
    /// and the milestone tail. Returns the selected row's line in `rows`
    /// when the selection is in this panel.
    fn render_panel(
        &self,
        theme: &Theme,
        width: usize,
        run: &FactoryRunSnapshot,
        index: usize,
        rows: &mut Vec<Line>,
    ) -> Option<usize> {
        let selected = self
            .selected
            .as_ref()
            .filter(|row| row.run_id == run.run_id);
        let header_selected = selected.is_some_and(|row| row.state_id.is_none());
        let selected_state = selected.and_then(|row| row.state_id.as_deref());
        let changed = self.recent_change.get(index).copied().unwrap_or(false);
        // The header: the selection marker, the run's name, its state.
        let mut header: Line = vec![Span::raw(if header_selected { "▸ " } else { "  " })];
        header.push(theme.fg_span(ThemeColor::ToolTitle, "factory: "));
        header.push(theme.fg_span(ThemeColor::Text, run.display_name()));
        let state_text = match run.state.as_deref() {
            Some(state) => format!(" — {state}"),
            None => " — not running".to_string(),
        };
        header.push(theme.fg_span(run_state_color(run.state.as_deref()), state_text));
        if changed {
            header.push(theme.fg_span(ThemeColor::Accent, "  ● changed"));
        }
        // The stats tail: elapsed, budget, parallel, instances.
        let running = run
            .usage
            .as_ref()
            .map(|usage| usage.running)
            .unwrap_or_default();
        let stats = vec![
            Span::raw("  "),
            theme.fg_span(ThemeColor::Muted, Self::stats_line(run, running)),
        ];
        let header_line = rows.len();
        rows.push(header);
        rows.push(truncate_line(&stats, width, ""));
        rows.push(vec![Span::raw("")]);
        let state_line = Self::render_diagram(theme, run, selected_state, rows);
        if !run.milestones.is_empty() {
            let tail = run
                .milestones
                .iter()
                .rev()
                .take(MILESTONE_TAIL)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ");
            rows.push(vec![
                Span::raw("  "),
                theme.fg_span(ThemeColor::MdQuote, "milestones: "),
                theme.fg_span(ThemeColor::Muted, tail),
            ]);
        }
        if header_selected {
            Some(header_line)
        } else {
            state_line
        }
    }

    fn stats_line(run: &FactoryRunSnapshot, running: u64) -> String {
        let elapsed = format_duration(run.elapsed_ms);
        let budget = match run.budget_limit_ms {
            Some(limit) => format!("budget {}/{}", elapsed, format_duration(limit)),
            None => format!("elapsed {elapsed}"),
        };
        let mut parts = vec![budget];
        if let Some(usage) = &run.usage {
            parts.push(format!(
                "{}/{} parallel",
                running.min(usage.max_parallel),
                usage.max_parallel
            ));
            parts.push(format!("{} settled", usage.settled));
            parts.push(format!("{} transitions", usage.transitions_fired));
        }
        let queued = run
            .nodes
            .values()
            .map(FactoryNodeState::queued_agents)
            .sum::<u64>();
        parts.push(format!("{running} running · {queued} queued"));
        parts.join(" · ")
    }

    /// The machine diagram: every state in the machine's declared order as
    /// a status-glyphed row (the selected state marked), its outgoing
    /// transitions as connector rows (joins once, back edges marked, the
    /// last-fired edges marked and colored). Returns the selected state's
    /// line in `rows`.
    fn render_diagram(
        theme: &Theme,
        run: &FactoryRunSnapshot,
        selected_state: Option<&str>,
        rows: &mut Vec<Line>,
    ) -> Option<usize> {
        let mut selected_line = None;
        let order: Vec<&str> = run.states.iter().map(|state| state.id.as_str()).collect();
        let position = |id: &str| order.iter().position(|candidate| *candidate == id);
        for state in &run.states {
            let node = run.nodes.get(&state.id);
            // The row paints by the NODE's live activity, not the aggregate
            // status: a multi-entry state whose latest entry settled while
            // an earlier one still runs stays bright (is_active covers
            // every entry's status, not just the newest).
            // A state without a session (never entered, or no child
            // spawned yet) paints dim whatever its status: it is not
            // selectable.
            let (glyph, color) = match node {
                Some(node) if node.latest_child().is_none() => {
                    (node_glyph(&node.status).0, ThemeColor::Dim)
                }
                Some(node) if node.is_active() => ("◐", ThemeColor::Accent),
                Some(node) => node_glyph(&node.status),
                None => ("○", ThemeColor::Dim),
            };
            let marker = if selected_state == Some(state.id.as_str()) {
                selected_line = Some(rows.len());
                " ▸ "
            } else {
                "   "
            };
            let mut row: Line = vec![
                Span::raw(marker),
                theme.fg_span(color, glyph.to_string()),
                Span::raw(" "),
                // The whole row paints in the node's status color: active
                // nodes bright (accent), pending dim, done muted, errors
                // red — the diagram's live highlighting.
                theme.fg_span(color, state.id.clone()),
            ];
            // The stage's agent occupancy rides the label — `reviewing
            // (3 run · 2 queued)` — so the diagram reads as a page of
            // machines with per-stage headcounts; a stage at rest
            // carries no fragment. The counts come from the kernel's
            // per-state report (the instance rows are the older-kernel
            // fallback), and the row's status color is unchanged.
            if let Some(node) = node {
                let occupancy = node.occupancy_label();
                if !occupancy.is_empty() {
                    row.push(theme.fg_span(color, format!(" ({occupancy})")));
                }
            }
            if let Some(python) = &state.python {
                row.push(theme.fg_span(ThemeColor::Dim, format!(" (py {python})")));
            } else if let Some(subagent) = &state.subagent {
                row.push(theme.fg_span(ThemeColor::Dim, format!(" ({subagent})")));
            }
            let status_text =
                node.map_or_else(|| "pending".to_string(), |node| node.status_line(state));
            let running = node.is_some_and(|node| node.is_active() && node.running_agents() > 0);
            if running {
                row.push(theme.bold(theme.fg_span(color, "  RUNNING".to_string())));
                if blocks::is_router_step(state) {
                    let routed = node.and_then(FactoryNodeState::routed_model);
                    let model =
                        routed.map_or(diagram::ROUTER_MODEL, |m| m.rsplit('/').next().unwrap_or(m));
                    row.push(theme.fg_span(
                        ThemeColor::MdLink,
                        format!(" {} {model}", blocks::ROUTER_GLYPH),
                    ));
                } else if let Some(model) = &state.model {
                    if state.subagent.as_deref() != Some(model.as_str()) {
                        row.push(theme.fg_span(ThemeColor::MdLink, format!(" {model}")));
                    }
                }
            } else {
                row.push(theme.fg_span(color, format!("  {status_text}")));
            }
            if state.entry {
                row.push(theme.fg_span(ThemeColor::Dim, "  [entry]".to_string()));
            }
            rows.push(row);
            // Each running child by its human name, with its elapsed time.
            for instance in node
                .filter(|_| running)
                .map(|node| node.instances.as_slice())
                .unwrap_or_default()
                .iter()
                .filter(|instance| instance.status == "running")
            {
                let Some(child) = instance.child.as_deref() else {
                    continue;
                };
                let name = run.child_names.get(child).map_or(child, String::as_str);
                let mut line: Line = vec![
                    Span::raw("   "),
                    Span::raw("│   "),
                    theme.fg_span(ThemeColor::Accent, "↳ ".to_string()),
                    theme.fg_span(ThemeColor::Text, name.to_string()),
                ];
                if let Some(ms) = run.child_elapsed.get(child).filter(|ms| **ms > 0) {
                    line.push(
                        theme.fg_span(ThemeColor::Dim, format!(" · {}", format_duration(*ms))),
                    );
                }
                rows.push(line);
            }
            // The outgoing edges under the source: single-source transitions
            // render once; a join (a multi-source from list) renders once
            // under its last source with the join label.
            let mut edges: Vec<FactoryTransition> = Vec::new();
            edges.extend(
                run.transitions
                    .iter()
                    .filter(|transition| {
                        transition.from.last().is_some_and(|from| from == &state.id)
                    })
                    .cloned(),
            );
            for edge in &edges {
                let fired = run
                    .last_fired
                    .iter()
                    .any(|candidate| candidate.matches(edge));
                let (marker, marker_color) = edge_marker(edge, &order, position);
                let mut row: Line = vec![Span::raw("   "), Span::raw("│ ")];
                if fired {
                    row.push(theme.fg_span(ThemeColor::Success, "»".to_string()));
                }
                row.push(theme.fg_span(
                    if fired {
                        ThemeColor::Success
                    } else {
                        marker_color
                    },
                    format!("{marker}▶ "),
                ));
                row.push(theme.fg_span(ThemeColor::MdLink, edge.to.clone()));
                if edge.from.len() > 1 {
                    row.push(
                        theme.fg_span(ThemeColor::Dim, format!(" (join: {})", edge.edge_label())),
                    );
                }
                if let Some(guard) = &edge.when {
                    row.push(theme.fg_span(ThemeColor::Dim, format!(" when {guard}")));
                }
                rows.push(row);
            }
        }
        selected_line
    }
}

/// The one printable character a key id names (`a`, `A`, `?`), if any.
fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && !ch.is_control()).then_some(ch)
}

/// A compact duration: seconds under a minute, minutes under an hour.
fn format_duration(ms: u64) -> String {
    let seconds = ms / 1_000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h{:02}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

#[cfg(test)]
mod captain_origin_tests {
    use super::*;
    use serde_json::json;

    fn paused_view() -> FactoryView {
        let reply = json!({"runs": [{
            "runId": "run-gate",
            "specId": "gate-check",
            "name": "gate-check",
            "state": "paused",
            "machine": {"states": [{"id": "check", "entry": true}], "transitions": []},
            "nodes": [{"id": "check", "status": "failed", "instances": []}],
        }]});
        FactoryView::from_reply(&reply, 30)
    }

    #[test]
    fn a_captain_origin_marks_the_page_and_names_the_run() {
        let mut view = paused_view();
        assert!(!view.returns_to_captain());
        assert_eq!(view.captain_run(), None);
        view.set_captain_origin(Some(CaptainRunOrigin {
            project: "alpha".into(),
            member: Some("gate-check".into()),
        }));
        assert!(view.returns_to_captain());
        assert_eq!(
            view.captain_run().and_then(|run| run.member.as_deref()),
            Some("gate-check")
        );
        let kb = KeybindingsManager::new();
        assert_eq!(view.handle_key("left", &kb), FactoryViewAction::Close);
    }

    #[test]
    fn the_answer_list_closes_when_the_run_is_no_longer_paused() {
        let kb = KeybindingsManager::new();
        let mut view = paused_view();
        assert_eq!(view.handle_key("m", &kb), FactoryViewAction::None);
        assert!(view.hint(&kb).0.contains("choose"), "{}", view.hint(&kb).0);
        // The run resumes elsewhere while the list is open.
        view.apply_runs(parse_factory_runs(&json!({"runs": [{
            "runId": "run-gate",
            "specId": "gate-check",
            "name": "gate-check",
            "state": "running",
            "machine": {"states": [{"id": "check", "entry": true}], "transitions": []},
            "nodes": [{"id": "check", "status": "running", "instances": []}],
        }]})));
        assert!(!view.hint(&kb).0.contains("choose"), "{}", view.hint(&kb).0);
        assert_eq!(
            view.handle_key("enter", &kb),
            FactoryViewAction::None,
            "Enter on the first row must not stop the live run"
        );
    }

    #[test]
    fn m_resume_is_the_first_answer_and_stop_is_the_next() {
        let kb = KeybindingsManager::new();
        let mut view = paused_view();
        assert_eq!(view.handle_key("m", &kb), FactoryViewAction::None);
        assert!(view.hint(&kb).0.contains("choose"), "{}", view.hint(&kb).0);
        assert_eq!(
            view.handle_key("enter", &kb),
            FactoryViewAction::ResumeWithNote {
                run_id: "run-gate".into(),
                note: String::new(),
            }
        );
        let mut view = paused_view();
        assert_eq!(view.handle_key("m", &kb), FactoryViewAction::None);
        assert_eq!(view.handle_key("down", &kb), FactoryViewAction::None);
        assert_eq!(
            view.handle_key("enter", &kb),
            FactoryViewAction::Stop {
                run_id: "run-gate".into(),
            }
        );
    }

    #[test]
    fn m_types_a_resume_note_and_enter_sends_it() {
        let kb = KeybindingsManager::new();
        let mut view = paused_view();
        assert_eq!(view.handle_key("m", &kb), FactoryViewAction::None);
        assert_eq!(view.handle_key("down", &kb), FactoryViewAction::None);
        assert_eq!(view.handle_key("down", &kb), FactoryViewAction::None);
        assert_eq!(view.handle_key("enter", &kb), FactoryViewAction::None);
        assert_eq!(view.resume_note(), Some(""));
        for key in ["f", "i", "x", "space", "i", "t", "backspace", "t"] {
            assert_eq!(view.handle_key(key, &kb), FactoryViewAction::None);
        }
        let hint = view.hint(&kb).0;
        assert!(hint.contains("resume note: fix it"), "{hint}");
        assert_eq!(
            view.handle_key("enter", &kb),
            FactoryViewAction::ResumeWithNote {
                run_id: "run-gate".into(),
                note: "fix it".into(),
            }
        );
        assert_eq!(view.resume_note(), None);
    }

    #[test]
    fn escape_cancels_the_note_without_closing_the_page() {
        let kb = KeybindingsManager::new();
        let mut view = paused_view();
        let _ = view.handle_key("m", &kb);
        assert_eq!(view.handle_key("escape", &kb), FactoryViewAction::None);
        assert_eq!(view.resume_note(), None);
        assert_eq!(view.handle_key("escape", &kb), FactoryViewAction::Close);
    }

    #[test]
    fn m_on_a_running_run_opens_no_note() {
        let kb = KeybindingsManager::new();
        let reply = json!({"runs": [{
            "runId": "run-live",
            "specId": "live",
            "state": "running",
            "machine": {"states": [], "transitions": []},
            "nodes": [],
        }]});
        let mut view = FactoryView::from_reply(&reply, 30);
        assert_eq!(view.handle_key("m", &kb), FactoryViewAction::None);
        assert_eq!(view.resume_note(), None);
    }

    #[test]
    fn a_running_state_names_its_child_and_elapsed_time() {
        let reply = json!({"runs": [{
            "runId": "run-live",
            "specId": "eigen-pipeline",
            "state": "running",
            "machine": {"states": [
                {"id": "design", "entry": true},
                {"id": "implement", "subagent": {"model": "antigravity/gemini-4-argon"}}
            ], "transitions": [{"from": ["design"], "to": "implement"}]},
            "nodes": [
                {"id": "design", "status": "done", "instances": [
                    {"status": "done", "child": "sub-11111111", "childName": "eigen › design #1"}
                ]},
                {"id": "implement", "status": "running", "running": 1, "queued": 0,
                 "entries": [{"index": 0, "status": "running"}],
                 "instances": [{"status": "running", "child": "sub-abc12345",
                                "childName": "eigen › implement #1.1", "durationMs": 12_400}]}
            ],
        }]});
        let view = FactoryView::from_reply(&reply, 40);
        let theme = Theme::builtin("prime", crate::theme::ColorMode::TrueColor);
        let rows: Vec<String> = view
            .render(&theme, 100, &KeybindingsManager::new())
            .iter()
            .map(|row| row.iter().map(|s| s.content.as_str()).collect())
            .collect();
        let all = rows.join("\n");
        let implement = rows.iter().find(|r| r.contains("◐ implement")).unwrap();
        assert!(implement.contains("RUNNING"), "{all}");
        assert!(
            all.contains("↳ eigen › implement #1.1 · 12s"),
            "the running child by name:\n{all}"
        );
        assert!(!all.contains("sub-abc12345"), "{all}");
    }
}
