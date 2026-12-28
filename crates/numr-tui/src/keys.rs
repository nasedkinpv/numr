//! Keyboard handling: which key does what in every mode and popup.

use crate::app::{App, EditGroup, InputMode, KeybindingMode, Operator, PendingCommand, Span};
use crate::config::EscapePair;
use crate::picker::PickerMode;
use crate::popups;
use crate::rates::RateFetcher;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

/// How long the first character of `insert_escape` waits for the second one.
const ESCAPE_TIMEOUT: Duration = Duration::from_secs(1);

/// What the event loop does after a key.
#[derive(Debug, PartialEq, Eq)]
pub enum ControlFlow {
    Continue,
    Exit,
}

/// Handle a key and record what it changed, so that it can be undone.
pub fn handle_key(
    mut key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) -> ControlFlow {
    // Older terminals send the same byte for both; the newer keyboard protocol does not.
    if key.code == KeyCode::Char('[') && key.modifiers == KeyModifiers::CONTROL {
        key = KeyCode::Esc.into();
    }
    let group = edit_group(key, app);
    app.begin_edit();
    let flow = dispatch_key(key, app, terminal_height, rate_fetcher);
    app.end_edit(group);
    // Typed text is undone word by word.
    if key.code == KeyCode::Char(' ') {
        app.close_edit_group();
    }
    flow
}

/// Text pasted into the terminal: never commands, and one undo step.
pub fn handle_paste(text: &str, app: &mut App) {
    if app.show_quit_confirmation || app.show_help {
        return;
    }
    if app.picker.is_some() {
        // Only into a text field: a pasted `y` must not answer a question.
        let line = text.split(['\r', '\n']).next().unwrap_or("");
        for c in line.chars().filter(|c| !c.is_control()) {
            app.picker_type(c);
        }
        return;
    }
    app.pending = PendingCommand::None;
    app.begin_edit();
    app.paste(text);
    app.end_edit(None);
}

/// The mouse wheel moves what is on top: the help, the documents list or the cursor.
pub fn handle_scroll(delta: isize, app: &mut App, terminal_height: u16) {
    if app.show_quit_confirmation {
        return;
    }
    if let Some(picker) = &mut app.picker {
        if picker.mode == PickerMode::Browse {
            // Unlike the arrow keys, a flick of the wheel stops at the ends.
            picker.selected = picker.selected.saturating_add_signed(delta);
            picker.clamp_selection();
        }
    } else if app.show_help {
        let key = if delta > 0 {
            KeyCode::Down
        } else {
            KeyCode::Up
        };
        handle_help(key, app, terminal_height);
    } else if delta > 0 {
        app.move_down();
    } else {
        app.move_up();
    }
}

/// The undo step a key of Standard mode may share with the keys before it. In Vim mode
/// a Normal command or a whole Insert session is one step.
fn edit_group(key: KeyEvent, app: &App) -> Option<EditGroup> {
    if app.config.preferences.keybinding_mode == KeybindingMode::Vim
        || !accepts_text_input(key.modifiers)
    {
        return None;
    }
    match key.code {
        KeyCode::Char(_) => Some(EditGroup::Typing),
        KeyCode::Backspace | KeyCode::Delete => Some(EditGroup::Erasing),
        _ => None,
    }
}

/// An open popup takes the key first, then the editing mode.
fn dispatch_key(
    key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) -> ControlFlow {
    if app.show_quit_confirmation {
        return handle_quit_confirmation(key.code, app);
    }
    if app.picker.is_some() {
        handle_picker_key(key, app);
        return ControlFlow::Continue;
    }
    // Shift+Tab works in both keybinding modes
    if key.code == KeyCode::BackTab {
        app.toggle_keybinding_mode();
        app.set_status(match app.config.preferences.keybinding_mode {
            KeybindingMode::Vim => "Vim",
            KeybindingMode::Standard => "Standard",
        });
        return ControlFlow::Continue;
    }
    match app.config.preferences.keybinding_mode {
        KeybindingMode::Standard => handle_standard_mode(key, app, terminal_height, rate_fetcher),
        KeybindingMode::Vim => handle_vim_mode(key, app, terminal_height, rate_fetcher),
    }
}

fn save(app: &mut App) -> bool {
    match app.save() {
        Ok(()) => true,
        Err(error) => {
            app.set_status(&format!("Save failed: {error}"));
            false
        }
    }
}

/// Exit, or ask what to do with unsaved changes. With `autosave_on_quit` they are
/// saved; if that fails the question is shown so nothing is lost.
pub(crate) fn quit(app: &mut App) -> ControlFlow {
    if !app.is_dirty() || (app.autosave_on_quit() && save(app)) {
        return ControlFlow::Exit;
    }
    app.show_quit_confirmation = true;
    ControlFlow::Continue
}

fn handle_quit_confirmation(key_code: KeyCode, app: &mut App) -> ControlFlow {
    match key_code {
        KeyCode::Char('y' | 'Y') => {
            if save(app) {
                return ControlFlow::Exit;
            }
            app.show_quit_confirmation = false;
        }
        KeyCode::Char('n' | 'N') => return ControlFlow::Exit,
        KeyCode::Esc | KeyCode::Char('q') => app.show_quit_confirmation = false,
        _ => {}
    }
    ControlFlow::Continue
}

/// Open, close, or navigate the mode-aware help popup.
/// Returns true when the key was consumed by help.
fn handle_help(key_code: KeyCode, app: &mut App, terminal_height: u16) -> bool {
    if !app.show_help {
        return match key_code {
            KeyCode::Char('?') | KeyCode::F(1) => {
                app.toggle_help();
                true
            }
            _ => false,
        };
    }

    let max_scroll =
        popups::help_max_scroll(terminal_height, app.config.preferences.keybinding_mode);
    let vim = app.config.preferences.keybinding_mode == KeybindingMode::Vim;

    match key_code {
        KeyCode::Char('?') | KeyCode::F(1) | KeyCode::Esc => {
            app.toggle_help();
            true
        }
        KeyCode::Char('q') if vim => {
            app.toggle_help();
            true
        }
        KeyCode::Char('j') if vim => {
            app.help_scroll_down(max_scroll);
            true
        }
        KeyCode::Char('k') if vim => {
            app.help_scroll_up();
            true
        }
        KeyCode::Down => {
            app.help_scroll_down(max_scroll);
            true
        }
        KeyCode::Up => {
            app.help_scroll_up();
            true
        }
        _ => true, // Consume all keys when help is open
    }
}

