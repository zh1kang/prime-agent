//! The detail-level view of a thinking block: one pure transform that both the
//! paint (`render_assistant_with_style`) and the count (`assistant_row_count`)
//! consume, so the rendered and counted rows stay identical.
//!
//! Capy-style compact presentation:
//! - `overview` (default): keeps settled history ultra-clean (up to 3 concise
//!   tool steps, collapsing >3 into a single step-count summary while keeping
//!   any `✗` failures visible). While streaming, shows at most the last 3
//!   concise steps plus a single 1-line `∴ <headline>` for active thinking.
//! - `details` (`Ctrl+O` once): compact structured timeline — every prose run
//!   (settled or streaming) folds to one `∴ <headline>` line, and consecutive
//!   identical tool markers fold to `(×N)` (compared before truncation).
//! - `all` (`Ctrl+O` twice): full verbatim thinking text.
use super::Detail;
use crate::width::{str_width, truncate_to_width};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

/// Max display columns of a tool marker line in `overview`.
const OVERVIEW_MARKER_COLS: usize = 78;
/// Max display columns of a tool marker line in `details`.
const DETAILS_MARKER_COLS: usize = 100;
/// Max individual tool markers shown directly in `overview` before collapsing.
const OVERVIEW_MAX_MARKERS: usize = 3;
/// Max display columns of a 1-line thinking headline in `overview`.
const OVERVIEW_HEADLINE_COLS: usize = 76;
/// Max display columns of a 1-line thinking headline in `details`.
const DETAILS_HEADLINE_COLS: usize = 80;

#[derive(Clone)]
struct MemoEntry {
    hash: u64,
    len: usize,
    detail: Detail,
    streaming_last: bool,
    output: Option<String>,
}

thread_local! {
    /// Small thread-local memo (paint + count run on the UI thread across 80ms spinner ticks)
    /// so unchanged streaming thinking blocks never rescan/reallocate every tick.
    static THINKING_MEMO: RefCell<[Option<MemoEntry>; 2]> = const { RefCell::new([None, None]) };
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether a thinking line is a tool progress marker.
fn is_tool_marker(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with('\u{25b8}') || line.starts_with('\u{2717}')
}

fn is_error_marker(line: &str) -> bool {
    line.trim_start().starts_with('\u{2717}')
}

/// Whether `format_thinking_for_detail` yields any text, without building it.
pub(crate) fn thinking_is_visible(text: &str, detail: Detail, streaming_last: bool) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    match detail {
        Detail::Overview => streaming_last || text.lines().any(is_tool_marker),
        Detail::Details | Detail::All => true,
    }
}

/// The thinking text shown at `detail`, or `None` when nothing shows.
/// `streaming_last` marks the final block of a still-streaming message.
pub(crate) fn format_thinking_for_detail(
    text: &str,
    detail: Detail,
    streaming_last: bool,
) -> Option<Cow<'_, str>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if detail == Detail::All {
        return Some(Cow::Borrowed(text));
    }
    let hash = text_hash(text);
    let len = text.len();
    if let Some(cached) = THINKING_MEMO.with(|memo| {
        let slots = memo.borrow();
        slots
            .iter()
            .flatten()
            .find(|entry| {
                entry.hash == hash
                    && entry.len == len
                    && entry.detail == detail
                    && entry.streaming_last == streaming_last
            })
            .map(|entry| entry.output.clone())
    }) {
        return cached.map(Cow::Owned);
    }

    let computed = match detail {
        Detail::All => unreachable!(),
        Detail::Overview => overview_view(text, streaming_last),
        Detail::Details => Some(details_view(text, streaming_last)),
    };

    THINKING_MEMO.with(|memo| {
        let mut slots = memo.borrow_mut();
        slots[1] = slots[0].take();
        slots[0] = Some(MemoEntry {
            hash,
            len,
            detail,
            streaming_last,
            output: computed.clone(),
        });
    });

    computed.map(Cow::Owned)
}

