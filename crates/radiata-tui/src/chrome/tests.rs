/// Separators stay inert, and a truncated row keeps no region for dropped groups.
#[test]
fn the_dock_segments_cover_each_groups_own_cells() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        subagents_running_direct: 2,
        heartbeats: 3,
        heartbeats_paused: 1,
        shells: items(1),
        factory_group: true,
        ..ActivityDock::default()
    };
    let (frame, segments) = render_activity_dock_segments(&dock, &theme, 120);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 2 subagents  ·  ◷ 3 heartbeats · ◐ 1 paused  ·  ▸ 1 shell  ·  ⚙ 0 machines"
    );
    let ordered: Vec<ActivityGroup> = segments.iter().map(|segment| segment.group).collect();
    assert_eq!(
        ordered,
        vec![
            ActivityGroup::Subagents,
            ActivityGroup::Heartbeats,
            ActivityGroup::Bash,
            ActivityGroup::Factory,
        ],
        "the segments follow the row's group order"
    );
    // The heartbeat segment covers the paused cluster too (the cluster
    // is the heartbeats group's own readout).
    let of = |text: &str| text.find(text).map(|_| 0);
    let _ = of;
    let subagents = &segments[0].cols;
    let heartbeats = &segments[1].cols;
    let bash = &segments[2].cols;
    // The recorded columns are display cells, and the row's glyphs are
    // one cell wide: slice the text by char, never by byte.
    let cells = |cols: &std::ops::Range<usize>| -> String {
        text.chars()
            .skip(cols.start)
            .take(cols.end - cols.start)
            .collect()
    };
    assert_eq!(cells(subagents), "◆ 2 subagents");
    assert_eq!(cells(heartbeats), "◷ 3 heartbeats · ◐ 1 paused");
    assert_eq!(cells(bash), "▸ 1 shell");
    let between = |a: &std::ops::Range<usize>, b: &std::ops::Range<usize>| -> String {
        text.chars().skip(a.end).take(b.start - a.end).collect()
    };
    assert_eq!(between(subagents, heartbeats), "  ·  ");
    assert_eq!(between(heartbeats, bash), "  ·  ");
    // A truncation that drops the trailing group keeps no region for
    // it: the segments clamp to the row the terminal kept.
    let (frame, segments) = render_activity_dock_segments(&dock, &theme, 20);
    let used = crate::width::spans_width(&frame[1]);
    assert!(used <= 20, "the row truncates inside the width");
    for segment in &segments {
        assert!(
            segment.cols.start < used,
            "a dropped segment records no span"
        );
        assert!(segment.cols.end <= used);
    }
    let dock = ActivityDock {
        goal_label: Some("Pursuing goal (0s)".to_string()),
        ..ActivityDock::default()
    };
    let (_, segments) = render_activity_dock_segments(&dock, &theme, 120);
    assert_eq!(
        segments.last().map(|segment| segment.group),
        Some(ActivityGroup::Goal)
    );
}

/// The hint spans exactly the arrow and the label, never the depth metadata beside them.
#[test]
fn the_tray_reports_the_manage_hints_own_cells() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let state = ChromeState {
        show_manage: true,
        tray_depth: Some(2),
        ..Default::default()
    };
    let (line, hint) = render_tray_with_hint(&state, &theme, 120);
    let hint = hint.expect("the manage hint reports its cells");
    let text = line
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text.chars()
            .skip(hint.start)
            .take(hint.end - hint.start)
            .collect::<String>(),
        "\u{2190} manage"
    );
    assert_eq!(
        text.chars().skip(hint.end).take(2).collect::<String>(),
        "  ",
        "the depth label stays outside the hint's span"
    );
    let state = ChromeState {
        show_manage: true,
        tray_override: Some("Press ctrl+c again to exit".to_string()),
        ..Default::default()
    };
    let (_, hint) = render_tray_with_hint(&state, &theme, 120);
    assert_eq!(hint, None, "an override label carries no hint region");
    let state = ChromeState::default();
    let (_, hint) = render_tray_with_hint(&state, &theme, 120);
    assert_eq!(hint, None, "a hidden manage hint carries no region");
}

#[test]
fn activity_dock_frames_one_row_with_running_paused_and_goal_counts() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        subagents_running_direct: 1,
        subagents_running_nested: 1,
        heartbeats: 3,
        heartbeats_paused: 1,
        shells: items(1),
        factory_group: true,
        captain: None,
        goal_label: Some("Pursuing goal (0s)".to_string()),
        ..ActivityDock::default()
    };
    // The heartbeat cluster and the goal label widen the row: the
    // fixture renders at 120 so the full line stays untruncated.
    let frame = render_activity_dock(&dock, &theme, 120);
    assert_eq!(frame.len(), 2, "a muted separator rule plus the row");
    let rule = frame[0]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(rule.chars().next(), Some('─'));
    assert_eq!(rule.chars().count(), 120);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 2 subagents  ·  ◷ 3 heartbeats · ◐ 1 paused  ·  ▸ 1 shell  ·  ⚙ 0 machines  ·  Pursuing goal (0s)"
    );
    // The operator's 2026-09-24 color-coding directive.
    let success = theme.fg_style(ThemeColor::Success).fg;
    let colored = |text: &str, color| {
        frame[1]
            .iter()
            .any(|span| span.content.contains(text) && span.style.fg == color)
    };
    assert!(colored("◆ 2 subagents", success));
    assert!(colored("◷ 3 heartbeats", success));
    assert!(colored("▸ 1 shell", success));
    assert!(colored("Pursuing goal", success));
    // A paused goal stays on the dock (the tray cluster is gone) in
    // the warning color — every live goal state keeps a surface.
    let dock = ActivityDock {
        goal_label: Some("Goal paused (0s)".to_string()),
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 100);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    let warning = theme.fg_style(ThemeColor::Warning).fg;
    assert!(
        text.contains("Goal paused (0s)"),
        "the paused row renders: {text}"
    );
    assert!(
        frame[1]
            .iter()
            .any(|span| span.content.contains("Goal paused") && span.style.fg == warning),
        "the paused goal reads amber"
    );
    // A running count of zero still renders: a long idle roster reads
    // as quiet, not as uniformly busy.
    let dock = ActivityDock {
        heartbeats: 1,
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 100);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 0 subagents  ·  ◷ 1 heartbeat  ·  ▸ 0 shells  ·  ⚙ 0 machines"
    );
    // The all-zero dock renders its own empty state — the zero
    // readout — and the zero segments stay neutral, never green. The
    // factory lane is advertised here (the unadvertised lane's row is
    // the pin of its own).
    let advertised = ActivityDock {
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&advertised, &theme, 100);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " \u{25c6} 0 subagents  \u{b7}  \u{25f7} 0 heartbeats  \u{b7}  \u{25b8} 0 shells  \u{b7}  \u{2699} 0 machines"
    );
    assert!(frame[1]
        .iter()
        .all(|span| span.style.fg != theme.fg_style(ThemeColor::Success).fg));
    // An overflowing row truncates INSIDE the width: the ellipsis
    // reserves its own column.
    let dock = ActivityDock {
        subagents_running_direct: 1,
        subagents_running_nested: 2,
        heartbeats: 4,
        heartbeats_paused: 2,
        shells: items(2),
        goal_label: Some("Pursuing goal (12m 05s)".to_string()),
        ..ActivityDock::default()
    };
    for width in 20..=45 {
        let frame = render_activity_dock(&dock, &theme, width);
        let row = &frame[1];
        let used = crate::width::spans_width(row);
        assert!(
            used <= width,
            "the truncated row stays inside {width}: {used}"
        );
        let text = row
            .iter()
            .map(|span| span.content.as_str())
            .collect::<String>();
        assert!(
            text.ends_with('\u{2026}'),
            "the truncation carries the ellipsis: {text:?}"
        );
    }
    // A row that fits whole keeps every character — the ellipsis
    // column is only borrowed when truncation actually happens.
    let frame = render_activity_dock(&dock, &theme, 120);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert!(
        !text.contains('\u{2026}'),
        "the untruncated row keeps its characters: {text:?}"
    );
    assert!(text.contains("Pursuing goal (12m 05s)"));
}

