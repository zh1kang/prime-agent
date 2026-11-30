//! The inline single-choice picker the `/effort` command opens: one list
//! rendered through the inline-picker component
//! (TS `ThinkingSelectorComponent` reduced to this seam - list, select,
//! apply; Esc cancels). Enter applies the picked row through the caller,
//! which dispatches on the picker's purpose; the picker owns only list state.

use serde_json::Value;

use crate::config_selector::{ConfigSelector, SelectorAction, SelectorKind, SelectorRow};
use crate::effort_picker::level_description;
use crate::keybindings::KeybindingsManager;
use crate::theme::{Theme, ThemeColor};
use crate::Line;

/// What the picked row applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChoicePurpose {
    /// `/effort`: the row key is a thinking level.
    Effort,
    /// A model question or a paused run: the answer is the option or the typed text.
    Ask,
}

/// One key press while the picker is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChoicePickerAction {
    /// Enter or Space on a row: the caller applies its key and the answer text.
    Apply {
        purpose: ChoicePurpose,
        key: String,
        answer: String,
    },
    /// Esc or Ctrl+C: close without applying.
    Cancel,
    /// Navigation or filter editing only.
    None,
}

/// One single-choice picker. Rows carry their key as the identity; the
/// selector owns filtering, navigation, and rendering.
#[derive(Debug)]
pub(crate) struct ChoicePicker {
    selector: ConfigSelector,
    purpose: ChoicePurpose,
    keys: Vec<String>,
    question: Option<String>,
    /// Text typed while the "Something else" row is selected.
    other: String,
}

impl ChoicePicker {
    /// The `/effort` picker: one row per level (label = level, description
    /// as the secondary filter field), the current level checked.
    #[must_use]
    pub fn effort(levels: &[String], current: Option<&str>) -> Self {
        let rows = levels
            .iter()
            .map(|level| {
                (
                    level.clone(),
                    level.clone(),
                    level_description(level).to_string(),
                )
            })
            .collect();
        Self::new(ChoicePurpose::Effort, rows, current, None)
    }

    /// One question: the options, then a row whose typed text is a different answer.
    #[must_use]
    pub fn ask(question: impl Into<String>, options: Vec<(String, String)>) -> Self {
        let mut rows: Vec<(String, String, String)> = options
            .into_iter()
            .map(|(label, description)| (label.clone(), label, description))
            .collect();
        rows.push((
            "other".to_string(),
            "Something else".to_string(),
            "Type a different answer".to_string(),
        ));
        Self::new(ChoicePurpose::Ask, rows, None, Some(question.into()))
    }

