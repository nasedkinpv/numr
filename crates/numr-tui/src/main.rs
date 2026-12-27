//! numr TUI - Terminal User Interface for the numr calculator

mod app;
mod clipboard;
mod config;
mod documents;
mod keys;
mod line_layout;
mod picker;
mod popups;
mod rates;
mod theme;
mod ui;

use crossterm::{
    cursor::SetCursorStyle,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::supports_keyboard_enhancement,
};
use ratatui::DefaultTerminal;
use std::io;
use std::time::Duration;

use app::{App, InputMode};
use clap::Parser;
use directories::ProjectDirs;
use keys::{handle_key, handle_paste, handle_scroll, ControlFlow};
use ratatui::layout::Rect;
use rates::RateFetcher;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "numr", author, version, about, long_about = None)]
struct Args {
    /// Path to the numr file to open
    #[arg(value_name = "FILE")]
    file: Option<PathBuf>,
}

/// Expand ~ to home directory (cross-platform)
fn expand_tilde(path: &str) -> PathBuf {
    if let Some(stripped) = path.strip_prefix("~/") {
        if let Some(base) = directories::BaseDirs::new() {
            return base.home_dir().join(stripped);
        }
    }
    PathBuf::from(path)
}

/// Turn off what `TerminalSession::enter` turned on.
fn disable_features(out: &mut impl io::Write, keyboard_enhancement: bool) -> io::Result<()> {
    if keyboard_enhancement {
        execute!(out, PopKeyboardEnhancementFlags)?;
    }
    execute!(
        out,
        DisableBracketedPaste,
        DisableMouseCapture,
        SetCursorStyle::DefaultUserShape
    )
}

/// Release builds abort on a panic, so nothing is dropped: only this hook, which runs
/// before Ratatui's own, can give the shell a usable terminal back.
fn restore_features_on_panic(keyboard_enhancement: bool) {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_features(&mut io::stdout(), keyboard_enhancement);
        hook(info);
    }));
}

/// Ratatui owns raw mode and the alternate screen. This session owns only the
/// crossterm features that Ratatui deliberately leaves to applications.
struct TerminalSession {
    terminal: DefaultTerminal,
    active: bool,
    keyboard_enhancement: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        let terminal = match ratatui::try_init() {
            Ok(terminal) => terminal,
            Err(error) => {
                ratatui::restore();
                return Err(error);
            }
        };
        let mut session = Self {
            terminal,
            active: true,
            keyboard_enhancement: false,
        };

        let setup = (|| {
            execute!(
                session.terminal.backend_mut(),
                EnableMouseCapture,
                EnableBracketedPaste,
                SetCursorStyle::DefaultUserShape
            )?;
            if matches!(supports_keyboard_enhancement(), Ok(true)) {
                session.keyboard_enhancement = true;
                execute!(
                    session.terminal.backend_mut(),
                    PushKeyboardEnhancementFlags(
                        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    )
                )?;
            }
            Ok(())
        })();
        if let Err(error) = setup {
            let _ = session.restore();
            return Err(error);
        }
        restore_features_on_panic(session.keyboard_enhancement);

