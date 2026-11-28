//! One running copy per user. A second launch asks the first to show its window, or
//! to open the `pinepods://` link it was started with, and exits: through a Unix
//! socket in the config folder, or a named pipe on Windows. macOS app bundles get
//! this from the system too; this covers running the binary.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// The longest message read from another launch.
const MAX_MESSAGE: usize = 8 * 1024;

/// What another launch asked for: `None` to show the window, or a link to open.
pub type Launch = Option<String>;

pub enum Instance {
    /// This is the copy that runs. Each message is another launch.
    First(UnboundedReceiver<Launch>),
    /// Another copy is running and has been handed this launch.
    Other,
}

/// Claims the single instance, or hands `link` over to the copy that has it. Copies
/// signed in through `PINEPODS_SERVER` (development, screenshots) run side by side.
pub fn claim(link: Option<&str>) -> Instance {
    if std::env::var_os("PINEPODS_SERVER").is_some() {
        return Instance::First(unbounded().1);
    }
    imp::claim(&encode(link))
}

fn encode(link: Option<&str>) -> Vec<u8> {
    match link {
        Some(link) => format!("open {}\n", link.trim()).into_bytes(),
        None => b"show\n".to_vec(),
    }
}

/// `None` for anything that isn't a message from another launch.
fn decode(message: &[u8]) -> Option<Launch> {
    let text = std::str::from_utf8(message).ok()?.trim_end();
    if text == "show" {
        return Some(None);
    }
    let link = text.strip_prefix("open ")?;
    (!link.is_empty() && !link.contains('\n')).then(|| Some(link.to_string()))
}

#[cfg(unix)]
mod imp {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    use super::*;

    pub fn claim(message: &[u8]) -> Instance {
        let path = match socket_path() {
            Ok(path) => path,
            Err(e) => {
                tracing::warn!("can't keep to one running copy: {e}");
                return Instance::First(unbounded().1);
            }
        };
        if let Ok(mut stream) = UnixStream::connect(&path)
            && stream.write_all(message).is_ok()
        {
            let _ = stream.shutdown(std::net::Shutdown::Write);
            return Instance::Other;
        }
        // Nobody answered: a socket left by a copy that didn't exit cleanly.
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(listener) => listener,
            Err(e) => {
                tracing::warn!("can't keep to one running copy: {e}");
                return Instance::First(unbounded().1);
            }
        };
        let (tx, rx) = unbounded();
        let spawned = std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || listen(listener, tx));
        if let Err(e) = spawned {
            tracing::warn!("can't keep to one running copy: {e}");
        }
        Instance::First(rx)
    }

    /// Socket paths are limited to about 100 bytes, so a deep config folder falls
    /// back to the per-user temp folder.
    fn socket_path() -> std::io::Result<std::path::PathBuf> {
        let path = pinepods_core::paths::config_dir()?.join("instance.sock");
        if path.as_os_str().len() < 100 {
            return Ok(path);
        }
        let slug = pinepods_core::identity::get().slug;
        let user = std::env::var("USER").unwrap_or_default();
        Ok(std::env::temp_dir().join(format!("{slug}-{user}.sock")))
    }

    fn listen(listener: UnixListener, tx: UnboundedSender<Launch>) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut buf = Vec::new();
            let _ = stream.take(MAX_MESSAGE as u64).read_to_end(&mut buf);
            if let Some(launch) = decode(&buf)
                && tx.unbounded_send(launch).is_err()
            {
                break;
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::*;
    use crate::runtime::RUNTIME;

    pub fn claim(message: &[u8]) -> Instance {
        // Pipes are shared by every session on the machine, so the name has the user's.
        let user = std::env::var("USERNAME").unwrap_or_default();
        let name = format!(
            r"\\.\pipe\{}-{}",
            pinepods_core::identity::get().slug,
            user.replace(['\\', '/'], "_")
        );
        let _guard = RUNTIME.enter();
        match ServerOptions::new().first_pipe_instance(true).create(&name) {
            Ok(server) => {
                let (tx, rx) = unbounded();
                RUNTIME.spawn(listen(name, server, tx));
                Instance::First(rx)
            }
            Err(_) => {
                let sent = RUNTIME.block_on(async {
                    let mut client = ClientOptions::new().open(&name)?;
                    client.write_all(message).await
                });
                match sent {
                    Ok(()) => Instance::Other,
                    Err(e) => {
                        tracing::warn!("another copy seems to be running but didn't answer: {e}");
                        Instance::First(unbounded().1)
                    }
                }
            }
        }
    }

    async fn listen(name: String, mut server: NamedPipeServer, tx: UnboundedSender<Launch>) {
        loop {
            if server.connect().await.is_err() {
                break;
            }
            let mut connected = server;
            server = match ServerOptions::new().create(&name) {
                Ok(next) => next,
                Err(e) => {
                    tracing::warn!("stopped listening for other launches: {e}");
                    break;
                }
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; MAX_MESSAGE];
                if let Ok(n) = connected.read(&mut buf).await
                    && let Some(launch) = decode(&buf[..n])
                {
                    let _ = tx.unbounded_send(launch);
                }
            });
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::*;

    pub fn claim(_: &[u8]) -> Instance {
        Instance::First(unbounded().1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_round_trip() {
        assert_eq!(decode(&encode(None)), Some(None));
        let link = "pinepods://episode/4?youtube=1";
        assert_eq!(decode(&encode(Some(link))), Some(Some(link.to_string())));
        assert_eq!(decode(b"show"), Some(None));
        assert_eq!(decode(b"open \n"), None);
        assert_eq!(decode(b"hello\n"), None);
        assert_eq!(decode(&[0xff, 0xfe]), None);
    }
}
