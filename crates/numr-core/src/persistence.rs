//! Durable native persistence shared by documents, configuration, and rate caches.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Replace a file atomically using a same-directory temporary file and the
/// platform's native replacement primitive (including on Windows).
///
/// On Unix, creation is private (0600 files, 0700 new parent directories), while
/// modification preserves the existing mode for intentionally shared `.numr`
/// files. Existing directories are never chmodded. Writing through a symlink replaces
/// the file it points to and keeps the link.
pub fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    atomic_write_staged(path, contents).map_err(|error| match error {
        WriteError::CreateDirectory(error) | WriteError::Write(error) => error,
    })
}

/// Retain the cache's distinction between parent creation and file-write errors.
#[derive(Debug)]
pub(crate) enum WriteError {
    CreateDirectory(io::Error),
    Write(io::Error),
}

pub(crate) fn atomic_write_staged(path: &Path, contents: &[u8]) -> Result<(), WriteError> {
    let target = fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_symlink())
        .then(|| fs::canonicalize(path).ok())
        .flatten();
    let path = target.as_deref().unwrap_or(path);
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(parent)
        .map_err(WriteError::CreateDirectory)?;
    write_file(path, contents).map_err(WriteError::Write)
}

fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let existing_permissions = match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            // Reject directories before opening a temporary file. In particular,
            // the Linux O_TMPFILE backend can leave a link after a failed rename.
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "cannot replace a directory with a file",
            ));
        }
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };

    #[cfg(unix)]
    let options = {
        use atomic_write_file::unix::OpenOptionsExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        // Keep the temporary file private even before writing any content.
        let mut options = atomic_write_file::OpenOptions::new();
        options.mode(0o600).preserve_mode(false);
        options
    };
    #[cfg(not(unix))]
    let options = atomic_write_file::OpenOptions::new();
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Set explicitly on the temporary file; do not depend on the user's umask.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents)?;
    file.flush()?;
    if let Some(permissions) = existing_permissions {
        // Writing can clear set-ID bits, so restore the exact mode after writing.
        file.set_permissions(permissions)?;
    }
    file.sync_all()?;
    file.commit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::io::Write;
    #[cfg(unix)]
    use std::path::Path;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory(test_name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "numr-core-{test_name}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    #[test]
    fn private_new_document_and_nested_directories() {
        let directory = temporary_directory("private-new");
        let parent = directory.join("nested");
        let path = parent.join("document.numr");
        atomic_write(&path, b"private").unwrap();
        let modes = (mode(&path), mode(&directory), mode(&parent));
        fs::remove_dir_all(directory).unwrap();
        assert_eq!(modes, (0o600, 0o700, 0o700));
    }

    #[cfg(unix)]
    #[test]
    fn private_overwrite_preserves_file_and_existing_directory_modes() {
        use std::os::unix::fs::PermissionsExt;
        let directory = temporary_directory("private-overwrite");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        let path = directory.join("document.numr");
        for permissions in [0o644, 0o600, 0o640, 0o6750] {
            fs::write(&path, b"old").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(permissions)).unwrap();
            atomic_write(&path, b"new").unwrap();
            assert_eq!(mode(&path), permissions);
            assert_eq!(mode(&directory), 0o755);
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_external_append_then_save_replaces_content() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let directory = temporary_directory("private-append");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("document.numr");
        let mut external = fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        external.write_all(b"external append").unwrap();
        drop(external);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        atomic_write(&path, b"saved content").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"saved content");
        assert_eq!(mode(&path), 0o600);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn private_bare_relative_filename() {
        const CHILD: &str = "NUMR_PERSISTENCE_RELATIVE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            atomic_write(PathBuf::from("document.numr").as_path(), b"relative").unwrap();
            assert_eq!(fs::read("document.numr").unwrap(), b"relative");
            return;
        }
        let directory = temporary_directory("relative");
        fs::create_dir(&directory).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::tests::private_bare_relative_filename",
            ])
            .env(CHILD, "1")
            .current_dir(&directory)
            .status()
            .unwrap();
        fs::remove_dir_all(directory).unwrap();
        assert!(status.success());
    }

    #[test]
    fn replaces_complete_file_and_cleans_temporary_file() {
        let directory = temporary_directory("atomic-write");
        let path = directory.join("document.numr");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "old contents").unwrap();

        atomic_write(&path, b"new contents").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new contents");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn does_not_replace_destination_when_rename_fails() {
        let directory = temporary_directory("atomic-write-failure");
        let destination = directory.join("destination");
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("sentinel"), "untouched").unwrap();

        assert!(atomic_write(&destination, b"replacement").is_err());

        assert_eq!(
            fs::read_to_string(destination.join("sentinel")).unwrap(),
            "untouched"
        );
        assert!(fs::read_dir(&directory).unwrap().count() >= 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn writing_through_a_symlink_keeps_the_link() {
        let directory = temporary_directory("symlink");
        fs::create_dir(&directory).unwrap();
        let (file, link) = (directory.join("real.numr"), directory.join("link.numr"));
        fs::write(&file, b"old").unwrap();
        std::os::unix::fs::symlink("real.numr", &link).unwrap();
        atomic_write(&link, b"new").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        fs::remove_dir_all(directory).unwrap();
    }
}
