//! The open document: its lines, results and the text derived from them.

use super::history::{Cursor, EditGroup, History, Text};
use numr_core::persistence::atomic_write;
use numr_core::{Decimal, DisplayOptions, Engine, RateError, Value};
use numr_editor::{char_to_byte_idx, Names};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Line and column (in characters); positions compare in text order.
pub(super) type Position = (usize, usize);

/// Get character count of a string (not byte count)
fn char_count(s: &str) -> usize {
    s.chars().count()
}

/// Only a missing destination is new. A dangling symlink or an inaccessible
/// file must not be silently replaced on save.
pub(super) fn is_new_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

pub(super) struct Document {
    lines: Vec<String>,
    results: Vec<Value>,
    render_state: DocumentRenderState,
    pub(super) path: Option<PathBuf>,
    pub(super) dirty: bool,
    pub(super) persist_rates: bool,
    /// Add an empty editing line after the content when loading (`open_at_end`)
    pub(super) trailing_empty_line: bool,
    /// Whether the last line is that added line, still untouched. It is not
    /// part of the saved document.
    transient_line: bool,
    /// What the last load or save left in the file
    saved_contents: String,
    history: History,
    pub(super) engine: Engine,
    pub(super) display_options: DisplayOptions,
}

#[derive(Default)]
struct DocumentRenderState {
    variable_names: Names,
    result_texts: Vec<Option<String>>,
    error_texts: Vec<Option<String>>,
    max_result_width: usize,
    totals_text: String,
}

impl Document {
    pub fn new(path: Option<PathBuf>) -> Self {
        let mut document = Self {
            lines: vec![String::new()],
            results: vec![Value::Empty],
            render_state: DocumentRenderState::default(),
            path,
            dirty: false,
            persist_rates: true,
            trailing_empty_line: false,
            transient_line: false,
            saved_contents: String::new(),
            history: History::default(),
            engine: Engine::new(),
            display_options: DisplayOptions::default(),
        };
        document.refresh_results();
        document.start_history();
        document
    }