/// The machines item shows ONE number — the running count, pluralized —
/// and never a paused count (the operator's dock-count directive): a paused run stays a state-colored
/// row inside the machines page, never a cluster on the bar.
#[test]
fn the_dock_counts_running_machines_only_never_the_paused_ones() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let colored = |dock: &ActivityDock| {
        render_activity_dock(dock, &theme, 120)[1]
            .iter()
            .skip_while(|span| !span.content.starts_with('⚙'))
            .map(|span| (span.content.clone(), span.style.fg))
            .collect::<Vec<_>>()
    };
    let paused_only = ActivityDock {
        factory_runs: vec!["nightly paused".to_string()],
        factory_running: 0,
        factory_group: true,
        ..ActivityDock::default()
    };
    let muted = theme.fg_style(ThemeColor::Muted).fg;
    let success = theme.fg_style(ThemeColor::Success).fg;
    assert_eq!(
        colored(&paused_only),
        vec![("⚙ 0 machines".to_string(), muted)],
        "a paused-only group numbers zero machines, never a paused count"
    );
    let mixed = ActivityDock {
        factory_runs: vec!["nightly paused".to_string(), "lint running".to_string()],
        factory_running: 1,
        ..paused_only.clone()
    };
    assert_eq!(
        colored(&mixed),
        vec![("⚙ 1 machine".to_string(), success)],
        "one running run reads the singular, and the paused run never clusters"
    );
    let two_running = ActivityDock {
        factory_runs: vec![
            "nightly paused".to_string(),
            "lint running".to_string(),
            "docs running".to_string(),
        ],
        factory_running: 2,
        ..paused_only
    };
    assert_eq!(
        colored(&two_running),
        vec![("⚙ 2 machines".to_string(), success)],
        "two running runs read the plural"
    );
    // The expanded breakdown follows the same rule: the count item
    // alone, then the state-labeled run items — no paused
    // segment, no spec number.
    let expanded = render_activity_dock(
        &ActivityDock {
            focused: true,
            ..mixed
        },
        &theme,
        120,
    );
    let machines_row = expanded
        .iter()
        .map(|line| {
            line.iter()
                .map(|span| span.content.clone())
                .collect::<String>()
        })
        .find(|row| row.starts_with(" ⚙ machines"))
        .expect("the machines row");
    assert_eq!(
        machines_row.trim_end(),
        " ⚙ machines    1 machine  ·  nightly paused  ·  lint running",
        "the breakdown item is the running count alone, pluralized"
    );
    // The same breakdown at TWO running runs: the plural branch of
    // the count item, on the expanded row (the collapsed plural is
    // pinned above; a singular-only expanded item would pass every
    // other assert in this battery).
    let expanded_two = render_activity_dock(
        &ActivityDock {
            focused: true,
            ..two_running
        },
        &theme,
        120,
    );
    let machines_row = line_texts(&expanded_two)
        .into_iter()
        .find(|row| row.starts_with(" ⚙ machines"))
        .expect("the machines row");
    assert_eq!(
        machines_row.trim_end(),
        " ⚙ machines    2 machines  ·  nightly paused  ·  lint running  ·  docs running",
        "the expanded breakdown reads the plural at two, like the collapsed bar"
    );
}

/// ONE number: direct children and nested descendants summed, never a `direct, nested` pair.
#[test]
fn prompt_bar_subagent_segment_is_the_running_count_only() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    // Two directly-running children, nothing nested.
    let dock = ActivityDock {
        subagents_running_direct: 2,
        subagents_running_nested: 0,
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 80);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 2 subagents  ·  ◷ 0 heartbeats  ·  ▸ 0 shells  ·  ⚙ 0 machines"
    );
    // Two running children plus seven running descendants: ONE
    // number — the summed total, never the pair, never the
    // descendant total, and no category breakdown.
    let dock = ActivityDock {
        subagents_running_direct: 2,
        subagents_running_nested: 7,
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 80);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 9 subagents  ·  ◷ 0 heartbeats  ·  ▸ 0 shells  ·  ⚙ 0 machines"
    );
    assert!(!text.contains("2,"), "no direct/nested pair: {text}");
    assert!(!text.contains("idle"), "no category breakdown: {text}");
    assert!(
        !text.contains('5'),
        "the descendant total never renders: {text}"
    );
    let dock = ActivityDock {
        subagents_running_direct: 0,
        subagents_running_nested: 1,
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 80);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text,
        " ◆ 1 subagent  ·  ◷ 0 heartbeats  ·  ▸ 0 shells  ·  ⚙ 0 machines"
    );
}

/// The plain text of each rendered line.
fn line_texts(frame: &[Line]) -> Vec<String> {
    frame
        .iter()
        .map(|line| line.iter().map(|span| span.content.as_str()).collect())
        .collect()
}