    /// `AskUserQuestion`: the first question's options. `None` when it has none.
    #[must_use]
    pub fn from_ask(args: &Value) -> Option<Self> {
        let first = args.get("questions")?.as_array()?.first()?;
        let question = first.get("question").and_then(Value::as_str)?.trim();
        if question.is_empty() {
            return None;
        }
        let options = first.get("options")?.as_array()?;
        let rows = options
            .iter()
            .filter_map(|option| {
                let label = option.get("label").and_then(Value::as_str)?.trim();
                if label.is_empty() {
                    return None;
                }
                let description = option
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Some((label.to_string(), description))
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return None;
        }
        Some(Self::ask(question, rows))
    }

    fn new(
        purpose: ChoicePurpose,
        rows: Vec<(String, String, String)>,
        current: Option<&str>,
        question: Option<String>,
    ) -> Self {
        let kind = match purpose {
            ChoicePurpose::Effort => SelectorKind::Effort,
            ChoicePurpose::Ask => SelectorKind::Question,
        };
        let keys: Vec<String> = rows.iter().map(|(key, _, _)| key.clone()).collect();
        let rows = rows
            .into_iter()
            .map(|(key, label, description)| SelectorRow::Item {
                checked: current == Some(key.as_str()),
                key,
                label,
                type_label: description,
                path: String::new(),
            })
            .collect();
        let selector = ConfigSelector::with_kind(rows, kind);
        ChoicePicker {
            selector,
            purpose,
            keys,
            question,
            other: String::new(),
        }
    }

    /// One bracketed paste into the search, or into the typed answer.
    pub fn paste(&mut self, text: &str) {
        if self.on_other() {
            self.other.push_str(text);
            return;
        }
        self.selector.paste(text);
    }

    fn on_other(&self) -> bool {
        self.purpose == ChoicePurpose::Ask && self.selector.selected_item_key() == Some("other")
    }

    fn answer_for(&self, key: &str) -> String {
        if key == "other" {
            self.other.trim().to_string()
        } else {
            key.to_string()
        }
    }

    /// The checked state of one row.
    #[cfg(test)]
    #[must_use]
    pub fn checked(&self, key: &str) -> Option<bool> {
        self.selector.checked(key)
    }

    /// One key id. Cancel keys close without applying; Enter/Space apply
    /// the row at the selection (single-select).
    pub fn handle_key(&mut self, key: &str, kb: &KeybindingsManager) -> ChoicePickerAction {
        if key == "ctrl+c" {
            return ChoicePickerAction::Cancel;
        }
        if self.on_other() {
            if kb.matches(key, "tui.select.cancel") {
                return ChoicePickerAction::Cancel;
            }
            if kb.matches(key, "tui.select.confirm") {
                let answer = self.other.trim().to_string();
                if answer.is_empty() {
                    return ChoicePickerAction::None;
                }
                return ChoicePickerAction::Apply {
                    purpose: self.purpose,
                    key: "other".to_string(),
                    answer,
                };
            }
            if key == "backspace" {
                self.other.pop();
                return ChoicePickerAction::None;
            }
            if key == "space" {
                self.other.push(' ');
                return ChoicePickerAction::None;
            }
            if let Some(ch) = single_char(key) {
                self.other.push(ch);
                return ChoicePickerAction::None;
            }
        }
        match self.selector.handle_key(key, kb) {
            Some(SelectorAction::Close | SelectorAction::Exit) => ChoicePickerAction::Cancel,
            Some(SelectorAction::Toggle { key, .. }) => {
                if self.keys.contains(&key) {
                    let answer = self.answer_for(&key);
                    if key == "other" && answer.is_empty() {
                        ChoicePickerAction::None
                    } else {
                        ChoicePickerAction::Apply {
                            purpose: self.purpose,
                            answer,
                            key,
                        }
                    }
                } else {
                    ChoicePickerAction::None
                }
            }
            None => ChoicePickerAction::None,
        }
    }

    /// The picker's rendered frame (the shared menu-panel grammar).
    #[must_use]
    pub fn render(&self, theme: &Theme, width: usize, kb: &KeybindingsManager) -> Vec<Line> {
        let mut lines = Vec::new();
        if let Some(question) = &self.question {
            lines.push(vec![theme.fg_span(ThemeColor::Warning, question.clone())]);
        }
        lines.extend(self.selector.render(theme, width, kb));
        if self.purpose == ChoicePurpose::Ask {
            let typed = if self.other.is_empty() {
                "Something else: type a different answer".to_string()
            } else {
                format!("other: {}\u{2588}", self.other)
            };
            lines.push(vec![theme.fg_span(ThemeColor::Dim, typed)]);
        }
        lines
    }

    /// The rows the picker's list window renders (the click surface's
    /// item-row span).
    #[must_use]
    pub fn visible_window(&self) -> (usize, usize) {
        self.selector.visible_window()
    }

    /// Move the selection to one filtered row (the click grammar's row
    /// select - the arrow keys' exact movement, no apply).
    pub fn select_position(&mut self, position: usize) {
        self.selector.select_position(position);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorMode, Theme};

    fn kb() -> KeybindingsManager {
        KeybindingsManager::new()
    }

    fn frame_text(picker: &ChoicePicker) -> Vec<String> {
        let theme = Theme::builtin("prime", ColorMode::TrueColor);
        picker
            .render(&theme, 60, &kb())
            .iter()
            .map(|line| line.iter().map(|span| span.content.as_str()).collect())
            .collect()
    }

    fn levels() -> Vec<String> {
        ["off", "low", "medium", "high"]
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn enter_applies_the_selected_level_and_escape_cancels() {
        let mut picker = ChoicePicker::effort(&levels(), None);
        assert_eq!(picker.handle_key("down", &kb()), ChoicePickerAction::None);
        assert_eq!(
            picker.handle_key("enter", &kb()),
            ChoicePickerAction::Apply {
                purpose: ChoicePurpose::Effort,
                key: "low".to_string(),
                answer: "low".to_string(),
            }
        );
        assert_eq!(
            picker.handle_key("escape", &kb()),
            ChoicePickerAction::Cancel
        );
    }

    #[test]
    fn the_effort_frame_lists_levels_and_their_descriptions() {
        let text = frame_text(&ChoicePicker::effort(&levels(), None));
        assert!(text.iter().any(|row| row.contains("Thinking Level")));
        assert!(text.iter().any(|row| row.contains("Moderate reasoning")));
    }

    #[test]
    fn a_question_applies_the_option_or_the_typed_answer() {
        let mut picker = ChoicePicker::ask(
            "Which path?",
            vec![
                ("Resume".to_string(), "continue".to_string()),
                ("Stop".to_string(), "halt".to_string()),
            ],
        );
        assert_eq!(
            picker.handle_key("enter", &kb()),
            ChoicePickerAction::Apply {
                purpose: ChoicePurpose::Ask,
                key: "Resume".to_string(),
                answer: "Resume".to_string(),
            }
        );
        let mut picker = ChoicePicker::ask(
            "Which path?",
            vec![("Resume".to_string(), "continue".to_string())],
        );
        assert_eq!(picker.handle_key("down", &kb()), ChoicePickerAction::None);
        for key in ["f", "i", "x", "space", "i", "t"] {
            assert_eq!(picker.handle_key(key, &kb()), ChoicePickerAction::None);
        }
        assert_eq!(
            picker.handle_key("enter", &kb()),
            ChoicePickerAction::Apply {
                purpose: ChoicePurpose::Ask,
                key: "other".to_string(),
                answer: "fix it".to_string(),
            }
        );
        let mut picker =
            ChoicePicker::ask("Which path?", vec![("Resume".into(), "continue".into())]);
        assert_eq!(
            picker.handle_key("escape", &kb()),
            ChoicePickerAction::Cancel
        );
        let text = frame_text(&ChoicePicker::ask(
            "Which path?",
            vec![("Resume".into(), "continue".into())],
        ));
        assert!(text.iter().any(|row| row.contains("Which path?")));
        assert!(text.iter().any(|row| row.contains("Something else")));
    }
}

/// The one printable character a key id names (`a`, `A`, `?`), if any.
fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && !ch.is_control()).then_some(ch)
}
