//! Named documents kept in one folder: list, open, save as, rename and delete.
//!
//! The start document (the default file, or the one given on the command line)
//! is always listed first and cannot be renamed or deleted from the picker.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use directories::ProjectDirs;

pub const EXTENSION: &str = "numr";

/// Folder of the named documents: `~/.config/numr/docs`.
pub fn docs_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "numr").map(|dirs| dirs.config_dir().join("docs"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub is_start: bool,
}

/// List the start document first, then the named documents, newest first.
pub fn list(dir: &Path, start: Option<&Path>) -> Vec<Entry> {
    let mut entries: Vec<Entry> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == EXTENSION))
        .filter(|path| Some(path.as_path()) != start)
        .filter_map(|path| {
            let name = path.file_stem()?.to_str()?.to_string();
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
            Some(Entry {
                name,
                path,
                modified,
                is_start: false,
            })
        })
        .collect();
    entries.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));

    if let Some(start) = start {
        let name = start
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("default")
            .to_string();
        let modified = fs::metadata(start).and_then(|m| m.modified()).ok();
        entries.insert(
            0,
            Entry {
                name,
                path: start.to_path_buf(),
                modified,
                is_start: true,
            },
        );
    }
    entries
}

/// Check a document name typed by the user and return it without extension.
pub fn validate_name(name: &str) -> Result<String, &'static str> {
    let name = name.trim();
    let name = name
        .strip_suffix(&format!(".{EXTENSION}"))
        .unwrap_or(name)
        .trim();
    if name.is_empty() {
        return Err("Type a name first");
    }
    if name.starts_with('.')
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
    {
        return Err("Names cannot contain / or \\ or start with a dot");
    }
    Ok(name.to_string())
}

pub fn path_for(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.{EXTENSION}"))
}

/// Rename a document file, refusing to overwrite another one.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a document with this name already exists",
        ));
    }
    fs::rename(from, to)
}

pub fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// "5m ago", "3h ago", "2d ago" for the picker list.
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

/// What the picker's text field is used for.
#[derive(Debug, Clone, PartialEq)]
pub enum PickerMode {
    /// Typing filters the list
    Browse,
    /// Typing edits the new name of `from`
    Rename { from: PathBuf },
    /// Typing edits the name to save the current document as
    SaveAs,
}

/// State of the documents popup (Ctrl+O).
#[derive(Debug, Clone)]
pub struct Picker {
    pub dir: PathBuf,
    pub start: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// Totals of each entry, same order as `entries`
    pub totals: Vec<String>,
    pub query: String,
    pub input: String,
    pub selected: usize,
    pub mode: PickerMode,
    pub message: Option<String>,
}

impl Picker {
    pub fn new(dir: PathBuf, start: Option<PathBuf>) -> Self {
        let mut picker = Self {
            dir,
            start,
            entries: Vec::new(),
            totals: Vec::new(),
            query: String::new(),
            input: String::new(),
            selected: 0,
            mode: PickerMode::Browse,
            message: None,
        };
        picker.reload();
        picker
    }

    pub fn reload(&mut self) {
        self.entries = list(&self.dir, self.start.as_deref());
        self.totals = vec![String::new(); self.entries.len()];
        self.clamp_selection();
    }

    /// Indexes into `entries` matching the filter, in display order.
    pub fn visible(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_directory(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("numr-library-{name}-{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_validated_and_lose_the_extension() {
        assert_eq!(validate_name("  budget.numr "), Ok("budget".to_string()));
        assert_eq!(
            validate_name("viaggio 2027"),
            Ok("viaggio 2027".to_string())
        );
        assert!(validate_name("").is_err());
        assert!(validate_name("../x").is_err());
        assert!(validate_name(".hidden").is_err());
    }

    #[test]
    fn list_puts_the_start_document_first_and_filters_by_name() {
        let dir = temporary_directory("list");
        let start = dir.join("start.txt");
        fs::write(&start, "1\n").unwrap();
        fs::write(dir.join("budget.numr"), "1\n").unwrap();
        fs::write(dir.join("Viaggio.numr"), "2\n").unwrap();
        fs::write(dir.join("notes.txt"), "x\n").unwrap();

        let mut picker = Picker::new(dir.clone(), Some(start.clone()));
        let names: Vec<_> = picker.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[0], "start");
        assert!(picker.entries[0].is_start);
        assert_eq!(names.len(), 3);

        picker.query = "via".to_string();
        assert_eq!(picker.selected_entry().unwrap().name, "Viaggio");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_refuses_to_overwrite_and_delete_ignores_missing_files() {
        let dir = temporary_directory("rename");
        let a = path_for(&dir, "a");
        let b = path_for(&dir, "b");
        fs::write(&a, "1\n").unwrap();
        fs::write(&b, "2\n").unwrap();
        assert!(rename(&a, &b).is_err());
        rename(&a, &path_for(&dir, "c")).unwrap();
        assert!(path_for(&dir, "c").exists());
        delete(&b).unwrap();
        delete(&b).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
