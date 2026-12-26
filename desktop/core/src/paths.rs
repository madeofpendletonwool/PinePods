//! Where the client keeps its files, in folders named after its identity slug.
//!
//! Config lives in `$XDG_CONFIG_HOME/<slug>` (`~/.config/…` by default) on every
//! platform. Logs, cache and downloads go to the platform's data and cache folders.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub fn config_dir() -> io::Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => dirs::home_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))?
            .join(".config"),
    };
    let dir = base.join(crate::identity::get().slug);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn log_dir() -> io::Result<PathBuf> {
    let base = dirs::data_local_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no data directory"))?;
    let dir = base.join(crate::identity::get().slug).join("logs");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The folder the user chose for downloads.
static DOWNLOADS: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Keeps downloads in `dir` from now on; `None` goes back to the usual place.
pub fn set_downloads_dir(dir: Option<PathBuf>) {
    *DOWNLOADS.write().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// `PINEPODS_DATA_DIR`, for a portable setup. It wins over the chosen folder.
pub fn data_dir_override() -> Option<PathBuf> {
    std::env::var_os("PINEPODS_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Downloaded episodes, for offline listening.
pub fn downloads_dir() -> io::Result<PathBuf> {
    let chosen = DOWNLOADS.read().unwrap_or_else(|e| e.into_inner()).clone();
    let dir = match (data_dir_override(), chosen) {
        (Some(data), _) => data.join("downloads"),
        (None, Some(chosen)) => chosen,
        (None, None) => usual_downloads_dir()?,
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Where downloads go unless the user chose somewhere else.
pub fn usual_downloads_dir() -> io::Result<PathBuf> {
    let base = dirs::data_local_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no data directory"))?;
    Ok(base.join(crate::identity::get().slug).join("downloads"))
}

/// Moves everything in `from` into `to`, copying where they're on different disks.
/// What's already in `to` under the same name is left alone.
pub fn move_contents(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    if fs::canonicalize(to)?.starts_with(fs::canonicalize(from)?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the new folder is inside the old one",
        ));
    }
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (old, new) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            move_contents(&old, &new)?;
            let _ = fs::remove_dir(&old);
        } else if !new.exists() && fs::rename(&old, &new).is_err() {
            fs::copy(&old, &new)?;
            fs::remove_file(&old)?;
        }
    }
    Ok(())
}

/// The platform's cache directory, for things that can be fetched again.
pub fn cache_dir() -> io::Result<PathBuf> {
    let base = dirs::cache_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no cache directory"))?;
    Ok(base.join(crate::identity::get().slug))
}

/// Writes `contents` so that only the current user can read it, replacing the file
/// atomically so a crash mid-write can't leave a truncated session behind.
pub fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    // `mode` only applies on creation; tighten a leftover temp file too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_a_folder() {
        let base = std::env::temp_dir().join(format!("pinepods-move-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        fs::create_dir_all(from.join("server-1/art")).unwrap();
        fs::write(from.join("server-1/ep-1.mp3"), "one").unwrap();
        fs::write(from.join("server-1/art/cover"), "art").unwrap();
        assert!(move_contents(&from, &from.join("inside")).is_err());
        fs::remove_dir_all(from.join("inside")).unwrap();
        move_contents(&from, &to).unwrap();
        assert_eq!(
            fs::read_to_string(to.join("server-1/ep-1.mp3")).unwrap(),
            "one"
        );
        assert!(to.join("server-1/art/cover").is_file());
        assert!(!from.join("server-1").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