/// Focus expands the dock into one row per group in `groups()` order, each with its details;
/// the unfocused dock is the single collapsed line.
#[test]
fn the_focused_dock_expands_into_one_row_per_group() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        subagents_running_direct: 2,
        subagents_running_nested: 1,
        subagents_idle: 1,
        subagents_inactive: 2,
        heartbeats: 2,
        heartbeats_active: vec!["5m lane canary".to_string()],
        heartbeats_paused: 1,
        shells: vec!["cargo test · 12.0s".to_string()],
        shells_persistent: 0,
        factory_runs: vec!["nightly paused".to_string()],
        factory_running: 0,
        factory_group: true,
        captain: None,
        goal_label: Some("Pursuing goal (0s)".to_string()),
        selected: ActivityGroup::Subagents,
        captain_item: None,
        focused: true,
    };
    let (frame, segments) = render_activity_dock_segments(&dock, &theme, 80);
    let texts = line_texts(&frame);
    assert_eq!(texts[0], "─".repeat(80), "the rule stays on top");
    let rows: Vec<&str> = texts[1..].iter().map(|row| row.trim_end()).collect();
    assert_eq!(
        rows,
        vec![
            " ◆ subagents   3 running · 1 idle · 2 inactive",
            " ◷ heartbeats  5m lane canary",
            " ▸ shells      1 running · 0 persistent  ·  cargo test · 12.0s",
            " ⚙ machines    nightly paused",
            " Pursuing goal (0s)",
        ]
    );
    assert_eq!(
        segments
            .iter()
            .map(|segment| (segment.group, segment.row))
            .collect::<Vec<_>>(),
        dock.groups().into_iter().zip(1..).collect::<Vec<_>>(),
        "every row is its group's click surface"
    );
    let collapsed = ActivityDock {
        focused: false,
        ..dock
    };
    let texts = line_texts(&render_activity_dock(&collapsed, &theme, 120));
    // The machines item carries one number (the operator's dock-count
    // directive): the paused run never clusters on the bar, so the
    // goal label keeps its full width here — no truncation ellipsis.
    assert_eq!(
        texts[1..],
        [" ◆ 3 subagents  ·  ◷ 2 heartbeats · ◐ 1 paused  ·  ▸ 1 shell  ·  ⚙ 0 machines  ·  Pursuing goal (0s)"]
    );
}

/// The selected row carries the ONE shared selection band across the full width (the hover's
/// own color, never the accent) while its spans keep their own colors; no other row is banded,
/// and the collapsed line never is.
#[test]
fn the_expanded_dock_bands_exactly_the_selected_row() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        heartbeats_active: items(2),
        shells: items(1),
        selected: ActivityGroup::Heartbeats,
        focused: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 60);
    let band = theme.selection_row_style();
    assert_eq!(band.bg, theme.hover_row_style().bg);
    assert_ne!(band.bg, theme.fg_style(ThemeColor::Accent).fg);
    let heartbeats = &frame[2];
    assert_eq!(
        crate::width::spans_width(heartbeats),
        60,
        "the band spans the row"
    );
    assert!(heartbeats.iter().all(|span| span.style.bg == band.bg));
    let title = heartbeats
        .iter()
        .find(|span| span.content == "◷ heartbeats")
        .expect("the heartbeats title renders");
    assert_eq!(title.style.fg, theme.fg_style(ThemeColor::Success).fg);
    for row in [&frame[1], &frame[3]] {
        assert!(row.iter().all(|span| span.style.bg != band.bg));
    }
    let collapsed = ActivityDock {
        focused: false,
        ..dock
    };
    let frame = render_activity_dock(&collapsed, &theme, 60);
    assert!(frame[1].iter().all(|span| span.style.bg.is_none()));
}

/// A row lists as many items as fit and counts the rest as `+N`; the shells row leads with its
/// running and persistent counts, and the marker counts the commands it hides.
#[test]
fn an_overflowing_expanded_row_counts_the_rest() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        shells: items(9),
        shells_persistent: 2,
        selected: ActivityGroup::Subagents,
        focused: true,
        ..ActivityDock::default()
    };
    let texts = line_texts(&render_activity_dock(&dock, &theme, 60));
    assert_eq!(
        texts[3],
        " ▸ shells      9 running · 2 persistent  ·  item 1  +8"
    );
}

/// A large activity list fits by terminal cells, including a multi-digit omitted count.
#[test]
fn a_large_expanded_row_fits_wide_items_and_counts_the_omitted_items() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        heartbeats_active: vec!["界界".to_string(); 4096],
        focused: true,
        ..ActivityDock::default()
    };
    let texts = line_texts(&render_activity_dock(&dock, &theme, 60));
    assert_eq!(
        texts[2],
        " ◷ heartbeats  界界  ·  界界  ·  界界  ·  界界  +4092"
    );
    assert_eq!(fitting_items(&dock.heartbeats_active, 4096 * 9 - 5), 4096);
}

/// A first item too long to sit beside the `+N` marker is ellipsized, so the omitted count still
/// renders.
#[test]
fn an_oversized_first_item_keeps_the_overflow_marker() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        heartbeats_active: vec![
            format!("5m {}", "check the deploy queue ".repeat(4)),
            "9m lane canary".to_string(),
        ],
        selected: ActivityGroup::Subagents,
        focused: true,
        ..ActivityDock::default()
    };
    let texts = line_texts(&render_activity_dock(&dock, &theme, 40));
    assert_eq!(texts[2], " ◷ heartbeats  5m check the deploy …  +1");
}

