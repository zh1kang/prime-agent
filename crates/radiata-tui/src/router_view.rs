//! The `/router` full-page TUI: Ramp Router V2-inspired control plane for
//! `radiata`'s local quota-, cost-, and complexity-aware model router.
//!
//! Reads and writes `~/.prime/harness/router-profile.json` (in Ramp's V2
//! profile schema), previews live tier recommendations against the current
//! quota cache (`router-quota-cache.json`) and circuit breaker state
//! (`router-health.json`), and surfaces external `@ramp/router` gateway
//! configuration when detected.

use crate::keybindings::KeybindingsManager;
use crate::menu_panel::hint_row;
use crate::theme::{Theme, ThemeColor};
use crate::usage_view::{bar_cells_width, bar_color, parse_usage, ProviderUsage, UsageReport};
use crate::width::{str_width, truncate_line, truncate_to_width};
use crate::{Line, Span};
use ratatui::style::Modifier;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const PROFILE_FILENAME: &str = "router-profile.json";
const QUOTA_CACHE_FILENAME: &str = "router-quota-cache.json";
const HEALTH_FILENAME: &str = "router-health.json";
/// `SOFT_THRESHOLD` and `HARD_THRESHOLD` in `model_router.py`.
const SOFT_THRESHOLD: f64 = 90.0;
const HARD_THRESHOLD: f64 = 98.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetSpec {
    pub slug: &'static str,
    pub label: &'static str,
    pub cost_efficient: bool,
    pub priority: &'static str,
    pub switchyard: bool,
    pub efficient_model: &'static str,
    pub capable_model: &'static str,
    pub sensitivity: &'static str,
}

/// The workload presets of `ROUTING_PRESETS` in `prime-agent-runtime/src/rlm/model_router.py`.
pub const PRESETS: &[PresetSpec] = &[
    PresetSpec {
        slug: "coding-agents",
        label: "Coding agents",
        cost_efficient: true,
        priority: "favor_cost",
        switchyard: false,
        efficient_model: "antigravity/gemini-4-carbon",
        capable_model: "anthropic/claude-opus-5-5",
        sensitivity: "balanced",
    },
    PresetSpec {
        slug: "coding-agents-experimental",
        label: "Coding agents (Switchyard)",
        cost_efficient: true,
        priority: "quota_aware",
        switchyard: true,
        efficient_model: "antigravity/gemini-4-carbon",
        capable_model: "anthropic/claude-opus-5-5",
        sensitivity: "balanced",
    },
    PresetSpec {
        slug: "production-agents",
        label: "General purpose agents",
        cost_efficient: true,
        priority: "favor_cost",
        switchyard: false,
        efficient_model: "anthropic/claude-haiku-5-5",
        capable_model: "anthropic/claude-sonnet-5-5",
        sensitivity: "balanced",
    },
    PresetSpec {
        slug: "low-latency",
        label: "Low latency",
        cost_efficient: false,
        priority: "throughput_only",
        switchyard: false,
        efficient_model: "anthropic/claude-haiku-5-5",
        capable_model: "anthropic/claude-sonnet-5-5",
        sensitivity: "balanced",
    },
    PresetSpec {
        slug: "automations",
        label: "Automations",
        cost_efficient: true,
        priority: "cost_only",
        switchyard: false,
        efficient_model: "openai-codex/gpt-6-luna",
        capable_model: "openai-codex/gpt-6.1-sol",
        sensitivity: "frugal",
    },
    PresetSpec {
        slug: "knowledge-work",
        label: "Research & analysis",
        cost_efficient: true,
        priority: "favor_cost",
        switchyard: false,
        efficient_model: "antigravity/gemini-4-carbon",
        capable_model: "anthropic/claude-opus-5-5",
        sensitivity: "quality",
    },
];

pub const MODES: &[(&str, &str)] = &[
    ("auto", "Auto (reroute on 98%+ quota, errors & retries)"),
    (
        "on",
        "Active (steer proactively on 90%+ quota & Switchyard)",
    ),
    ("off", "Off (always keep pinned models)"),
];

pub const PRIORITIES: &[(&str, &str)] = &[
    ("quota_aware", "Quota-aware"),
    ("favor_cost", "Prefer cheaper"),
    ("cost_only", "Cheapest"),
    ("favor_throughput", "Prefer faster"),
    ("throughput_only", "Fastest"),
];

pub const SENSITIVITIES: &[(&str, &str)] = &[
    ("frugal", "Frugal (frontier only -> capable)"),
    ("balanced", "Balanced (strong/frontier -> capable)"),
    ("quality", "Quality (balanced+ -> capable)"),
];

#[derive(Debug, Clone, Copy)]
struct CatalogEntry {
    model: &'static str,
    tier: &'static str,
    pool: &'static str,
    cost: f64,
    thinking: &'static str,
}

/// Mirrors `CATALOG` in `prime-agent-runtime/src/rlm/model_router.py`: the preview must rank the
/// same candidates the router launches.
const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        model: "anthropic/claude-opus-5-5",
        tier: "frontier",
        pool: "claude",
        cost: 25.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "openai-codex/gpt-6.1-sol",
        tier: "frontier",
        pool: "codex",
        cost: 16.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "antigravity/gemini-4-neon",
        tier: "frontier",
        pool: "antigravity-gemini",
        cost: 15.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "anthropic/claude-sonnet-5-5",
        tier: "strong",
        pool: "claude",
        cost: 15.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "openai-codex/gpt-6.1-sol",
        tier: "strong",
        pool: "codex",
        cost: 16.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "antigravity/gemini-4-neon",
        tier: "strong",
        pool: "antigravity-gemini",
        cost: 15.0,
        thinking: "high",
    },
    CatalogEntry {
        model: "anthropic/claude-sonnet-5-5",
        tier: "balanced",
        pool: "claude",
        cost: 15.0,
        thinking: "medium",
    },
    CatalogEntry {
        model: "openai-codex/gpt-6-luna",
        tier: "balanced",
        pool: "codex",
        cost: 8.0,
        thinking: "medium",
    },
    CatalogEntry {
        model: "antigravity/gemini-4-carbon",
        tier: "balanced",
        pool: "antigravity-gemini",
        cost: 10.0,
        thinking: "medium",
    },
    CatalogEntry {
        model: "anthropic/claude-haiku-5-5",
        tier: "fast",
        pool: "claude",
        cost: 5.0,
        thinking: "low",
    },
    CatalogEntry {
        model: "openai-codex/gpt-6-luna",
        tier: "fast",
        pool: "codex",
        cost: 8.0,
        thinking: "low",
    },
    CatalogEntry {
        model: "antigravity/gemini-4-carbon",
        tier: "fast",
        pool: "antigravity-gemini",
        cost: 10.0,
        thinking: "low",
    },
];

