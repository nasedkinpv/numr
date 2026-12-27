//! Cursor and viewport: movement and scrolling over a document.

use super::document::Document;
use crate::line_layout::{cells_before_cursor, measure_wrapped_cursor, wrapped_height};
use numr_editor::Names;

/// Horizontal scroll margin (keep cursor this many chars from edge)
const CURSOR_MARGIN: usize = 5;

#[derive(Clone, Copy)]
pub(super) struct ViewState {
    pub(super) cursor_x: usize,
    pub(super) cursor_y: usize,
    /// Cells scrolled to the right
    viewport_x: usize,
    viewport_y: usize,
    viewport_width: usize,
    viewport_height: usize,
}

impl ViewState {
    pub fn sync_after_wrap_toggle(&mut self, wrap_mode: bool, doc: &Document) {
        if wrap_mode {
            self.viewport_x = 0;
        } else {
            self.viewport_y = self.cursor_y.saturating_sub(self.viewport_height / 2);
        }
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn cursor_x(&self) -> usize {
        self.cursor_x
    }

    pub fn cursor_y(&self) -> usize {
        self.cursor_y
    }

    pub fn viewport_x(&self) -> usize {
        self.viewport_x
    }

    pub fn viewport_y(&self) -> usize {
        self.viewport_y
    }

    pub fn set_viewport_size(
        &mut self,
        width: usize,
        height: usize,
        doc: &Document,
        wrap_mode: bool,
    ) {
        self.viewport_width = width;
        self.viewport_height = height;
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn get_wrapped_height(&self, text: &str, variables: &Names) -> usize {
        wrapped_height(text, variables, self.viewport_width)
    }

    #[cfg(test)]
    pub fn get_cursor_wrapped_position(&self, doc: &Document) -> (usize, usize) {
        if self.viewport_width == 0 {
            return (0, self.cursor_x);
        }

        let line = doc.line(self.cursor_y).unwrap_or("");
        measure_wrapped_cursor(
            line,
            doc.variable_names(),
            self.cursor_x,
            self.viewport_width,
        )
    }

    pub fn ensure_cursor_visible(&mut self, doc: &Document, wrap_mode: bool) {
        if wrap_mode {
            let visual_row = self.get_cursor_visual_row(doc);

            if visual_row < self.viewport_y {
                self.viewport_y = visual_row;
            } else if visual_row >= self.viewport_y + self.viewport_height {
                self.viewport_y = visual_row.saturating_sub(self.viewport_height.saturating_sub(1));
            }
        } else {
            if self.cursor_y < self.viewport_y {
                self.viewport_y = self.cursor_y;
            } else if self.cursor_y >= self.viewport_y + self.viewport_height {
                self.viewport_y = self
                    .cursor_y
                    .saturating_sub(self.viewport_height.saturating_sub(1));
            }

            let line = doc.line(self.cursor_y).unwrap_or("");
            let cursor_cell = cells_before_cursor(line, self.cursor_x, 0);
            let margin = CURSOR_MARGIN.min(self.viewport_width / 4);
            if cursor_cell < self.viewport_x + margin {
                self.viewport_x = cursor_cell.saturating_sub(margin);
            } else if cursor_cell >= self.viewport_x + self.viewport_width.saturating_sub(margin) {
                self.viewport_x =
                    cursor_cell.saturating_sub(self.viewport_width.saturating_sub(margin + 1));
            }
        }
    }

    pub fn move_up(&mut self, doc: &Document, wrap_mode: bool) {
        if self.cursor_y > 0 {
            self.cursor_y -= 1;
            self.cursor_x = self.cursor_x.min(doc.line_char_len(self.cursor_y));
            self.ensure_cursor_visible(doc, wrap_mode);
        }
    }

    pub fn move_down(&mut self, doc: &Document, wrap_mode: bool) {
        if self.cursor_y < doc.line_count().saturating_sub(1) {
            self.cursor_y += 1;
            self.cursor_x = self.cursor_x.min(doc.line_char_len(self.cursor_y));
            self.ensure_cursor_visible(doc, wrap_mode);
        }
    }

    pub fn move_left(&mut self, doc: &Document, wrap_mode: bool) {
        if self.cursor_x > 0 {
            self.cursor_x -= 1;
        } else if self.cursor_y > 0 {
            self.cursor_y -= 1;
            self.cursor_x = doc.line_char_len(self.cursor_y);
        }
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_right(&mut self, doc: &Document, wrap_mode: bool) {
        let line_char_len = doc.line_char_len(self.cursor_y);
        if self.cursor_x < line_char_len {
            self.cursor_x += 1;
        } else if self.cursor_y < doc.line_count().saturating_sub(1) {
            self.cursor_y += 1;
            self.cursor_x = 0;
        }
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_to_line_start(&mut self, doc: &Document, wrap_mode: bool) {
        self.cursor_x = 0;
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_to_line_end(&mut self, doc: &Document, wrap_mode: bool) {
        self.cursor_x = doc.line_char_len(self.cursor_y);
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_to_first_line(&mut self, doc: &Document, wrap_mode: bool) {
        self.cursor_y = 0;
        self.cursor_x = 0;
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_to_last_line(&mut self, doc: &Document, wrap_mode: bool) {
        self.cursor_y = doc.line_count().saturating_sub(1);
        self.cursor_x = 0;
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn page_up(&mut self, doc: &Document, wrap_mode: bool) {
        let page_size = self.viewport_height.saturating_sub(1).max(1);
        if self.cursor_y > 0 {
            self.cursor_y = self.cursor_y.saturating_sub(page_size);
            self.cursor_x = self.cursor_x.min(doc.line_char_len(self.cursor_y));
            self.ensure_cursor_visible(doc, wrap_mode);
        }
    }

    pub fn page_down(&mut self, doc: &Document, wrap_mode: bool) {
        let page_size = self.viewport_height.saturating_sub(1).max(1);
        if self.cursor_y < doc.line_count().saturating_sub(1) {
            self.cursor_y = (self.cursor_y + page_size).min(doc.line_count().saturating_sub(1));
            self.cursor_x = self.cursor_x.min(doc.line_char_len(self.cursor_y));
            self.ensure_cursor_visible(doc, wrap_mode);
        }
    }

    pub fn move_word_forward(&mut self, doc: &Document, wrap_mode: bool) {
        let line = doc.line(self.cursor_y).unwrap_or("");
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();

        if self.cursor_x >= len {
            if self.cursor_y < doc.line_count().saturating_sub(1) {
                self.cursor_y += 1;
                self.cursor_x = 0;
                let next_line: Vec<char> = doc.line(self.cursor_y).unwrap_or("").chars().collect();
                while self.cursor_x < next_line.len() && next_line[self.cursor_x].is_whitespace() {
                    self.cursor_x += 1;
                }
            }
            self.ensure_cursor_visible(doc, wrap_mode);
            return;
        }

        let mut pos = self.cursor_x;
        while pos < len && !chars[pos].is_whitespace() {
            pos += 1;
        }
        while pos < len && chars[pos].is_whitespace() {
            pos += 1;
        }

        if pos >= len && self.cursor_y < doc.line_count().saturating_sub(1) {
            self.cursor_y += 1;
            self.cursor_x = 0;
            let next_line: Vec<char> = doc.line(self.cursor_y).unwrap_or("").chars().collect();
            while self.cursor_x < next_line.len() && next_line[self.cursor_x].is_whitespace() {
                self.cursor_x += 1;
            }
        } else {
            self.cursor_x = pos.min(len);
        }
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_word_backward(&mut self, doc: &Document, wrap_mode: bool) {
        if self.cursor_x == 0 {
            if self.cursor_y > 0 {
                self.cursor_y -= 1;
                self.cursor_x = doc.line_char_len(self.cursor_y);
            } else {
                return;
            }
        }

        let line = doc.line(self.cursor_y).unwrap_or("");
        let chars: Vec<char> = line.chars().collect();

        if chars.is_empty() {
            self.cursor_x = 0;
            self.ensure_cursor_visible(doc, wrap_mode);
            return;
        }

        let mut pos = self.cursor_x.saturating_sub(1);
        while pos > 0 && chars[pos].is_whitespace() {
            pos -= 1;
        }
        while pos > 0 && !chars[pos - 1].is_whitespace() {
            pos -= 1;
        }

        self.cursor_x = pos;
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    pub fn move_word_end(&mut self, doc: &Document, wrap_mode: bool) {
        let line = doc.line(self.cursor_y).unwrap_or("");
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();

        if self.cursor_x >= len.saturating_sub(1) {
            if self.cursor_y < doc.line_count().saturating_sub(1) {
                self.cursor_y += 1;
                self.cursor_x = 0;
                let next_line: Vec<char> = doc.line(self.cursor_y).unwrap_or("").chars().collect();
                while self.cursor_x < next_line.len() && next_line[self.cursor_x].is_whitespace() {
                    self.cursor_x += 1;
                }
                while self.cursor_x < next_line.len().saturating_sub(1)
                    && !next_line[self.cursor_x + 1].is_whitespace()
                {
                    self.cursor_x += 1;
                }
            }
            self.ensure_cursor_visible(doc, wrap_mode);
            return;
        }

        let mut pos = self.cursor_x + 1;
        while pos < len && chars[pos].is_whitespace() {
            pos += 1;
        }
        while pos < len.saturating_sub(1) && !chars[pos + 1].is_whitespace() {
            pos += 1;
        }

        self.cursor_x = pos.min(len.saturating_sub(1));
        self.ensure_cursor_visible(doc, wrap_mode);
    }

    fn get_cursor_visual_row(&self, doc: &Document) -> usize {
        let mut visual_row = 0;
        for (i, line) in doc.lines().iter().enumerate() {
            if i == self.cursor_y {
                return visual_row
                    + measure_wrapped_cursor(
                        line,
                        doc.variable_names(),
                        self.cursor_x,
                        self.viewport_width,
                    )
                    .0;
            }
            visual_row += self.get_wrapped_height(line, doc.variable_names());
        }
        visual_row
    }
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            cursor_x: 0,
            cursor_y: 0,
            viewport_x: 0,
            viewport_y: 0,
            viewport_width: 80,
            viewport_height: 20,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::App;
    use super::*;
    use ratatui::widgets::{Paragraph, Wrap};

    #[test]
    fn wrap_measurement_matches_ratatui_for_whitespace_and_unicode() {
        let cases = [
            "",
            "hello world",
            "               4 Indent",
            "1 + 2          // trailing comment",
            "1 + 2//comment-without-space",
            "€20 + 30° + 漢字 + 🧮",
            "e\u{301} + 1",
        ];

        for width in [0, 1, 4, 8, 12] {
            for text in cases {
                let expected = if text.is_empty() || width == 0 {
                    1
                } else {
                    Paragraph::new(crate::line_layout::highlight_line(text, &Names::default()))
                        .wrap(Wrap { trim: false })
                        .line_count(width)
                        .max(1)
                };
                assert_eq!(
                    wrapped_height(text, &Names::default(), width as usize),
                    expected,
                    "width={width}, text={text:?}"
                );
            }
        }
    }

    #[test]
    fn test_get_wrapped_height() {
        let mut app = App::default();
        app.set_viewport_size(5, 20);
        assert_eq!(app.get_wrapped_height("hello world"), 2);

        app.set_viewport_size(11, 20);
        assert_eq!(app.get_wrapped_height("hello world"), 1);

        app.set_viewport_size(3, 20);
        assert!(app.get_wrapped_height("hello world") >= 2);
    }

    #[test]
    fn test_get_cursor_wrapped_position() {
        let mut app = App {
            document: Document::from_lines(vec!["hello world".to_string()]),
            ..Default::default()
        };
        app.set_viewport_size(6, 20);

        assert_eq!(app.get_cursor_wrapped_position(), (0, 0));

        app.view.cursor_x = 5;
        assert_eq!(app.get_cursor_wrapped_position(), (0, 5));

        app.view.cursor_x = 6;
        let (row, _col) = app.get_cursor_wrapped_position();
        assert_eq!(row, 1, "cursor_x=6 should be on row 1");

        app.view.cursor_x = 8;
        assert_eq!(app.get_cursor_wrapped_position(), (1, 2));

        app.document = Document::from_lines(vec!["hello   world".to_string()]);
        app.set_viewport_size(16, 20);
        app.view.cursor_x = 7;
        assert_eq!(app.get_cursor_wrapped_position(), (0, 7));
    }

    #[test]
    fn wrapped_cursor_respects_grapheme_and_cell_boundaries() {
        let mut app = App {
            document: Document::from_lines(vec!["e\u{301} 🧮 + 1".to_string()]),
            ..Default::default()
        };
        app.set_viewport_size(4, 20);

        app.view.cursor_x = 1;
        assert_eq!(
            app.get_cursor_wrapped_position(),
            (0, 0),
            "a cursor inside a combining grapheme stays on its rendered cell"
        );

        app.view.cursor_x = 3;
        assert_eq!(app.get_cursor_wrapped_position(), (0, 2));

        app.view.cursor_x = 4;
        assert_eq!(app.get_cursor_wrapped_position(), (1, 0));
    }
}