/// One press steps to the neighboring rendered group and wraps; N groups take exactly N presses.
#[test]
fn dock_arrows_visit_every_group_even_when_empty() {
    // The all-zero dock with the factory lane advertised: the
    // heartbeats, shells, and factory groups are empty and stay in
    // the cycle.
    let dock = ActivityDock {
        factory_group: true,
        ..ActivityDock::default()
    };
    assert_eq!(
        dock.groups(),
        vec![
            ActivityGroup::Subagents,
            ActivityGroup::Heartbeats,
            ActivityGroup::Bash,
            ActivityGroup::Factory,
        ]
    );
    assert_eq!(
        dock.step(ActivityGroup::Subagents, ActivityDirection::Next),
        ActivityGroup::Heartbeats
    );
    assert_eq!(
        dock.step(ActivityGroup::Heartbeats, ActivityDirection::Next),
        ActivityGroup::Bash
    );
    assert_eq!(
        dock.step(ActivityGroup::Bash, ActivityDirection::Next),
        ActivityGroup::Factory
    );
    assert_eq!(
        dock.step(ActivityGroup::Factory, ActivityDirection::Next),
        ActivityGroup::Subagents,
        "the cycle wraps past the last group"
    );
    // Up: the same groups in reverse, wrapping past the first.
    assert_eq!(
        dock.step(ActivityGroup::Subagents, ActivityDirection::Prev),
        ActivityGroup::Factory,
        "the cycle wraps past the first group"
    );
    assert_eq!(
        dock.step(ActivityGroup::Factory, ActivityDirection::Prev),
        ActivityGroup::Bash
    );
    assert_eq!(
        dock.step(ActivityGroup::Bash, ActivityDirection::Prev),
        ActivityGroup::Heartbeats
    );
    assert_eq!(
        dock.step(ActivityGroup::Heartbeats, ActivityDirection::Prev),
        ActivityGroup::Subagents
    );
    // N groups take exactly N presses to return to the start — the
    // emptiness of a group never moves another.
    for direction in [ActivityDirection::Next, ActivityDirection::Prev] {
        let mut walked = ActivityGroup::Subagents;
        let rendered = dock.groups().len();
        for presses in 1..=rendered {
            walked = dock.step(walked, direction);
            assert_eq!(
                walked == ActivityGroup::Subagents,
                presses == rendered,
                "the cycle length is exactly the rendered group count"
            );
        }
    }
}

/// Filling groups changes only the rendered counts, never the order,
/// the neighbors, or the press count.
#[test]
fn dock_arrows_visit_the_same_groups_with_items() {
    let dock = ActivityDock {
        subagents_running_direct: 1,
        subagents_running_nested: 2,
        heartbeats: 2,
        heartbeats_paused: 1,
        shells: items(1),
        factory_group: true,
        captain: None,
        goal_label: Some("Pursuing goal (0s)".to_string()),
        ..ActivityDock::default()
    };
    assert_eq!(
        dock.groups(),
        vec![
            ActivityGroup::Subagents,
            ActivityGroup::Heartbeats,
            ActivityGroup::Bash,
            ActivityGroup::Factory,
            ActivityGroup::Goal,
        ]
    );
    // The full cycle right: every group in order, the goal group
    // included, back to the start in six presses.
    let mut walked = ActivityGroup::Subagents;
    for expected in [
        ActivityGroup::Heartbeats,
        ActivityGroup::Bash,
        ActivityGroup::Factory,
        ActivityGroup::Goal,
        ActivityGroup::Subagents,
    ] {
        walked = dock.step(walked, ActivityDirection::Next);
        assert_eq!(walked, expected);
    }
    let mut walked = ActivityGroup::Subagents;
    for expected in [
        ActivityGroup::Goal,
        ActivityGroup::Factory,
        ActivityGroup::Bash,
        ActivityGroup::Heartbeats,
        ActivityGroup::Subagents,
    ] {
        walked = dock.step(walked, ActivityDirection::Prev);
        assert_eq!(walked, expected);
    }
}

/// A stale selection steps to a group the dock still renders — never to a hidden segment.
#[test]
fn dock_goal_group_unmounts_with_its_row() {
    let with_goal = ActivityDock {
        goal_label: Some("Goal paused (0s)".to_string()),
        factory_group: true,
        ..ActivityDock::default()
    };
    assert!(with_goal.groups().contains(&ActivityGroup::Goal));
    let ended = ActivityDock {
        factory_group: true,
        ..ActivityDock::default()
    };
    assert!(
        !ended.groups().contains(&ActivityGroup::Goal),
        "the goal group leaves the cycle when its row unmounts"
    );
    assert_eq!(
        ended.step(ActivityGroup::Goal, ActivityDirection::Prev),
        ActivityGroup::Factory,
        "a stale goal selection lands on the row's last group"
    );
    assert_eq!(
        ended.step(ActivityGroup::Goal, ActivityDirection::Next),
        ActivityGroup::Heartbeats,
        "a stale goal selection steps from the row's first group"
    );
}

/// The factory group is the lane's opt-in surface: an unadvertised
/// `factory_activity` lane mounts no factory group anywhere — no row
/// segment, no traversal, no click region (the factory's default-off
/// gate; the dock's factory group renders exactly while the daemon
/// advertises the lane).
#[test]
fn an_unadvertised_factory_lane_mounts_no_factory_group() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    // The default dock is the unadvertised lane (the opt-in default).
    let dock = ActivityDock::default();
    assert!(
        !dock.groups().contains(&ActivityGroup::Factory),
        "the unadvertised lane stays out of the traversal cycle"
    );
    let (frame, segments) = render_activity_dock_segments(&dock, &theme, 120);
    let text = frame[1]
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(
        text, " ◆ 0 subagents  ·  ◷ 0 heartbeats  ·  ▸ 0 shells",
        "no factory segment renders: {text}"
    );
    assert!(
        segments
            .iter()
            .all(|segment| segment.group != ActivityGroup::Factory),
        "no factory click region records"
    );
    // The arrows wrap the remaining groups exactly: a stale Factory
    // selection steps to the row's real ends, never a hidden group.
    assert_eq!(
        dock.step(ActivityGroup::Bash, ActivityDirection::Next),
        ActivityGroup::Subagents,
        "the cycle wraps past the shells group"
    );
    assert_eq!(
        dock.step(ActivityGroup::Subagents, ActivityDirection::Prev),
        ActivityGroup::Bash,
        "the reverse cycle wraps past the subagents group"
    );
}

/// An empty group keeps its expanded row: its glyph and name render dimmed with no details,
/// and the row stays selectable.
#[test]
fn an_empty_group_renders_a_dimmed_row_and_stays_selectable() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = ActivityDock {
        heartbeats_paused: 2,
        selected: ActivityGroup::Heartbeats,
        focused: true,
        factory_group: true,
        ..ActivityDock::default()
    };
    let frame = render_activity_dock(&dock, &theme, 60);
    let dim = theme.fg_style(ThemeColor::Dim).fg;
    let band = theme.selection_row_style();
    for (row, title) in
        frame[1..]
            .iter()
            .zip(["◆ subagents", "◷ heartbeats", "▸ shells", "⚙ machines"])
    {
        let text: String = row.iter().map(|span| span.content.as_str()).collect();
        assert_eq!(text.trim_end(), format!(" {title}"), "no details: {text:?}");
        let span = row
            .iter()
            .find(|span| span.content == title)
            .unwrap_or_else(|| panic!("the {title} row renders: {text:?}"));
        assert_eq!(span.style.fg, dim, "the empty {title} row reads dimmed");
    }
    assert!(
        frame[2].iter().all(|span| span.style.bg == band.bg),
        "the empty heartbeats row (paused heartbeats only) carries the selection"
    );
}