/// Handle a key while the documents popup (Ctrl+O) is open.
fn handle_picker_key(key: KeyEvent, app: &mut App) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let typing_only = accepts_text_input(key.modifiers);
    let Some(mode) = app.picker.as_ref().map(|picker| picker.mode.clone()) else {
        return;
    };

    match mode {
        PickerMode::ConfirmDelete { .. } => match key.code {
            KeyCode::Char('y') | KeyCode::Enter => app.picker_confirm(),
            KeyCode::Char('n') | KeyCode::Esc => app.picker_cancel(),
            _ => {}
        },
        PickerMode::Unsaved { .. } => match key.code {
            KeyCode::Char('s') => app.picker_resolve_unsaved(true),
            KeyCode::Char('d') => app.picker_resolve_unsaved(false),
            KeyCode::Esc => app.picker_cancel(),
            _ => {}
        },
        PickerMode::Browse | PickerMode::SaveAs | PickerMode::Rename { .. } => {
            let browsing = mode == PickerMode::Browse;
            match key.code {
                KeyCode::Esc => app.picker_cancel(),
                KeyCode::Enter => app.picker_confirm(),
                KeyCode::Backspace => app.picker_backspace(),
                KeyCode::Up if browsing => app.picker_move(-1),
                KeyCode::Down if browsing => app.picker_move(1),
                KeyCode::Char('o') if ctrl => app.close_picker(),
                KeyCode::Char('s') if ctrl && browsing => app.picker_start_save_as(),
                KeyCode::Char('r') if ctrl && browsing => app.picker_start_rename(),
                KeyCode::Char('d') if ctrl && browsing => app.picker_delete(),
                KeyCode::Char('n') if ctrl && browsing => app.picker_new(),
                KeyCode::Char(c) if typing_only => app.picker_type(c),
                _ => {}
            }
        }
    }
}

/// Keys that mean the same in every mode. Returns true when the key was one of them.
fn handle_shared_key(key: KeyEvent, app: &mut App, rate_fetcher: &RateFetcher) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    match key.code {
        KeyCode::Char('s') if ctrl => {
            if save(app) {
                app.set_status(crate::app::STATUS_SAVED);
            }
        }
        KeyCode::Char('r') if ctrl => rate_fetcher.request(app),
        KeyCode::Char('n') if ctrl => app.clear_document(),
        KeyCode::Char('o') if ctrl => app.open_picker(),
        KeyCode::Up => app.move_up(),
        KeyCode::Down => app.move_down(),
        KeyCode::Left => app.move_left(),
        KeyCode::Right => app.move_right(),
        KeyCode::Home => app.move_to_line_start(),
        KeyCode::End => app.move_to_line_end(),
        KeyCode::PageUp => app.page_up(),
        KeyCode::PageDown => app.page_down(),
        KeyCode::F(12) => app.toggle_debug(),
        _ => return false,
    }
    true
}

/// Keys that edit text while typing: Standard mode and Vim Insert mode.
fn handle_typing(key: KeyEvent, app: &mut App) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let super_key = key.modifiers.contains(KeyModifiers::SUPER);

    match key.code {
        KeyCode::Char('w') if ctrl => app.delete_word_backward(),
        KeyCode::Char('u') if ctrl => app.delete_to_line_start(),
        KeyCode::Backspace if alt => app.delete_word_backward(),
        KeyCode::Backspace if super_key => app.delete_to_line_start(),
        KeyCode::Char(c) if accepts_text_input(key.modifiers) => app.insert_char(c),
        KeyCode::Backspace => app.delete_char(),
        KeyCode::Delete => app.delete_char_forward(),
        KeyCode::Enter => app.new_line(),
        _ => {}
    }
}

fn accepts_text_input(modifiers: KeyModifiers) -> bool {
    modifiers.difference(KeyModifiers::SHIFT).is_empty()
}

/// Handle Standard mode keys (direct input like traditional editors)
fn handle_standard_mode(
    key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) -> ControlFlow {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if handle_help(key.code, app, terminal_height) || handle_shared_key(key, app, rate_fetcher) {
        return ControlFlow::Continue;
    }

    match key.code {
        KeyCode::Char('q') if ctrl => return quit(app),
        KeyCode::Char('k') if ctrl => app.delete_to_line_end(),
        KeyCode::Char('a') if ctrl => app.move_to_line_start(),
        KeyCode::Char('e') if ctrl => app.move_to_line_end(),
        KeyCode::Char('g') if ctrl => app.move_to_first_line(),
        KeyCode::Char('z') if ctrl => app.undo(),
        KeyCode::Char('y') if ctrl => app.redo(),
        KeyCode::Char('l') if ctrl => app.toggle_line_numbers(),
        KeyCode::Char('z') if alt => app.toggle_wrap(),
        KeyCode::Char('h') if ctrl => app.toggle_header(),
        KeyCode::Char('m') if alt => app.toggle_centered(),
        _ => handle_typing(key, app),
    }

    ControlFlow::Continue
}

