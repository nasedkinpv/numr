//! Application state and logic

use crate::config::Config;
use crate::documents::{self, Library, LibraryError};
use crate::line_layout::{measure_wrapped_cursor, wrapped_height};
use crate::persistence::atomic_write;
use crate::picker::{PendingAction, Picker, PickerMode};
use numr_core::{
    refresh::RefreshState, Decimal, DisplayOptions, Engine, FetchConfig, RateError, Value,
};
use numr_editor::{char_to_byte_idx, Names};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// ========================================
// Status Display Constants
// ========================================

/// Status message for successful save
pub(crate) const STATUS_SAVED: &str = "Saved";
pub(crate) const STATUS_RATES_UNAVAILABLE: &str = "Rates unavailable";

/// Timeout for "Saved" status message
const STATUS_SAVED_TIMEOUT: Duration = Duration::from_millis(1500);

/// Timeout for general status messages
const STATUS_TIMEOUT: Duration = Duration::from_millis(3000);

/// Horizontal scroll margin (keep cursor this many chars from edge)
const CURSOR_MARGIN: usize = 5;

/// Application state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Insert,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FetchStatus {
    Idle,
    Fetching,
    Success,
    Error(String),
}

/// Pending command for multi-key sequences (like dd, gg)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PendingCommand {
    #[default]
    None,
    Delete, // Waiting for second 'd' to complete 'dd'
    Go,     // Waiting for second 'g' to complete 'gg'
}

// Re-export KeybindingMode so main.rs can use it
pub use crate::config::KeybindingMode;

/// Get character count of a string (not byte count)
fn char_count(s: &str) -> usize {
    s.chars().count()
}

