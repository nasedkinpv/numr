//! State of the documents popup (Ctrl+O). File operations go through
//! `App`'s document operations; this module only holds what the popup shows.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::documents::{same_file, Library};

/// A row of the popup.
#[derive(Debug, Clone, PartialEq)]
pub struct PickerEntry {
    pub name: String,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    /// The document numr started with: listed first, never renamed or deleted here
    pub is_start: bool,
}

/// What a confirmation prompt continues with.
#[derive(Debug, Clone, PartialEq)]
pub enum PendingAction {
    Open(PathBuf),
    Create(String),
}

/// What the popup is doing.
#[derive(Debug, Clone, PartialEq)]
pub enum PickerMode {
    /// Typing filters the list
    Browse,
    /// Typing edits the new name of `from`
    Rename { from: PathBuf },
    /// Typing edits the name to save the open document as
    SaveAs,
    /// Asking whether to delete a document
    ConfirmDelete { path: PathBuf, name: String },
    /// The open document has unsaved changes: save, discard, or cancel `then`
    Unsaved { then: PendingAction },
}

#[derive(Debug, Clone)]
pub struct Picker {
    pub library: Library,
    pub entries: Vec<PickerEntry>,
    /// Totals of each entry, same order as `entries`
    pub totals: Vec<String>,
    pub query: String,
    pub input: String,
    pub selected: usize,
    pub mode: PickerMode,
    pub message: Option<String>,
}

impl Picker {
    pub fn new(library: Library) -> Self {
        Self {
            library,
            entries: Vec::new(),
            totals: Vec::new(),
            query: String::new(),
            input: String::new(),
            selected: 0,
            mode: PickerMode::Browse,
            message: None,
        }
    }

    /// List the start document first, then the library, newest first.
    pub fn reload(&mut self, start: Option<&Path>) {
        let mut entries: Vec<PickerEntry> = match self.library.list() {
            Ok(entries) => entries
                .into_iter()
                .filter(|entry| !start.is_some_and(|start| same_file(&entry.path, start)))
                .map(|entry| PickerEntry {
                    name: entry.name,
                    path: entry.path,
                    modified: entry.modified,
                    is_start: false,
                })
                .collect(),
            Err(error) => {
                self.message = Some(format!(
                    "Cannot list {}: {error}",
                    self.library.dir().display()
                ));
                Vec::new()
            }
        };
        if let Some(start) = start {
            entries.insert(
                0,
                PickerEntry {
                    name: start
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("default")
                        .to_string(),
                    path: start.to_path_buf(),
                    modified: std::fs::metadata(start).and_then(|m| m.modified()).ok(),
                    is_start: true,
                },
            );
        }
        self.entries = entries;
        self.totals = vec![String::new(); self.entries.len()];
        self.clamp_selection();
    }

    /// Indexes into `entries` matching the filter, in display order.
    pub fn visible(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.name.to_lowercase().contains(query.trim()))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn selected_entry(&self) -> Option<&PickerEntry> {
        self.visible()
            .get(self.selected)
            .map(|index| &self.entries[*index])
    }

    pub fn move_selection(&mut self, delta: isize) {
        let count = self.visible().len();
        if count == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count as isize) as usize;
    }

    pub fn clamp_selection(&mut self) {
        let count = self.visible().len();
        self.selected = self.selected.min(count.saturating_sub(1));
    }

    /// Whether typing edits a text field (filter or name).
    pub fn is_typing(&self) -> bool {
        matches!(
            self.mode,
            PickerMode::Browse | PickerMode::SaveAs | PickerMode::Rename { .. }
        )
    }

    /// The text field currently being edited.
    pub fn field_mut(&mut self) -> &mut String {
        match self.mode {
            PickerMode::Browse => &mut self.query,
            _ => &mut self.input,
        }
    }

    pub fn field(&self) -> &str {
        match self.mode {
            PickerMode::Browse => &self.query,
            _ => &self.input,
        }
    }
}

/// "5m ago", "3h ago", "2d ago" for the list.
pub fn age_label(modified: Option<SystemTime>) -> String {
    let Some(elapsed) = modified.and_then(|time| time.elapsed().ok()) else {
        return String::new();
    };
    let minutes = elapsed.as_secs() / 60;
    match minutes {
        0 => "now".to_string(),
        1..=59 => format!("{minutes}m ago"),
        60..=1439 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_start_document_comes_first_and_the_filter_matches_names() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("numr-picker-{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        let start = dir.join("start.txt");
        fs::write(&start, "1\n").unwrap();
        fs::write(dir.join("budget.numr"), "1\n").unwrap();
        fs::write(dir.join("Viaggio.numr"), "2\n").unwrap();

        let mut picker = Picker::new(Library::new(dir.clone()));
        picker.reload(Some(&start));
        assert_eq!(picker.entries.len(), 3);
        assert!(picker.entries[0].is_start);
        assert_eq!(picker.entries[0].name, "start");

        picker.query = "via".to_string();
        assert_eq!(picker.selected_entry().unwrap().name, "Viaggio");
        picker.query = "zzz".to_string();
        assert!(picker.selected_entry().is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