/// Handle Vim mode keys (modal editing)
fn handle_vim_mode(
    key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) -> ControlFlow {
    // The second key of a command; any other key cancels it.
    match std::mem::take(&mut app.pending) {
        PendingCommand::None => {}
        PendingCommand::Go => {
            if key.code == KeyCode::Char('g') {
                app.move_to_first_line();
            }
            return ControlFlow::Continue;
        }
        PendingCommand::Operator(operator) => {
            handle_operator_motion(key, app, operator);
            return ControlFlow::Continue;
        }
        PendingCommand::OperatorGo(operator) => {
            if key.code == KeyCode::Char('g') {
                app.operate(operator, App::move_to_first_line, Span::Lines);
            }
            return ControlFlow::Continue;
        }
        PendingCommand::Escape(typed, second) => {
            if key.code == KeyCode::Char(second) && typed.elapsed() < ESCAPE_TIMEOUT {
                app.delete_char();
                app.mode = InputMode::Normal;
                return ControlFlow::Continue;
            }
        }
    }

    match app.mode {
        InputMode::Normal => handle_vim_normal_mode(key, app, terminal_height, rate_fetcher),
        InputMode::Insert => {
            handle_vim_insert_mode(key, app, rate_fetcher);
            ControlFlow::Continue
        }
        InputMode::Visual { .. } => {
            handle_vim_visual_mode(key, app, terminal_height, rate_fetcher);
            ControlFlow::Continue
        }
    }
}

/// Handle Vim Normal mode keys
fn handle_vim_normal_mode(
    key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) -> ControlFlow {
    if handle_help(key.code, app, terminal_height) {
        return ControlFlow::Continue;
    }
    // Vim's redo; `R` refreshes the rates here instead.
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('r') {
        app.redo();
        return ControlFlow::Continue;
    }
    if handle_shared_key(key, app, rate_fetcher) || handle_vim_motion(key, app) {
        return ControlFlow::Continue;
    }

    match key.code {
        KeyCode::Char('q') => return quit(app),
        // Ctrl+d is not `d`: the other letters are commands only on their own.
        KeyCode::Char(_) if !accepts_text_input(key.modifiers) => {}
        // Enter insert mode
        KeyCode::Char('i') => app.mode = InputMode::Insert,
        KeyCode::Char('a') => {
            app.move_right();
            app.mode = InputMode::Insert;
        }
        KeyCode::Char('A') => {
            app.move_to_line_end();
            app.mode = InputMode::Insert;
        }
        KeyCode::Char('I') => {
            app.move_to_line_start();
            app.mode = InputMode::Insert;
        }
        KeyCode::Char('o') => {
            app.move_to_line_end();
            app.new_line();
            app.mode = InputMode::Insert;
        }
        KeyCode::Char('O') => {
            app.move_to_line_start();
            app.new_line();
            app.move_up();
            app.mode = InputMode::Insert;
        }
        KeyCode::Char('C') => app.operate(Operator::Change, App::move_to_line_end, Span::InLine),
        KeyCode::Char('s') => app.operate(Operator::Change, App::move_right, Span::Text),
        // Editing
        KeyCode::Char('x') => app.operate(Operator::Delete, App::move_right, Span::Text),
        KeyCode::Char('X') => app.operate(Operator::Delete, App::move_left, Span::Text),
        KeyCode::Char('d') => app.pending = PendingCommand::Operator(Operator::Delete),
        KeyCode::Char('c') => app.pending = PendingCommand::Operator(Operator::Change),
        KeyCode::Char('y') => app.pending = PendingCommand::Operator(Operator::Yank),
        KeyCode::Char('D') => app.operate(Operator::Delete, App::move_to_line_end, Span::InLine),
        KeyCode::Char('Y') => app.operate(Operator::Yank, |_| {}, Span::Lines),
        KeyCode::Char('p') => app.put(false),
        KeyCode::Char('P') => app.put(true),
        KeyCode::Char('v') => app.toggle_visual(false),
        KeyCode::Char('V') => app.toggle_visual(true),
        KeyCode::Char('J') => app.join_with_next_line(),
        KeyCode::Char('u') => app.undo(),
        KeyCode::Char('R') => rate_fetcher.request(app),
        // Toggles
        KeyCode::Char('W') => app.toggle_wrap(),
        KeyCode::Char('N') => app.toggle_line_numbers(),
        KeyCode::Char('H') => app.toggle_header(),
        KeyCode::Char('M') => app.toggle_centered(),
        _ => {}
    }

    ControlFlow::Continue
}

/// Handle Vim Visual mode keys: motions extend the selection, a command ends it.
fn handle_vim_visual_mode(
    key: KeyEvent,
    app: &mut App,
    terminal_height: u16,
    rate_fetcher: &RateFetcher,
) {
    // Another text may replace this one, and the selection would point into nothing.
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('n' | 'o'))
    {
        app.mode = InputMode::Normal;
    }
    if handle_help(key.code, app, terminal_height)
        || handle_shared_key(key, app, rate_fetcher)
        || handle_vim_motion(key, app)
        || !accepts_text_input(key.modifiers)
    {
        return;
    }
    match key.code {
        KeyCode::Esc => app.mode = InputMode::Normal,
        KeyCode::Char('v') => app.toggle_visual(false),
        KeyCode::Char('V') => app.toggle_visual(true),
        KeyCode::Char('o') => app.swap_selection_ends(),
        KeyCode::Char('d' | 'x') | KeyCode::Delete => app.operate_on_selection(Operator::Delete),
        KeyCode::Char('c' | 's') => app.operate_on_selection(Operator::Change),
        KeyCode::Char('y') => app.operate_on_selection(Operator::Yank),
        KeyCode::Char('p' | 'P') => app.put_over_selection(),
        _ => {}
    }
}

/// Keys that move the cursor in Normal and Visual mode. Returns true for one of them.
fn handle_vim_motion(key: KeyEvent, app: &mut App) -> bool {
    if !accepts_text_input(key.modifiers) {
        return false;
    }
    match key.code {
        KeyCode::Char(' ') => app.move_right(),
        KeyCode::Char('h') => app.move_left(),
        KeyCode::Char('j') => app.move_down(),
        KeyCode::Char('k') => app.move_up(),
        KeyCode::Char('l') => app.move_right(),
        KeyCode::Char('w') => app.move_word_forward(),
        KeyCode::Char('b') => app.move_word_backward(),
        KeyCode::Char('e') => app.move_word_end(),
        KeyCode::Char('G') => app.move_to_last_line(),
        KeyCode::Char('g') => app.pending = PendingCommand::Go,
        KeyCode::Char('0' | '^') => app.move_to_line_start(),
        KeyCode::Char('$') => app.move_to_line_end(),
        _ => return false,
    }
    true
}