struct Document {
    lines: Vec<String>,
    results: Vec<Value>,
    render_state: DocumentRenderState,
    path: Option<PathBuf>,
    dirty: bool,
    persist_rates: bool,
    /// Add an empty editing line after the content when loading (`open_at_end`)
    trailing_empty_line: bool,
    /// Whether the last line is that added line, still untouched. It is not
    /// part of the saved document.
    transient_line: bool,
    engine: Engine,
    display_options: DisplayOptions,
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
            engine: Engine::new(),
            display_options: DisplayOptions::default(),
        };
        document.refresh_results();
        document
    }

    #[cfg(test)]
    fn from_lines(lines: Vec<String>) -> Self {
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
            engine: Engine::new(),
            display_options: DisplayOptions::default(),
        };
        document.refresh_results();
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
            self.dirty = false;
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
            self.dirty = false;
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
        self.dirty = false;
        Ok(())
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

    pub fn delete_line(&mut self, line: usize) -> usize {
        if self.lines.len() > 1 && line < self.lines.len() {
            self.lines.remove(line);
            self.recalculate();
            line.min(self.lines.len().saturating_sub(1))
        } else {
            self.lines[0].clear();
            self.recalculate();
            0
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

    pub fn delete_to_line_end(&mut self, line: usize, char_col: usize) -> bool {
        if line < self.lines.len() {
            let byte_idx = char_to_byte_idx(&self.lines[line], char_col);
            self.lines[line].truncate(byte_idx);
            self.recalculate();
            true
        } else {
            false
        }
    }

    /// Replace the document with one empty line. The file on disk is untouched until the
    /// next save, so quitting without saving still recovers the old contents.
    pub fn clear(&mut self) {
        self.lines = vec![String::new()];
        self.recalculate();
    }

    #[cfg(test)]
    fn set_lines(&mut self, lines: Vec<String>) {
        self.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        self.refresh_results();
        self.dirty = false;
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

struct ViewState {
    cursor_x: usize,
    cursor_y: usize,
    viewport_x: usize,
    viewport_y: usize,
    viewport_width: usize,
    viewport_height: usize,
}

impl ViewState {
    fn sync_after_wrap_toggle(&mut self, wrap_mode: bool, doc: &Document) {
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

            let margin = CURSOR_MARGIN.min(self.viewport_width / 4);
            if self.cursor_x < self.viewport_x + margin {
                self.viewport_x = self.cursor_x.saturating_sub(margin);
            } else if self.cursor_x >= self.viewport_x + self.viewport_width.saturating_sub(margin)
            {
                self.viewport_x = self
                    .cursor_x
                    .saturating_sub(self.viewport_width.saturating_sub(margin + 1));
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

/// Only a missing destination is new. A dangling symlink or an inaccessible
/// file must not be silently replaced on save.
fn is_new_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// What a document operation does with unsaved changes of the open document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedChanges {
    /// Keep the modified document open and fail with `DocumentError::Unsaved`
    Refuse,
    /// Drop the changes
    Discard,
}

#[derive(Debug)]
pub enum DocumentError {
    /// The open document has unsaved changes
    Unsaved,
    /// The operation does not apply to the open document
    Open,
    Library(LibraryError),
    Io(io::Error),
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocumentError::Unsaved => f.write_str("the open document has unsaved changes"),
            DocumentError::Open => f.write_str("the document is open"),
            DocumentError::Library(error) => write!(f, "{error}"),
            DocumentError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DocumentError {}

impl From<LibraryError> for DocumentError {
    fn from(error: LibraryError) -> Self {
        DocumentError::Library(error)
    }
}

impl From<io::Error> for DocumentError {
    fn from(error: io::Error) -> Self {
        DocumentError::Io(error)
    }
}

pub struct App {
    document: Document,
    view: ViewState,
    pub mode: InputMode,
    pub keybinding_mode: KeybindingMode,
    pub pending: PendingCommand,
    pub debug_mode: bool,
    pub wrap_mode: bool,
    pub fetch_status: FetchStatus,
    pub fetch_start: Option<Instant>,
    /// Freshness of the rates in use and pacing of retries while offline
    rate_refresh: RefreshState,
    pub status_message: Option<String>,
    pub status_start: Option<Instant>,
    pub show_help: bool,
    pub help_scroll: usize,
    pub show_line_numbers: bool,
    pub show_header: bool,
    pub show_quit_confirmation: bool,
    load_failed: bool,
    /// Documents popup (Ctrl+O), when open
    pub picker: Option<Picker>,
    /// The document numr started with, pinned first in the popup
    start_path: Option<PathBuf>,
    config: Config,
    /// CoinGecko ids of the `[crypto]` entries registered on the document engine
    crypto_ids: std::collections::BTreeMap<String, String>,
}

impl App {
    pub fn new(path: Option<PathBuf>, config: Config) -> Self {
        let keybinding_mode = config.preferences.keybinding_mode;
        let mode = match keybinding_mode {
            KeybindingMode::Standard => InputMode::Insert,
            KeybindingMode::Vim => InputMode::Normal,
        };
        let wrap_mode = config.preferences.wrap_mode;
        let show_line_numbers = config.preferences.show_line_numbers;
        let show_header = config.preferences.show_header;
        let debug_mode = config.preferences.debug_mode;

        let mut app = Self {
            start_path: path.clone(),
            document: Document::new(path),
            config,
            keybinding_mode,
            mode,
            wrap_mode,
            show_line_numbers,
            show_header,
            debug_mode,
            ..Self::default()
        };

        app.document.trailing_empty_line = app.config.preferences.open_at_end;
        app.document.display_options = DisplayOptions {
            decimals: app.config.preferences.decimals,
        };
        // Configured crypto must exist before the cache load, so its cached rates apply.
        let crypto =
            numr_core::crypto::apply_crypto_config(&mut app.document.engine, &app.config.crypto);
        app.crypto_ids = crypto.coingecko_ids;
        app.document.refresh_results();
        if let Some(warning) = crypto.warnings.first() {
            app.set_status(warning);
        }

        match app.document.load_rates_from_cache() {
            Ok(age) => app.rate_refresh = RefreshState::from_cache_age(age),
            Err(error) => app.set_status(&format!("Rates cache error: {error}")),
        }

        if let Some(path) = app.document.path() {
            if !is_new_file(path) {
                if app.load().is_err() {
                    app.load_failed = true;
                    app.set_status("Load failed");
                } else {
                    app.move_to_start_position();
                }
            }
        }
        app
    }

    pub fn lines(&self) -> &[String] {
        self.document.lines()
    }

    pub fn path(&self) -> Option<&Path> {
        self.document.path()
    }

    pub fn is_dirty(&self) -> bool {
        self.document.dirty()
    }

    pub fn cursor_x(&self) -> usize {
        self.view.cursor_x()
    }

    pub fn cursor_y(&self) -> usize {
        self.view.cursor_y()
    }

    pub fn viewport_x(&self) -> usize {
        self.view.viewport_x()
    }

    pub fn viewport_y(&self) -> usize {
        self.view.viewport_y()
    }

    #[cfg(test)]
    pub(crate) fn set_lines_for_test(&mut self, lines: Vec<String>) {
        self.document.set_lines(lines);
    }

    /// Load lines from the file
    pub fn load(&mut self) -> io::Result<()> {
        self.document.load()
    }

    /// Save lines to the file
    pub fn save(&mut self) -> io::Result<()> {
        self.document.save()?;
        self.load_failed = false;
        Ok(())
    }

    /// Whether quitting saves a modified document instead of asking.
    pub fn autosave_on_quit(&self) -> bool {
        self.config.preferences.autosave_on_quit && !self.load_failed
    }

    #[cfg(test)]
    pub(crate) fn set_autosave_on_quit_for_test(&mut self, enabled: bool) {
        self.config.preferences.autosave_on_quit = enabled;
    }

    /// Save current preferences to config file
    fn save_config(&mut self) {
        self.config.preferences.keybinding_mode = self.keybinding_mode;
        self.config.preferences.wrap_mode = self.wrap_mode;
        self.config.preferences.show_line_numbers = self.show_line_numbers;
        self.config.preferences.show_header = self.show_header;
        self.config.preferences.debug_mode = self.debug_mode;
        if let Err(error) = self.config.save() {
            self.set_status(&format!("Config error: {error}"));
        }
    }

    /// Build fetch configuration for exchange-rate APIs from persisted settings.
    pub fn fetch_config(&self) -> FetchConfig {
        let mut fetch = FetchConfig::from(&self.config.api);
        fetch.extra_coingecko_ids.clone_from(&self.crypto_ids);
        fetch
    }

    /// Update viewport dimensions and keep the cursor visible within them.
    pub fn set_viewport_size(&mut self, width: usize, height: usize) {
        self.view
            .set_viewport_size(width, height, &self.document, self.wrap_mode);
    }

    /// Toggle debug mode
    pub fn toggle_debug(&mut self) {
        self.debug_mode = !self.debug_mode;
        self.save_config();
    }

    /// Toggle wrap mode
    pub fn toggle_wrap(&mut self) {
        self.wrap_mode = !self.wrap_mode;
        self.view
            .sync_after_wrap_toggle(self.wrap_mode, &self.document);
        self.save_config();
    }

    /// Set a temporary status message
    pub fn set_status(&mut self, msg: &str) {
        self.status_message = Some(msg.to_string());
        self.status_start = Some(Instant::now());
    }

    /// Time until the status message expires; None when there is no message.
    fn status_remaining(&self) -> Option<Duration> {
        let timeout = if self.status_message.as_deref()? == STATUS_SAVED {
            STATUS_SAVED_TIMEOUT
        } else {
            STATUS_TIMEOUT
        };
        Some(timeout.saturating_sub(self.status_start?.elapsed()))
    }

    /// Clear the status message if it has expired.
    pub fn clear_status_if_expired(&mut self) -> bool {
        let expired = self.status_remaining() == Some(Duration::ZERO);
        if expired {
            self.status_message = None;
            self.status_start = None;
        }
        expired
    }

    /// Whether time alone can change the next rendered frame.
    pub fn has_active_animation(&self) -> bool {
        self.fetch_status == FetchStatus::Fetching
    }

    /// Time until the shared refresh policy wants new rates for this document.
    fn rates_next_check(&self) -> Option<Duration> {
        let engine = &self.document.engine;
        self.rate_refresh.next_check(engine, engine.rate_needs())
    }

    /// Whether an automatic rate fetch should start now: nothing is in flight and the
    /// refresh policy finds the rates too old for the currencies the document names.
    pub fn rates_refresh_due(&self) -> bool {
        self.fetch_status != FetchStatus::Fetching
            && self.rates_next_check() == Some(Duration::ZERO)
    }

    /// Whole minutes since the rates in use were fetched.
    pub fn rates_age_minutes(&self) -> Option<u64> {
        let engine = &self.document.engine;
        if !engine.rate_snapshot().covers(engine.rate_needs()) {
            return None;
        }
        self.rate_refresh.age().map(|age| age.as_secs() / 60)
    }

    /// Duration until the rates age label changes, the rates expire or a retry is allowed.
    fn rates_wakeup(&self) -> Option<Duration> {
        let minute = Duration::from_secs(60);
        let next_minute = self
            .rate_refresh
            .age()
            .map(|age| minute - Duration::from_nanos((age.as_nanos() % minute.as_nanos()) as u64));
        // While a fetch runs the policy still reports "due"; the fetch result wakes us.
        let due = (self.fetch_status != FetchStatus::Fetching)
            .then(|| self.rates_next_check())
            .flatten();
        match (next_minute, due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Duration until animation, status expiry or the rates timer can change the next frame.
    pub fn next_wakeup(&self) -> Option<Duration> {
        let animation = self
            .has_active_animation()
            .then_some(Duration::from_millis(80));
        [animation, self.status_remaining(), self.rates_wakeup()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Toggle help popup
    pub fn toggle_help(&mut self) {
        self.show_help = !self.show_help;
        if self.show_help {
            self.help_scroll = 0;
        }
    }

    /// Scroll help popup up
    pub fn help_scroll_up(&mut self) {
        self.help_scroll = self.help_scroll.saturating_sub(1);
    }

    /// Scroll help popup down
    pub fn help_scroll_down(&mut self, max_scroll: usize) {
        if self.help_scroll < max_scroll {
            self.help_scroll += 1;
        }
    }

    /// Toggle line numbers
    pub fn toggle_line_numbers(&mut self) {
        self.show_line_numbers = !self.show_line_numbers;
        self.save_config();
    }

    /// Toggle header visibility
    pub fn toggle_header(&mut self) {
        self.show_header = !self.show_header;
        self.save_config();
    }

    /// Page up
    pub fn page_up(&mut self) {
        self.view.page_up(&self.document, self.wrap_mode);
    }

    /// Page down
    pub fn page_down(&mut self) {
        self.view.page_down(&self.document, self.wrap_mode);
    }

    /// Insert a character at cursor position
    pub fn insert_char(&mut self, c: char) {
        let line = self.view.cursor_y;
        let char_col = self.view.cursor_x;
        if self.document.insert_char(line, char_col, c) {
            self.view.cursor_x += 1;
            self.view
                .ensure_cursor_visible(&self.document, self.wrap_mode);
        }
    }

    /// Delete character before cursor
    pub fn delete_char(&mut self) {
        let line = self.view.cursor_y;
        let char_col = self.view.cursor_x;
        if let Some((new_y, new_x)) = self.document.delete_char_before(line, char_col) {
            self.view.cursor_y = new_y;
            self.view.cursor_x = new_x;
            self.view
                .ensure_cursor_visible(&self.document, self.wrap_mode);
        }
    }

    /// Delete character after cursor
    pub fn delete_char_forward(&mut self) {
        if self
            .document
            .delete_char_forward(self.view.cursor_y, self.view.cursor_x)
        {
            self.view
                .ensure_cursor_visible(&self.document, self.wrap_mode);
        }
    }

    /// Delete whitespace and the previous word, matching terminal Alt+Backspace/Ctrl+W.
    pub fn delete_word_backward(&mut self) {
        if self.view.cursor_x == 0 {
            self.delete_char();
            return;
        }

        while self.view.cursor_x > 0
            && self
                .document
                .line(self.view.cursor_y)
                .and_then(|line| line.chars().nth(self.view.cursor_x - 1))
                .is_some_and(char::is_whitespace)
        {
            self.delete_char();
        }
        while self.view.cursor_x > 0
            && self
                .document
                .line(self.view.cursor_y)
                .and_then(|line| line.chars().nth(self.view.cursor_x - 1))
                .is_some_and(|c| !c.is_whitespace())
        {
            self.delete_char();
        }
    }

    /// Delete from the cursor to the beginning of the current line.
    pub fn delete_to_line_start(&mut self) {
        while self.view.cursor_x > 0 {
            self.delete_char();
        }
    }

    /// Clear the whole document (Ctrl+n)
    pub fn clear_document(&mut self) {
        self.document.clear();
        self.view.move_to_first_line(&self.document, self.wrap_mode);
        self.set_status("Document cleared; quit without saving to restore the file");
    }

    /// Delete the current line
    pub fn delete_line(&mut self) {
        self.view.cursor_y = self.document.delete_line(self.view.cursor_y);
        self.view.cursor_x = 0;
        self.view
            .ensure_cursor_visible(&self.document, self.wrap_mode);
    }

    /// Insert a new line
    pub fn new_line(&mut self) {
        if let Some((new_y, new_x)) = self
            .document
            .new_line(self.view.cursor_y, self.view.cursor_x)
        {
            self.view.cursor_y = new_y;
            self.view.cursor_x = new_x;
            self.view
                .ensure_cursor_visible(&self.document, self.wrap_mode);
        }
    }

    /// Move cursor up
    pub fn move_up(&mut self) {
        self.view.move_up(&self.document, self.wrap_mode);
    }

    /// Move cursor down
    pub fn move_down(&mut self) {
        self.view.move_down(&self.document, self.wrap_mode);
    }

    /// Calculate wrapped height of a line
    #[cfg(test)]
    pub fn get_wrapped_height(&self, text: &str) -> usize {
        self.view
            .get_wrapped_height(text, self.document.variable_names())
    }

    /// Get cursor position within wrapped line: (row_offset_within_line, x_position)
    #[cfg(test)]
    pub fn get_cursor_wrapped_position(&self) -> (usize, usize) {
        self.view.get_cursor_wrapped_position(&self.document)
    }

    /// Move cursor left
    pub fn move_left(&mut self) {
        self.view.move_left(&self.document, self.wrap_mode);
    }

    /// Move cursor right
    pub fn move_right(&mut self) {
        self.view.move_right(&self.document, self.wrap_mode);
    }

    /// Move to start of current line
    pub fn move_to_line_start(&mut self) {
        self.view.move_to_line_start(&self.document, self.wrap_mode);
    }

    /// Move to end of current line
    pub fn move_to_line_end(&mut self) {
        self.view.move_to_line_end(&self.document, self.wrap_mode);
    }

    /// Move to first line (gg in vim)
    pub fn move_to_first_line(&mut self) {
        self.view.move_to_first_line(&self.document, self.wrap_mode);
    }

    /// Move to last line (G in vim)
    pub fn move_to_last_line(&mut self) {
        self.view.move_to_last_line(&self.document, self.wrap_mode);
    }

    /// Delete from cursor to end of line (D in vim)
    pub fn delete_to_line_end(&mut self) {
        if self
            .document
            .delete_to_line_end(self.view.cursor_y, self.view.cursor_x)
        {
            self.view
                .ensure_cursor_visible(&self.document, self.wrap_mode);
        }
    }

    /// Move to next word start (w in vim)
    pub fn move_word_forward(&mut self) {
        self.view.move_word_forward(&self.document, self.wrap_mode);
    }

    /// Move to previous word start (b in vim)
    pub fn move_word_backward(&mut self) {
        self.view.move_word_backward(&self.document, self.wrap_mode);
    }

    /// Move to end of word (e in vim)
    pub fn move_word_end(&mut self) {
        self.view.move_word_end(&self.document, self.wrap_mode);
    }

    /// Join the current line with the next line, inserting a single space when needed.
    pub fn join_with_next_line(&mut self) {
        self.move_to_line_end();
        let join_col = self.view.cursor_x;
        self.delete_char_forward();

        let line = self.document.line(self.view.cursor_y).unwrap_or("");
        let char_before = join_col.checked_sub(1).and_then(|i| line.chars().nth(i));
        let char_after = line.chars().nth(join_col);
        let needs_space =
            char_before.is_some_and(|c| c != ' ') && char_after.is_some_and(|c| c != ' ');
        if needs_space {
            self.insert_char(' ');
        }
    }

    /// Toggle keybinding mode between Vim and Standard
    pub fn toggle_keybinding_mode(&mut self) {
        self.keybinding_mode = match self.keybinding_mode {
            KeybindingMode::Vim => {
                self.mode = InputMode::Insert;
                KeybindingMode::Standard
            }
            KeybindingMode::Standard => {
                self.mode = InputMode::Normal;
                KeybindingMode::Vim
            }
        };
        self.save_config();
    }

    /// Get totals grouped by type (currency, unit, etc.)
    pub fn totals_text(&self) -> &str {
        self.document.totals_text()
    }

    pub fn variable_names(&self) -> &Names {
        self.document.variable_names()
    }

    pub fn result_text(&self, line_idx: usize) -> Option<&str> {
        self.document.result_text(line_idx)
    }

    pub fn max_result_width(&self) -> usize {
        self.document.max_result_width()
    }

    /// Get errors for the current line (for debug panel)
    pub fn current_line_error(&self) -> Option<&str> {
        self.document.current_line_error(self.view.cursor_y)
    }

    /// Update exchange rates and save to cache
    pub fn update_rates(&mut self, result: Result<numr_core::FetchResult, String>) {
        let applied = result.and_then(|fetch| {
            self.document
                .update_rates(&fetch.rates)
                .map_err(|error| error.to_string())?;
            Ok(fetch)
        });
        match applied {
            Ok(fetch_result) => {
                let cache_error = if self.document.persist_rates {
                    self.document
                        .engine
                        .save_rates_to_cache(&fetch_result.rates)
                        .err()
                } else {
                    None
                };
                self.fetch_status = FetchStatus::Success;
                self.rate_refresh.succeeded();
                match (fetch_result.warning.as_deref(), cache_error) {
                    (Some(warning), Some(error)) => {
                        self.set_status(&format!("Rates partial: {warning}; cache: {error}"));
                    }
                    (Some(warning), None) => {
                        self.set_status(&format!("Rates partial: {warning}"));
                    }
                    (None, Some(error)) => {
                        self.set_status(&format!("Rates cache error: {error}"));
                    }
                    (None, None) => {}
                }
            }
            Err(e) => {
                self.fetch_status = FetchStatus::Error(e);
                self.rate_refresh.failed();
                self.set_status(STATUS_RATES_UNAVAILABLE);
            }
        }
    }
}

/// Document operations, independent of any UI; the documents popup uses them.
impl App {
    /// Open another document. With `UnsavedChanges::Refuse`, a modified document
    /// stays open and `DocumentError::Unsaved` is returned: save it, or retry with
    /// `UnsavedChanges::Discard`. On a load error the current document stays open.
    pub fn open_document(
        &mut self,
        path: PathBuf,
        unsaved: UnsavedChanges,
    ) -> Result<(), DocumentError> {
        if self.is_open(&path) {
            return Ok(());
        }
        self.check_unsaved(unsaved)?;
        self.document.open(path)?;
        // The file that failed to load, if any, is no longer the open one.
        self.load_failed = false;
        self.move_to_start_position();
        Ok(())
    }

    /// Where the cursor starts in a document that was just opened.
    fn move_to_start_position(&mut self) {
        if self.config.preferences.open_at_end {
            self.move_to_last_line();
        } else {
            self.move_to_first_line();
        }
    }

    /// Create an empty document called `name` in `library` and open it.
    /// Never overwrites an existing document.
    pub fn create_document(
        &mut self,
        library: &Library,
        name: &str,
        unsaved: UnsavedChanges,
    ) -> Result<PathBuf, DocumentError> {
        self.check_unsaved(unsaved)?;
        let path = library.write_new(name, b"")?;
        self.open_document(path.clone(), UnsavedChanges::Discard)?;
        Ok(path)
    }

    /// Save the open document as a new document called `name` in `library` and
    /// keep editing it there; the previous file is left as it was last saved.
    /// Never overwrites an existing document.
    pub fn save_document_as(
        &mut self,
        library: &Library,
        name: &str,
    ) -> Result<PathBuf, DocumentError> {
        let path = library.write_new(name, self.document.contents().as_bytes())?;
        self.document.path = Some(path.clone());
        self.document.dirty = false;
        self.load_failed = false;
        Ok(path)
    }

    /// Rename a document of `library`; the open document keeps being edited
    /// under its new name. Never overwrites an existing document.
    pub fn rename_document(
        &mut self,
        library: &Library,
        path: &Path,
        name: &str,
    ) -> Result<PathBuf, DocumentError> {
        let open = self.is_open(path);
        let renamed = library.rename(path, name)?;
        if open {
            self.document.path = Some(renamed.clone());
        }
        Ok(renamed)
    }

    /// Delete a document of `library`. The open document cannot be deleted:
    /// open another one first.
    pub fn delete_document(&mut self, library: &Library, path: &Path) -> Result<(), DocumentError> {
        if self.is_open(path) {
            return Err(DocumentError::Open);
        }
        library.delete(path)?;
        Ok(())
    }

    fn is_open(&self, path: &Path) -> bool {
        self.document
            .path()
            .is_some_and(|open| documents::same_file(open, path))
    }

    fn check_unsaved(&self, unsaved: UnsavedChanges) -> Result<(), DocumentError> {
        if unsaved == UnsavedChanges::Refuse && self.is_dirty() {
            return Err(DocumentError::Unsaved);
        }
        Ok(())
    }
}

/// The documents popup (Ctrl+O), built on the document operations above.
impl App {
    /// Name of the open document, shown in the footer when it is not the start one.
    pub fn document_name(&self) -> Option<&str> {
        let path = self.document.path()?;
        if Some(path) == self.start_path.as_deref() {
            return None;
        }
        path.file_stem().and_then(|stem| stem.to_str())
    }

    /// Open the documents popup listing the `docs` folder of the config directory.
    pub fn open_picker(&mut self) {
        match documents::docs_dir() {
            Some(dir) => self.open_picker_in(Library::new(dir)),
            None => self.set_status("No folder for documents"),
        }
    }

    pub(crate) fn open_picker_in(&mut self, library: Library) {
        self.picker = Some(Picker::new(library));
        self.reload_picker();
    }

    fn reload_picker(&mut self) {
        let Some(mut picker) = self.picker.take() else {
            return;
        };
        picker.reload(self.start_path.as_deref());
        let mut engine = Engine::new();
        numr_core::crypto::apply_crypto_config(&mut engine, &self.config.crypto);
        let _ = engine.load_rates_from_cache();
        let options = self.document.display_options;
        picker.totals = picker
            .entries
            .iter()
            .map(|entry| {
                fs::read_to_string(&entry.path)
                    .map(|content| {
                        engine
                            .evaluate_document(&content)
                            .totals
                            .iter()
                            .map(|value| value.format_with_options(options))
                            .collect::<Vec<_>>()
                            .join("  ")
                    })
                    .unwrap_or_default()
            })
            .collect();
        self.picker = Some(picker);
    }

    fn picker_message(&mut self, message: impl Into<String>) {
        if let Some(picker) = &mut self.picker {
            picker.message = Some(message.into());
        }
    }

    fn set_picker_mode(&mut self, mode: PickerMode) {
        if let Some(picker) = &mut self.picker {
            picker.mode = mode;
            picker.message = None;
        }
    }

    pub fn close_picker(&mut self) {
        self.picker = None;
    }

    /// Enter: open the selected document, create one named as the filter,
    /// or confirm the current prompt.
    pub fn picker_confirm(&mut self) {
        let Some(picker) = &self.picker else { return };
        match picker.mode.clone() {
            PickerMode::Browse => match picker.selected_entry() {
                Some(entry) => self.run_pending(PendingAction::Open(entry.path.clone())),
                None => self.picker_new(),
            },
            PickerMode::SaveAs => self.picker_save_as(),
            PickerMode::Rename { from } => self.picker_rename(&from),
            PickerMode::ConfirmDelete { path, name } => self.delete_now(&path, &name),
            PickerMode::Unsaved { .. } => {}
        }
    }

    /// Create an empty document named as the filter text and open it.
    pub fn picker_new(&mut self) {
        let Some(picker) = &self.picker else { return };
        let name = picker.query.clone();
        self.run_pending(PendingAction::Create(name));
    }

    /// Open or create a document. With unsaved changes, save them when
    /// `autosave_on_quit` is on; otherwise ask whether to save or discard.
    fn run_pending(&mut self, action: PendingAction) {
        if self.is_dirty() && self.autosave_on_quit() {
            if let Err(error) = self.save() {
                return self.picker_message(format!("Save failed: {error}"));
            }
        }
        self.run_action(action, UnsavedChanges::Refuse);
    }

    fn run_action(&mut self, action: PendingAction, unsaved: UnsavedChanges) {
        let Some(library) = self.picker.as_ref().map(|picker| picker.library.clone()) else {
            return;
        };
        let result = match &action {
            PendingAction::Open(path) => self.open_document(path.clone(), unsaved),
            PendingAction::Create(name) => {
                self.create_document(&library, name, unsaved).map(|_| ())
            }
        };
        match result {
            Ok(()) => {
                self.close_picker();
                let name = self.document_name().unwrap_or("start document").to_string();
                self.set_status(&format!("Opened {name}"));
            }
            Err(DocumentError::Unsaved) => {
                self.set_picker_mode(PickerMode::Unsaved { then: action });
            }
            Err(error) => self.picker_message(format!("Failed: {error}")),
        }
    }

    /// Answer to the unsaved-changes prompt: save or discard, then continue.
    pub fn picker_resolve_unsaved(&mut self, save: bool) {
        let Some(PickerMode::Unsaved { then }) = self.picker.as_ref().map(|p| p.mode.clone())
        else {
            return;
        };
        if save {
            if let Err(error) = self.save() {
                return self.picker_message(format!("Save failed: {error}"));
            }
        }
        self.set_picker_mode(PickerMode::Browse);
        self.run_action(then, UnsavedChanges::Discard);
    }

    /// Ctrl+S: ask for a name to save the open document under.
    pub fn picker_start_save_as(&mut self) {
        if let Some(picker) = &mut self.picker {
            picker.input = picker.query.clone();
        }
        self.set_picker_mode(PickerMode::SaveAs);
    }

    /// Ctrl+R: ask for the new name of the selected document.
    pub fn picker_start_rename(&mut self) {
        let Some(entry) = self
            .picker
            .as_ref()
            .and_then(|p| p.selected_entry().cloned())
        else {
            return;
        };
        if entry.is_start {
            return self.picker_message("The start document cannot be renamed");
        }
        if let Some(picker) = &mut self.picker {
            picker.input = entry.name;
        }
        self.set_picker_mode(PickerMode::Rename { from: entry.path });
    }

    fn picker_save_as(&mut self) {
        let Some(picker) = &self.picker else { return };
        let (library, name) = (picker.library.clone(), picker.input.clone());
        match self.save_document_as(&library, &name) {
            Ok(_) => {
                self.close_picker();
                let name = self.document_name().unwrap_or_default().to_string();
                self.set_status(&format!("Saved as {name}"));
            }
            Err(error) => self.picker_message(format!("Save failed: {error}")),
        }
    }

    fn picker_rename(&mut self, from: &Path) {
        let Some(picker) = &self.picker else { return };
        let (library, name) = (picker.library.clone(), picker.input.clone());
        match self.rename_document(&library, from, &name) {
            Ok(path) => {
                if let Some(picker) = &mut self.picker {
                    picker.query.clear();
                }
                self.set_picker_mode(PickerMode::Browse);
                self.reload_picker();
                let name = library.name_of(&path).unwrap_or_default();
                self.picker_message(format!("Renamed to {name}"));
            }
            Err(error) => self.picker_message(format!("Rename failed: {error}")),
        }
    }

    /// Ctrl+D: delete the selected document, after asking unless
    /// `delete_without_confirmation` is set.
    pub fn picker_delete(&mut self) {
        let Some(entry) = self
            .picker
            .as_ref()
            .and_then(|p| p.selected_entry().cloned())
        else {
            return;
        };
        if entry.is_start {
            return self.picker_message("The start document cannot be deleted");
        }
        if self.config.preferences.delete_without_confirmation {
            self.delete_now(&entry.path, &entry.name);
        } else {
            self.set_picker_mode(PickerMode::ConfirmDelete {
                path: entry.path,
                name: entry.name,
            });
        }
    }

    fn delete_now(&mut self, path: &Path, name: &str) {
        let Some(library) = self.picker.as_ref().map(|picker| picker.library.clone()) else {
            return;
        };
        self.set_picker_mode(PickerMode::Browse);
        if self.is_open(path) {
            // Deleting the open document drops its changes: go back to the start document.
            let Some(start) = self.start_path.clone() else {
                return self.picker_message("Open another document first");
            };
            if let Err(error) = self.open_document(start, UnsavedChanges::Discard) {
                return self.picker_message(format!("Delete failed: {error}"));
            }
        }
        if let Err(error) = self.delete_document(&library, path) {
            return self.picker_message(format!("Delete failed: {error}"));
        }
        self.reload_picker();
        self.picker_message(format!("Deleted {name}"));
    }

    /// Esc: leave a prompt, or close the popup.
    pub fn picker_cancel(&mut self) {
        match &self.picker {
            Some(picker) if picker.mode != PickerMode::Browse => {
                self.set_picker_mode(PickerMode::Browse);
            }
            _ => self.close_picker(),
        }
    }

    pub fn picker_type(&mut self, c: char) {
        if let Some(picker) = &mut self.picker {
            if picker.is_typing() {
                picker.field_mut().push(c);
                picker.message = None;
                picker.selected = 0;
            }
        }
    }

    pub fn picker_backspace(&mut self) {
        if let Some(picker) = &mut self.picker {
            if picker.is_typing() {
                picker.field_mut().pop();
                picker.message = None;
                picker.clamp_selection();
            }
        }
    }

    pub fn picker_move(&mut self, delta: isize) {
        if let Some(picker) = &mut self.picker {
            picker.move_selection(delta);
        }
    }
}

impl Default for App {
    fn default() -> Self {
        Self {
            document: Document::default(),
            crypto_ids: std::collections::BTreeMap::new(),
            view: ViewState::default(),
            mode: InputMode::Normal,
            keybinding_mode: KeybindingMode::Vim,
            pending: PendingCommand::None,
            debug_mode: false,
            wrap_mode: false,
            fetch_status: FetchStatus::Idle,
            fetch_start: None,
            rate_refresh: RefreshState::default(),
            status_message: None,
            status_start: None,
            show_help: false,
            help_scroll: 0,
            show_line_numbers: false,
            show_header: false,
            show_quit_confirmation: false,
            load_failed: false,
            picker: None,
            start_path: None,
            config: Config::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clear_document_leaves_one_dirty_empty_line() {
        let mut app = super::App::default();
        app.set_lines_for_test(vec!["x = 1".into(), "x * 2".into()]);
        app.move_to_last_line();
        app.clear_document();
        assert_eq!(app.document.lines(), [String::new()]);
        assert!(app.document.dirty());
        assert_eq!((app.view.cursor_y, app.view.cursor_x), (0, 0));
    }

    use super::*;
    use ratatui::widgets::{Paragraph, Wrap};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory(test_name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "numr-document-{test_name}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn open_at_end_starts_on_an_empty_last_line_and_keeps_files_unchanged() {
        let directory = temporary_directory("open-at-end");
        let path = directory.join("calculation.numr");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "1 + 1\n\n€20\n").unwrap();

        let mut config = Config::default();
        config.preferences.open_at_end = true;
        let mut app = App::new(Some(path.clone()), config);
        assert_eq!(app.lines(), ["1 + 1", "", "€20", ""]);
        assert_eq!(app.cursor_y(), 3);
        assert!(!app.is_dirty());
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "1 + 1\n\n€20\n");

        // Trailing blank lines saved on purpose survive a round trip, and the
        // cursor lands on the last one instead of a new line.
        fs::write(&path, "x = 1\n\n\n").unwrap();
        let mut config = Config::default();
        config.preferences.open_at_end = true;
        let mut app = App::new(Some(path.clone()), config.clone());
        assert_eq!(app.lines(), ["x = 1", "", ""]);
        assert_eq!(app.cursor_y(), 2);
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "x = 1\n\n\n");

        // Text typed on the transient line is saved; new trailing lines are kept.
        fs::write(&path, "x = 1\n").unwrap();
        let mut app = App::new(Some(path.clone()), config.clone());
        app.insert_char('2');
        app.new_line();
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "x = 1\n2\n\n");

        // Edits elsewhere do not turn the transient line into a saved one.
        fs::write(&path, "1\n2\n").unwrap();
        let mut app = App::new(Some(path.clone()), config.clone());
        app.move_to_first_line();
        app.new_line();
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "\n1\n2\n");

        // A blank line the user added stays, even if the line count is unchanged.
        fs::write(&path, "1\n2\n").unwrap();
        let mut app = App::new(Some(path.clone()), config.clone());
        app.move_to_first_line();
        app.delete_line();
        app.move_to_last_line();
        app.insert_char('9');
        app.new_line();
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "2\n9\n\n");

        // Documents opened later follow the preference too.
        let other = directory.join("other.numr");
        fs::write(&other, "1\n2\n").unwrap();
        app.open_document(other, UnsavedChanges::Refuse).unwrap();
        assert_eq!(app.cursor_y(), 2);

        // Off by default: the document opens at the top, as before.
        fs::write(&path, "1 + 1\n\n€20\n").unwrap();
        let app = App::new(Some(path.clone()), Config::default());
        assert_eq!(app.lines(), ["1 + 1", "", "€20"]);
        assert_eq!(app.cursor_y(), 0);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_load_requires_confirmation_even_with_autosave() {
        let path = temporary_directory("unreadable");
        let original = b"\xfforiginal";
        fs::write(&path, original).unwrap();
        let mut config = Config::default();
        config.preferences.autosave_on_quit = true;
        let mut app = App::new(Some(path.clone()), config);
        app.insert_char('7');
        assert!(matches!(
            crate::handlers::handle_quit(&mut app),
            crate::handlers::QuitResult::ShowConfirmation
        ));
        assert!(app.is_dirty());
        assert_eq!(fs::read(&path).unwrap(), original);
        app.save().unwrap();
        assert!(app.autosave_on_quit());
        fs::remove_file(path).unwrap();
    }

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

    #[test]
    fn test_default_app_starts_clean() {
        let app = App::default();
        assert!(!app.is_dirty());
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

    #[test]
    fn animation_only_runs_for_time_varying_status() {
        let mut app = App::default();
        assert!(!app.has_active_animation());
        assert!(app.next_wakeup().is_none());

        app.set_status("Saved");
        assert!(!app.has_active_animation());
        assert!(app.next_wakeup().is_some());

        app.fetch_status = FetchStatus::Fetching;
        assert!(app.has_active_animation());
        assert!(app
            .next_wakeup()
            .is_some_and(|delay| delay <= Duration::from_millis(80)));

        app.status_start = Some(Instant::now() - Duration::from_secs(4));
        assert!(app.clear_status_if_expired());
        assert!(app.has_active_animation());
    }

    #[test]
    fn test_update_rates_success_updates_results() {
        let mut app = App {
            document: Document::from_lines(vec!["1 BTC in USD".to_string()]),
            ..Default::default()
        };

        // Simulate successful fetch with a specific rate
        let mut rates = std::collections::HashMap::new();
        rates.insert("BTC".to_string(), Decimal::from(42000));
        let result = Ok(numr_core::FetchResult {
            rates,
            warning: None,
        });
        app.update_rates(result);

        assert!(matches!(app.fetch_status, FetchStatus::Success));
        // Result should reflect the new rate
        let value = &app.document.results()[0];
        assert_eq!(
            value.as_decimal(),
            Some(Decimal::from(42000)),
            "1 BTC in USD should equal the updated rate"
        );
        assert!(
            !app.is_dirty(),
            "rate updates should not mark document dirty"
        );
    }

    #[test]
    fn test_update_rates_with_crypto_warning_shows_status() {
        let mut app = App::default();

        let rates = HashMap::from([("EUR".to_string(), Decimal::ONE)]);
        let result = Ok(numr_core::FetchResult {
            rates,
            warning: Some("crypto rates unavailable: 403 Forbidden".to_string()),
        });
        app.update_rates(result);

        assert!(matches!(app.fetch_status, FetchStatus::Success));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Rates partial: crypto rates unavailable: 403 Forbidden")
        );
        app.set_lines_for_test(vec!["1 BTC in EUR".to_string()]);
        assert_eq!(app.rates_age_minutes(), None);
        assert!(!app.rates_refresh_due());
        app.rate_refresh.updated_at = Instant::now().checked_sub(Duration::from_secs(61));
        assert!(app.rates_refresh_due());
        app.set_lines_for_test(vec!["1 EUR in USD".to_string()]);
        assert!(!app.rates_refresh_due());
        assert_eq!(app.rates_age_minutes(), Some(1));
    }

    #[test]
    fn rejected_rates_do_not_reset_age_or_skip_retry_backoff() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1 EUR in USD".to_string()]);
        let previous = Instant::now().checked_sub(Duration::from_secs(3700));
        app.rate_refresh.updated_at = previous;
        assert!(app.rates_refresh_due());
        app.update_rates(Ok(numr_core::FetchResult {
            rates: HashMap::from([("EUR".to_string(), Decimal::ZERO)]),
            warning: None,
        }));
        assert!(matches!(app.fetch_status, FetchStatus::Error(_)));
        assert_eq!(app.rate_refresh.updated_at, previous);
        assert!(!app.rates_refresh_due());
        app.rate_refresh.failed_at = Instant::now().checked_sub(Duration::from_secs(61));
        assert!(app.rates_refresh_due());
    }

    #[test]
    fn automatic_rate_refresh_follows_the_policy_for_the_document() {
        let minutes = |n: u64| Instant::now().checked_sub(Duration::from_secs(n * 60));
        let mut app = App::default();
        app.set_lines_for_test(vec!["2 + 2".to_string(), "# 5 usd".to_string()]);
        assert!(!app.rates_refresh_due(), "no currency, no fetch");
        app.set_lines_for_test(vec!["100 THB in MAD".to_string()]);
        assert!(app.rates_refresh_due(), "ISO pair with no built-in rate");
        app.set_lines_for_test(vec!["MAD = 7".to_string(), "2 MAD".to_string()]);
        assert!(!app.rates_refresh_due(), "a variable shadows the ISO code");

        app.set_lines_for_test(vec!["100 usd in eur".to_string()]);
        assert!(app.rates_refresh_due(), "currency without live rates");

        app.update_rates(Ok(numr_core::FetchResult {
            rates: HashMap::from([("EUR".into(), Decimal::ONE), ("BTC".into(), Decimal::ONE)]),
            warning: None,
        }));
        assert!(!app.rates_refresh_due(), "fresh rates");
        assert_eq!(app.rates_age_minutes(), Some(0));

        app.rate_refresh.updated_at = minutes(20);
        assert!(
            !app.rates_refresh_due(),
            "fiat rates stay fresh for an hour"
        );
        app.set_lines_for_test(vec!["1 btc in eur".to_string()]);
        assert!(app.rates_refresh_due(), "crypto rates expire sooner");

        app.fetch_status = FetchStatus::Fetching;
        assert!(!app.rates_refresh_due(), "already fetching");
        assert!(
            app.next_wakeup().is_some_and(|d| d > Duration::ZERO),
            "no busy loop while fetching"
        );

        app.fetch_status = FetchStatus::Idle;
        app.update_rates(Err("offline".to_string()));
        assert!(!app.rates_refresh_due(), "recent failure pauses retries");
        assert!(app
            .next_wakeup()
            .is_some_and(|d| d <= Duration::from_secs(60)));
    }

    #[test]
    fn test_update_rates_error_sets_error_status() {
        let mut app = App::default();

        let result = Err("Failed to fetch fiat rates: timeout".to_string());
        app.update_rates(result);

        assert!(matches!(app.fetch_status, FetchStatus::Error(_)));
        if let FetchStatus::Error(msg) = &app.fetch_status {
            assert!(msg.contains("timeout"));
        }
        assert_eq!(
            app.status_message.as_deref(),
            Some(STATUS_RATES_UNAVAILABLE)
        );
    }

    #[test]
    fn test_refresh_results_preserves_dirty_state() {
        let mut app = App {
            document: Document::from_lines(vec!["1 + 1".to_string()]),
            ..Default::default()
        };

        app.document.refresh_results();
        assert!(!app.is_dirty());

        app.document.recalculate();
        assert!(app.is_dirty());

        app.document.refresh_results();
        assert!(app.is_dirty());
    }

    #[test]
    fn document_operations_protect_unsaved_changes_and_never_overwrite() {
        let directory = temporary_directory("document-operations");
        let library = Library::new(directory.join("docs"));
        let start = directory.join("default.numr");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&start, "10 eur\n").unwrap();
        let mut app = App::new(Some(start.clone()), Config::default());

        // Unsaved changes block switching until saved or discarded.
        app.insert_char('+');
        assert!(matches!(
            app.create_document(&library, "trip", UnsavedChanges::Refuse),
            Err(DocumentError::Unsaved)
        ));
        assert!(!library.dir().join("trip.numr").exists());
        assert_eq!(app.path(), Some(start.as_path()));

        // Save as copies the edits to a new document and keeps editing it there.
        let budget = app.save_document_as(&library, "budget").unwrap();
        assert_eq!(fs::read_to_string(&budget).unwrap(), "+10 eur\n");
        assert_eq!(fs::read_to_string(&start).unwrap(), "10 eur\n");
        assert_eq!(app.path(), Some(budget.as_path()));
        assert!(!app.is_dirty());
        assert!(matches!(
            app.save_document_as(&library, "budget"),
            Err(DocumentError::Library(LibraryError::AlreadyExists(_)))
        ));

        // Create opens an empty document; discarding drops the edits.
        app.insert_char('1');
        let trip = app
            .create_document(&library, "trip", UnsavedChanges::Discard)
            .unwrap();
        assert_eq!(app.path(), Some(trip.as_path()));
        assert_eq!(app.lines(), [""]);
        assert_eq!(fs::read_to_string(&budget).unwrap(), "+10 eur\n");

        // Renaming the open document keeps editing it under the new name;
        // renaming onto another document fails and changes nothing.
        assert!(app.rename_document(&library, &trip, "budget").is_err());
        let travel = app.rename_document(&library, &trip, "travel").unwrap();
        assert_eq!(app.path(), Some(travel.as_path()));
        app.insert_char('5');
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&travel).unwrap(), "5\n");

        // The open document cannot be deleted; others can.
        assert!(matches!(
            app.delete_document(&library, &travel),
            Err(DocumentError::Open)
        ));
        app.open_document(budget.clone(), UnsavedChanges::Refuse)
            .unwrap();
        assert_eq!(app.lines(), ["+10 eur"]);
        assert_eq!((app.cursor_x(), app.cursor_y()), (0, 0));
        app.delete_document(&library, &travel).unwrap();
        assert!(!travel.exists());

        // A document that cannot be read leaves the open one in place.
        let unreadable = library.dir().join("broken.numr");
        fs::create_dir_all(&unreadable).unwrap();
        assert!(matches!(
            app.open_document(unreadable, UnsavedChanges::Refuse),
            Err(DocumentError::Io(_))
        ));
        assert_eq!(app.path(), Some(budget.as_path()));
        assert_eq!(app.lines(), ["+10 eur"]);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn documents_popup_asks_before_deleting_and_before_dropping_changes() {
        let directory = temporary_directory("documents-popup");
        let library = Library::new(directory.join("docs"));
        let start = directory.join("default.numr");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&start, "10 eur\n").unwrap();
        let mut app = App::new(Some(start.clone()), Config::default());
        let type_text = |app: &mut App, text: &str| {
            for c in text.chars() {
                app.picker_type(c);
            }
        };

        // Save as "budget": the edits move to docs/budget.numr.
        app.insert_char('+');
        app.open_picker_in(library.clone());
        app.picker_start_save_as();
        type_text(&mut app, "budget");
        app.picker_confirm();
        assert!(app.picker.is_none());
        assert_eq!(app.document_name(), Some("budget"));
        let budget = library.dir().join("budget.numr");
        assert_eq!(fs::read_to_string(&budget).unwrap(), "+10 eur\n");
        assert_eq!(fs::read_to_string(&start).unwrap(), "10 eur\n");

        // With unsaved changes, opening another document asks first;
        // Esc keeps everything, "d" discards and opens.
        app.insert_char('1');
        app.open_picker_in(library.clone());
        assert!(app.picker.as_ref().unwrap().entries[0].is_start);
        app.picker_confirm();
        assert!(matches!(
            app.picker.as_ref().unwrap().mode,
            PickerMode::Unsaved { .. }
        ));
        app.picker_cancel();
        assert_eq!(app.path(), Some(budget.as_path()));
        assert!(app.is_dirty());
        app.picker_confirm();
        app.picker_resolve_unsaved(false);
        assert_eq!(app.path(), Some(start.as_path()));
        assert_eq!(fs::read_to_string(&budget).unwrap(), "+10 eur\n");

        // "s" saves first. Enter on an unknown name creates a document.
        app.insert_char('5');
        app.open_picker_in(library.clone());
        type_text(&mut app, "trip");
        app.picker_confirm();
        app.picker_resolve_unsaved(true);
        assert_eq!(fs::read_to_string(&start).unwrap(), "510 eur\n");
        assert_eq!(app.document_name(), Some("trip"));

        // Rename the open document; renaming onto another name fails.
        app.open_picker_in(library.clone());
        type_text(&mut app, "trip");
        app.picker_start_rename();
        for _ in 0.."trip".len() {
            app.picker_backspace();
        }
        type_text(&mut app, "budget");
        app.picker_confirm();
        assert!(app
            .picker
            .as_ref()
            .unwrap()
            .message
            .as_deref()
            .unwrap()
            .contains("exists"));
        app.picker_backspace();
        app.picker_confirm();
        assert_eq!(app.document_name(), Some("budge"));

        // Delete asks first: "n" keeps the document, confirming deletes it.
        // The start document cannot be deleted; deleting the open one returns to it.
        app.open_picker_in(library.clone());
        app.picker_delete();
        assert!(start.exists());
        type_text(&mut app, "budge");
        app.picker_delete();
        assert!(matches!(
            app.picker.as_ref().unwrap().mode,
            PickerMode::ConfirmDelete { .. }
        ));
        app.picker_cancel();
        assert!(library.dir().join("budge.numr").exists());
        app.picker_delete();
        app.picker_confirm();
        assert!(!library.dir().join("budge.numr").exists());
        assert_eq!(app.path(), Some(start.as_path()));

        // delete_without_confirmation skips the question.
        app.config.preferences.delete_without_confirmation = true;
        app.open_picker_in(library.clone());
        type_text(&mut app, "budget");
        app.picker_delete();
        assert!(!budget.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_never_saved_start_document_can_be_reopened() {
        let directory = temporary_directory("never-saved-start");
        let library = Library::new(directory.join("docs"));
        let start = directory.join("default.numr");
        let mut app = App::new(Some(start.clone()), Config::default());
        app.insert_char('1');
        let budget = app.save_document_as(&library, "budget").unwrap();

        app.open_document(start.clone(), UnsavedChanges::Refuse)
            .unwrap();
        assert_eq!(app.lines(), [""]);
        assert!(!start.exists(), "opening does not create the file");

        // Deleting the open document returns to the missing start document.
        app.open_document(budget.clone(), UnsavedChanges::Refuse)
            .unwrap();
        app.open_picker_in(library);
        app.picker_move(1);
        app.picker_delete();
        app.picker_confirm();
        assert!(!budget.exists());
        assert_eq!(app.path(), Some(start.as_path()));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_document_opened_through_another_path_is_listed_once_and_protected() {
        let directory = temporary_directory("alias-path");
        let library = Library::new(directory.join("docs"));
        let budget = library.write_new("budget", b"1\n").unwrap();
        let alias = directory.join("docs/../docs/budget.numr");
        let mut app = App::new(Some(alias), Config::default());

        app.open_picker_in(library.clone());
        let entries = &app.picker.as_ref().unwrap().entries;
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_start);
        assert!(matches!(
            app.delete_document(&library, &budget),
            Err(DocumentError::Open)
        ));
        assert!(budget.exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