#[test]
fn speed_footer_is_one_dim_row_truncated_to_width() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let row = render_speed_footer("188 tok/s · avg 200", &theme, 100);
    let text = row
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(text, "188 tok/s · avg 200");
    assert_eq!(row.len(), 1);
    let narrow = render_speed_footer("188 tok/s · avg 200", &theme, 10);
    let text = narrow
        .iter()
        .map(|span| span.content.as_str())
        .collect::<String>();
    assert_eq!(text.chars().count(), 10);
    assert!(!text.contains("…"));
}

use super::*;
use crate::theme::{ColorMode, Theme};
use serde_json::json;

/// `count` placeholder detail items for one dock group.
fn items(count: usize) -> Vec<String> {
    (1..=count).map(|item| format!("item {item}")).collect()
}

fn theme() -> Theme {
    Theme::builtin("prime", ColorMode::TrueColor)
}

#[test]
fn token_count_formats() {
    assert_eq!(format_token_count(999), "999");
    assert_eq!(format_token_count(6_123), "6.1k");
    assert_eq!(format_token_count(61_234), "61k");
    assert_eq!(format_token_count(1_234_567), "1.2M");
}

#[test]
fn splash_renders_logo_version_model_and_cwd() {
    let state = ChromeState {
        version: "0.0.0".to_string(),
        cwd: "/tmp/project".to_string(),
        model_id: Some("faux-1".to_string()),
        ..Default::default()
    };
    let lines = render_splash(&state, &theme(), 120);
    assert_eq!(lines[0], Vec::new());
    let text = |line: &Line| line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(lines.iter().any(|l| text(l).contains("radiata v0.0.0")));
    assert!(lines.iter().any(|l| text(l).contains("model faux-1")));
    assert!(lines.iter().any(|l| text(l).contains("cwd /tmp/project")));
    // Every row of the spider lily mark renders, each glyph in its brand tone.
    let theme = theme();
    for (row, glyphs) in crate::brand::LOGO_ROWS.iter().enumerate() {
        let line = &lines[row + 1];
        assert!(text(line).contains(glyphs.trim_end()), "mark row {row}");
        let mut column = 0;
        for span in line.iter().skip(1) {
            for glyph in span.content.chars() {
                if column < glyphs.chars().count() && glyph != ' ' {
                    let tone = crate::brand::logo_tone(row, column);
                    assert_eq!(
                        span.style.fg,
                        theme.fg_style(tone).fg,
                        "row {row} col {column}"
                    );
                }
                column += 1;
            }
        }
    }
}

#[test]
fn top_bar_anchors_name_left_and_cost_right_with_rule() {
    let state = ChromeState {
        chat_name: "shared-cwd".to_string(),
        cost_usd: Some(12.34),
        ..Default::default()
    };
    let line = render_top_bar(&state, &theme(), 40);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert_eq!(str_width(&text), 40);
    assert!(text.starts_with(" shared-cwd ─"));
    assert!(text.ends_with("─ $12.34 "));
}

#[test]
fn top_bar_handles_missing_negative_and_narrow_cost() {
    let state = |cost| ChromeState {
        chat_name: "MOSAIC".to_string(),
        cost_usd: cost,
        ..Default::default()
    };
    let text = |line: Line| line.iter().map(|s| s.content.as_str()).collect::<String>();
    let width = 41;
    let with_cost = text(render_top_bar(&state(Some(0.0)), &theme(), width));
    assert_eq!(str_width(&with_cost), width);
    assert!(with_cost.starts_with(" MOSAIC ─"));
    assert!(with_cost.ends_with("─ $0.00 "));

    // Without a cost, the rule runs cleanly to the right padding.
    let bare = text(render_top_bar(&state(None), &theme(), width));
    assert_eq!(str_width(&bare), width);
    assert!(bare.starts_with(" MOSAIC ─"));
    assert!(bare.ends_with("─ "));
    assert!(!bare.contains('$'));

    // A negative cost is hidden cleanly.
    let negative = text(render_top_bar(&state(Some(-1.0)), &theme(), width));
    assert_eq!(negative, bare);

    // Narrow width truncates the title without overflowing or dropping the cost.
    let narrow = text(render_top_bar(
        &ChromeState {
            chat_name: "very-long-project-name".to_string(),
            cost_usd: Some(9.50),
            ..Default::default()
        },
        &theme(),
        18,
    ));
    assert_eq!(str_width(&narrow), 18);
    assert!(narrow.ends_with("$9.50 "));
}

#[test]
fn tray_left_and_right_labels() {
    let state = ChromeState {
        show_manage: true,
        model_id: Some("faux-1".to_string()),
        context: Some(ContextUsage {
            tokens: 6_123,
            context_window: 128_000,
        }),
        ..Default::default()
    };
    let line = render_tray(&state, &theme(), 120);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(text.starts_with("\u{2190} manage"));
    assert!(text.contains("faux-1 \u{00b7} 6.1k context (5%)"));
    assert_eq!(str_width(&text), 120);
}

/// `fast` for the priority tier, the tier name for any other non-default
/// tier, nothing for `default` or an unset tier.
#[test]
fn tray_service_tier_badge_follows_the_ts_shape() {
    let state = |tier: Option<&str>| ChromeState {
        model_id: Some("gpt-5.5".to_string()),
        service_tier: tier.map(str::to_string),
        ..Default::default()
    };
    let badge = |tier: Option<&str>| {
        let line = render_tray(&state(tier), &theme(), 120);
        line.iter().map(|s| s.content.as_str()).collect::<String>()
    };
    assert!(
        badge(Some("priority")).contains("gpt-5.5 \u{00b7} fast"),
        "priority renders the fast token"
    );
    assert!(
        badge(Some("flex")).contains("gpt-5.5 \u{00b7} flex"),
        "a non-default tier renders its name"
    );
    for tier in [Some("default"), None] {
        let text = badge(tier);
        assert!(!text.contains(" \u{00b7} "), "{tier:?} renders no badge");
    }
}

