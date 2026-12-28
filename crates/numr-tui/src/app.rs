//! Application state and logic

mod document;
mod history;
mod operations;
mod operators;
mod popup;
mod view;

use crate::config::Config;
use crate::picker::Picker;
use crate::recovery::Recovery;
use numr_core::{refresh::RefreshState, DisplayOptions, FetchConfig};
use numr_editor::Names;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use document::{is_new_file, Document, Position};
pub use history::EditGroup;
pub use operations::{DocumentError, UnsavedChanges};
use operators::Register;
pub use operators::{Operator, Span};
use view::ViewState;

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

/// At most this much typing is lost when numr is killed.
const RECOVERY_DELAY: Duration = Duration::from_secs(1);

/// Application state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Insert,
    /// Selecting text between `anchor` and the cursor
    Visual {
        anchor: Position,
        whole_lines: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum FetchStatus {
    Idle,
    Fetching,
    Success,
    Error(String),
}

/// Pending command for multi-key sequences (like dw, dd, gg)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PendingCommand {
    #[default]
    None,
    /// `g`, waiting for the second one
    Go,
    /// `d`, `c` or `y`, waiting for a motion
    Operator(Operator),
    /// An operator and `g`
    OperatorGo(Operator),
    /// The first character of `insert_escape`, typed at this time; the second one ends Insert
    Escape(Instant, char),
}

// Re-export KeybindingMode so main.rs can use it
pub use crate::config::KeybindingMode;

pub struct App {
    document: Document,
    view: ViewState,
    pub mode: InputMode,
    pub pending: PendingCommand,
    register: Register,
    /// Yanked text that the event loop has yet to copy to the system clipboard
    pub yanked: Option<String>,
    /// The cursor before the edit that is being made
    edit_start: Position,
    pub fetch_status: FetchStatus,
    pub fetch_start: Option<Instant>,
    /// Freshness of the rates in use and pacing of retries while offline
    rate_refresh: RefreshState,
    pub status_message: Option<String>,
    pub status_start: Option<Instant>,
    pub show_help: bool,
    pub help_scroll: usize,
    pub show_quit_confirmation: bool,
    /// The file could not be read, or the text was recovered: never save it unasked
    ask_to_save: bool,
    recovery: Recovery,
    /// When the copy of the unsaved text is brought up to date
    recovery_due: Option<Instant>,
    /// Documents popup (Ctrl+O), when open
    pub picker: Option<Picker>,
    /// The document numr started with, pinned first in the popup
    start_path: Option<PathBuf>,
    pub config: Config,
    /// CoinGecko ids of the `[crypto]` entries registered on the document engine
    crypto_ids: std::collections::BTreeMap<String, String>,
}

