//! A copy of unsaved text next to its document, for when numr does not get to save it.
//!
//! The copy exists only while there are unsaved changes. numr holds a lock on it, so
//! another numr with the same document does not take the text of a running one.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Recovery {
    copy: Option<Copy>,
}

struct Copy {
    path: PathBuf,
    file: File,
    text: String,
}

/// Where the copy of a document is: `.trip.numr.unsaved` for `trip.numr`.
pub fn path_for(document: &Path) -> Option<PathBuf> {
    let name = document.file_name()?.to_str()?;
    Some(document.with_file_name(format!(".{name}.unsaved")))
}

impl Recovery {
    /// The text a numr that is no longer running left for this document.
    pub fn find(&mut self, document: &Path) -> Option<String> {
        let path = path_for(document)?;
        let mut file = OpenOptions::new().read(true).write(true).open(&path).ok()?;
        file.try_lock().ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        self.copy = Some(Copy {
            path,
            file,
            text: text.clone(),
        });
        Some(text)
    }

    /// Keep the unsaved text of this document. A copy that is not ours is never touched.
    pub fn keep(&mut self, document: &Path, text: String) -> io::Result<()> {
        let path = path_for(document).ok_or(io::ErrorKind::InvalidFilename)?;
        if self.copy.as_ref().is_some_and(|copy| copy.path != path) {
            self.discard();
        }
        let copy = match &mut self.copy {
            Some(copy) => copy,
            None => {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let file = options.open(&path)?;
                if let Err(error) = file.try_lock() {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                self.copy.insert(Copy {
                    path,
                    file,
                    text: String::new(),
                })
            }
        };
        if copy.text != text {
            // Written in place: replacing the file would lose the lock.
            copy.file.rewind()?;
            copy.file.write_all(text.as_bytes())?;
            copy.file.set_len(text.len() as u64)?;
            copy.text = text;
        }
        Ok(())
    }

    /// The text is saved or not wanted any more.
    pub fn discard(&mut self) {
        if let Some(copy) = self.copy.take() {
            let _ = fs::remove_file(copy.path);
        }
    }
}
