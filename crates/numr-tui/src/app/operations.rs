//! Document operations of the app, independent of any UI; the documents popup uses them.

use super::App;
use crate::documents::{self, Library, LibraryError};
use std::io;
use std::path::{Path, PathBuf};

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
    pub(super) fn move_to_start_position(&mut self) {
        if self.config.preferences.open_at_end {
            self.move_to_last_line();
        } else {
            self.move_to_first_line();
        }
        // An Insert session goes on, but its edits now belong to this document.
        self.edit_start = self.position();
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
        self.document.mark_saved();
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

    pub(super) fn is_open(&self, path: &Path) -> bool {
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

#[cfg(test)]
mod tests {
    use super::super::temporary_directory;
    use super::*;
    use crate::app::{Operator, Span};
    use crate::config::Config;
    use std::fs;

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
        app.operate(Operator::Delete, |_| {}, Span::Lines);
        app.move_to_last_line();
        app.insert_char('9');
        app.new_line();
        app.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "2\n9\n\n");

        // What happens on the added line and the blank line before it decides what is saved.
        for (edit, saved) in [
            (
                (|app| {
                    app.insert_char('9');
                    app.delete_char();
                }) as fn(&mut App),
                "1\n\n2\n",
            ),
            (
                |app| {
                    app.insert_char('9');
                    app.new_line();
                    app.delete_char();
                    app.delete_char();
                },
                "1\n\n2\n\n",
            ),
            (|app| app.new_line(), "1\n\n2\n\n"),
            (
                |app| {
                    app.delete_char();
                    app.delete_char();
                },
                "1\n\n\n",
            ),
            (
                |app| {
                    app.new_line();
                    app.operate(Operator::Delete, |_| {}, Span::Lines);
                },
                "1\n\n2\n\n",
            ),
            (|app| app.clear_document(), "\n"),
        ] {
            fs::write(&path, "1\n\n2\n").unwrap();
            let mut app = App::new(Some(path.clone()), config.clone());
            edit(&mut app);
            app.save().unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        }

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
}