/// A level on a reasoning model renders; everything else keeps the bare id.
#[test]
fn effort_suffix_gates_on_model_reasoning() {
    let reasoning = json!({
        "model": { "id": "faux-1", "provider": "faux", "reasoning": true },
        "thinkingLevel": "high",
    });
    assert_eq!(
        tray_thinking_suffix(&reasoning),
        Some("high".to_string()),
        "a reasoning model's session level renders as the suffix"
    );
    let plain = json!({
        "model": { "id": "faux-1", "provider": "faux", "reasoning": false },
        "thinkingLevel": "high",
    });
    assert_eq!(
        tray_thinking_suffix(&plain),
        None,
        "no reasoning, no suffix"
    );
    assert_eq!(
        tray_thinking_suffix(&json!({ "thinkingLevel": "high" })),
        None,
        "no model block, no suffix"
    );
    let unknown = json!({
        "model": { "id": "faux-1", "provider": "faux", "reasoning": true },
        "thinkingLevel": "default",
    });
    assert_eq!(
        tray_thinking_suffix(&unknown),
        None,
        "a level outside the wire vocabulary keeps the bare id"
    );
    let off = json!({
        "model": { "id": "faux-1", "provider": "faux", "reasoning": true },
        "thinkingLevel": "off",
    });
    assert_eq!(
        tray_thinking_suffix(&off),
        Some("off".to_string()),
        "an explicit off renders `model:off` like the TS tray"
    );
}

#[test]
fn tray_renders_the_effort_suffix_and_the_bare_id_without_it() {
    let mut state = ChromeState {
        show_manage: true,
        model_id: Some("faux-1".to_string()),
        thinking_suffix: Some("high".to_string()),
        ..Default::default()
    };
    let line = render_tray(&state, &theme(), 120);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(
        text.contains("faux-1:high"),
        "the effort suffix rides the id: {text}"
    );
    state.thinking_suffix = None;
    let line = render_tray(&state, &theme(), 120);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(text.contains("faux-1"), "the bare id still renders: {text}");
    assert!(!text.contains("faux-1:"), "no suffix, no colon: {text}");
}

/// The tray never carries the goal label (operator directive 2026-09-24: "pursuing goal
/// should not show up in the line below prompt bar"); the goal lives in the activity dock.
#[test]
fn tray_never_repeats_the_heartbeat_counts() {
    let state = ChromeState {
        show_manage: true,
        model_id: Some("mock-1".to_string()),
        context: Some(ContextUsage {
            tokens: 190,
            context_window: 128_000,
        }),
        ..Default::default()
    };
    let line = render_tray(&state, &theme(), 120);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(text.contains("mock-1 \u{b7} 190 context (0%)"));
    assert!(!text.contains("Pursuing goal"));
    assert!(!text.contains("goal"));
    assert!(!text.contains("heartbeat"));
    assert!(!text.contains("Ctrl+R"));
    assert_eq!(str_width(&text), 120);
}

#[test]
fn tray_override_replaces_location_label() {
    let state = ChromeState {
        show_manage: true,
        tray_override: Some("Press Ctrl+C again to exit".to_string()),
        model_id: Some("faux-1".to_string()),
        ..Default::default()
    };
    let line = render_tray(&state, &theme(), 120);
    let text = line.iter().map(|s| s.content.as_str()).collect::<String>();
    assert!(text.starts_with("Press Ctrl+C again to exit"));
    assert!(!text.contains("manage"));
}

#[test]
fn detail_status_label() {
    assert_eq!(
        conversation_detail_status(false, false, "Ctrl+O"),
        "Collapsed mode (Ctrl+O to expand)"
    );
    assert_eq!(
        conversation_detail_status(false, true, "Ctrl+O"),
        "Details mode (Ctrl+O to expand)"
    );
    assert_eq!(
        conversation_detail_status(true, true, "Ctrl+O"),
        "Expanded mode (Ctrl+O to collapse)"
    );
}

/// The collapsed shells segment breaks out its persistent shells like the heartbeats' paused
/// cluster, and its click region covers the cluster; without any it keeps the plain count.
#[test]
fn the_collapsed_shells_segment_counts_persistent_shells() {
    let render = |shells_persistent| {
        let dock = ActivityDock {
            shells: items(2),
            shells_persistent,
            ..ActivityDock::default()
        };
        let (frame, segments) = render_activity_dock_segments(&dock, &theme(), 120);
        let text: String = frame[1].iter().map(|span| span.content.as_str()).collect();
        let bash = segments
            .iter()
            .find(|segment| segment.group == ActivityGroup::Bash)
            .expect("the shells segment")
            .cols
            .clone();
        text.chars()
            .skip(bash.start)
            .take(bash.end - bash.start)
            .collect::<String>()
    };
    assert_eq!(render(1), "▸ 2 shells · 1 persistent");
    assert_eq!(render(0), "▸ 2 shells");
}