/// Compact Capy-style `overview` view.
fn overview_view(text: &str, streaming_last: bool) -> Option<String> {
    let mut raw_markers: Vec<String> = Vec::new();
    let mut trailing_prose: Vec<&str> = Vec::new();
    for line in text.lines() {
        if is_tool_marker(line) {
            raw_markers.push(normalize_marker_whitespace(line));
            trailing_prose.clear();
        } else if !line.trim().is_empty() {
            trailing_prose.push(line.trim_end());
        }
    }

    // Deduplicate on FULL normalized markers BEFORE truncating so two distinct
    // paths sharing a long prefix never falsely collapse into `(×2)`.
    let deduped = dedup_consecutive_markers(&raw_markers);

    let mut out: Vec<String> = Vec::new();
    if streaming_last {
        if deduped.len() > OVERVIEW_MAX_MARKERS {
            let earlier = raw_markers.len().saturating_sub(
                deduped[deduped.len() - OVERVIEW_MAX_MARKERS..]
                    .iter()
                    .map(|(_, count)| *count)
                    .sum::<usize>(),
            );
            if earlier > 0 {
                out.push(format!(
                    "\u{25b8} +{earlier} earlier {}",
                    step_plural(earlier)
                ));
            }
            for (line, count) in &deduped[deduped.len() - OVERVIEW_MAX_MARKERS..] {
                out.push(format_deduped(line, *count, OVERVIEW_MARKER_COLS));
            }
        } else {
            for (line, count) in &deduped {
                out.push(format_deduped(line, *count, OVERVIEW_MARKER_COLS));
            }
        }
        if !trailing_prose.is_empty() {
            let headline = latest_headline(&trailing_prose, OVERVIEW_HEADLINE_COLS);
            out.push(format!("\u{2234} {headline}"));
        }
    } else if raw_markers.is_empty() {
        return None;
    } else if deduped.len() <= OVERVIEW_MAX_MARKERS {
        for (line, count) in &deduped {
            out.push(format_deduped(line, *count, OVERVIEW_MARKER_COLS));
        }
    } else {
        out.push(collapse_steps_summary(&raw_markers));
        for line in raw_markers.iter().filter(|line| is_error_marker(line)) {
            out.push(truncate_cols(line, OVERVIEW_MARKER_COLS));
        }
    }

    (!out.is_empty()).then(|| out.join("\n"))
}

/// The `details` view: compact tool markers (deduped before truncation) and 1-line `∴` headlines.
fn details_view(text: &str, streaming_last: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let mut pending_markers: Vec<String> = Vec::new();
    for line in text.lines() {
        if is_tool_marker(line) {
            if !run.is_empty() {
                flush_markers(&mut pending_markers, &mut out);
                condense_run(&run, false, &mut out);
                run.clear();
            }
            pending_markers.push(normalize_marker_whitespace(line));
        } else if !line.trim().is_empty() {
            flush_markers(&mut pending_markers, &mut out);
            run.push(line.trim_end());
        }
    }
    flush_markers(&mut pending_markers, &mut out);
    condense_run(&run, streaming_last, &mut out);
    out.join("\n")
}

fn flush_markers(pending: &mut Vec<String>, out: &mut Vec<String>) {
    if pending.is_empty() {
        return;
    }
    for (line, count) in dedup_consecutive_markers(pending) {
        out.push(format_deduped(&line, count, DETAILS_MARKER_COLS));
    }
    pending.clear();
}

/// Append one prose run as a single crisp 1-line `∴ <headline>`.
fn condense_run(run: &[&str], streaming: bool, out: &mut Vec<String>) {
    if run.is_empty() {
        return;
    }
    if streaming {
        let headline = latest_headline(run, DETAILS_HEADLINE_COLS);
        out.push(format!("\u{2234} {headline}"));
        return;
    }
    let snippet = summary_snippet(run, DETAILS_HEADLINE_COLS);
    let extra = run.len() - 1;
    if extra == 0 {
        out.push(format!("\u{2234} {snippet}"));
    } else {
        out.push(format!("\u{2234} {snippet} (+{extra} {})", plural(extra)));
    }
}

