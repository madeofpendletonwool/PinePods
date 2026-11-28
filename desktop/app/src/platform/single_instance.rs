//! One running copy per user. A second launch asks the first to show its window and
//! exits: through a Unix socket in the config folder, or a named pipe on Windows.
//! macOS app bundles get this from the system too; this covers running the binary.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

const MESSAGE: &[u8] = b"show\n";

pub enum Instance {
    /// This is the copy that runs. Each message is another launch.
    First(UnboundedReceiver<()>),
    /// Another copy is running and has been asked to show itself.
    Other,
}

/// Claims the single instance, or hands over to the copy that has it. Copies signed
/// in through `PINEPODS_SERVER` (development, screenshots) run side by side.
pub fn claim() -> Instance {
    if std::env::var_os("PINEPODS_SERVER").is_some() {
        return Instance::First(unbounded().1);
    }
    imp::claim()
}

fn is_show(message: &[u8]) -> bool {
    message.starts_with(&MESSAGE[..4])
}

#[cfg(unix)]
mod imp {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    use super::*;

    pub fn claim() -> Instance {
        let path = match socket_path() {
            Ok(path) => path,
            Err(e) => {
                tracing::warn!("can't keep to one running copy: {e}");
                return Instance::First(unbounded().1);
            }
        };
        if let Ok(mut stream) = UnixStream::connect(&path)
            && stream.write_all(MESSAGE).is_ok()
        {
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

    fn listen(listener: UnixListener, tx: UnboundedSender<()>) {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut buf = [0u8; 16];
            let n = stream.read(&mut buf).unwrap_or(0);
            if is_show(&buf[..n]) && tx.unbounded_send(()).is_err() {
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

    pub fn claim() -> Instance {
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
                    client.write_all(MESSAGE).await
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

    async fn listen(name: String, mut server: NamedPipeServer, tx: UnboundedSender<()>) {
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
                let mut buf = [0u8; 16];
                if let Ok(n) = connected.read(&mut buf).await
                    && is_show(&buf[..n])
                {
                    let _ = tx.unbounded_send(());
                }
            });
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::*;

    pub fn claim() -> Instance {
        Instance::First(unbounded().1)
    }
}