const EFFICIENT_CHOICES: &[&str] = &[
    "antigravity/gemini-4-carbon",
    "openai-codex/gpt-6-luna",
    "anthropic/claude-haiku-5-5",
];

const CAPABLE_CHOICES: &[&str] = &[
    "antigravity/gemini-4-neon",
    "anthropic/claude-opus-5-5",
    "openai-codex/gpt-6.1-sol",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterProfileDraft {
    pub routing_mode: String,
    pub preset_slug: String,
    pub provider_priority: String,
    pub cost_efficient: bool,
    pub switchyard_enabled: bool,
    pub efficient_model: String,
    pub capable_model: String,
    pub sensitivity: String,
}

impl Default for RouterProfileDraft {
    fn default() -> Self {
        let base = PRESETS[0];
        Self {
            routing_mode: "auto".to_string(),
            preset_slug: base.slug.to_string(),
            // Matches `RoutingProfile()` default in `model_router.py` when no profile file exists.
            provider_priority: "quota_aware".to_string(),
            cost_efficient: base.cost_efficient,
            switchyard_enabled: base.switchyard,
            efficient_model: base.efficient_model.to_string(),
            capable_model: base.capable_model.to_string(),
            sensitivity: base.sensitivity.to_string(),
        }
    }
}

impl RouterProfileDraft {
    fn apply_preset(&mut self, spec: PresetSpec) {
        self.preset_slug = spec.slug.to_string();
        self.cost_efficient = spec.cost_efficient;
        self.provider_priority = spec.priority.to_string();
        self.switchyard_enabled = spec.switchyard;
        self.efficient_model = spec.efficient_model.to_string();
        self.capable_model = spec.capable_model.to_string();
        self.sensitivity = spec.sensitivity.to_string();
    }

    pub fn validate_switchyard(&self) -> Option<String> {
        if !self.switchyard_enabled {
            return None;
        }
        if self.efficient_model == self.capable_model {
            return Some("Choose different efficient and capable models.".to_string());
        }
        let low = CATALOG.iter().find(|c| c.model == self.efficient_model);
        let high = CATALOG.iter().find(|c| c.model == self.capable_model);
        if let (Some(low), Some(high)) = (low, high) {
            if high.cost < 2.0 * low.cost {
                return Some(
                    "Capable model must cost at least 2\u{d7} the efficient model on output tokens."
                        .to_string(),
                );
            }
        }
        None
    }

    pub fn to_json(&self) -> Value {
        let preset_label = PRESETS
            .iter()
            .find(|p| p.slug == self.preset_slug)
            .map_or("Coding agents", |p| p.label);
        json!({
            "name": preset_label,
            "preset_type": self.preset_slug,
            "routing_mode": self.routing_mode,
            "cost_efficient_routing_enabled": self.cost_efficient,
            "provider_routing_preference": self.provider_priority,
            "switchyard_routing_enabled": self.switchyard_enabled,
            "switchyard_settings": {
                "efficient_model": self.efficient_model,
                "capable_model": self.capable_model,
                "sensitivity_config_name": self.sensitivity,
            }
        })
    }

    pub fn from_json(value: &Value) -> Self {
        let mut draft = Self::default();
        let Some(obj) = value.as_object() else {
            return draft;
        };
        if let Some(slug) = obj
            .get("preset_type")
            .or_else(|| obj.get("slug"))
            .and_then(Value::as_str)
        {
            if let Some(spec) = PRESETS.iter().find(|p| p.slug == slug) {
                draft.apply_preset(*spec);
            }
        }
        if let Some(mode) = obj.get("routing_mode").and_then(Value::as_str) {
            if MODES.iter().any(|(k, _)| *k == mode) {
                draft.routing_mode = mode.to_string();
            }
        }
        if let Some(prio) = obj
            .get("provider_routing_preference")
            .or_else(|| obj.get("provider_priority"))
            .and_then(Value::as_str)
        {
            if PRIORITIES.iter().any(|(k, _)| *k == prio) {
                draft.provider_priority = prio.to_string();
            }
        }
        if let Some(cost_eff) = obj
            .get("cost_efficient_routing_enabled")
            .or_else(|| obj.get("cost_efficient"))
            .and_then(Value::as_bool)
        {
            draft.cost_efficient = cost_eff;
        }
        if let Some(sw) = obj
            .get("switchyard_routing_enabled")
            .and_then(Value::as_bool)
        {
            draft.switchyard_enabled = sw;
        }
        if let Some(sw_obj) = obj.get("switchyard_settings").and_then(Value::as_object) {
            if let Some(eff) = sw_obj.get("efficient_model").and_then(Value::as_str) {
                if !eff.is_empty() {
                    draft.efficient_model = eff.to_string();
                }
            }
            if let Some(cap) = sw_obj.get("capable_model").and_then(Value::as_str) {
                if !cap.is_empty() {
                    draft.capable_model = cap.to_string();
                }
            }
            if let Some(sens) = sw_obj
                .get("sensitivity_config_name")
                .or_else(|| sw_obj.get("sensitivity"))
                .and_then(Value::as_str)
            {
                if SENSITIVITIES.iter().any(|(k, _)| *k == sens) {
                    draft.sensitivity = sens.to_string();
                }
            }
        }
        draft.drop_unknown_models();
        draft
    }

    /// Mirrors `load_routing_profile`: a saved model that left the catalog takes its preset's
    /// default, and Switchyard stays on only while the resulting pair is valid. The file is
    /// rewritten only on the next save.
    fn drop_unknown_models(&mut self) {
        let spec = PRESETS
            .iter()
            .find(|p| p.slug == self.preset_slug)
            .copied()
            .unwrap_or(PRESETS[0]);
        let known = |model: &str| CATALOG.iter().any(|c| c.model == model);
        if !known(&self.efficient_model) {
            self.efficient_model = spec.efficient_model.to_string();
        }
        if !known(&self.capable_model) {
            self.capable_model = spec.capable_model.to_string();
        }
        if self.validate_switchyard().is_some() {
            self.switchyard_enabled = false;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolSnapshot {
    pub pool: String,
    pub used_percent: f64,
    pub circuit_open: bool,
    pub failure_ewma: f64,
    pub latency_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouterViewAction {
    None,
    Refresh,
    Saved,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouterView {
    home_dir: PathBuf,
    saved: RouterProfileDraft,
    draft: RouterProfileDraft,
    selected: usize,
    pools: Vec<PoolSnapshot>,
    ramp_gateway: Option<String>,
    /// The mode `PA_MODEL_ROUTER` forces over the saved profile, if set.
    env_mode: Option<&'static str>,
    refreshing: bool,
    notice: Option<String>,
    error: Option<String>,
}

const ROW_COUNT: usize = 8;

impl RouterView {
    #[must_use]
    pub fn open(report: Option<&UsageReport>, refreshing: bool) -> Self {
        Self::open_in(default_harness_dir(), report, refreshing)
    }

    #[must_use]
    pub fn open_in(home_dir: PathBuf, report: Option<&UsageReport>, refreshing: bool) -> Self {
        let saved = load_profile(&home_dir.join(PROFILE_FILENAME));
        let mut view = Self {
            saved: saved.clone(),
            draft: saved,
            selected: 0,
            pools: Vec::new(),
            ramp_gateway: detect_ramp_gateway(),
            env_mode: env_router_mode(std::env::var("PA_MODEL_ROUTER").ok().as_deref()),
            refreshing,
            notice: None,
            error: None,
            home_dir,
        };
        view.reload_telemetry_inner(report);
        view
    }

    pub fn set_refreshing(&mut self) {
        self.refreshing = true;
    }

    pub fn reload_telemetry(&mut self, report: Option<&UsageReport>) {
        self.refreshing = false;
        if self.notice.as_deref() == Some("Refreshing quotas\u{2026}") {
            self.notice = None;
        }
        self.reload_telemetry_inner(report);
    }

    fn reload_telemetry_inner(&mut self, report: Option<&UsageReport>) {
        let providers = match report {
            Some(UsageReport::Loaded(list)) => Some(list.clone()),
            _ => load_cached_providers(&self.home_dir.join(QUOTA_CACHE_FILENAME)),
        };
        let health = load_health_map(&self.home_dir.join(HEALTH_FILENAME));
        self.pools = build_pool_snapshots(providers.as_deref(), &health);
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.draft != self.saved
    }

    pub fn handle_key(&mut self, key: &str, kb: &KeybindingsManager) -> RouterViewAction {
        if key == "ctrl+c" || key == "q" || kb.matches(key, "tui.select.cancel") {
            return RouterViewAction::Close;
        }
        if key == "r" {
            self.notice = Some("Refreshing quotas\u{2026}".to_string());
            self.refreshing = true;
            return RouterViewAction::Refresh;
        }
        if key == "s" {
            return self.save();
        }
        if key == "d" {
            self.draft = self.saved.clone();
            self.error = None;
            self.notice = Some("Discarded unsaved changes.".to_string());
            return RouterViewAction::None;
        }
        if key == "k" || kb.matches(key, "tui.select.up") {
            self.selected = self.selected.saturating_sub(1);
            return RouterViewAction::None;
        }
        if key == "j" || kb.matches(key, "tui.select.down") {
            self.selected = (self.selected + 1).min(ROW_COUNT - 1);
            return RouterViewAction::None;
        }
        if key == "left" || key == "h" || key == "backspace" {
            self.step_selected(-1);
            return RouterViewAction::None;
        }
        if key == "right"
            || key == "l"
            || key == "space"
            || key == "enter"
            || kb.matches(key, "tui.select.confirm")
        {
            self.step_selected(1);
            return RouterViewAction::None;
        }
        RouterViewAction::None
    }

    fn step_selected(&mut self, delta: isize) {
        self.notice = None;
        self.error = None;
        match self.selected {
            0 => {
                let keys: Vec<&str> = MODES.iter().map(|(k, _)| *k).collect();
                self.draft.routing_mode = cycle_str(&keys, &self.draft.routing_mode, delta);
            }
            1 => {
                let idx = PRESETS
                    .iter()
                    .position(|p| p.slug == self.draft.preset_slug)
                    .unwrap_or(0);
                let next = (idx as isize + delta).rem_euclid(PRESETS.len() as isize) as usize;
                self.draft.apply_preset(PRESETS[next]);
            }
            2 => {
                let keys: Vec<&str> = PRIORITIES.iter().map(|(k, _)| *k).collect();
                self.draft.provider_priority =
                    cycle_str(&keys, &self.draft.provider_priority, delta);
            }
            3 => {
                self.draft.cost_efficient = !self.draft.cost_efficient;
            }
            4 => {
                self.draft.switchyard_enabled = !self.draft.switchyard_enabled;
            }
            5 => {
                self.draft.efficient_model =
                    cycle_str(EFFICIENT_CHOICES, &self.draft.efficient_model, delta);
            }
            6 => {
                self.draft.capable_model =
                    cycle_str(CAPABLE_CHOICES, &self.draft.capable_model, delta);
            }
            7 => {
                let keys: Vec<&str> = SENSITIVITIES.iter().map(|(k, _)| *k).collect();
                self.draft.sensitivity = cycle_str(&keys, &self.draft.sensitivity, delta);
            }
            _ => {}
        }
        if let Some(err) = self.draft.validate_switchyard() {
            self.error = Some(err);
        }
    }

    fn save(&mut self) -> RouterViewAction {
        if let Some(err) = self.draft.validate_switchyard() {
            self.error = Some(err);
            return RouterViewAction::None;
        }
        let path = self.home_dir.join(PROFILE_FILENAME);
        if let Some(parent) = path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                self.error = Some(format!("Could not create router directory: {err}"));
                return RouterViewAction::None;
            }
        }
        let payload = match serde_json::to_string_pretty(&self.draft.to_json()) {
            Ok(text) => format!("{text}\n"),
            Err(err) => {
                self.error = Some(format!("Could not encode profile: {err}"));
                return RouterViewAction::None;
            }
        };
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if let Err(err) = std::fs::write(&tmp, payload).and_then(|()| std::fs::rename(&tmp, &path))
        {
            self.error = Some(format!("Could not save router profile: {err}"));
            return RouterViewAction::None;
        }
        self.saved = self.draft.clone();
        self.error = None;
        self.notice = Some(format!("Saved to {}", path.display()));
        RouterViewAction::Saved
    }

    pub fn render(
        &mut self,
        theme: &Theme,
        width: usize,
        kb: &KeybindingsManager,
        viewport_rows: usize,
    ) -> Vec<Line> {
        let width = width.max(1);
        let viewport_rows = viewport_rows.max(1);
        let mut lines: Vec<Line> = Vec::with_capacity(viewport_rows);
        lines.push(Vec::new());

        // Title bar
        let status = if self.refreshing {
            "refreshing\u{2026}".to_string()
        } else if self.is_dirty() {
            "unsaved changes (press s to save)".to_string()
        } else if let Some(gw) = &self.ramp_gateway {
            format!("Gateway: {gw}")
        } else {
            "saved".to_string()
        };
        let mut title: Line = vec![
            Span::raw("  "),
            theme.bold(theme.fg_span(ThemeColor::Text, "Router")),
        ];
        let left_w: usize = title.iter().map(|s| str_width(&s.content)).sum();
        let status_w = str_width(&status);
        let gap = if left_w + 2 + status_w + 2 <= width {
            width - left_w - status_w - 2
        } else {
            2
        };
        title.push(Span::raw(" ".repeat(gap)));
        title.push(theme.fg_span(
            if self.is_dirty() {
                ThemeColor::Warning
            } else {
                ThemeColor::Muted
            },
            status,
        ));
        lines.push(truncate_line(&title, width, "\u{2026}"));

        let rule_w = width.saturating_sub(4).max(1);
        lines.push(vec![
            Span::raw(if width >= 4 { "  " } else { "" }),
            theme.fg_span(ThemeColor::BorderMuted, "\u{2500}".repeat(rule_w)),
        ]);
        lines.push(Vec::new());

        // Summary strip
        lines.push(self.render_summary_strip(theme, width));
        lines.push(Vec::new());

        // Section 1: Routing Strategy controls
        lines.push(vec![
            Span::raw("  "),
            theme.bold(theme.fg_span(ThemeColor::Accent, "Routing Strategy")),
        ]);
        let controls: [(&str, String); ROW_COUNT] = [
            ("Router mode", self.mode_label()),
            (
                "Workload preset",
                PRESETS
                    .iter()
                    .find(|p| p.slug == self.draft.preset_slug)
                    .map_or(self.draft.preset_slug.as_str(), |p| p.label)
                    .to_string(),
            ),
            (
                "Provider priority",
                lookup_label(PRIORITIES, &self.draft.provider_priority),
            ),
            (
                "Cost-efficient",
                if self.draft.cost_efficient {
                    "Enabled".to_string()
                } else {
                    "Disabled".to_string()
                },
            ),
            (
                "Switchyard 2-tier",
                if self.draft.switchyard_enabled {
                    "Enabled".to_string()
                } else {
                    "Disabled".to_string()
                },
            ),
            ("  Efficient model", self.draft.efficient_model.clone()),
            ("  Capable model", self.draft.capable_model.clone()),
            (
                "  Sensitivity",
                lookup_label(SENSITIVITIES, &self.draft.sensitivity),
            ),
        ];
        for (idx, (label, val)) in controls.iter().enumerate() {
            let selected = idx == self.selected;
            let dimmed = idx >= 5 && !self.draft.switchyard_enabled;
            let prefix = if selected { "  \u{25b8} " } else { "    " };
            let label_pad = 22usize.saturating_sub(str_width(label));
            let row = if selected {
                let sel = theme.soft_selection_style();
                let accent = sel
                    .patch(theme.fg_style(ThemeColor::Accent))
                    .add_modifier(Modifier::BOLD);
                let text = sel
                    .patch(theme.fg_style(ThemeColor::Text))
                    .add_modifier(Modifier::BOLD);
                let muted = sel.patch(theme.fg_style(ThemeColor::Muted));
                vec![
                    Span::styled(prefix, accent),
                    Span::styled(format!("{label}{}", " ".repeat(label_pad)), text),
                    Span::styled("  \u{25c2} ", muted),
                    Span::styled(val.clone(), text),
                    Span::styled(" \u{25b8}", muted),
                ]
            } else {
                let label_color = if dimmed {
                    ThemeColor::Dim
                } else {
                    ThemeColor::Muted
                };
                let val_color = if dimmed {
                    ThemeColor::Dim
                } else {
                    ThemeColor::Text
                };
                vec![
                    Span::raw(prefix),
                    theme.fg_span(label_color, format!("{label}{}", " ".repeat(label_pad))),
                    Span::raw("    "),
                    theme.fg_span(val_color, val.clone()),
                ]
            };
            lines.push(truncate_line(&row, width, "\u{2026}"));
        }

        if let Some(err) = &self.error {
            lines.push(vec![
                Span::raw("    "),
                theme.fg_span(ThemeColor::Error, err.clone()),
            ]);
        } else if let Some(note) = &self.notice {
            lines.push(vec![
                Span::raw("    "),
                theme.fg_span(ThemeColor::Success, note.clone()),
            ]);
        }

        // Section 2: Live Tier Preview
        lines.push(Vec::new());
        lines.push(vec![
            Span::raw("  "),
            theme.bold(theme.fg_span(ThemeColor::Accent, "Live Tier Preview")),
        ]);
        for tier in ["fast", "balanced", "strong", "frontier"] {
            let (model, thinking, note) = self.preview_tier(tier);
            let mut row = vec![
                Span::raw("    "),
                theme.fg_span(ThemeColor::Muted, format!("{tier:<10}")),
                Span::raw("  "),
                theme.fg_span(
                    if model == "none healthy" {
                        ThemeColor::Error
                    } else {
                        ThemeColor::Text
                    },
                    model,
                ),
            ];
            if !thinking.is_empty() {
                row.push(Span::raw("  "));
                row.push(theme.fg_span(ThemeColor::Dim, thinking));
            }
            if !note.is_empty() {
                row.push(Span::raw("  "));
                row.push(theme.fg_span(ThemeColor::Dim, note));
            }
            lines.push(truncate_line(&row, width, "\u{2026}"));
        }

        // Section 3: Live Pool Headroom
        if !self.pools.is_empty() {
            lines.push(Vec::new());
            lines.push(vec![
                Span::raw("  "),
                theme.bold(theme.fg_span(ThemeColor::Accent, "Pool Headroom")),
            ]);
            let bar_w = if width >= 70 { 18 } else { 12 };
            for pool in &self.pools {
                let (filled, empty) = bar_cells_width(pool.used_percent, bar_w);
                let color = if pool.circuit_open {
                    ThemeColor::Error
                } else {
                    bar_color(pool.used_percent)
                };
                let label = truncate_to_width(&pool.pool, 22, "\u{2026}");
                let pad = 22usize.saturating_sub(str_width(&label));
                let mut row = vec![
                    Span::raw("    "),
                    theme.fg_span(color, "\u{25cf}"),
                    Span::raw(" "),
                    theme.fg_span(ThemeColor::Muted, format!("{label}{}", " ".repeat(pad))),
                    Span::raw("  "),
                    theme.fg_span(color, filled),
                    theme.fg_span(ThemeColor::BorderMuted, empty),
                    Span::raw("  "),
                    theme.fg_span(
                        if pool.used_percent >= 85.0 {
                            ThemeColor::Error
                        } else {
                            ThemeColor::Text
                        },
                        format!("{:>3.0}%", pool.used_percent.clamp(0.0, 999.0)),
                    ),
                ];
                if pool.circuit_open {
                    row.push(Span::raw("  "));
                    row.push(theme.fg_span(ThemeColor::Error, "circuit open"));
                }
                lines.push(truncate_line(&row, width, "\u{2026}"));
            }
        }

        let footer_rows = 2;
        if lines.len() + footer_rows > viewport_rows {
            lines.truncate(viewport_rows.saturating_sub(footer_rows));
        }
        while lines.len() + footer_rows < viewport_rows {
            lines.push(Vec::new());
        }
        let close = kb.first_key("tui.select.cancel").map_or_else(
            || "Esc".to_string(),
            |key| crate::keybindings::format_key_text(&key),
        );
        lines.push(hint_row(
            theme,
            width,
            &format!(
                "\u{2191}\u{2193} select \u{b7} \u{2190}\u{2192}/Enter change \u{b7} s save \u{b7} d discard \u{b7} r refresh \u{b7} {close} close"
            ),
        ));
        lines.push(Vec::new());
        lines.truncate(viewport_rows);
        lines
    }

    /// The mode the router runs with: `PA_MODEL_ROUTER` wins over the saved profile.
    fn effective_mode(&self) -> &str {
        self.env_mode.unwrap_or(self.draft.routing_mode.as_str())
    }

    fn mode_label(&self) -> String {
        match self.env_mode {
            Some(env) if env != self.draft.routing_mode => format!(
                "{} (PA_MODEL_ROUTER override; saved: {})",
                lookup_label(MODES, env),
                self.draft.routing_mode
            ),
            Some(env) => format!("{} (PA_MODEL_ROUTER)", lookup_label(MODES, env)),
            None => lookup_label(MODES, &self.draft.routing_mode),
        }
    }

    fn render_summary_strip(&self, theme: &Theme, width: usize) -> Line {
        let muted = theme.fg_style(ThemeColor::Muted);
        let value = theme
            .fg_style(ThemeColor::Text)
            .add_modifier(Modifier::BOLD);
        let dim = theme.fg_style(ThemeColor::Dim);
        let mode_short = match self.effective_mode() {
            "on" => "Active",
            "off" => "Off",
            _ => "Auto",
        };
        let prio_short = lookup_label(PRIORITIES, &self.draft.provider_priority);
        let sw_short = if self.draft.switchyard_enabled {
            format!("On ({})", self.draft.sensitivity)
        } else {
            "Off".to_string()
        };
        let spans = vec![
            Span::raw("  "),
            Span::styled("Mode ", muted),
            Span::styled(mode_short, value),
            Span::styled("   \u{b7}   ", dim),
            Span::styled("Priority ", muted),
            Span::styled(prio_short, value),
            Span::styled("   \u{b7}   ", dim),
            Span::styled("Switchyard ", muted),
            Span::styled(sw_short, value),
        ];
        truncate_line(&spans, width, "\u{2026}")
    }

    fn pool_ok(&self, pool: &str, tier: &str) -> (bool, f64, f64, f64) {
        let limit = if matches!(tier, "strong" | "frontier") {
            HARD_THRESHOLD
        } else {
            SOFT_THRESHOLD
        };
        match self.pools.iter().find(|p| p.pool == pool) {
            Some(p) => (
                !p.circuit_open && p.used_percent < limit,
                p.used_percent,
                p.failure_ewma,
                p.latency_ms,
            ),
            None => (true, 0.0, 0.0, 0.0),
        }
    }

    fn preview_tier(&self, tier: &str) -> (String, String, String) {
        if self.effective_mode() == "off" {
            return (
                "pinned model".to_string(),
                String::new(),
                "router off".to_string(),
            );
        }
        let thinking = match tier {
            "fast" => "low",
            "balanced" => "medium",
            _ => "high",
        };
        if self.draft.switchyard_enabled && self.draft.validate_switchyard().is_none() {
            let use_capable = match self.draft.sensitivity.as_str() {
                "frugal" => tier == "frontier",
                "quality" => tier != "fast",
                _ => matches!(tier, "strong" | "frontier"),
            };
            let target = if use_capable {
                &self.draft.capable_model
            } else {
                &self.draft.efficient_model
            };
            if let Some(entry) = CATALOG.iter().find(|c| c.model == target) {
                let (ok, _, _, _) = self.pool_ok(entry.pool, tier);
                if ok {
                    let tag = if use_capable {
                        "switchyard capable"
                    } else {
                        "switchyard efficient"
                    };
                    return (
                        entry.model.to_string(),
                        thinking.to_string(),
                        tag.to_string(),
                    );
                }
            }
        }
        const TIER_ORDER: [&str; 4] = ["fast", "balanced", "strong", "frontier"];
        let start_idx = TIER_ORDER.iter().position(|&t| t == tier).unwrap_or(1);
        for &candidate_tier in &TIER_ORDER[start_idx..] {
            let mut viable: Vec<(CatalogEntry, f64, f64, f64)> = CATALOG
                .iter()
                .filter(|c| c.tier == candidate_tier)
                .filter_map(|&c| {
                    let (ok, pressure, failure, latency) = self.pool_ok(c.pool, candidate_tier);
                    ok.then_some((c, pressure, failure, latency))
                })
                .collect();
            if viable.is_empty() {
                continue;
            }
            viable.sort_by(|(a, ap, af, al), (b, bp, bf, bl)| {
                match self.draft.provider_priority.as_str() {
                    "throughput_only" => al
                        .total_cmp(bl)
                        .then_with(|| af.total_cmp(bf))
                        .then_with(|| ap.total_cmp(bp))
                        .then_with(|| a.cost.total_cmp(&b.cost))
                        .then_with(|| a.model.cmp(b.model)),
                    "favor_throughput" => al
                        .total_cmp(bl)
                        .then_with(|| af.total_cmp(bf))
                        .then_with(|| a.cost.total_cmp(&b.cost))
                        .then_with(|| ap.total_cmp(bp))
                        .then_with(|| a.model.cmp(b.model)),
                    "cost_only" | "favor_cost" => a
                        .cost
                        .total_cmp(&b.cost)
                        .then_with(|| af.total_cmp(bf))
                        .then_with(|| al.total_cmp(bl))
                        .then_with(|| a.model.cmp(b.model)),
                    _ => {
                        // quota_aware (default): 25% pressure band, then cost, failure, latency.
                        ((ap / 25.0) as u32)
                            .cmp(&((bp / 25.0) as u32))
                            .then_with(|| a.cost.total_cmp(&b.cost))
                            .then_with(|| af.total_cmp(bf))
                            .then_with(|| al.total_cmp(bl))
                            .then_with(|| a.model.cmp(b.model))
                    }
                }
            });
            let (best, pressure, _, _) = viable[0];
            let note = if candidate_tier != tier {
                if pressure > 0.0 {
                    format!("{} {:.0}% ({candidate_tier})", best.pool, pressure)
                } else {
                    format!("{} ({candidate_tier})", best.pool)
                }
            } else if pressure > 0.0 {
                format!("{} {:.0}%", best.pool, pressure)
            } else {
                best.pool.to_string()
            };
            return (best.model.to_string(), best.thinking.to_string(), note);
        }
        (
            "none healthy".to_string(),
            String::new(),
            "all pools full".to_string(),
        )
    }
}

fn cycle_str(choices: &[&str], current: &str, delta: isize) -> String {
    let idx = choices.iter().position(|c| *c == current).unwrap_or(0);
    let next = (idx as isize + delta).rem_euclid(choices.len() as isize) as usize;
    choices[next].to_string()
}

fn lookup_label(pairs: &[(&str, &str)], key: &str) -> String {
    pairs
        .iter()
        .find(|(k, _)| *k == key)
        .map_or_else(|| key.to_string(), |(_, label)| (*label).to_string())
}

/// `PA_MODEL_ROUTER` parsed as `router_mode()` in `model_router.py` reads it; an unset or
/// unrecognized value leaves the saved profile in charge.
fn env_router_mode(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "0" | "false" | "off" | "no" => Some("off"),
        "1" | "true" | "on" | "yes" => Some("on"),
        "auto" => Some("auto"),
        _ => None,
    }
}

/// `router-quota-cache.json` in the router home (`PA_ROUTER_HOME`, else `~/.prime/harness`).
pub(crate) fn quota_cache_path() -> PathBuf {
    default_harness_dir().join(QUOTA_CACHE_FILENAME)
}

fn default_harness_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PA_ROUTER_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".prime/harness")
}

fn load_profile(path: &Path) -> RouterProfileDraft {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|val| RouterProfileDraft::from_json(&val))
        .unwrap_or_default()
}

