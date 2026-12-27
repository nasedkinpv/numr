//! Vim operators, the selection they can work on, and the register they fill.

use super::document::Position;
use super::{App, InputMode};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
}

/// How much of the text between the cursor and where a motion leads an operator takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    /// Only the part in the cursor's line
    InLine,
    /// Like `InLine`; a change keeps the spaces after the word (`cw`)
    Word,
    /// Everything, but no line break in front of the cursor (`b` from a line start)
    Back,
    /// Everything, line breaks included
    Text,
    /// Everything and the character the motion leads to (`e`)
    Inclusive,
    /// Whole lines
    Lines,
}

/// The last deleted or yanked text; it outlives switching documents.
#[derive(Default)]
pub(super) struct Register {
    lines: Vec<String>,
    whole_lines: bool,
}

impl App {
    /// Apply an operator to what lies between the cursor and where `motion` leads.
    pub fn operate(&mut self, operator: Operator, motion: fn(&mut App), span: Span) {
        let view = self.view;
        let cursor = self.position();
        motion(self);
        let target = self.position();
        // A yank must not scroll to the far end of what it copies.
        self.view = view;

        let (mut start, mut end) = (cursor.min(target), cursor.max(target));
        let line_len = |line| self.document.line_char_len(line);
        match span {
            Span::Lines => return self.operate_on_lines(operator, start, end.0),
            Span::Text => {}
            Span::Back => {
                if end.1 == 0 && end.0 > start.0 {
                    end = (end.0 - 1, line_len(end.0 - 1));
                }
            }
            Span::Inclusive => end.1 = (end.1 + 1).min(line_len(end.0)),
            Span::InLine | Span::Word => {
                start = start.max((cursor.0, 0));
                end = end.min((cursor.0, line_len(cursor.0)));
            }
        }
        if span == Span::Word && operator == Operator::Change {
            let line = self.document.line(cursor.0).unwrap_or("");
            let taken: Vec<char> = line.chars().take(end.1).skip(start.1).collect();
            // On a space `cw` changes the spaces, like `dw`.
            let word = taken.iter().rposition(|c| !c.is_whitespace());
            end.1 = word.map_or(end.1, |last| start.1 + last + 1);
        }

        self.operate_on_text(operator, start, end);
    }

    fn operate_on_text(&mut self, operator: Operator, start: Position, end: Position) {
        if start < end {
            self.fill_register(operator, self.document.text(start, end), false);
            if operator != Operator::Yank {
                self.document.replace_text(start, end, &[]);
            }
        }
        self.move_to(start);
        if operator == Operator::Change {
            self.mode = InputMode::Insert;
        }
    }

    /// Keep the text for `p`. Only a yank also goes to the system clipboard: a deletion
    /// must not replace what was copied elsewhere.
    fn fill_register(&mut self, operator: Operator, lines: Vec<String>, whole_lines: bool) {
        if operator == Operator::Yank {
            let line_end = if whole_lines { "\n" } else { "" };
            self.yanked = Some(lines.join("\n") + line_end);
        }
        self.register = Register { lines, whole_lines };
    }

    fn operate_on_lines(&mut self, operator: Operator, start: Position, last: usize) {
        let first = start.0;
        let lines = self.document.lines()[first..=last].to_vec();
        self.fill_register(operator, lines, true);
        match operator {
            Operator::Yank => self.move_to(start),
            Operator::Delete => {
                self.document.replace_lines(first..last + 1, &[]);
                self.move_to((first, 0));
            }
            Operator::Change => {
                self.document
                    .replace_lines(first..last + 1, &[String::new()]);
                self.move_to((first, 0));
                self.mode = InputMode::Insert;
            }
        }
    }

    /// Start selecting at the cursor, switch between characters and whole lines, or stop
    /// when the selection already is of that kind.
    pub fn toggle_visual(&mut self, whole_lines: bool) {
        self.mode = match self.mode {
            InputMode::Visual { whole_lines: w, .. } if w == whole_lines => InputMode::Normal,
            InputMode::Visual { anchor, .. } => InputMode::Visual {
                anchor,
                whole_lines,
            },
            _ => InputMode::Visual {
                anchor: self.position(),
                whole_lines,
            },
        };
    }

    /// Continue the selection from its other end.
    pub fn swap_selection_ends(&mut self) {
        let cursor = self.position();
        if let InputMode::Visual { anchor, .. } = &mut self.mode {
            let other = std::mem::replace(anchor, cursor);
            self.move_to(other);
        }
    }