/// Normalize whitespace on the full marker before deduplication.
fn normalize_marker_whitespace(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fold consecutive identical FULL markers into `(marker, count)` pairs.
fn dedup_consecutive_markers(markers: &[String]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for marker in markers {
        if let Some((last, count)) = out.last_mut() {
            if last == marker {
                *count += 1;
                continue;
            }
        }
        out.push((marker.clone(), 1));
    }
    out
}

fn format_deduped(line: &str, count: usize, max_cols: usize) -> String {
    if count <= 1 {
        truncate_cols(line, max_cols)
    } else {
        let suffix = format!(" (\u{00d7}{count})");
        let budget = max_cols.saturating_sub(str_width(&suffix)).max(12);
        format!("{}{suffix}", truncate_cols(line, budget))
    }
}

/// Build a compact Capy-style summary line for >3 settled steps:
/// `▸ 12 steps (6 bash, 4 read, 2 edit) · Ctrl+O for details`
fn collapse_steps_summary(raw_markers: &[String]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for marker in raw_markers {
        if is_error_marker(marker) {
            *counts.entry("error").or_insert(0) += 1;
        } else {
            let label = normalized_tool_label(marker);
            *counts.entry(label).or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<(&str, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let breakdown: Vec<String> = ranked
        .into_iter()
        .take(3)
        .map(|(name, count)| format!("{count} {name}"))
        .collect();
    let total = raw_markers.len();
    if breakdown.is_empty() {
        format!(
            "\u{25b8} {total} {} \u{b7} Ctrl+O for details",
            step_plural(total)
        )
    } else {
        format!(
            "\u{25b8} {total} {} ({}) \u{b7} Ctrl+O for details",
            step_plural(total),
            breakdown.join(", ")
        )
    }
}

/// Short canonical verb/tool name for step-count summaries.
fn normalized_tool_label(marker: &str) -> &str {
    let rest = marker
        .trim_start()
        .trim_start_matches('\u{25b8}')
        .trim_start();
    let token = rest.split_whitespace().next().unwrap_or("step");
    match token.to_ascii_lowercase().as_str() {
        "bash" | "run_command" | "shell" | "exec" => "bash",
        "read" | "read_file" | "view_file" | "open" => "read",
        "edit" | "edit_file" | "write" | "write_file" | "replace_file_content" => "edit",
        "grep" | "rg" | "search" | "glob" | "find" | "grep_search" | "find_by_name" => "search",
        "python" | "python_repl" | "ipython" => "python",
        "web" | "websearch" | "search_web" | "fetch" | "webfetch" => "web",
        _ => token,
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        "line"
    } else {
        "lines"
    }
}

fn step_plural(count: usize) -> &'static str {
    if count == 1 {
        "step"
    } else {
        "steps"
    }
}

/// Extract a `**bold heading**` from a line if present.
fn bold_heading(line: &str) -> Option<&str> {
    let start = line.find("**")?;
    let rest = &line[start + 2..];
    let end = rest.find("**")?;
    let inner = rest[..end].trim();
    (!inner.is_empty()).then_some(inner)
}

/// The run's first bold heading (`**…**`), else its first line, as plain text
/// truncated to `max_cols` display columns.
fn summary_snippet(run: &[&str], max_cols: usize) -> String {
    let source = run
        .iter()
        .find_map(|line| bold_heading(line))
        .unwrap_or(run[0]);
    truncate_cols(&strip_markdown(source), max_cols)
}

/// The run's latest bold heading (`**…**`), else its last non-empty line, for
/// crisp 1-line live streaming progress.
fn latest_headline(run: &[&str], max_cols: usize) -> String {
    let source = run
        .iter()
        .rev()
        .find_map(|line| bold_heading(line))
        .unwrap_or_else(|| run[run.len() - 1]);
    truncate_cols(&strip_markdown(source), max_cols)
}

/// Drop block prefixes (`#`, `>`, list bullets) and inline emphasis/code marks.
fn strip_markdown(line: &str) -> String {
    let mut rest = line.trim();
    loop {
        let unquoted = rest.trim_start_matches(['#', '>']).trim_start();
        let next = unquoted
            .strip_prefix("- ")
            .or_else(|| unquoted.strip_prefix("* "))
            .unwrap_or(unquoted);
        if next == rest {
            break;
        }
        rest = next;
    }
    let stripped: String = rest.chars().filter(|c| !matches!(c, '*' | '`')).collect();
    let stripped = stripped.replace("__", "");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Grapheme- and display-column-aware truncation with word-boundary preference.
fn truncate_cols(text: &str, max_cols: usize) -> String {
    if str_width(text) <= max_cols {
        return text.to_string();
    }
    let raw = truncate_to_width(text, max_cols, "\u{2026}");
    let Some(stem) = raw.strip_suffix('\u{2026}') else {
        return raw;
    };
    let stem = match stem.rfind(' ') {
        Some(space) if str_width(&stem[..space]) >= max_cols * 2 / 3 => &stem[..space],
        _ => stem,
    };
    format!(
        "{}\u{2026}",
        stem.trim_end_matches([' ', ',', ';', ':', '.', '-'])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(text: &str, detail: Detail, streaming_last: bool) -> Option<String> {
        format_thinking_for_detail(text, detail, streaming_last).map(Cow::into_owned)
    }

    #[test]
    fn tool_markers_are_classified_by_their_leading_glyph() {
        assert!(is_tool_marker("\u{25b8} write_file a.rs"));
        assert!(is_tool_marker("   \u{2717} tool failed"));
        assert!(!is_tool_marker("thinking about \u{25b8} later"));
        assert!(!is_tool_marker(""));
    }

    #[test]
    fn distinct_long_paths_never_falsely_merge_as_duplicates() {
        let prefix =
            "a/very/long/shared/workspace/directory/path/that/exceeds/the/display/budget/by/far";
        let text =
            format!("\u{25b8} read_file {prefix}/alpha.rs\n\u{25b8} read_file {prefix}/beta.rs");
        let overview = fmt(&text, Detail::Overview, false).unwrap();
        assert!(
            !overview.contains("\u{00d7}2"),
            "distinct files must not merge: {overview}"
        );
        assert_eq!(overview.lines().count(), 2);

        let details = fmt(&text, Detail::Details, false).unwrap();
        assert!(
            !details.contains("\u{00d7}2"),
            "distinct files must not merge: {details}"
        );
        assert_eq!(details.lines().count(), 2);
    }

    #[test]
    fn wide_cjk_and_emoji_truncate_within_display_column_budget() {
        let cjk = format!(
            "\u{25b8} read_file {}",
            "\u{65e5}\u{672c}\u{8a9e}".repeat(30)
        );
        let out = fmt(&cjk, Detail::Overview, false).unwrap();
        assert!(
            str_width(&out) <= OVERVIEW_MARKER_COLS,
            "width={}: {out}",
            str_width(&out)
        );
    }

    #[test]
    fn overview_settled_keeps_up_to_three_markers_and_collapses_more() {
        let text = "Plan the edit.\n\nMore prose.\n\u{25b8} write_file a.rs\n\nprose\n\u{2717} tool failed";
        assert_eq!(
            fmt(text, Detail::Overview, false).as_deref(),
            Some("\u{25b8} write_file a.rs\n\u{2717} tool failed")
        );
        assert_eq!(fmt("only prose\n\nhere", Detail::Overview, false), None);
        assert_eq!(fmt("   ", Detail::Overview, false), None);

        let many = "\
\u{25b8} run_command git status
\u{25b8} read_file src/a.rs
\u{25b8} read_file src/b.rs
\u{25b8} write_file src/a.rs
\u{2717} cargo test failed";
        assert_eq!(
            fmt(many, Detail::Overview, false).as_deref(),
            Some(
                "\u{25b8} 5 steps (2 read, 1 bash, 1 edit) \u{b7} Ctrl+O for details\n\
                 \u{2717} cargo test failed"
            )
        );
    }

    #[test]
    fn overview_streaming_shows_concise_tail_and_one_line_headline() {
        let prose_only = "**Inspecting the kernel**\n\nLong reasoning paragraph here.";
        assert_eq!(
            fmt(prose_only, Detail::Overview, true).as_deref(),
            Some("\u{2234} Inspecting the kernel")
        );

        let many = "\
\u{25b8} run_command ls
\u{25b8} read_file a.rs
\u{25b8} read_file b.rs
\u{25b8} write_file c.rs
\u{25b8} run_command cargo test
Checking the test failures now.";
        assert_eq!(
            fmt(many, Detail::Overview, true).as_deref(),
            Some(
                "\u{25b8} +2 earlier steps\n\
                 \u{25b8} read_file b.rs\n\
                 \u{25b8} write_file c.rs\n\
                 \u{25b8} run_command cargo test\n\
                 \u{2234} Checking the test failures now."
            )
        );
    }

    #[test]
    fn all_is_verbatim() {
        let text = "  **Plan**\n\nline one\nline two\n\u{25b8} run_command ls\n";
        assert_eq!(fmt(text, Detail::All, false).as_deref(), Some(text.trim()));
        assert_eq!(fmt("\n\n", Detail::All, false), None);
    }

    #[test]
    fn details_collapses_prose_runs_to_one_line_and_dedups_markers() {
        let text = "**Inspecting the parser**\n\nI need to read the file first.\n\nThen edit it.\n\u{25b8} read_file src/lib.rs\n\u{25b8} read_file src/lib.rs\nShort note.\n\u{25b8} write_file src/lib.rs\nFirst of two.\nSecond of two.";
        assert_eq!(
            fmt(text, Detail::Details, false).as_deref(),
            Some(
                "\u{2234} Inspecting the parser (+2 lines)\n\
                 \u{25b8} read_file src/lib.rs (\u{00d7}2)\n\
                 \u{2234} Short note.\n\
                 \u{25b8} write_file src/lib.rs\n\
                 \u{2234} First of two. (+1 line)"
            )
        );
    }

    #[test]
    fn details_summarizes_one_long_line() {
        let long = format!("`alpha` {}", "word ".repeat(40));
        let out = fmt(&long, Detail::Details, false).unwrap();
        assert!(out.starts_with("\u{2234} alpha word"), "{out}");
        assert!(out.ends_with('\u{2026}'), "{out}");
        assert!(!out.contains("(+"), "{out}");
        assert!(str_width(&out) <= DETAILS_HEADLINE_COLS + 2, "{out}");
    }

    #[test]
    fn details_streaming_folds_to_one_live_headline() {
        let paragraphs: Vec<String> = (1..=20).map(|n| format!("paragraph {n}")).collect();
        let text = paragraphs.join("\n\n");
        assert_eq!(
            fmt(&text, Detail::Details, true).as_deref(),
            Some("\u{2234} paragraph 20")
        );
        // Only the final run is live; a run before a tool marker is settled.
        let mixed = "a\nb\nc\nd\n\u{25b8} run_command ls\ne\nf";
        assert_eq!(
            fmt(mixed, Detail::Details, true).as_deref(),
            Some("\u{2234} a (+3 lines)\n\u{25b8} run_command ls\n\u{2234} f")
        );
    }

    #[test]
    fn visibility_predicate_matches_the_transform() {
        let samples = [
            "",
            "  \n ",
            "prose",
            "prose\n\nmore",
            "\u{25b8} write_file a.rs",
            "prose\n  \u{2717} failed",
        ];
        for text in samples {
            for detail in [Detail::Overview, Detail::Details, Detail::All] {
                for streaming in [false, true] {
                    assert_eq!(
                        thinking_is_visible(text, detail, streaming),
                        format_thinking_for_detail(text, detail, streaming).is_some(),
                        "{text:?} {detail:?} {streaming}"
                    );
                }
            }
        }
    }

    #[test]
    fn snippet_strips_markdown_prefixes() {
        assert_eq!(strip_markdown("## > - `code` and *em*"), "code and em");
        assert_eq!(truncate_cols("short", 10), "short");
        let cut = truncate_cols(&"abcdefghij ".repeat(20), 30);
        assert!(cut.ends_with('\u{2026}') && str_width(&cut) <= 30, "{cut}");
    }
}
