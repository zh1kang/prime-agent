//! Static machine-spec rendering for the Captain review and the machine editor:
//! the spec's states and transitions drawn with the run view's block diagram,
//! plus the header and per-node detail lines shown around it.

use serde_json::Value;

use super::blocks::{block_diagram, BOX_ROWS};
use super::diagram::{FactoryState, FactoryTransition};
use super::{parse_run, scrubbed_string, FactoryView};
use crate::keybindings::KeybindingsManager;
use crate::theme::{Theme, ThemeColor};
use crate::width::truncate_line;
use crate::{Line, Span};

/// Rendering options for [`machine_block_diagram`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct DiagramRenderOptions<'a> {
    /// Selected state id: paints its box in the accent.
    pub selected_state: Option<&'a str>,
    /// Viewport width budget: rows wider than it are clipped.
    pub max_width: Option<usize>,
    /// The model of agent states that name no model or role (the run's host model), shown as
    /// `inherit (<model>)`; empty means the default model.
    pub inherit_model: Option<&'a str>,
}

/// The rendered machine diagram. `node_spans` records each state's `(id, top_row,
/// bottom_row)` top-to-bottom, so callers can step nodes and scroll the selected box
/// into view.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MachineDiagram {
    pub lines: Vec<Line>,
    pub node_spans: Vec<(String, usize, usize)>,
}

/// Render an executable machine spec using the same boxes and wires as a live run.
pub fn machine_graph(spec: &Value) -> Option<String> {
    let theme = Theme::builtin("prime", crate::theme::ColorMode::TrueColor);
    Some(
        machine_block_diagram(&theme, spec, &DiagramRenderOptions::default())?
            .lines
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

/// Parse a compiled machine spec and render it through the shared block diagram
/// renderer (`blocks.rs`) with the selection highlight.
pub(crate) fn machine_block_diagram(
    theme: &Theme,
    spec: &Value,
    options: &DiagramRenderOptions<'_>,
) -> Option<MachineDiagram> {
    let states: Vec<FactoryState> = spec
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
    let edges: Vec<FactoryTransition> = spec
        .get("transitions")?
        .as_array()?
        .iter()
        .map(FactoryTransition::parse)
        .collect::<Option<_>>()?;
    let selected = options
        .selected_state
        .and_then(|id| states.iter().position(|state| state.id == id));
    let diagram = block_diagram(theme, &states, &edges, selected, None);
    let mut node_spans: Vec<(String, usize, usize)> = states
        .iter()
        .zip(&diagram.node_rows)
        .map(|(state, top)| (state.id.clone(), *top, *top + BOX_ROWS))
        .collect();
    node_spans.sort_by_key(|(_, top, _)| *top);
    let lines = match options.max_width {
        Some(limit) => diagram
            .lines
            .iter()
            .map(|row| truncate_line(row, limit, ""))
            .collect(),
        None => diagram.lines,
    };
    Some(MachineDiagram { lines, node_spans })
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
