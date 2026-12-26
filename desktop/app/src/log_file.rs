//! The log, on the terminal and in a file to attach to a bug report.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

use tracing_subscriber::fmt::writer::MakeWriterExt as _;

/// The file starts over once it's this big.
const MAX_SIZE: u64 = 5 * 1024 * 1024;

pub fn path() -> Option<PathBuf> {
    Some(pinepods_core::paths::log_dir().ok()?.join("pinepods.log"))
}

pub fn init() {
    let log = tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "warn,pinepods=info,pinepods_core=info".into()),
    );
    match open() {
        Some(file) => {
            let file = Arc::new(file);
            let writer = io::stdout.and(move || LogFile(file.clone()));
            log.with_ansi(false).with_writer(writer).init();
        }
        None => log.init(),
    }
}

fn open() -> Option<File> {
    let path = path()?;
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SIZE);
    OpenOptions::new()
        .create(true)
        .write(true)
        .append(!full)
        .truncate(full)
        .open(path)
        .ok()
}

/// Leaves keys out, so the file is safe to share.
struct LogFile(Arc<File>);

impl Write for LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let clean = without_keys(&String::from_utf8_lossy(line));
        self.0.as_ref().write_all(clean.as_bytes())?;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.as_ref().flush()
    }
}

/// Addresses in errors can carry the API key: `…?api_key=abc&user_id=1`.
fn without_keys(line: &str) -> String {
    let mut parts = line.split("api_key=");
    let mut clean = parts.next().unwrap_or_default().to_string();
    for part in parts {
        clean.push_str("api_key=…");
        let end = part
            .find(|c: char| !(c.is_ascii_alphanumeric() || "%-_.~".contains(c)))
            .unwrap_or(part.len());
        clean.push_str(&part[end..]);
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::without_keys;

    #[test]
    fn keys_stay_out_of_the_file() {
        assert_eq!(
            without_keys("GET (https://a/b?api_key=k%26y&user_id=2) failed, api_key=xyz\n"),
            "GET (https://a/b?api_key=…&user_id=2) failed, api_key=…\n"
        );
        assert_eq!(without_keys("plain\n"), "plain\n");
    }
}