/// The key after `d`, `c` or `y`: a motion, or the same letter for the whole line.
fn handle_operator_motion(key: KeyEvent, app: &mut App, operator: Operator) {
    if !accepts_text_input(key.modifiers) {
        return;
    }
    let (motion, span): (fn(&mut App), Span) = match (key.code, operator) {
        (KeyCode::Char('d'), Operator::Delete)
        | (KeyCode::Char('c'), Operator::Change)
        | (KeyCode::Char('y'), Operator::Yank) => (|_| {}, Span::Lines),
        (KeyCode::Char('g'), _) => {
            app.pending = PendingCommand::OperatorGo(operator);
            return;
        }
        (KeyCode::Char('G'), _) => (App::move_to_last_line, Span::Lines),
        // Like in Vim, these do nothing without a line to move to.
        (KeyCode::Char('j') | KeyCode::Down, _) if app.cursor_y() + 1 < app.lines().len() => {
            (App::move_down, Span::Lines)
        }
        (KeyCode::Char('k') | KeyCode::Up, _) if app.cursor_y() > 0 => (App::move_up, Span::Lines),
        (KeyCode::Char('h') | KeyCode::Left, _) => (App::move_left, Span::InLine),
        (KeyCode::Char('l' | ' ') | KeyCode::Right, _) => (App::move_right, Span::InLine),
        (KeyCode::Char('0' | '^') | KeyCode::Home, _) => (App::move_to_line_start, Span::InLine),
        (KeyCode::Char('$') | KeyCode::End, _) => (App::move_to_line_end, Span::InLine),
        (KeyCode::Char('w'), _) => (App::move_word_forward, Span::Word),
        (KeyCode::Char('b'), _) => (App::move_word_backward, Span::Back),
        (KeyCode::Char('e'), _) => (App::move_word_end, Span::Inclusive),
        _ => return,
    };
    app.operate(operator, motion, span);
}