#[test]
fn the_captain_dock_group_renders_collapsed_expanded_needs_you_stopped_and_absent() {
    let theme = theme();
    // Absent when the current project has no Captain.
    let none = ActivityDock {
        factory_group: true,
        ..ActivityDock::default()
    };
    assert!(!none.groups().contains(&ActivityGroup::Captain));
    let (frame, segments) = render_activity_dock_segments(&none, &theme, 140);
    let text: String = frame[1].iter().map(|s| s.content.as_str()).collect();
    assert!(!text.contains("captain"), "{text}");
    assert!(segments.iter().all(|s| s.group != ActivityGroup::Captain));

    // Active with working, factory run, and needs you (in warning color).
    let active = ActivityDock {
        factory_group: true,
        captain: Some(CaptainDockState {
            project_id: "p1".into(),
            name: "alpha".into(),
            state: "active".into(),
            lead_state: "running".into(),
            needs_you: 1,
            factory_running: 1,
            factory_paused: 0,
            active: vec![
                CaptainDockActiveItem {
                    label: "ship".into(),
                    kind: "project_factory".into(),
                    state: "draft".into(),
                    state_text: "needs review".into(),
                    step: None,
                },
                CaptainDockActiveItem {
                    label: "review-sweep".into(),
                    kind: "factory".into(),
                    state: "running".into(),
                    state_text: "working".into(),
                    step: Some("implement".into()),
                },
            ],
            ..CaptainDockState::default()
        }),
        ..ActivityDock::default()
    };
    assert_eq!(
        active.groups(),
        vec![
            ActivityGroup::Subagents,
            ActivityGroup::Heartbeats,
            ActivityGroup::Bash,
            ActivityGroup::Factory,
            ActivityGroup::Captain,
        ]
    );
    assert_eq!(
        active.step(ActivityGroup::Factory, ActivityDirection::Next),
        ActivityGroup::Captain
    );
    assert_eq!(
        active.step(ActivityGroup::Captain, ActivityDirection::Next),
        ActivityGroup::Subagents
    );
    assert_eq!(
        active.step(ActivityGroup::Subagents, ActivityDirection::Prev),
        ActivityGroup::Captain
    );

    let (frame, segments) = render_activity_dock_segments(&active, &theme, 160);
    let collapsed: String = frame[1].iter().map(|s| s.content.as_str()).collect();
    assert!(
        collapsed.contains("⚓ captain · working · 1 factory run · 1 needs you"),
        "{collapsed}"
    );
    let needs_span = frame[1]
        .iter()
        .find(|s| s.content == "1 needs you")
        .expect("needs you span");
    assert_eq!(needs_span.style.fg, theme.fg_style(ThemeColor::Warning).fg);
    let cap_seg = segments
        .iter()
        .find(|s| s.group == ActivityGroup::Captain)
        .expect("captain click segment");
    assert!(cap_seg.cols.end > cap_seg.cols.start);

    // Paused / stopped state.
    let paused = ActivityDock {
        captain: Some(CaptainDockState {
            project_id: "p1".into(),
            name: "alpha".into(),
            state: "paused".into(),
            ..CaptainDockState::default()
        }),
        ..ActivityDock::default()
    };
    let (frame, _) = render_activity_dock_segments(&paused, &theme, 120);
    let paused_text: String = frame[1].iter().map(|s| s.content.as_str()).collect();
    assert!(paused_text.contains("⚓ captain · paused"), "{paused_text}");
    let paused_span = frame[1]
        .iter()
        .find(|s| s.content == "paused")
        .expect("paused span");
    assert_eq!(paused_span.style.fg, theme.fg_style(ThemeColor::Warning).fg);

    // Expanded mode: one header row + one row per active run or factory.
    let expanded = ActivityDock {
        focused: true,
        selected: ActivityGroup::Captain,
        ..active
    };
    let (exp_frame, exp_segments) = render_activity_dock_segments(&expanded, &theme, 100);
    let lines: Vec<String> = exp_frame
        .iter()
        .map(|row| row.iter().map(|s| s.content.as_str()).collect::<String>())
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("ship") && l.contains("needs review")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("review-sweep")
            && l.contains("working")
            && l.contains("implement")),
        "{lines:?}"
    );
    let cap_segs: Vec<_> = exp_segments
        .iter()
        .filter(|s| s.group == ActivityGroup::Captain)
        .collect();
    assert_eq!(
        cap_segs.len(),
        3,
        "header row plus 2 active sub-rows are clickable"
    );
}

#[test]
fn expanded_captain_rows_scrub_control_characters() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let captain = CaptainDockState {
        project_id: "p1".into(),
        name: "alpha".into(),
        state: "active".into(),
        active: vec![CaptainDockActiveItem {
            label: "evil\u{1b}]52;c;aGk=\u{7}".into(),
            kind: "factory".into(),
            state: "running".into(),
            state_text: "work\u{1b}[2Jing\nnext".into(),
            step: Some("step\u{1b}[31m".into()),
        }],
        ..CaptainDockState::default()
    };
    let rows = render_expanded_captain_rows(&captain, &theme, 200, None);
    let text: String = rows[0].iter().map(|s| s.content.as_str()).collect();
    assert!(
        !text.chars().any(char::is_control),
        "control characters reach the dock row: {text:?}"
    );
    assert!(text.contains("evil ]52;c;aGk= "), "{text:?}");
    assert!(text.contains("work [2Jing next"), "{text:?}");
}

fn captain_dock() -> ActivityDock {
    ActivityDock {
        factory_group: true,
        captain: Some(CaptainDockState {
            project_id: "p1".into(),
            name: "alpha".into(),
            state: "active".into(),
            factory_running: 1,
            factory_paused: 1,
            active: vec![
                CaptainDockActiveItem {
                    label: "gate-check".into(),
                    kind: "factory".into(),
                    state: "paused".into(),
                    state_text: "paused".into(),
                    step: None,
                },
                CaptainDockActiveItem {
                    label: "ship".into(),
                    kind: "project_factory".into(),
                    state: "draft".into(),
                    state_text: "needs review".into(),
                    step: None,
                },
            ],
            ..CaptainDockState::default()
        }),
        ..ActivityDock::default()
    }
}

#[test]
fn dock_selection_steps_through_the_captain_sub_rows() {
    use ActivityDirection::{Next, Prev};
    use DockSelection::{CaptainItem, Group};
    let dock = captain_dock();
    let captain = Group(ActivityGroup::Captain);
    assert_eq!(dock.step_selection(captain, Next), CaptainItem(0));
    assert_eq!(dock.step_selection(CaptainItem(0), Next), CaptainItem(1));
    assert_eq!(
        dock.step_selection(CaptainItem(1), Next),
        Group(ActivityGroup::Subagents)
    );
    assert_eq!(
        dock.step_selection(Group(ActivityGroup::Subagents), Prev),
        CaptainItem(1)
    );
    assert_eq!(dock.step_selection(CaptainItem(0), Prev), captain);
    assert_eq!(CaptainItem(1).group(), ActivityGroup::Captain);
    assert_eq!(CaptainItem(1).captain_item(), Some(1));
    assert_eq!(Group(ActivityGroup::Bash).captain_item(), None);

    // A sub-row index past the rendered rows selects the group row.
    let stale = ActivityDock {
        selected: ActivityGroup::Captain,
        captain_item: Some(5),
        ..captain_dock()
    };
    assert_eq!(stale.selection(), captain);
}

#[test]
fn the_selected_captain_sub_row_carries_the_highlight_band() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let band = theme.selection_row_style().bg;
    let dock = ActivityDock {
        focused: true,
        selected: ActivityGroup::Captain,
        captain_item: Some(1),
        ..captain_dock()
    };
    let (frame, _) = render_activity_dock_segments(&dock, &theme, 80);
    let text = |row: &Line| row.iter().map(|s| s.content.as_str()).collect::<String>();
    let banded = |row: &Line| row.iter().all(|s| s.style.bg == band);
    let header = frame
        .iter()
        .find(|row| text(row).contains("⚓ captain"))
        .unwrap();
    let gate = frame
        .iter()
        .find(|row| text(row).contains("gate-check"))
        .unwrap();
    let ship = frame.iter().find(|row| text(row).contains("ship")).unwrap();
    assert!(
        !banded(header),
        "the group row loses the band to its sub-row"
    );
    assert!(!banded(gate));
    assert!(banded(ship));

    let on_group = ActivityDock {
        captain_item: None,
        ..dock
    };
    let (frame, _) = render_activity_dock_segments(&on_group, &theme, 80);
    let header = frame
        .iter()
        .find(|row| text(row).contains("⚓ captain"))
        .unwrap();
    assert!(banded(header));
}