    #[cfg(test)]
    pub(super) fn from_lines(lines: Vec<String>) -> Self {
        let mut document = Self {
            lines: if lines.is_empty() {
                vec![String::new()]
            } else {
                lines
            },
            results: Vec::new(),
            render_state: DocumentRenderState::default(),
            path: None,
            dirty: false,
            persist_rates: false,
            trailing_empty_line: false,
            transient_line: false,
            saved_contents: String::new(),
            history: History::default(),
            engine: Engine::new(),
            display_options: DisplayOptions::default(),
        };
        document.refresh_results();
        document.start_history();
        document
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    #[cfg(test)]
    pub fn results(&self) -> &[Value] {
        &self.results
    }

    pub fn line(&self, index: usize) -> Option<&str> {
        self.lines.get(index).map(String::as_str)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_char_len(&self, index: usize) -> usize {
        self.line(index).map(char_count).unwrap_or(0)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn totals_text(&self) -> &str {
        &self.render_state.totals_text
    }

    pub fn variable_names(&self) -> &Names {
        &self.render_state.variable_names
    }

    pub fn result_text(&self, line_idx: usize) -> Option<&str> {
        self.render_state
            .result_texts
            .get(line_idx)
            .and_then(Option::as_deref)
    }

    pub fn max_result_width(&self) -> usize {
        self.render_state.max_result_width
    }

    pub fn current_line_error(&self, line_idx: usize) -> Option<&str> {
        self.render_state
            .error_texts
            .get(line_idx)
            .and_then(Option::as_deref)
    }

    pub fn load(&mut self) -> io::Result<()> {
        if let Some(path) = &self.path {
            let content = fs::read_to_string(path)?;
            self.lines = content.lines().map(String::from).collect();
            let needs_empty_line =
                self.trailing_empty_line && self.lines.last().is_some_and(|line| !line.is_empty());
            if self.lines.is_empty() {
                self.lines.push(String::new());
            }
            self.transient_line = needs_empty_line;
            if needs_empty_line {
                // Transient editing line: not part of the saved document.
                self.lines.push(String::new());
            }
            self.refresh_results();
            self.start_history();
        }
        Ok(())
    }

    /// Switch to another file. On a load error nothing changes: the previous
    /// file stays open, so a later save cannot overwrite the unreadable one.
    /// A missing file opens empty, as at startup, and is created on save.
    pub fn open(&mut self, path: PathBuf) -> io::Result<()> {
        if is_new_file(&path) {
            self.path = Some(path);
            self.lines = vec![String::new()];
            self.transient_line = false;
            self.refresh_results();
            self.start_history();
            return Ok(());
        }
        let previous = self.path.replace(path);
        let result = self.load();
        if result.is_err() {
            self.path = previous;
        }
        result
    }

    /// The file contents a save writes: everything but the transient line.
    pub fn contents(&self) -> String {
        let end = self.lines.len() - usize::from(self.transient_line);
        let mut contents = self.lines[..end].join("\n");
        contents.push('\n');
        contents
    }

    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "document has no save path")
        })?;
        atomic_write(path, self.contents().as_bytes())?;
        self.mark_saved();
        Ok(())
    }

    /// The file now has the current contents.
    pub fn mark_saved(&mut self) {
        self.dirty = false;
        self.saved_contents = self.contents();
    }

    /// Another text was opened: it is unmodified and has nothing to undo.
    fn start_history(&mut self) {
        self.mark_saved();
        self.history = History::new(Text {
            lines: self.lines.clone(),
            transient_line: self.transient_line,
        });
    }

    /// Make the changes since the last call one undo step.
    pub fn record_edit(&mut self, cursors: (Cursor, Cursor), group: Option<EditGroup>) {
        self.history
            .record(&self.lines, self.transient_line, cursors, group);
    }

    /// The next edit is undone on its own, even if it continues the last one.
    pub fn close_edit_group(&mut self) {
        self.history.close_group();
    }

    /// Undo the last recorded edit. Returns the cursor from before it.
    pub fn undo(&mut self) -> Option<Cursor> {
        let restored = self.history.undo();
        self.restore(restored)
    }

    /// Repeat the last undone edit. Returns the cursor from after it.
    pub fn redo(&mut self) -> Option<Cursor> {
        let restored = self.history.redo();
        self.restore(restored)
    }

    fn restore(&mut self, restored: Option<(Text, Cursor)>) -> Option<Cursor> {
        let (text, cursor) = restored?;
        self.lines = text.lines;
        self.transient_line = text.transient_line;
        self.dirty = self.contents() != self.saved_contents;
        self.refresh_results();
        Some(cursor)
    }

    /// Load the rate cache, returning the age of the loaded rates.
    pub fn load_rates_from_cache(&mut self) -> Result<Option<Duration>, RateError> {
        let age = self.engine.load_rates_from_cache()?;
        if age.is_some() {
            self.refresh_results();
        }
        Ok(age)
    }

    pub fn update_rates(&mut self, raw_rates: &HashMap<String, Decimal>) -> Result<(), RateError> {
        self.engine.apply_raw_rates(raw_rates)?;
        self.refresh_results();
        Ok(())
    }

    /// Re-evaluate all lines after a user edit. Marks document as dirty.
    pub fn recalculate(&mut self) {
        self.dirty = true;
        // Typing on the added line, or deleting it, ends its special treatment.
        self.transient_line &=
            self.lines.len() > 1 && self.lines.last().is_some_and(String::is_empty);
        self.recompute_results();
    }

    /// Re-evaluate all lines without marking dirty (for loads, rate updates, etc.)
    pub fn refresh_results(&mut self) {
        self.recompute_results();
    }

    pub fn insert_char(&mut self, line: usize, char_col: usize, c: char) -> bool {
        if line < self.lines.len() {
            let byte_idx = char_to_byte_idx(&self.lines[line], char_col);
            self.lines[line].insert(byte_idx, c);
            self.recalculate();
            true
        } else {
            false
        }
    }

    pub fn delete_char_before(&mut self, line: usize, char_col: usize) -> Option<(usize, usize)> {
        if char_col > 0 && line < self.lines.len() {
            let byte_idx = char_to_byte_idx(&self.lines[line], char_col - 1);
            self.lines[line].remove(byte_idx);
            self.recalculate();
            Some((line, char_col - 1))
        } else if char_col == 0 && line > 0 && line < self.lines.len() {
            let current_line = self.lines.remove(line);
            let previous_col = char_count(&self.lines[line - 1]);
            self.lines[line - 1].push_str(&current_line);
            self.recalculate();
            Some((line - 1, previous_col))
        } else {
            None
        }
    }

    pub fn delete_char_forward(&mut self, line: usize, char_col: usize) -> bool {
        if line >= self.lines.len() {
            return false;
        }

        let line_char_len = char_count(&self.lines[line]);
        if char_col < line_char_len {
            let byte_idx = char_to_byte_idx(&self.lines[line], char_col);
            self.lines[line].remove(byte_idx);
            self.recalculate();
            true
        } else if char_col == line_char_len && line < self.lines.len() - 1 {
            let next_line = self.lines.remove(line + 1);
            self.lines[line].push_str(&next_line);
            self.recalculate();
            true
        } else {
            false
        }
    }

    pub fn new_line(&mut self, line: usize, char_col: usize) -> Option<(usize, usize)> {
        if line < self.lines.len() {
            let byte_idx = char_to_byte_idx(&self.lines[line], char_col);
            let remainder = self.lines[line].split_off(byte_idx);
            self.lines.insert(line + 1, remainder);
            self.recalculate();
            Some((line + 1, 0))
        } else {
            None
        }
    }

    /// The text between two positions, as one string per line it touches.
    pub fn text(&self, start: Position, end: Position) -> Vec<String> {
        let mut lines = self.lines[start.0..=end.0].to_vec();
        if let Some(last) = lines.last_mut() {
            last.truncate(char_to_byte_idx(last, end.1));
        }
        let head = char_to_byte_idx(&lines[0], start.1);
        lines[0].drain(..head);
        lines
    }

    /// Replace the text between two positions, which may be on different lines.
    pub fn replace_text(&mut self, start: Position, end: Position, text: &[String]) {
        if start == end && text.is_empty() {
            return;
        }
        let head = &self.lines[start.0][..char_to_byte_idx(&self.lines[start.0], start.1)];
        let tail = &self.lines[end.0][char_to_byte_idx(&self.lines[end.0], end.1)..];
        let mut lines = text.to_vec();
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines[0].insert_str(0, head);
        if let Some(last) = lines.last_mut() {
            last.push_str(tail);
        }
        self.replace_lines(start.0..end.0 + 1, &lines);
    }

    /// Replace whole lines; the document always keeps at least one.
    pub fn replace_lines(&mut self, range: std::ops::Range<usize>, lines: &[String]) {
        // Without its last line, an empty line before it is an ordinary one.
        self.transient_line &= !(lines.is_empty() && range.end == self.lines.len());
        self.lines.splice(range, lines.iter().cloned());
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.recalculate();
    }

    /// Replace the document with one empty line. The file on disk is untouched until the
    /// next save, so quitting without saving still recovers the old contents.
    pub fn clear(&mut self) {
        self.lines = vec![String::new()];
        self.recalculate();
    }

    #[cfg(test)]
    pub(super) fn set_lines(&mut self, lines: Vec<String>) {
        self.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        self.refresh_results();
        self.start_history();
    }

    // NOTE: Re-evaluates all lines from scratch on every edit. Could be optimized
    // to re-eval from the dirty line onward using engine state snapshots, but at
    // typical document sizes (<100 lines) this completes in ~1ms. Not worth the
    // complexity of incremental eval until users report actual lag.
    fn recompute_results(&mut self) {
        // Terminate every editor line so `str::lines` also retains the final
        // empty line (including the one-line empty document).
        let mut content = self.lines.join("\n");
        content.push('\n');
        let document = self.engine.evaluate_document(&content);
        self.results = document.lines.into_iter().map(|line| line.value).collect();

        let variable_names = Names {
            variables: document
                .variables
                .into_iter()
                .map(|(name, _)| name)
                .collect(),
            currencies: self.engine.configured_crypto_words().into_iter().collect(),
        };
        let result_texts: Vec<Option<String>> = self
            .results
            .iter()
            .map(|value| {
                if value.is_error() || value.is_empty() {
                    None
                } else {
                    Some(value.format_with_options(self.display_options))
                }
            })
            .collect();
        let max_result_width = result_texts
            .iter()
            .filter_map(Option::as_deref)
            .map(|text| text.chars().count())
            .max()
            .unwrap_or(0);
        let error_texts = self
            .results
            .iter()
            .map(|value| match value {
                Value::Error(error) => Some(error.to_string()),
                _ => None,
            })
            .collect();
        let totals_text = document
            .totals
            .into_iter()
            .map(|value| value.format_with_options(self.display_options))
            .collect::<Vec<_>>()
            .join("  ");
        self.render_state = DocumentRenderState {
            variable_names,
            result_texts,
            error_texts,
            max_result_width,
            totals_text,
        };
    }
}