        Ok(session)
    }

    fn terminal_mut(&mut self) -> &mut DefaultTerminal {
        &mut self.terminal
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;

        let mut first_error = None;
        remember_first_error(
            disable_features(self.terminal.backend_mut(), self.keyboard_enhancement),
            &mut first_error,
        );
        if let Err(error) = ratatui::try_restore() {
            remember_first_error(Err(error), &mut first_error);
            // try_restore short-circuits if disabling raw mode fails. Still
            // attempt the lower-impact screen cleanup before returning.
            remember_first_error(
                execute!(
                    self.terminal.backend_mut(),
                    crossterm::terminal::LeaveAlternateScreen
                ),
                &mut first_error,
            );
        }
        remember_first_error(self.terminal.show_cursor(), &mut first_error);

        first_error.map_or(Ok(()), Err)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn remember_first_error(result: io::Result<()>, first_error: &mut Option<io::Error>) {
    if let Err(error) = result {
        if first_error.is_none() {
            *first_error = Some(error);
        }
    }
}

fn main() -> io::Result<()> {
    // Parse args first - handles --help/--version before terminal setup
    let args = Args::parse();

    // Load config
    let (config, config_warning) = config::Config::load();

    // Determine path: CLI arg > config.files.default_path > default location
    let path = args.file.or_else(|| {
        config
            .files
            .default_path
            .as_ref()
            .map(|s| expand_tilde(s))
            .or_else(|| {
                ProjectDirs::from("", "", "numr")
                    .map(|proj_dirs| proj_dirs.config_dir().join("default.numr"))
            })
    });

    // Setup terminal only after arg parsing to keep --help/--version ordinary.
    let mut terminal = TerminalSession::enter()?;

    // Create app and run
    let mut app = App::new(path, config);

    // Show config warning if any
    if let Some(warning) = config_warning {
        app.set_status(&warning);
    }

    // Rates are fetched by the event loop as soon as the document names a currency.
    let rate_fetcher = RateFetcher::new();

    let run_result = run_app(terminal.terminal_mut(), &mut app, &rate_fetcher);
    let restore_result = terminal.restore();
    run_result?;
    restore_result
}

fn run_app(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    rate_fetcher: &RateFetcher,
) -> io::Result<()> {
    let mut stdout = io::stdout();
    let mut needs_redraw = true;

    loop {
        needs_redraw |= app.clear_status_if_expired();
        needs_redraw |= rate_fetcher.try_complete(app);
        if app.rates_refresh_due() {
            rate_fetcher.request(app);
            needs_redraw = true;
        }

        if needs_redraw {
            let terminal_size = terminal.size()?;
            let terminal_area = Rect::new(0, 0, terminal_size.width, terminal_size.height);
            let (viewport_width, viewport_height) = ui::viewport_dimensions(app, terminal_area);
            app.set_viewport_size(viewport_width, viewport_height);

            terminal.draw(|frame| ui::draw(frame, app))?;
            update_cursor_style(&mut stdout, app)?;
            needs_redraw = false;
        }

        let wakeup = app.next_wakeup();
        let poll_timeout = wakeup.unwrap_or(Duration::from_secs(60 * 60));
        if event::poll(poll_timeout)? {
            needs_redraw = true;
            match event::read()? {
                // Windows also reports releases.
                Event::Key(key) if !key.is_release() => {
                    let terminal_height = terminal.size()?.height;
                    if handle_key(key, app, terminal_height, rate_fetcher) == ControlFlow::Exit {
                        return Ok(());
                    }
                    if let Some(text) = app.yanked.take() {
                        if clipboard::copy(&text, terminal.backend_mut()).is_err() {
                            app.set_status("Copy failed");
                        }
                    }
                }
                Event::Paste(text) => handle_paste(&text, app),
                Event::Mouse(mouse) => match mouse.kind {
                    event::MouseEventKind::ScrollDown => {
                        handle_scroll(1, app, terminal.size()?.height);
                    }
                    event::MouseEventKind::ScrollUp => {
                        handle_scroll(-1, app, terminal.size()?.height);
                    }
                    _ => {}
                },
                _ => {}
            }
        } else if wakeup.is_some() {
            // Scheduled frames also update the rate age while the editor is idle.
            needs_redraw = true;
        }
    }
}

/// Update cursor style based on current mode; Standard mode always inserts.
fn update_cursor_style(stdout: &mut io::Stdout, app: &App) -> io::Result<()> {
    let style = match app.mode {
        InputMode::Insert => SetCursorStyle::BlinkingBar,
        InputMode::Normal | InputMode::Visual { .. } => SetCursorStyle::DefaultUserShape,
    };
    execute!(stdout, style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_terminal_error_is_not_masked_by_cleanup_errors() {
        let mut first = None;
        remember_first_error(
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "first")),
            &mut first,
        );
        remember_first_error(Err(io::Error::other("second")), &mut first);

        assert_eq!(first.unwrap().to_string(), "first");
    }
}
