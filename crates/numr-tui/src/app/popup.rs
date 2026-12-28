//! The documents popup (Ctrl+O), built on the document operations.
//! What it shows is in `crate::picker`.

use super::{App, DocumentError, UnsavedChanges};
use crate::documents::{self, Library};
use crate::picker::{PendingAction, Picker, PickerMode};
use numr_core::Engine;
use std::fs;
use std::path::Path;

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
                // A document that was just opened has unsaved changes only if they are recovered.
                self.set_status(&if self.is_dirty() {
                    format!("Opened {name}, recovered unsaved changes; undo to drop them")
                } else {
                    format!("Opened {name}")
                });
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

#[cfg(test)]
mod tests {
    use super::super::temporary_directory;
    use super::*;
    use crate::config::Config;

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