impl Default for Document {
    fn default() -> Self {
        let mut document = Self::new(None);
        document.persist_rates = false;
        document
    }
}

#[cfg(test)]
mod tests {
    use super::super::temporary_directory;
    use super::*;

    #[test]
    fn comments_do_not_change_displayed_totals() {
        for (middle, expected) in [("200 # ANS", "300"), ("total # subtotal", "100")] {
            let document = Document::from_lines(vec!["100".into(), middle.into(), "total".into()]);
            assert_eq!(document.result_text(2), Some(expected));
        }
    }

    #[test]
    fn document_adapter_matches_core_results_and_rendering() {
        let sources = [
            "",
            "\n",
            "1\n",
            "1\n\n",
            " \n\t\n",
            "x = 1.234567 kg\nx * 3\n\n+ 0.1 kg\n1 / 0\ntotal\n",
            "x = 10\n2\n+ 3\ntotal\nans * 2\n# comment\n5 USD\n",
        ];
        for source in sources {
            for decimals in [None, Some(0), Some(4), Some(28)] {
                let options = DisplayOptions {
                    decimals: decimals.map(|value| numr_core::DecimalPlaces::new(value).unwrap()),
                };
                let mut document =
                    Document::from_lines(source.split('\n').map(String::from).collect());
                document.display_options = options;
                document.refresh_results();
                let expected = Engine::new().evaluate_document(&format!("{source}\n"));
                assert_eq!(document.results.len(), document.lines.len(), "{source:?}");
                assert_eq!(document.engine.lines(), expected.lines, "{source:?}");
                assert_eq!(
                    document.results,
                    expected
                        .lines
                        .iter()
                        .map(|line| line.value.clone())
                        .collect::<Vec<_>>(),
                    "{source:?}"
                );
                assert_eq!(
                    &document.variable_names().variables,
                    &expected
                        .variables
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect::<std::collections::HashSet<_>>()
                );
                let mut max_width = 0;
                for (index, line) in expected.lines.iter().enumerate() {
                    match &line.value {
                        Value::Empty => {
                            assert_eq!(document.result_text(index), None);
                            assert_eq!(document.current_line_error(index), None);
                        }
                        Value::Error(error) => {
                            assert_eq!(document.result_text(index), None);
                            assert_eq!(
                                document.current_line_error(index),
                                Some(error.to_string().as_str())
                            );
                        }
                        value => {
                            let text = value.format_with_options(options);
                            max_width = max_width.max(text.chars().count());
                            assert_eq!(document.result_text(index), Some(text.as_str()));
                            assert_eq!(document.current_line_error(index), None);
                        }
                    }
                }
                assert_eq!(document.max_result_width(), max_width);
                assert_eq!(
                    document.totals_text(),
                    expected
                        .totals
                        .iter()
                        .map(|value| value.format_with_options(options))
                        .collect::<Vec<_>>()
                        .join("  ")
                );
                assert!(!document.dirty());
            }
        }
    }

