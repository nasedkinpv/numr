//! Named documents kept in one folder, independent of any UI.
//!
//! [`Library`] lists, creates, writes, renames and deletes `*.numr` files in
//! one folder. Every operation refuses to overwrite an existing document, and a
//! failed operation leaves the folder as it was: new files are written to a
//! private temporary file and then linked into place, which fails if the
//! destination exists; renames link the new name before removing the old one.
//! What the open document does around these operations (unsaved changes, which
//! file is open) is handled by `App`.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use directories::ProjectDirs;

use numr_core::persistence::atomic_write;

pub const EXTENSION: &str = "numr";

/// Folder of the named documents: `<config dir>/numr/docs`.
pub fn docs_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some("/numr-no-such-folder".into()); // never the developer's own documents
    }
    ProjectDirs::from("", "", "numr").map(|dirs| dirs.config_dir().join("docs"))
}

/// Whether two paths, possibly spelled differently, name the same file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[derive(Debug)]
pub enum LibraryError {
    /// The name cannot be used for a document file
    InvalidName(&'static str),
    /// Another document already has this name
    AlreadyExists(String),
    /// The path is not a document of this library
    NotInLibrary,
    Io(io::Error),
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LibraryError::InvalidName(reason) => f.write_str(reason),
            LibraryError::AlreadyExists(name) => write!(f, "{name} already exists"),
            LibraryError::NotInLibrary => f.write_str("not a document of the documents folder"),
            LibraryError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for LibraryError {}

impl From<io::Error> for LibraryError {
    fn from(error: io::Error) -> Self {
        LibraryError::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

/// Check a document name and return it without the extension.
pub fn validate_name(name: &str) -> Result<String, LibraryError> {
    let name = name.trim();
    let name = name
        .strip_suffix(&format!(".{EXTENSION}"))
        .unwrap_or(name)
        .trim();
    if name.is_empty() {
        return Err(LibraryError::InvalidName("Type a name first"));
    }
    if name.starts_with('.')
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
    {
        return Err(LibraryError::InvalidName(
            "Names cannot contain / or \\ or start with a dot",
        ));
    }
    Ok(name.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    dir: PathBuf,
}

impl Library {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of the document called `name`, after validating the name.
    pub fn path_for(&self, name: &str) -> Result<PathBuf, LibraryError> {
        let name = validate_name(name)?;
        Ok(self.dir.join(format!("{name}.{EXTENSION}")))
    }

    /// Name of a document of this library, or None for any other path.
    pub fn name_of(&self, path: &Path) -> Option<String> {
        if path.parent() != Some(self.dir.as_path())
            || path.extension().is_none_or(|ext| ext != EXTENSION)
        {
            return None;
        }
        let name = path.file_stem()?.to_str()?;
        validate_name(name).ok()
    }

    /// Documents, newest first. A missing folder has no documents.
    pub fn list(&self) -> io::Result<Vec<Entry>> {
        let read_dir = match fs::read_dir(&self.dir) {
            Ok(read_dir) => read_dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut entries = Vec::new();
        for entry in read_dir {
            let path = entry?.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = self.name_of(&path) else {
                continue;
            };
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
            entries.push(Entry {
                name,
                path,
                modified,
            });
        }
        entries.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));
        Ok(entries)
    }

    /// Write a new document called `name`; fails if one already exists.
    pub fn write_new(&self, name: &str, contents: &[u8]) -> Result<PathBuf, LibraryError> {
        let path = self.path_for(name)?;
        let name = validate_name(name)?;
        if path.exists() {
            return Err(LibraryError::AlreadyExists(name));
        }
        // Write privately and durably first, then link into place: linking
        // fails if another document appeared meanwhile, and never overwrites.
        let staged = self.dir.join(format!(".{name}.{}.new", std::process::id()));
        atomic_write(&staged, contents)?;
        let linked = fs::hard_link(&staged, &path);
        let _ = fs::remove_file(&staged);
        match linked {
            Ok(()) => Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(LibraryError::AlreadyExists(name))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Give a document a new name; fails if another document has it.
    pub fn rename(&self, from: &Path, name: &str) -> Result<PathBuf, LibraryError> {
        if self.name_of(from).is_none() {
            return Err(LibraryError::NotInLibrary);
        }
        let to = self.path_for(name)?;
        if to == from {
            return Ok(to);
        }
        // Link the new name first: it fails if the name is taken, and the
        // document is never without a name if removing the old one fails.
        match fs::hard_link(from, &to) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(LibraryError::AlreadyExists(validate_name(name)?));
            }
            Err(error) => return Err(error.into()),
        }
        if let Err(error) = fs::remove_file(from) {
            let _ = fs::remove_file(&to);
            return Err(error.into());
        }
        Ok(to)
    }

    /// Delete a document of this library.
    pub fn delete(&self, path: &Path) -> Result<(), LibraryError> {
        if self.name_of(path).is_none() {
            return Err(LibraryError::NotInLibrary);
        }
        fs::remove_file(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn library(test_name: &str) -> Library {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Library::new(std::env::temp_dir().join(format!(
            "numr-library-{test_name}-{}-{nonce}",
            std::process::id()
        )))
    }

    #[test]
    fn names_are_validated() {
        assert_eq!(validate_name(" budget.numr ").unwrap(), "budget");
        for bad in ["", "  ", ".hidden", "a/b", "a\\b", "tab\there"] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn documents_are_written_listed_renamed_and_deleted_without_overwriting() {
        let library = library("lifecycle");
        assert!(library.list().unwrap().is_empty(), "missing folder");

        let budget = library.write_new("budget", b"10 eur\n").unwrap();
        let trip = library.write_new("trip.numr", b"5 usd\n").unwrap();
        assert!(matches!(
            library.write_new("budget", b"other\n"),
            Err(LibraryError::AlreadyExists(_))
        ));
        assert_eq!(fs::read_to_string(&budget).unwrap(), "10 eur\n");

        fs::write(library.dir().join("notes.txt"), "x").unwrap();
        let mut names: Vec<String> = library
            .list()
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        names.sort();
        assert_eq!(names, ["budget", "trip"]);

        assert!(matches!(
            library.rename(&budget, "trip"),
            Err(LibraryError::AlreadyExists(_))
        ));
        assert_eq!(fs::read_to_string(&trip).unwrap(), "5 usd\n");
        assert_eq!(library.rename(&budget, "budget").unwrap(), budget);
        let spese = library.rename(&budget, "spese").unwrap();
        assert!(!budget.exists());
        assert_eq!(fs::read_to_string(&spese).unwrap(), "10 eur\n");

        let outside = library.dir().join("notes.txt");
        assert!(matches!(
            library.delete(&outside),
            Err(LibraryError::NotInLibrary)
        ));
        assert!(matches!(
            library.rename(&outside, "x"),
            Err(LibraryError::NotInLibrary)
        ));
        library.delete(&spese).unwrap();
        assert!(!spese.exists());
        assert!(library.delete(&spese).is_err());

        let leftovers: Vec<_> = fs::read_dir(library.dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        fs::remove_dir_all(library.dir()).unwrap();
    }
}