impl App {
    pub fn new(path: Option<PathBuf>, config: Config) -> Self {
        let mode = match config.preferences.keybinding_mode {
            KeybindingMode::Standard => InputMode::Insert,
            KeybindingMode::Vim => InputMode::Normal,
        };

        let mut app = Self {
            start_path: path.clone(),
            document: Document::new(path),
            config,
            mode,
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
            if !is_new_file(path) && app.load().is_err() {
                app.ask_to_save = true;
                app.set_status("Load failed");
                return app;
            }
        }
        app.recover();
        app.move_to_start_position();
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

    fn position(&self) -> Position {
        (self.view.cursor_y, self.view.cursor_x)
    }

    /// Put the cursor at a position, or at the nearest one the document has.
    fn move_to(&mut self, (line, column): Position) {
        self.view.cursor_y = line.min(self.document.line_count() - 1);
        self.view.cursor_x = column.min(self.document.line_char_len(self.view.cursor_y));
        self.view
            .ensure_cursor_visible(&self.document, self.config.preferences.wrap_mode);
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
        self.ask_to_save = false;
        self.update_recovery();
        Ok(())
    }

    /// Whether quitting saves a modified document instead of asking.
    pub fn autosave_on_quit(&self) -> bool {
        self.config.preferences.autosave_on_quit && !self.ask_to_save
    }

    /// Write the config after a preference changed
    fn save_config(&mut self) {
        if let Err(error) = self.config.save() {
            self.set_status(&format!("Config error: {error}"));
        }
    }

    /// Build fetch configuration for exchange-rate APIs from persisted settings.
    pub fn fetch_config(&self) -> FetchConfig {
        let mut fetch = FetchConfig::from(self.config.api.clone());
        fetch.extra_coingecko_ids.clone_from(&self.crypto_ids);
        fetch
    }

    /// Update viewport dimensions and keep the cursor visible within them.
    pub fn set_viewport_size(&mut self, width: usize, height: usize) {
        self.view.set_viewport_size(
            width,
            height,
            &self.document,
            self.config.preferences.wrap_mode,
        );
    }

    /// Toggle debug mode
    pub fn toggle_debug(&mut self) {
        self.config.preferences.debug_mode = !self.config.preferences.debug_mode;
        self.save_config();
    }

    /// Toggle wrap mode
    pub fn toggle_wrap(&mut self) {
        self.config.preferences.wrap_mode = !self.config.preferences.wrap_mode;
        self.view
            .sync_after_wrap_toggle(self.config.preferences.wrap_mode, &self.document);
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

    /// Bring the unsaved text of a numr that did not get to save it back as an edit, so
    /// that undo returns to the saved text.
    fn recover(&mut self) {
        let text = self
            .document
            .path()
            .and_then(|path| self.recovery.find(path))
            .filter(|text| !text.is_empty() && *text != self.document.contents());
        if let Some(text) = text {
            self.document.set_contents(&text);
            self.document.record_edit(((0, 0), (0, 0)), None);
            self.ask_to_save = true;
            self.set_status("Recovered unsaved changes; undo to drop them");
        }
        self.update_recovery();
    }

    /// Something may have changed the text: update its copy in a moment.
    pub fn schedule_recovery(&mut self) {
        self.recovery_due
            .get_or_insert_with(|| Instant::now() + RECOVERY_DELAY);
    }

    pub fn update_recovery_if_due(&mut self) {
        if self.recovery_due.is_some_and(|due| due <= Instant::now()) {
            self.update_recovery();
        }
    }

    /// Keep a copy of unsaved text; without unsaved text there is none.
    pub fn update_recovery(&mut self) {
        self.recovery_due = None;
        match self.document.path() {
            // Without a copy numr still works, so an error here is not worth a message.
            Some(path) if self.is_dirty() => {
                let _ = self.recovery.keep(path, self.document.contents());
            }
            _ => self.recovery.discard(),
        }
    }

    /// The user is done with the text: saved or not, it must not come back.
    pub fn discard_recovery(&mut self) {
        self.recovery.discard();
    }

    /// Duration until animation, status expiry or the rates timer can change the next frame.
    pub fn next_wakeup(&self) -> Option<Duration> {
        let animation = self
            .has_active_animation()
            .then_some(Duration::from_millis(80));
        let recovery = self
            .recovery_due
            .map(|due| due.saturating_duration_since(Instant::now()));
        [
            animation,
            self.status_remaining(),
            self.rates_wakeup(),
            recovery,
        ]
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
        self.config.preferences.show_line_numbers = !self.config.preferences.show_line_numbers;
        self.save_config();
    }

    /// Toggle header visibility
    pub fn toggle_header(&mut self) {
        self.config.preferences.show_header = !self.config.preferences.show_header;
        self.save_config();
    }

    /// Toggle between the full width and a centered column
    pub fn toggle_centered(&mut self) {
        self.config.preferences.centered = !self.config.preferences.centered;
        self.save_config();
    }

    /// Page up
    pub fn page_up(&mut self) {
        self.view
            .page_up(&self.document, self.config.preferences.wrap_mode);
    }

    /// Page down
    pub fn page_down(&mut self) {
        self.view
            .page_down(&self.document, self.config.preferences.wrap_mode);
    }

    /// Insert a character at cursor position
    pub fn insert_char(&mut self, c: char) {
        self.type_over(self.position(), self.position(), &[c.to_string()]);
    }

    /// Insert a line break at the cursor.
    pub fn new_line(&mut self) {
        self.type_over(
            self.position(),
            self.position(),
            &[String::new(), String::new()],
        );
    }

    /// Replace the text between two positions and put the cursor after the new one.
    fn type_over(&mut self, start: Position, end: Position, text: &[String]) {
        self.document.replace_text(start, end, text);
        let last_len = text.last().map_or(0, |line| line.chars().count());
        self.move_to(match text.len() {
            0 | 1 => (start.0, start.1 + last_len),
            lines => (start.0 + lines - 1, last_len),
        });
    }

    /// Delete the text between the cursor and where `motion` leads.
    fn erase(&mut self, motion: fn(&mut App)) {
        let cursor = self.position();
        let target = self.target_of(motion);
        self.type_over(cursor.min(target), cursor.max(target), &[]);
    }

    /// Where a motion leads; the cursor and the view stay.
    fn target_of(&mut self, motion: fn(&mut App)) -> Position {
        let view = self.view;
        motion(self);
        let target = self.position();
        self.view = view;
        target
    }

    /// Delete character before cursor
    pub fn delete_char(&mut self) {
        self.erase(Self::move_left);
    }

    /// Delete character after cursor
    pub fn delete_char_forward(&mut self) {
        self.erase(Self::move_right);
    }

    /// Delete whitespace and the previous word, matching terminal Alt+Backspace/Ctrl+W.
    pub fn delete_word_backward(&mut self) {
        self.erase(if self.view.cursor_x == 0 {
            Self::move_left
        } else {
            Self::move_word_backward
        });
    }

    /// Delete from the cursor to the beginning of the current line.
    pub fn delete_to_line_start(&mut self) {
        self.erase(Self::move_to_line_start);
    }

    /// Delete from the cursor to the end of the line.
    pub fn delete_to_line_end(&mut self) {
        self.erase(Self::move_to_line_end);
    }

    /// Whether a Vim Insert session is running; it is undone as a whole.
    fn in_insert_session(&self) -> bool {
        self.config.preferences.keybinding_mode == KeybindingMode::Vim
            && self.mode == InputMode::Insert
    }

    /// Note the cursor before a key that may edit the document.
    pub fn begin_edit(&mut self) {
        if !self.in_insert_session() {
            self.edit_start = self.position();
        }
    }

    /// Record what the key changed as an undo step, or as a part of the open `group`.
    pub fn end_edit(&mut self, group: Option<EditGroup>) {
        if !self.in_insert_session() {
            self.document
                .record_edit((self.edit_start, self.position()), group);
        }
    }

    /// Start a new undo step with the next edit.
    pub fn close_edit_group(&mut self) {
        self.document.close_edit_group();
    }

    pub fn undo(&mut self) {
        match self.document.undo() {
            Some(cursor) => self.move_to(cursor),
            None => self.set_status("Nothing to undo"),
        }
    }

    pub fn redo(&mut self) {
        match self.document.redo() {
            Some(cursor) => self.move_to(cursor),
            None => self.set_status("Nothing to redo"),
        }
    }

    /// Clear the whole document (Ctrl+n)
    pub fn clear_document(&mut self) {
        // Text typed in a running Insert session is an undo step of its own.
        self.document
            .record_edit((self.edit_start, self.position()), None);
        self.edit_start = self.position();
        self.document.clear();
        self.view
            .move_to_first_line(&self.document, self.config.preferences.wrap_mode);
        self.set_status("Document cleared; undo or quit without saving to restore it");
    }

    /// Move cursor up
    pub fn move_up(&mut self) {
        self.view
            .move_up(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move cursor down
    pub fn move_down(&mut self) {
        self.view
            .move_down(&self.document, self.config.preferences.wrap_mode);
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
        self.view
            .move_left(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move cursor right
    pub fn move_right(&mut self) {
        self.view
            .move_right(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to start of current line
    pub fn move_to_line_start(&mut self) {
        self.view
            .move_to_line_start(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to end of current line
    pub fn move_to_line_end(&mut self) {
        self.view
            .move_to_line_end(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to first line (gg in vim)
    pub fn move_to_first_line(&mut self) {
        self.view
            .move_to_first_line(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to last line (G in vim)
    pub fn move_to_last_line(&mut self) {
        self.view
            .move_to_last_line(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to next word start (w in vim)
    pub fn move_word_forward(&mut self) {
        self.view
            .move_word_forward(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to previous word start (b in vim)
    pub fn move_word_backward(&mut self) {
        self.view
            .move_word_backward(&self.document, self.config.preferences.wrap_mode);
    }

    /// Move to end of word (e in vim)
    pub fn move_word_end(&mut self) {
        self.view
            .move_word_end(&self.document, self.config.preferences.wrap_mode);
    }

    /// Join the current line with the next line, inserting a single space when needed.
    pub fn join_with_next_line(&mut self) {
        self.move_to_line_end();
        let end = self.position();
        let Some(next) = self.document.line(end.0 + 1) else {
            return;
        };
        let apart = |c: Option<char>| c.is_some_and(|c| c != ' ');
        let line = self.document.line(end.0).unwrap_or("");
        let space = if apart(line.chars().next_back()) && apart(next.chars().next()) {
            " "
        } else {
            ""
        };
        self.type_over(end, (end.0 + 1, 0), &[space.to_string()]);
    }

    /// Toggle keybinding mode between Vim and Standard
    pub fn toggle_keybinding_mode(&mut self) {
        self.pending = PendingCommand::None;
        self.config.preferences.keybinding_mode = match self.config.preferences.keybinding_mode {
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

impl Default for App {
    fn default() -> Self {
        Self {
            document: Document::default(),
            crypto_ids: std::collections::BTreeMap::new(),
            view: ViewState::default(),
            mode: InputMode::Normal,
            pending: PendingCommand::None,
            register: Register::default(),
            yanked: None,
            edit_start: (0, 0),
            fetch_status: FetchStatus::Idle,
            fetch_start: None,
            rate_refresh: RefreshState::default(),
            status_message: None,
            status_start: None,
            show_help: false,
            help_scroll: 0,
            show_quit_confirmation: false,
            ask_to_save: false,
            recovery: Recovery::default(),
            recovery_due: None,
            picker: None,
            start_path: None,
            config: Config::default(),
        }
    }
}

#[cfg(test)]
#[test]
fn deleting_back_removes_whole_characters_and_keeps_the_rest() {
    let mut app = App::default();
    app.set_lines_for_test(vec!["цена  é🧮 = 5".into()]);
    for _ in 0..8 {
        app.move_right();
    }
    app.delete_word_backward();
    assert_eq!((app.lines()[0].as_str(), app.cursor_x()), ("цена   = 5", 6));
    app.delete_word_backward();
    assert_eq!((app.lines()[0].as_str(), app.cursor_x()), (" = 5", 0));
    app.move_right();
    app.delete_to_line_start();
    assert_eq!((app.lines()[0].as_str(), app.cursor_x()), ("= 5", 0));
}

#[cfg(test)]
fn temporary_directory(test_name: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "numr-document-{test_name}-{}-{nonce}",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use numr_core::Decimal;
    use std::collections::HashMap;
    use std::fs;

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

    #[test]
    fn failed_load_requires_confirmation_even_with_autosave() {
        let path = temporary_directory("unreadable");
        let original = b"\xfforiginal";
        fs::write(&path, original).unwrap();
        let mut config = Config::default();
        config.preferences.autosave_on_quit = true;
        let mut app = App::new(Some(path.clone()), config);
        app.insert_char('7');
        assert_eq!(
            crate::keys::quit(&mut app),
            crate::keys::ControlFlow::Continue
        );
        assert!(app.show_quit_confirmation);
        assert!(app.is_dirty());
        assert_eq!(fs::read(&path).unwrap(), original);
        app.save().unwrap();
        assert!(app.autosave_on_quit());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_default_app_starts_clean() {
        let app = App::default();
        assert!(!app.is_dirty());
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

        app.insert_char('1');
        assert!(app.is_dirty());

        app.document.refresh_results();
        assert!(app.is_dirty());
    }
}