    #[test]
    fn document_replacement_clears_variables_but_preserves_rates_and_dirty_state() {
        let mut document = Document::from_lines(vec!["old = 10".into()]);
        let rates = HashMap::from([("BTC".to_string(), Decimal::from(42000))]);
        document.update_rates(&rates).unwrap();
        document.lines = vec!["1 BTC in USD".into(), String::new()];
        document.recalculate();
        assert!(document.dirty());
        assert!(document.variable_names().variables.is_empty());
        assert_eq!(document.results[0].as_decimal(), Some(Decimal::from(42000)));
        assert_eq!(document.results[1], Value::Empty);
        document.refresh_results();
        assert!(document.dirty());
        assert_eq!(document.results[0].as_decimal(), Some(Decimal::from(42000)));
    }

    #[test]
    fn decimal_preferences_format_results_widths_and_totals_without_changing_values() {
        let mut document = Document::from_lines(vec!["x = 1.234567 kg".into(), "x * 3".into()]);
        let before = document.results.clone();
        document.display_options = DisplayOptions {
            decimals: Some(numr_core::DecimalPlaces::new(4).unwrap()),
        };
        document.refresh_results();
        assert_eq!(document.result_text(0), Some("1.2346 kg"));
        assert_eq!(document.result_text(1), Some("3.7037 kg"));
        assert_eq!(document.max_result_width(), 9);
        assert_eq!(document.totals_text(), "4.9383 kg");
        assert_eq!(document.results, before);
    }