/// Handle Vim Insert mode keys
fn handle_vim_insert_mode(key: KeyEvent, app: &mut App, rate_fetcher: &RateFetcher) {
    if key.code == KeyCode::Esc {
        app.mode = InputMode::Normal;
    } else if !handle_shared_key(key, app, rate_fetcher) {
        handle_typing(key, app);
        if let Some(EscapePair(first, second)) = app.config.preferences.insert_escape {
            if key.code == KeyCode::Char(first) && accepts_text_input(key.modifiers) {
                app.pending = PendingCommand::Escape(Instant::now(), second);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TERMINAL_HEIGHT: u16 = 8;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn modified_key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn standard_mode_edits_unicode_and_moves_between_lines() {
        let rate_fetcher = RateFetcher::new();
        let mut app = App::default();
        app.config.preferences.keybinding_mode = KeybindingMode::Standard;
        app.mode = InputMode::Insert;

        handle_standard_mode(
            key(KeyCode::Char('é')),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        handle_standard_mode(
            key(KeyCode::Enter),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        handle_standard_mode(
            key(KeyCode::Char('🧮')),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );

        assert_eq!(app.lines(), &["é".to_string(), "🧮".to_string()]);
        assert_eq!((app.cursor_x(), app.cursor_y()), (1, 1));
        assert!(app.is_dirty());
    }

    #[test]
    fn standard_mode_supports_terminal_native_deletion_shortcuts() {
        let rate_fetcher = RateFetcher::new();
        let mut app = App::default();
        app.config.preferences.keybinding_mode = KeybindingMode::Standard;

        for c in "hello world  ".chars() {
            handle_standard_mode(
                key(KeyCode::Char(c)),
                &mut app,
                TERMINAL_HEIGHT,
                &rate_fetcher,
            );
        }
        handle_standard_mode(
            modified_key(KeyCode::Backspace, KeyModifiers::ALT),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &["hello ".to_string()]);

        handle_standard_mode(
            modified_key(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &[String::new()]);

        for c in "one two".chars() {
            handle_standard_mode(
                key(KeyCode::Char(c)),
                &mut app,
                TERMINAL_HEIGHT,
                &rate_fetcher,
            );
        }
        handle_standard_mode(
            modified_key(KeyCode::Char('w'), KeyModifiers::CONTROL),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &["one ".to_string()]);

        handle_standard_mode(
            modified_key(KeyCode::Backspace, KeyModifiers::SUPER),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &[String::new()]);

        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
            KeyModifiers::META,
            KeyModifiers::HYPER,
        ] {
            handle_standard_mode(
                modified_key(KeyCode::Char('x'), modifiers),
                &mut app,
                TERMINAL_HEIGHT,
                &rate_fetcher,
            );
        }
        assert_eq!(app.lines(), &[String::new()]);

        handle_standard_mode(
            modified_key(KeyCode::Char('X'), KeyModifiers::SHIFT),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &["X".to_string()]);
    }

    #[test]
    fn vim_mode_transitions_and_pending_delete_are_consistent() {
        let rate_fetcher = RateFetcher::new();
        let mut app = App::default();

        handle_vim_mode(
            key(KeyCode::Char('i')),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.mode, InputMode::Insert);
        for code in [
            KeyCode::Char('é'),
            KeyCode::Enter,
            KeyCode::Char('2'),
            KeyCode::Esc,
        ] {
            handle_vim_mode(key(code), &mut app, TERMINAL_HEIGHT, &rate_fetcher);
        }
        assert_eq!(app.mode, InputMode::Normal);

        handle_vim_mode(
            key(KeyCode::Char('d')),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );
        assert_eq!(app.pending, PendingCommand::Operator(Operator::Delete));
        handle_vim_mode(
            key(KeyCode::Char('d')),
            &mut app,
            TERMINAL_HEIGHT,
            &rate_fetcher,
        );

        assert_eq!(app.lines(), &["é".to_string()]);
        assert_eq!(app.pending, PendingCommand::None);
        assert_eq!((app.cursor_x(), app.cursor_y()), (0, 0));
    }

    #[test]
    fn vim_insert_mode_supports_safe_native_deletion_shortcuts() {
        let rate_fetcher = RateFetcher::new();
        let mut app = App::default();
        app.mode = InputMode::Insert;

        for c in "hello world".chars() {
            handle_vim_insert_mode(key(KeyCode::Char(c)), &mut app, &rate_fetcher);
        }
        handle_vim_insert_mode(
            modified_key(KeyCode::Char('w'), KeyModifiers::CONTROL),
            &mut app,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &["hello ".to_string()]);

        handle_vim_insert_mode(
            modified_key(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut app,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &[String::new()]);
        assert_eq!(app.mode, InputMode::Insert);

        for c in "hello world".chars() {
            handle_vim_insert_mode(key(KeyCode::Char(c)), &mut app, &rate_fetcher);
        }
        handle_vim_insert_mode(
            modified_key(KeyCode::Backspace, KeyModifiers::ALT),
            &mut app,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &["hello ".to_string()]);
        handle_vim_insert_mode(
            modified_key(KeyCode::Backspace, KeyModifiers::SUPER),
            &mut app,
            &rate_fetcher,
        );
        assert_eq!(app.lines(), &[String::new()]);

        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
            KeyModifiers::META,
            KeyModifiers::HYPER,
        ] {
            handle_vim_insert_mode(
                modified_key(KeyCode::Char('x'), modifiers),
                &mut app,
                &rate_fetcher,
            );
        }
        assert_eq!(app.lines(), &[String::new()]);
    }

    /// Press keys: a char is itself, `^x` is Ctrl+x, `<` is Backspace, `\n` Enter and
    /// `\u{1b}` Esc.
    fn press(app: &mut App, keys: &str) {
        let rate_fetcher = RateFetcher::new();
        let mut keys = keys.chars();
        while let Some(c) = keys.next() {
            let event = match c {
                '^' => modified_key(
                    KeyCode::Char(keys.next().expect("a key after ^")),
                    KeyModifiers::CONTROL,
                ),
                '<' => key(KeyCode::Backspace),
                '\n' => key(KeyCode::Enter),
                '\u{1b}' => key(KeyCode::Esc),
                c => key(KeyCode::Char(c)),
            };
            handle_key(event, app, TERMINAL_HEIGHT, &rate_fetcher);
        }
    }

    #[test]
    fn insert_mode_ends_without_the_escape_key() {
        let mut app = App::default();
        press(&mut app, "i1jk^[");
        assert_eq!(
            (app.lines(), app.mode),
            (&["1jk".into()][..], InputMode::Normal)
        );

        app.config.preferences.insert_escape = Some(EscapePair('j', 'k'));
        for (keys, text, mode) in [
            ("ccjjk", "j", InputMode::Normal),
            ("cck", "k", InputMode::Insert),
            ("\u{1b}ccj1k", "j1k", InputMode::Insert),
            ("\u{1b}ccjk", "", InputMode::Normal),
        ] {
            press(&mut app, keys);
            assert_eq!(
                (app.lines(), app.mode),
                (&[text.into()][..], mode),
                "{keys:?}"
            );
        }

        press(&mut app, "ij");
        handle_paste("2", &mut app);
        press(&mut app, "k");
        assert_eq!(app.lines(), ["j2k"]);
        press(&mut app, "j");
        app.pending = PendingCommand::Escape(Instant::now() - ESCAPE_TIMEOUT, 'k');
        press(&mut app, "k");
        assert_eq!(app.lines(), ["j2kjk"]);
    }

    #[test]
    fn vim_undoes_commands_and_whole_insert_sessions() {
        let mut app = App::default();
        press(&mut app, "ia = 1\nb = 2\nc = 3\u{1b}");
        assert_eq!(app.lines(), ["a = 1", "b = 2", "c = 3"]);

        press(&mut app, "ggjdd");
        assert_eq!(app.lines(), ["a = 1", "c = 3"]);
        press(&mut app, "ggC9\u{1b}");
        assert_eq!(app.lines(), ["9", "c = 3"]);

        press(&mut app, "Gu");
        assert_eq!(app.lines(), ["a = 1", "c = 3"]);
        assert_eq!((app.cursor_x(), app.cursor_y()), (0, 0));
        press(&mut app, "u");
        assert_eq!(app.lines(), ["a = 1", "b = 2", "c = 3"]);
        assert_eq!(app.cursor_y(), 1);
        press(&mut app, "u");
        assert_eq!(app.lines(), [""]);
        assert!(!app.is_dirty());
        press(&mut app, "u");
        assert_eq!(app.status_message.as_deref(), Some("Nothing to undo"));

        press(&mut app, "^r^r^r^r");
        assert_eq!(app.lines(), ["9", "c = 3"]);
        assert_eq!(app.status_message.as_deref(), Some("Nothing to redo"));
        assert!(app.is_dirty());

        // A new edit drops what could be redone; keys inside help edit nothing.
        press(&mut app, "ux^r");
        assert_eq!(app.lines(), [" = 1", "c = 3"]);
        press(&mut app, "?u?");
        assert_eq!(app.lines(), [" = 1", "c = 3"]);
    }

    /// Text, keys from the first character of line 2, then the text and cursor (column,
    /// line) after them. Every case must also be undone by `u`.
    #[test]
    fn vim_operators_take_what_their_motion_covers() {
        let text = "a b\nцена  = 5 🧮\n\nx y";
        for (keys, expected, cursor) in [
            // Words
            ("dw", "a b\n= 5 🧮\n\nx y", (0, 1)),
            ("lde", "a b\nц  = 5 🧮\n\nx y", (1, 1)),
            ("cwz\u{1b}", "a b\nz  = 5 🧮\n\nx y", (1, 1)),
            ("wwcwz\u{1b}", "a b\nцена  = z 🧮\n\nx y", (9, 1)),
            ("wwwdw", "a b\nцена  = 5 \n\nx y", (10, 1)),
            ("wdb", "a b\n= 5 🧮\n\nx y", (0, 1)),
            ("db", "a \nцена  = 5 🧮\n\nx y", (2, 0)),
            // Inside the line
            ("wd0", "a b\n= 5 🧮\n\nx y", (0, 1)),
            ("wd$", "a b\nцена  \n\nx y", (6, 1)),
            ("wD", "a b\nцена  \n\nx y", (6, 1)),
            ("wdh", "a b\nцена = 5 🧮\n\nx y", (5, 1)),
            ("dl", "a b\nена  = 5 🧮\n\nx y", (0, 1)),
            // Whole lines
            ("dj", "a b\nx y", (0, 1)),
            ("dk", "\nx y", (0, 0)),
            ("dG", "a b", (0, 0)),
            ("dgg", "\nx y", (0, 0)),
            ("jccz\u{1b}", "a b\nцена  = 5 🧮\nz\nx y", (1, 2)),
            ("cGz\u{1b}", "a b\nz", (1, 1)),
            // Put
            ("xp", "a b\nецна  = 5 🧮\n\nx y", (1, 1)),
            ("ddp", "a b\n\nцена  = 5 🧮\nx y", (0, 2)),
            ("yyP", "a b\nцена  = 5 🧮\nцена  = 5 🧮\n\nx y", (0, 1)),
            (
                "ykGp",
                "a b\nцена  = 5 🧮\n\nx y\na b\nцена  = 5 🧮",
                (0, 4),
            ),
            ("ywP", "a b\nцена  цена  = 5 🧮\n\nx y", (5, 1)),
            ("jyyp", "a b\nцена  = 5 🧮\n\n\nx y", (0, 3)),
            // A break between lines is text, too: `x` at the end of a line joins lines.
            ("ggA\u{1b}x$P", "a bцена  = 5 🧮\n\n\nx y", (14, 0)),
        ] {
            let mut app = App::default();
            app.set_lines_for_test(text.split('\n').map(String::from).collect());
            press(&mut app, "j");
            press(&mut app, keys);
            assert_eq!(app.lines().join("\n"), expected, "{keys:?}");
            assert_eq!((app.cursor_x(), app.cursor_y()), cursor, "{keys:?}");
            assert_eq!(app.mode, InputMode::Normal, "{keys:?}");
            while app.is_dirty() {
                press(&mut app, "u");
            }
            assert_eq!(app.lines().join("\n"), text, "{keys:?}");
        }
    }

    /// The same as above for commands on a selection.
    #[test]
    fn vim_visual_commands_work_on_the_selection() {
        let text = "a b\nцена  = 5 🧮\n\nx y";
        for (keys, expected, cursor) in [
            ("ved", "a b\n  = 5 🧮\n\nx y", (0, 1)),
            ("v$x", "a b\n\n\nx y", (0, 1)),
            ("wvbd", "a b\n 5 🧮\n\nx y", (0, 1)),
            ("lvGd", "a b\nц y", (1, 1)),
            ("lvggd", "на  = 5 🧮\n\nx y", (0, 0)),
            ("vec1\u{1b}", "a b\n1  = 5 🧮\n\nx y", (1, 1)),
            ("Vd", "a b\n\nx y", (0, 1)),
            ("Vjs1\u{1b}", "a b\n1\nx y", (1, 1)),
            ("vVkd", "\nx y", (0, 0)),
            ("ggVGd", "", (0, 0)),
            // `o` continues from the other end
            ("lvlohd", "a b\nа  = 5 🧮\n\nx y", (0, 1)),
            // Yank, then put over another selection; the replaced text can be put next
            ("veyggvpp", "ценаa b\nцена  = 5 🧮\n\nx y", (4, 0)),
            ("veyGVp", "a b\nцена  = 5 🧮\n\nцена", (0, 3)),
            ("yyGVp", "a b\nцена  = 5 🧮\n\nцена  = 5 🧮", (0, 3)),
            ("yygglvp", "a\nцена  = 5 🧮\nb\nцена  = 5 🧮\n\nx y", (0, 1)),
            // An empty line has nothing to replace: the register stays
            ("veyjvpp", "a b\nцена  = 5 🧮\nценацена\nx y", (7, 2)),
        ] {
            let mut app = App::default();
            app.set_lines_for_test(text.split('\n').map(String::from).collect());
            press(&mut app, "j");
            press(&mut app, keys);
            assert_eq!(app.lines().join("\n"), expected, "{keys:?}");
            assert_eq!((app.cursor_x(), app.cursor_y()), cursor, "{keys:?}");
            assert_eq!(app.mode, InputMode::Normal, "{keys:?}");
            while app.is_dirty() {
                press(&mut app, "u");
            }
            assert_eq!(app.lines().join("\n"), text, "{keys:?}");
        }
    }

    #[test]
    fn vim_visual_mode_ends_without_a_command() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1 + 2".into(), "3".into()]);
        for keys in [
            "v\u{1b}",
            "vv",
            "VV",
            "vVv\u{1b}",
            "vq\u{1b}",
            "vp",
            "^v",
            "v^o^o",
        ] {
            press(&mut app, keys);
            app.close_picker();
            assert_eq!(app.mode, InputMode::Normal, "{keys:?}");
            assert_eq!(app.lines(), ["1 + 2", "3"], "{keys:?}");
        }
        press(&mut app, "GV^n");
        assert_eq!(app.mode, InputMode::Normal);
        assert_eq!(app.selected_columns(0), None);
    }

    /// Mode, keys, pasted text, then the text and cursor (column, line) after it.
    #[test]
    fn pasted_text_is_never_run_as_commands() {
        use KeybindingMode::{Standard, Vim};
        for (mode, keys, pasted, expected, cursor) in [
            (Vim, "l", "dd\ru", "1dd\nu + 2\n3", (1, 1)),
            (Vim, "d", "d", "d1 + 2\n3", (1, 0)),
            (Vim, "A", "\t5\r\n6\n", "1 + 2 5\n6\n\n3", (0, 2)),
            (Standard, "", "ц\u{1b}🧮", "ц🧮1 + 2\n3", (2, 0)),
            (Vim, "v", "9", "9 + 2\n3", (1, 0)),
            (Vim, "V", "7\n8\n", "7\n8\n3", (1, 1)),
            (Vim, "Vj", "\n", "", (0, 0)),
        ] {
            let mut app = App::default();
            app.set_lines_for_test(vec!["1 + 2".into(), "3".into()]);
            if mode == Standard {
                app.toggle_keybinding_mode();
            }
            press(&mut app, keys);
            handle_paste(pasted, &mut app);
            assert_eq!(app.lines().join("\n"), expected, "{pasted:?}");
            assert_eq!((app.cursor_x(), app.cursor_y()), cursor, "{pasted:?}");
            press(&mut app, if mode == Vim { "\u{1b}u" } else { "^z" });
            assert_eq!(app.lines(), ["1 + 2", "3"], "one undo step: {pasted:?}");
        }
    }

    #[test]
    fn pasting_does_not_answer_questions() {
        let mut app = App::default();
        app.insert_char('1');
        app.show_quit_confirmation = true;
        handle_paste("n", &mut app);
        assert!(app.show_quit_confirmation);
        assert_eq!(app.lines(), ["1"]);

        app.show_quit_confirmation = false;
        app.open_picker();
        let picker = app.picker.as_mut().unwrap();
        picker.mode = PickerMode::ConfirmDelete {
            path: "/numr-no-such-file".into(),
            name: "x".into(),
        };
        handle_paste("y", &mut app);
        let picker = app.picker.as_mut().unwrap();
        assert!(matches!(picker.mode, PickerMode::ConfirmDelete { .. }));
        picker.mode = PickerMode::Browse;
        handle_paste("trip\nq", &mut app);
        assert_eq!(app.picker.as_ref().unwrap().field(), "trip");
        assert_eq!(app.lines(), ["1"]);
    }

    #[test]
    fn pasting_nothing_keeps_the_selection() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["123".into()]);
        press(&mut app, "vl");
        handle_paste("", &mut app);
        handle_paste("\u{1b}", &mut app);
        assert_eq!(app.lines(), ["123"]);
        assert!(matches!(app.mode, InputMode::Visual { .. }));
        handle_paste("4", &mut app);
        assert_eq!(app.lines(), ["43"]);
    }

    #[test]
    fn the_wheel_scrolls_what_is_on_top() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1".into(), "2".into(), "3".into()]);
        handle_scroll(1, &mut app, TERMINAL_HEIGHT);
        assert_eq!(app.cursor_y(), 1);
        press(&mut app, "?");
        handle_scroll(1, &mut app, TERMINAL_HEIGHT);
        assert_eq!((app.cursor_y(), app.help_scroll), (1, 1));
        press(&mut app, "?^o");
        let entry = |name: &str| crate::picker::PickerEntry {
            name: name.into(),
            path: name.into(),
            modified: None,
            is_start: false,
        };
        app.picker.as_mut().unwrap().entries = vec![entry("a"), entry("b")];
        for (delta, selected) in [(1, 1), (1, 1), (-1, 0), (-1, 0)] {
            handle_scroll(delta, &mut app, TERMINAL_HEIGHT);
            assert_eq!(app.picker.as_ref().unwrap().selected, selected);
        }
        assert_eq!(app.cursor_y(), 1);
        app.close_picker();
        handle_scroll(-1, &mut app, TERMINAL_HEIGHT);
        assert_eq!(app.cursor_y(), 0);
    }

    #[test]
    fn only_yanked_text_goes_to_the_system_clipboard() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1 + 2".into(), "3".into()]);
        for (keys, yanked) in [
            ("yw", Some("1 ")),
            ("Vjy", Some("1 + 2\n3\n")),
            ("vjy", Some("1 + 2\n3")),
            ("xddp", None),
        ] {
            press(&mut app, keys);
            assert_eq!(app.yanked.take().as_deref(), yanked, "{keys:?}");
        }
    }

    #[test]
    fn vim_yanks_and_cancelled_operators_leave_the_text_alone() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1 + 2".into(), "3".into()]);
        press(&mut app, "p");
        assert_eq!(app.status_message.as_deref(), Some("Nothing to paste"));
        for keys in [
            "d\u{1b}", "dz", "dgz", "d^d", "^d", "dk", "Gdj", "ggdh", "y$", "yG", "Y", "cd", "yc",
        ] {
            press(&mut app, keys);
            assert_eq!(app.lines(), ["1 + 2", "3"], "{keys:?}");
            assert_eq!(app.pending, PendingCommand::None, "{keys:?}");
            assert_eq!(app.mode, InputMode::Normal, "{keys:?}");
            assert!(!app.is_dirty(), "{keys:?}");
        }
        // Deleting every line leaves an empty one.
        press(&mut app, "ggdGp");
        assert_eq!(app.lines(), ["", "1 + 2", "3"]);
    }

    #[test]
    fn vim_yank_does_not_scroll() {
        let mut app = App::default();
        app.set_lines_for_test((0..50).map(|n| n.to_string()).collect());
        app.set_viewport_size(40, 10);
        press(&mut app, "yG");
        assert_eq!((app.viewport_y(), app.cursor_y()), (0, 0));
    }

    #[test]
    fn an_insert_session_ends_with_the_document_it_was_in() {
        let dir = std::env::temp_dir().join(format!("numr-switch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("short.numr");
        std::fs::write(&path, "7\n").unwrap();
        let mut app = App::default();
        app.set_lines_for_test(vec!["1".into(), "2".into(), "3".into()]);
        press(&mut app, "Gi");
        app.open_document(path, crate::app::UnsavedChanges::Refuse)
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        press(&mut app, "8\u{1b}u");
        assert_eq!((app.cursor_x(), app.cursor_y()), (0, 0));
        press(&mut app, "dd");
        assert_eq!(app.lines(), [""]);
    }

    #[test]
    fn clearing_in_insert_mode_can_be_undone() {
        let mut app = App::default();
        press(&mut app, "i1\n2^n3\u{1b}");
        assert_eq!(app.lines(), ["3"]);
        press(&mut app, "u");
        assert_eq!(app.lines(), ["1", "2"]);
        assert_eq!((app.cursor_x(), app.cursor_y()), (1, 1));
        press(&mut app, "u");
        assert_eq!(app.lines(), [""]);
    }

    #[test]
    fn text_typed_and_erased_again_is_not_a_change() {
        let mut app = App::default();
        for keys in ["i1<\u{1b}", "dd", "cc\u{1b}"] {
            press(&mut app, keys);
            assert!(!app.is_dirty(), "{keys:?}");
        }
    }

    #[test]
    fn switching_the_keybinding_mode_cancels_a_pending_command() {
        let mut app = App::default();
        app.set_lines_for_test(vec!["1".into(), "2".into()]);
        press(&mut app, "d");
        app.toggle_keybinding_mode();
        app.toggle_keybinding_mode();
        press(&mut app, "d");
        assert_eq!(app.lines(), ["1", "2"]);
    }

    #[test]
    fn standard_mode_undoes_words_deletions_and_clearing() {
        let mut app = App::default();
        app.toggle_keybinding_mode();
        press(&mut app, "tax = 15\n<<<");
        assert_eq!(app.lines(), ["tax = "]);
        press(&mut app, "^z");
        assert_eq!(app.lines(), ["tax = 15", ""]);
        press(&mut app, "^z^z");
        assert_eq!(app.lines(), ["tax = "]);
        press(&mut app, "^y^n");
        assert_eq!(app.lines(), [""]);
        press(&mut app, "^z");
        assert_eq!(app.lines(), ["tax = 15"]);
        assert_eq!((app.cursor_x(), app.cursor_y()), (8, 0));
    }

    #[test]
    fn undo_tracks_the_saved_file_and_stops_at_opening() {
        let dir = std::env::temp_dir().join(format!("numr-undo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doc.numr");
        std::fs::write(&path, "1\n").unwrap();
        let mut config = crate::config::Config::default();
        config.preferences.open_at_end = true;
        let mut app = App::new(Some(path.clone()), config);
        app.config.preferences.keybinding_mode = KeybindingMode::Vim;
        app.mode = InputMode::Normal;

        press(&mut app, "u");
        assert_eq!(app.lines(), ["1", ""]);
        press(&mut app, "i2\u{1b}");
        app.save().unwrap();
        press(&mut app, "u");
        assert!(app.is_dirty(), "the file has the undone text");
        press(&mut app, "^r");
        assert!(!app.is_dirty());

        // The added empty line is again not a part of the document after an undo.
        press(&mut app, "u");
        app.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quit_flow_preserves_unsaved_documents_until_the_user_decides() {
        let mut app = App::default();
        assert_eq!(quit(&mut app), ControlFlow::Exit);

        app.insert_char('1');
        assert_eq!(quit(&mut app), ControlFlow::Continue);

        app.show_quit_confirmation = true;
        assert_eq!(
            handle_quit_confirmation(KeyCode::Esc, &mut app),
            ControlFlow::Continue
        );
        assert!(!app.show_quit_confirmation);
        assert!(app.is_dirty());

        app.show_quit_confirmation = true;
        assert_eq!(
            handle_quit_confirmation(KeyCode::Char('y'), &mut app),
            ControlFlow::Continue
        );
        assert!(app.is_dirty());
        assert!(app
            .status_message
            .as_deref()
            .is_some_and(|message| message.starts_with("Save failed:")));

        assert_eq!(
            handle_quit_confirmation(KeyCode::Char('n'), &mut app),
            ControlFlow::Exit
        );
    }

    #[test]
    fn autosave_on_quit_saves_and_exits_without_confirmation() {
        let dir = std::env::temp_dir().join(format!(
            "numr-autosave-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doc.numr");

        let mut app = App::new(Some(path.clone()), crate::config::Config::default());
        app.config.preferences.autosave_on_quit = true;
        app.insert_char('1');
        assert!(app.is_dirty());

        assert_eq!(quit(&mut app), ControlFlow::Exit);
        assert!(!app.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim_end(), "1");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn autosave_on_quit_falls_back_to_confirmation_when_save_fails() {
        let mut app = App::default();
        app.config.preferences.autosave_on_quit = true;
        app.insert_char('1');

        assert_eq!(quit(&mut app), ControlFlow::Continue);
        assert!(app.is_dirty());
        assert!(app
            .status_message
            .as_deref()
            .is_some_and(|message| message.starts_with("Save failed:")));
    }

    #[test]
    fn help_keys_are_mode_aware() {
        for mode in [KeybindingMode::Standard, KeybindingMode::Vim] {
            let mut app = App::default();
            app.config.preferences.keybinding_mode = mode;
            assert!(handle_help(KeyCode::F(1), &mut app, 24));
            assert!(app.show_help);
            assert!(handle_help(KeyCode::Down, &mut app, 24));
            assert_eq!(app.help_scroll, 1);

            let close_key = if mode == KeybindingMode::Vim {
                KeyCode::Char('q')
            } else {
                KeyCode::Esc
            };
            assert!(handle_help(close_key, &mut app, 24));
            assert!(!app.show_help);
        }
    }
}