#[test]
fn captain_factory_runs_fold_into_the_factory_group() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let dock = captain_dock().with_captain_factory_runs();
    assert_eq!(dock.factory_running, 1);
    assert_eq!(dock.factory_runs, vec!["⚓ gate-check paused".to_string()]);
    let (frame, _) = render_activity_dock_segments(&dock, &theme, 160);
    let row: String = frame[1].iter().map(|s| s.content.as_str()).collect();
    assert!(row.contains("⚙ 1 machine"), "{row}");

    let without = ActivityDock::default().with_captain_factory_runs();
    assert_eq!(without.factory_running, 0);
    assert!(without.factory_runs.is_empty());
}

fn crew_member(label: &str, state: &str, state_text: &str) -> CaptainDockCrewMember {
    CaptainDockCrewMember {
        label: label.into(),
        state: state.into(),
        state_text: state_text.into(),
    }
}

fn dock_lines(dock: &ActivityDock, width: usize) -> Vec<String> {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    render_activity_dock_segments(dock, &theme, width)
        .0
        .iter()
        .map(|row| row.iter().map(|s| s.content.as_str()).collect())
        .collect()
}

#[test]
fn the_first_group_is_the_crew_in_a_project_with_a_captain() {
    let theme = Theme::builtin("prime", ColorMode::TrueColor);
    let crew = ActivityDock {
        subagents_running_direct: 1,
        subagents_idle: 2,
        captain: Some(CaptainDockState {
            state: "active".into(),
            crew: vec![
                crew_member("parser-fix", "needs_you", "needs you"),
                crew_member("docs\u{1b}[2J", "running", "working"),
                crew_member("bench", "running", "working"),
                crew_member("triage", "ready", "idle"),
            ],
            ..CaptainDockState::default()
        }),
        ..ActivityDock::default()
    };
    // Collapsed: the crew threads working now plus this session's running subagents.
    let collapsed = dock_lines(&crew, 160);
    assert!(collapsed[1].starts_with(" ◆ 3 crew  ·  "), "{collapsed:?}");
    assert!(!collapsed[1].contains("subagent"), "{collapsed:?}");
    let count = render_activity_dock(&crew, &theme, 160)[1][1].clone();
    assert_eq!(count.style.fg, theme.fg_style(ThemeColor::Success).fg);

    // Expanded: the state counts, every crew thread with its dot, then the subagents.
    let expanded = ActivityDock {
        focused: true,
        ..crew.clone()
    };
    let (frame, segments) = render_activity_dock_segments(&expanded, &theme, 100);
    let lines: Vec<String> = frame
        .iter()
        .map(|row| row.iter().map(|s| s.content.as_str()).collect())
        .collect();
    assert_eq!(
        lines[1..6]
            .iter()
            .map(|line| line.trim_end())
            .collect::<Vec<_>>(),
        [
            " ◆ crew        1 needs you · 2 working · 1 idle",
            "   ◐ parser-fix · needs you",
            "   ● docs [2J · working",
            "   ● bench · working",
            "   ○ triage · idle",
        ]
    );
    assert_eq!(lines[6], "   ● subagents · 1 running · 2 idle · 0 inactive");
    let dot = |row: usize| frame[row][1].style.fg;
    assert_eq!(dot(2), theme.fg_style(ThemeColor::Warning).fg);
    assert_eq!(dot(3), theme.fg_style(ThemeColor::Success).fg);
    assert_eq!(dot(5), theme.fg_style(ThemeColor::Muted).fg);
    // The header and every sub-row belong to the group's click surface.
    assert_eq!(
        segments
            .iter()
            .filter(|s| s.group == ActivityGroup::Subagents)
            .map(|s| s.row)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );

    // A long crew list caps its rows; the subagents row still shows.
    let many = ActivityDock {
        focused: true,
        subagents_running_direct: 1,
        captain: Some(CaptainDockState {
            crew: (0..9)
                .map(|n| crew_member(&format!("thread-{n}"), "done", "done"))
                .collect(),
            ..CaptainDockState::default()
        }),
        ..ActivityDock::default()
    };
    let lines = dock_lines(&many, 100);
    assert!(lines[1].contains("◆ crew") && lines[1].contains("9 done"));
    assert_eq!(lines[7], "   ○ thread-5 · done");
    assert_eq!(lines[8], "   +3 more");
    assert_eq!(lines[9], "   ● subagents · 1 running · 0 idle · 0 inactive");

    // No crew and no subagents: the dim name alone.
    let empty = ActivityDock {
        focused: true,
        captain: Some(CaptainDockState::default()),
        ..ActivityDock::default()
    };
    assert_eq!(dock_lines(&empty, 40)[1].trim_end(), " ◆ crew");
    assert!(dock_lines(
        &ActivityDock {
            focused: false,
            ..empty
        },
        120
    )[1]
    .starts_with(" ◆ 0 crew  ·  "));
}

#[test]
fn the_first_group_reads_subagents_without_a_captain() {
    let dock = ActivityDock {
        subagents_running_direct: 1,
        subagents_idle: 2,
        ..ActivityDock::default()
    };
    assert!(dock_lines(&dock, 120)[1].starts_with(" ◆ 1 subagent  ·  "));
    let expanded = dock_lines(
        &ActivityDock {
            focused: true,
            ..dock
        },
        100,
    );
    assert!(
        expanded[1].starts_with(" ◆ subagents   1 running · 2 idle · 0 inactive"),
        "{expanded:?}"
    );
    assert!(expanded[2].contains("heartbeats"), "{expanded:?}");
}

#[test]
fn nav_memory_saves_and_restores_per_session_positions() {
    let mut nav = NavMemory::default();
    assert_eq!(nav.switch_transcript("a", Some((3, 1))), None);
    assert_eq!(nav.switch_transcript("b", Some((7, 0))), None);
    assert_eq!(nav.session_scroll.get("a"), Some(&(7, 0)));
    assert_eq!(nav.switch_transcript("a", None), Some((7, 0)));
    assert!(
        !nav.session_scroll.contains_key("b"),
        "a following chat saves nothing"
    );
    assert_eq!(nav.switch_transcript("a", Some((1, 1))), None);
    assert_eq!(nav.transcript_session.as_deref(), Some("a"));
}
