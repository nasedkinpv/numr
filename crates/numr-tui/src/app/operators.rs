//! Vim operators and the register they fill: delete, change, yank and put.

use super::document::Position;
use super::{App, InputMode};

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

        if start < end {
            self.register = Register {
                lines: self.document.text(start, end),
                whole_lines: false,
            };
            if operator != Operator::Yank {
                self.document.replace_text(start, end, &[]);
            }
        }
        self.move_to(start);
        if operator == Operator::Change {
            self.mode = InputMode::Insert;
        }
    }

    fn operate_on_lines(&mut self, operator: Operator, start: Position, last: usize) {
        let first = start.0;
        self.register = Register {
            lines: self.document.lines()[first..=last].to_vec(),
            whole_lines: true,
        };
        match operator {
            Operator::Yank => self.move_to(start),
            Operator::Delete => {
                self.document.replace_lines(first..last + 1, &[]);
                self.move_to((first.min(self.document.line_count() - 1), 0));
            }
            Operator::Change => {
                self.document
                    .replace_lines(first..last + 1, &[String::new()]);
                self.move_to((first, 0));
                self.mode = InputMode::Insert;
            }
        }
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
            match lines.as_slice() {
                // On the last character, so that another `p` continues after it.
                [text] => (line, at.1 + text.chars().count() - 1),
                _ => at,
            }
        };
        self.move_to(cursor);
    }

    fn position(&self) -> Position {
        (self.view.cursor_y, self.view.cursor_x)
    }

    pub(super) fn move_to(&mut self, (line, column): Position) {
        self.view.cursor_y = line;
        self.view.cursor_x = column;
        self.view
            .ensure_cursor_visible(&self.document, self.config.preferences.wrap_mode);
    }
}