    /// Where the selection starts and ends (exclusive), and whether it is of whole lines.
    fn selection(&self) -> Option<(Position, Position, bool)> {
        let InputMode::Visual {
            anchor,
            whole_lines,
        } = self.mode
        else {
            return None;
        };
        let cursor = self.position();
        let (start, end) = (cursor.min(anchor), cursor.max(anchor));
        let end_len = self.document.line_char_len(end.0);
        Some(if whole_lines {
            ((start.0, 0), (end.0, end_len), true)
        } else {
            (start, (end.0, (end.1 + 1).min(end_len)), false)
        })
    }

    /// The selected columns of a line; empty for an empty line inside the selection.
    pub fn selected_columns(&self, line: usize) -> Option<Range<usize>> {
        let (start, end, _) = self.selection()?;
        (start.0..=end.0).contains(&line).then(|| {
            let from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 {
                end.1
            } else {
                self.document.line_char_len(line)
            };
            from..to
        })
    }

    pub fn operate_on_selection(&mut self, operator: Operator) {
        if let Some((start, end, whole_lines)) = self.selection() {
            self.mode = InputMode::Normal;
            if whole_lines {
                self.operate_on_lines(operator, start, end.0);
            } else {
                self.operate_on_text(operator, start, end);
            }
        }
    }

    /// Replace the selection with the register, which then holds the replaced text.
    pub fn put_over_selection(&mut self) {
        let Some((start, end, over_lines)) = self.selection() else {
            return;
        };
        self.mode = InputMode::Normal;
        if self.register.lines.is_empty() {
            return self.set_status("Nothing to paste");
        }
        let replaced = Register {
            lines: self.document.text(start, end),
            whole_lines: over_lines,
        };
        let Register { lines, whole_lines } = std::mem::take(&mut self.register);
        if over_lines {
            self.document.replace_lines(start.0..end.0 + 1, &lines);
            self.move_to(start);
        } else if whole_lines {
            // Whole lines split the line they are put into.
            let empty = [String::new()];
            let split = [&empty[..], &lines[..], &empty[..]].concat();
            self.document.replace_text(start, end, &split);
            self.move_to((start.0 + 1, 0));
        } else {
            self.document.replace_text(start, end, &lines);
            self.move_to(end_of_put(start, &lines));
        }
        self.register = if start < end || over_lines {
            replaced
        } else {
            Register { lines, whole_lines }
        };
    }

    /// Insert text from the terminal at the cursor or over the selection. The cursor goes
    /// after it, as if it was typed.
    pub fn paste(&mut self, text: &str) {
        // Terminals send Enter for a line break; numr draws no tabs.
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines: Vec<String> = text
            .replace('\t', " ")
            .split('\n')
            .map(|line| line.chars().filter(|c| !c.is_control()).collect())
            .collect();
        let cursor = self.position();
        let (start, end, whole_lines) = self.selection().unwrap_or((cursor, cursor, false));
        if self.selection().is_some() {
            self.mode = InputMode::Normal;
        }
        if whole_lines && lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        self.document.replace_text(start, end, &lines);
        let last_len = lines.last().map_or(0, |line| line.chars().count());
        self.move_to(if lines.len() > 1 {
            (start.0 + lines.len() - 1, last_len)
        } else {
            (start.0, start.1 + last_len)
        });
    }

    /// Put the register before or after the cursor; whole lines go above or below its line.
    pub fn put(&mut self, before: bool) {
        let (line, column) = self.position();
        let Register { lines, whole_lines } = &self.register;
        let cursor = if lines.is_empty() {
            return self.set_status("Nothing to paste");
        } else if *whole_lines {
            let at = line + usize::from(!before);
            self.document.replace_lines(at..at, lines);
            (at, 0)
        } else {
            let after = (column + 1).min(self.document.line_char_len(line));
            let at = (line, if before { column } else { after });
            self.document.replace_text(at, at, lines);
            end_of_put(at, lines)
        };
        self.move_to(cursor);
    }
}

/// The cursor after putting text at `start`: on its last character, so that another `p`
/// continues after it, or at its start when it has several lines.
fn end_of_put(start: Position, text: &[String]) -> Position {
    match text {
        [text] => (start.0, start.1 + text.chars().count().saturating_sub(1)),
        _ => start,
    }
}