    #[test]
    fn document_save_atomically_replaces_contents() {
        let directory = temporary_directory("save");
        let path = directory.join("calculation.numr");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "old\n").unwrap();

        let mut document = Document::from_lines(vec!["1 + 1".into(), "€20".into()]);
        document.path = Some(path.clone());
        document.recalculate();
        document.save().unwrap();

        assert_eq!(fs::read_to_string(path).unwrap(), "1 + 1\n€20\n");
        assert!(!document.dirty());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_document_save_keeps_original_and_dirty_state() {
        let directory = temporary_directory("save-failure");
        let destination = directory.join("calculation.numr");
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("sentinel"), "untouched").unwrap();

        let mut document = Document::from_lines(vec!["replacement".into()]);
        document.path = Some(destination.clone());
        document.recalculate();
        let error = document.save().unwrap_err();

        assert!(!error.to_string().is_empty());
        assert_eq!(
            fs::read_to_string(destination.join("sentinel")).unwrap(),
            "untouched"
        );
        assert!(document.dirty());
        assert!(fs::read_dir(&directory).unwrap().count() >= 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn document_edits_respect_unicode_character_boundaries() {
        let mut document = Document::from_lines(vec!["aé🧮z".into()]);

        assert!(document.insert_char(0, 2, '+'));
        assert_eq!(document.line(0), Some("aé+🧮z"));
        assert_eq!(document.delete_char_before(0, 4), Some((0, 3)));
        assert_eq!(document.line(0), Some("aé+z"));
        assert!(!document.delete_char_forward(3, 0));
    }

    #[test]
    fn render_state_is_refreshed_once_with_document_results() {
        let document = Document::from_lines(vec!["tax = 20%".into(), "100 + tax".into()]);

        assert!(document.variable_names().variables.contains("tax"));
        assert_eq!(document.result_text(1), Some("120"));
        assert!(document.max_result_width() >= 3);
    }
}
