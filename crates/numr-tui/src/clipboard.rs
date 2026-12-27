//! Copying to the system clipboard.
//!
//! A system tool comes first, because it works in every terminal and the text outlives
//! numr. Over SSH, or without a tool, the terminal is asked to copy (OSC 52). tmux ignores
//! that request from programs by default, but passes on what it is given itself.

use crossterm::{clipboard::CopyToClipboard, execute};
use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// numr stands still while a tool runs, so a stuck one is stopped.
const TOOL_TIMEOUT: Duration = Duration::from_secs(1);

pub fn copy(text: &str, terminal: &mut impl Write) -> io::Result<()> {
    let tools = tools(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if tools.iter().any(|tool| run(tool, text).is_ok()) {
        return Ok(());
    }
    execute!(terminal, CopyToClipboard::to_clipboard_from(text))
}

/// The commands that may reach the clipboard of the screen numr is shown on.
fn tools(is_set: impl Fn(&str) -> bool) -> Vec<&'static [&'static str]> {
    let mut tools: Vec<&[&str]> = Vec::new();
    if !is_set("SSH_CONNECTION") && !is_set("SSH_TTY") {
        if cfg!(target_os = "macos") {
            // pbcopy reads its input in the encoding of the locale.
            tools.push(&["env", "LC_ALL=en_US.UTF-8", "pbcopy"]);
        }
        if is_set("WAYLAND_DISPLAY") {
            tools.push(&["wl-copy", "--type", "text/plain"]);
        }
        if is_set("DISPLAY") {
            tools.push(&["xclip", "-selection", "clipboard"]);
            tools.push(&["xsel", "--clipboard", "--input"]);
        }
    }
    if is_set("TMUX") {
        tools.push(&["tmux", "load-buffer", "-w", "-"]);
    }
    tools
}

fn run(tool: &[&str], text: &str) -> io::Result<()> {
    // The tools stay in the background to serve the text: they must not hold the terminal.
    let mut child = Command::new(tool[0])
        .args(&tool[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let text = text.to_owned();
        // A stuck tool does not read either; stopping it ends this thread.
        std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    }
    let deadline = Instant::now() + TOOL_TIMEOUT;
    while Instant::now() < deadline {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(_) => return Err(io::Error::other("the clipboard tool failed")),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    child.kill()?;
    child.wait()?;
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_session_uses_the_tools_of_its_display() {
        let names = |set: &[&str]| -> Vec<&str> {
            tools(|name| set.contains(&name))
                .iter()
                .map(|tool| tool[0])
                .filter(|name| *name != "env")
                .collect()
        };
        assert_eq!(
            names(&["WAYLAND_DISPLAY", "DISPLAY"]),
            ["wl-copy", "xclip", "xsel"]
        );
        assert_eq!(names(&["DISPLAY"]), ["xclip", "xsel"]);
        assert!(names(&[]).is_empty());
        assert_eq!(names(&["DISPLAY", "TMUX"]), ["xclip", "xsel", "tmux"]);
        assert!(names(&["DISPLAY", "SSH_TTY"]).is_empty());
        assert_eq!(names(&["DISPLAY", "SSH_TTY", "TMUX"]), ["tmux"]);
    }

    #[test]
    fn a_missing_failing_or_stuck_tool_is_an_error() {
        assert!(run(&["numr-no-such-tool"], "1").is_err());
        assert!(run(&["false"], "1").is_err());
        assert!(run(&["cat"], "1").is_ok());
        let long = "1".repeat(1 << 20);
        assert!(run(&["cat"], &long).is_ok());
        let error = run(&["sleep", "30"], &long).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