fn load_cached_providers(path: &Path) -> Option<Vec<ProviderUsage>> {
    let text = std::fs::read_to_string(path).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    let raw = doc.get("raw")?.as_str()?;
    parse_usage(raw).ok()
}

fn load_health_map(path: &Path) -> HashMap<String, (bool, f64, f64)> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let Some(pools) = doc.get("pools").and_then(Value::as_object) else {
        return out;
    };
    for (pool, entry) in pools {
        if !POOLS.contains(&pool.as_str()) {
            continue;
        }
        let open_until = entry
            .get("open_until")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let failure = entry
            .get("failure_ewma")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let latency = entry
            .get("latency_ewma_ms")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        out.insert(pool.clone(), (now < open_until, failure, latency));
    }
    out
}

/// Mirrors `POOLS` in `model_router.py`; health rows of any other pool are ignored.
const POOLS: &[&str] = &[
    "claude",
    "codex",
    "antigravity-gemini",
    "antigravity-claude-gpt",
];

fn provider_pools(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" => &POOLS[0..1],
        "codex" => &POOLS[1..2],
        "antigravity" => &POOLS[2..4],
        _ => &[],
    }
}

fn build_pool_snapshots(
    providers: Option<&[ProviderUsage]>,
    health: &HashMap<String, (bool, f64, f64)>,
) -> Vec<PoolSnapshot> {
    let mut map: HashMap<String, f64> = HashMap::new();
    if let Some(list) = providers {
        for p in list {
            // `_canonical_provider` in `model_router.py`.
            let name = match p.provider.to_ascii_lowercase().as_str() {
                "claude" | "anthropic" | "claude-cli" => "claude",
                "codex" | "openai-codex" => "codex",
                "antigravity" | "agy" => "antigravity",
                _ => continue,
            };
            // A provider that reported only an error counts as full, as `PoolQuota.used_percent`.
            if p.error.is_some() && p.windows.is_empty() {
                for pool in provider_pools(name) {
                    map.entry((*pool).to_string()).or_insert(100.0);
                }
                continue;
            }
            match name {
                "claude" | "codex" => {
                    if let Some(max_pct) = p.windows.iter().map(|w| w.used_percent).reduce(f64::max)
                    {
                        map.insert(name.to_string(), max_pct);
                    }
                }
                "antigravity" => {
                    let mut gem = 0.0_f64;
                    let mut cg = 0.0_f64;
                    let mut shared = 0.0_f64;
                    let mut has_gem = false;
                    let mut has_cg = false;
                    let mut has_shared = false;
                    for w in &p.windows {
                        let lower = w.label.to_ascii_lowercase();
                        if lower.contains("gemini") {
                            gem = gem.max(w.used_percent);
                            has_gem = true;
                        } else if lower.contains("claude")
                            || lower.contains("gpt")
                            || lower.contains("opus")
                            || lower.contains("sonnet")
                        {
                            cg = cg.max(w.used_percent);
                            has_cg = true;
                        } else {
                            shared = shared.max(w.used_percent);
                            has_shared = true;
                        }
                    }
                    if has_shared {
                        if !has_gem {
                            gem = shared;
                            has_gem = true;
                        }
                        if !has_cg {
                            cg = shared;
                            has_cg = true;
                        }
                    }
                    if has_gem {
                        map.insert("antigravity-gemini".to_string(), gem);
                    }
                    if has_cg {
                        map.insert("antigravity-claude-gpt".to_string(), cg);
                    }
                }
                _ => {}
            }
        }
    }
    POOLS
        .iter()
        .filter_map(|&pool| {
            let used = map.get(pool).copied()?;
            let (open, failure, latency) = health.get(pool).copied().unwrap_or((false, 0.0, 0.0));
            Some(PoolSnapshot {
                pool: pool.to_string(),
                used_percent: used,
                circuit_open: open,
                failure_ewma: failure,
                latency_ms: latency,
            })
        })
        .collect()
}

