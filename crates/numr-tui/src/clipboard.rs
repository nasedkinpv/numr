//! Copying to the system clipboard.
//!
//! A system tool comes first, because it works in every terminal and the text outlives
//! numr. Over SSH, or without a tool, the terminal is asked to copy (OSC 52).

use crossterm::{clipboard::CopyToClipboard, execute};
use std::io::{self, Write};
use std::process::{Command, Stdio};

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
    if is_set("SSH_CONNECTION") || is_set("SSH_TTY") {
        return tools;
    }
    if cfg!(target_os = "macos") {
        tools.push(&["pbcopy"]);
    }
    if is_set("WAYLAND_DISPLAY") {
        tools.push(&["wl-copy", "--type", "text/plain"]);
    }
    if is_set("DISPLAY") {
        tools.push(&["xclip", "-selection", "clipboard"]);
        tools.push(&["xsel", "--clipboard", "--input"]);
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
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(text.as_bytes()));
    let status = child.wait()?;
    written?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("the clipboard tool failed"))
    }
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
                .filter(|name| *name != "pbcopy")
                .collect()
        };
        assert_eq!(
            names(&["WAYLAND_DISPLAY", "DISPLAY"]),
            ["wl-copy", "xclip", "xsel"]
        );
        assert_eq!(names(&["DISPLAY"]), ["xclip", "xsel"]);
        assert!(names(&[]).is_empty());
        assert!(
            tools(|_| true).is_empty(),
            "over SSH the display is another one"
        );
    }

    #[test]
    fn a_missing_or_failing_tool_is_an_error() {
        assert!(run(&["numr-no-such-tool"], "1").is_err());
        assert!(run(&["false"], "1").is_err());
        assert!(run(&["cat"], "1").is_ok());
    }
}