fn detect_ramp_gateway() -> Option<String> {
    if let (Ok(url), Ok(key)) = (
        std::env::var("ROUTER_BASE_URL"),
        std::env::var("ROUTER_API_KEY"),
    ) {
        if !url.trim().is_empty() && !key.trim().is_empty() {
            return Some("env".to_string());
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let mut found = Vec::new();
    if home.join(".claude/ramp-router-state.json").is_file() {
        found.push("claude-code");
    }
    if home.join(".gemini/config/ramp-router-state.json").is_file() {
        found.push("antigravity");
    }
    (!found.is_empty()).then(|| found.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ColorMode;

    fn theme() -> Theme {
        Theme::builtin("prime", ColorMode::TrueColor)
    }

    fn kb() -> KeybindingsManager {
        KeybindingsManager::new()
    }

    fn text(line: &Line) -> String {
        line.iter().map(|s| s.content.as_str()).collect()
    }

    #[test]
    fn cycles_presets_saves_and_reloads_ramp_v2_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = RouterView::open_in(dir.path().to_path_buf(), None, false);
        assert!(!view.is_dirty());
        // Row 0 -> Mode: auto -> on
        assert_eq!(view.handle_key("right", &kb()), RouterViewAction::None);
        assert_eq!(view.draft.routing_mode, "on");
        assert!(view.is_dirty());
        // Row 1 -> Workload preset: coding-agents -> coding-agents-experimental (Switchyard on)
        view.handle_key("down", &kb());
        view.handle_key("right", &kb());
        assert_eq!(view.draft.preset_slug, "coding-agents-experimental");
        assert!(view.draft.switchyard_enabled);
        // Save and verify persistence
        assert_eq!(view.handle_key("s", &kb()), RouterViewAction::Saved);
        assert!(!view.is_dirty());
        let reloaded = RouterView::open_in(dir.path().to_path_buf(), None, false);
        assert_eq!(reloaded.draft.routing_mode, "on");
        assert_eq!(reloaded.draft.preset_slug, "coding-agents-experimental");
        assert!(reloaded.draft.switchyard_enabled);
    }

    #[test]
    fn renders_live_tier_preview_and_pool_headroom_within_width() {
        let dir = tempfile::tempdir().unwrap();
        let providers = parse_usage(
            r#"[
              {"provider":"claude","usage":{"primary":{"usedPercent":100,"windowMinutes":300}}},
              {"provider":"antigravity","usage":{"extraRateWindows":[
                {"title":"Gemini 5-hour","window":{"usedPercent":40,"windowMinutes":300}},
                {"title":"Claude/GPT 5-hour","window":{"usedPercent":100,"windowMinutes":300}}
              ]}}
            ]"#,
        )
        .unwrap();
        let report = UsageReport::Loaded(providers);
        let mut view = RouterView::open_in(dir.path().to_path_buf(), Some(&report), false);
        let rows: Vec<String> = view
            .render(&theme(), 90, &kb(), 36)
            .iter()
            .map(text)
            .collect();
        assert!(rows.iter().any(|r| r.contains("Router")));
        assert!(!rows.iter().any(|r| r.contains("Ramp")));
        assert!(rows.iter().any(|r| r.contains("Routing Strategy")));
        assert!(rows.iter().any(|r| r.contains("Live Tier Preview")));
        assert!(rows.iter().any(|r| r.contains("antigravity-gemini")));
        assert!(rows.iter().any(|r| r.contains("antigravity/gemini-4-carbon")));
        for row in &rows {
            assert!(str_width(row) <= 90, "{row:?}");
        }
    }

    #[test]
    fn env_override_names_the_effective_mode() {
        assert_eq!(env_router_mode(None), None);
        assert_eq!(env_router_mode(Some("")), None);
        assert_eq!(env_router_mode(Some(" TRUE ")), Some("on"));
        assert_eq!(env_router_mode(Some("no")), Some("off"));
        assert_eq!(env_router_mode(Some("auto")), Some("auto"));

        let dir = tempfile::tempdir().unwrap();
        let mut view = RouterView::open_in(dir.path().to_path_buf(), None, false);
        view.env_mode = Some("off");
        let rows: Vec<String> = view
            .render(&theme(), 160, &kb(), 36)
            .iter()
            .map(text)
            .collect();
        assert!(rows.iter().any(|r| r.contains("Mode Off")), "{rows:#?}");
        assert!(
            rows.iter()
                .any(|r| r.contains("(PA_MODEL_ROUTER override; saved: auto)")),
            "{rows:#?}"
        );
    }

    #[test]
    fn catalog_lists_the_python_router_rows() {
        let has =
            |model: &str, tier: &str| CATALOG.iter().any(|c| c.model == model && c.tier == tier);
        assert!(has("openai-codex/gpt-6-luna", "balanced"));
        assert!(has("antigravity/gemini-4-neon", "strong"));
        assert!(CATALOG.iter().all(|c| !c.model.contains("gpt-5.5")));
        assert!(CAPABLE_CHOICES.iter().all(|m| !m.contains("gpt-5.5")));
        assert_eq!(PRESETS[0].slug, "coding-agents");
        assert_eq!(PRESETS[0].priority, "favor_cost");
    }

    #[test]
    fn switchyard_rejects_same_model_pair() {
        let draft = RouterProfileDraft {
            switchyard_enabled: true,
            efficient_model: "antigravity/gemini-4-neon".to_string(),
            capable_model: "antigravity/gemini-4-neon".to_string(),
            ..RouterProfileDraft::default()
        };
        assert!(draft.validate_switchyard().is_some());
    }

    #[test]
    fn left_key_cycles_option_back_without_closing_router_modal() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = RouterView::open_in(dir.path().to_path_buf(), None, false);
        assert_eq!(view.draft.routing_mode, "auto");
        // Pressing Left (←) must cycle backward within the selected option,
        // NOT trigger app.modal.back and exit /router.
        let action = view.handle_key("left", &kb());
        assert_eq!(action, RouterViewAction::None);
        assert_eq!(view.draft.routing_mode, "off");
        let action = view.handle_key("backspace", &kb());
        assert_eq!(action, RouterViewAction::None);
        assert_eq!(view.draft.routing_mode, "on");
        // Esc still closes /router.
        assert_eq!(view.handle_key("escape", &kb()), RouterViewAction::Close);
    }

    #[test]
    fn preview_tier_never_uses_xhigh() {
        let dir = tempfile::tempdir().unwrap();
        let view = RouterView::open_in(dir.path().to_path_buf(), None, false);
        for tier in ["fast", "balanced", "strong", "frontier"] {
            let (_, thinking, _) = view.preview_tier(tier);
            assert_ne!(thinking, "xhigh", "tier {tier} must never use xhigh");
        }
        assert!(CATALOG.iter().all(|c| c.thinking != "xhigh"));
    }

    #[test]
    fn unknown_saved_model_takes_the_preset_default_without_rewriting_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROFILE_FILENAME);
        let stale = r#"{"name":"Coding agents","preset_type":"coding-agents","routing_mode":"auto",
            "switchyard_routing_enabled":true,
            "switchyard_settings":{"efficient_model":"cursor/composer-2.5-fast",
              "capable_model":"antigravity/gemini-4-neon","sensitivity_config_name":"balanced"}}"#;
        std::fs::write(&path, stale).unwrap();
        let mut view = RouterView::open_in(dir.path().to_path_buf(), None, false);
        assert_eq!(view.draft.efficient_model, "antigravity/gemini-4-carbon");
        assert_eq!(view.draft.capable_model, "antigravity/gemini-4-neon");
        // carbon -> neon fails the 2x cost gate, so Switchyard stays off.
        assert!(!view.draft.switchyard_enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);
        assert_eq!(view.handle_key("s", &kb()), RouterViewAction::Saved);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["switchyard_settings"]["efficient_model"],
            "antigravity/gemini-4-carbon"
        );
    }

    #[test]
    fn presets_name_catalog_models() {
        for spec in PRESETS {
            assert!(
                CATALOG.iter().any(|c| c.model == spec.efficient_model),
                "{}",
                spec.slug
            );
            assert!(
                CATALOG.iter().any(|c| c.model == spec.capable_model),
                "{}",
                spec.slug
            );
        }
    }

    #[test]
    fn pool_headroom_ignores_removed_pools_and_matches_the_python_binding_rule() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(HEALTH_FILENAME),
            r#"{"pools":{"cursor-third-party":{"open_until":9999999999,"failure_ewma":1.0},
                "codex":{"open_until":9999999999,"failure_ewma":0.5}}}"#,
        )
        .unwrap();
        let providers = parse_usage(
            r#"[
              {"provider":"codex","usage":null,"error":{"message":"not logged in"}},
              {"provider":"cursor","usage":{"tertiary":{"usedPercent":100,"windowMinutes":43200}}},
              {"provider":"antigravity","rateWindowLabels":{"primary":"Gemini Models","secondary":"Claude and GPT"},
               "usage":{"primary":{"usedPercent":99.5,"windowMinutes":10080},
                        "secondary":{"usedPercent":3,"windowMinutes":300}}}
            ]"#,
        )
        .unwrap();
        let report = UsageReport::Loaded(providers);
        let view = RouterView::open_in(dir.path().to_path_buf(), Some(&report), false);
        let pools: Vec<(&str, f64, bool)> = view
            .pools
            .iter()
            .map(|p| (p.pool.as_str(), p.used_percent, p.circuit_open))
            .collect();
        assert_eq!(
            pools,
            [
                ("codex", 100.0, true),
                ("antigravity-gemini", 99.5, false),
                ("antigravity-claude-gpt", 3.0, false),
            ]
        );
    }
}
