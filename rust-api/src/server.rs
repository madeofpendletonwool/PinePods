//! Serving the app, and ending what plugins hold open when the server stops.

use std::fmt::Debug;
use std::future::Future;
use std::io::{self, IoSlice};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::{
    extract::connect_info::Connected,
    serve::{IncomingStream, Listener},
    Router,
};
use futures::task::AtomicWaker;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::AppState;

/// Serve until `stop`, and then until the requests under way are done.
pub async fn serve(listener: impl Listener<Addr: Debug>, app: Router, stop: impl Future<Output = ()> + Send + 'static) -> io::Result<()> {
    axum::serve(Connections(listener), app.into_make_service_with_connect_info::<Hangup>())
        .with_graceful_shutdown(stop)
        .await
}

pub async fn shutdown(state: AppState, signal: impl Future<Output = ()>) {
    signal.await;
    // Speakers play on; the next process picks them up where this one left them.
    tokio::join!(state.plugins.stop(), state.cast.stop(&state));
}

/// Closes a request's connection, also while the other side doesn't read: ending the response
/// would wait for that.
#[derive(Clone)]
pub struct Hangup {
    cut: Arc<Cut>,
    closed: CancellationToken,
}

#[derive(Default)]
struct Cut {
    done: AtomicBool,
    waker: AtomicWaker,
}

impl Hangup {
    pub fn hang_up(&self) {
        self.cut.done.store(true, Ordering::Relaxed);
        self.cut.waker.wake();
    }

    /// Returns once the connection is closed, by anyone.
    pub async fn closed(&self) {
        self.closed.cancelled().await;
    }
}

struct Connections<L>(L);

impl<L: Listener> Listener for Connections<L> {
    type Io = Connection<L::Io>;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Connection<L::Io>, L::Addr) {
        let (stream, from) = Listener::accept(&mut self.0).await;
        let hangup = Hangup { cut: Default::default(), closed: CancellationToken::new() };
        (Connection { stream, _closed: hangup.closed.clone().drop_guard(), hangup }, from)
    }

    fn local_addr(&self) -> io::Result<L::Addr> {
        self.0.local_addr()
    }
}

impl<L: Listener> Connected<IncomingStream<'_, Connections<L>>> for Hangup {
    fn connect_info(stream: IncomingStream<'_, Connections<L>>) -> Self {
        stream.io().hangup.clone()
    }
}

struct Connection<S> {
    stream: S,
    hangup: Hangup,
    _closed: DropGuard,
}

impl<S> Connection<S> {
    fn check(&self, cx: &mut Context<'_>) -> io::Result<()> {
        self.hangup.cut.waker.register(cx.waker());
        if self.hangup.cut.done.load(Ordering::Relaxed) {
            Err(io::ErrorKind::ConnectionAborted.into())
        } else {
            Ok(())
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Connection<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Connection<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[IoSlice<'_>]) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, Bytes},
        extract::ConnectInfo,
        routing::get,
    };
    use std::net::Ipv4Addr;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn a_connection_the_other_side_does_not_read_is_hung_up() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (sender, mut hangups) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            "/",
            get(move |ConnectInfo(hangup): ConnectInfo<Hangup>| {
                let _ = sender.send(hangup);
                async { Body::from_stream(futures::stream::repeat_with(|| Ok::<_, io::Error>(Bytes::from_static(&[0; 1 << 16])))) }
            }),
        );
        tokio::spawn(serve(listener, app, std::future::pending()));
        let mut client = TcpStream::connect(addr).await.unwrap();
        client.write_all(b"GET / HTTP/1.1\r\nHost: pinepods\r\n\r\n").await.unwrap();
        let hangup = hangups.recv().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        hangup.hang_up();
        tokio::time::timeout(Duration::from_secs(5), hangup.closed()).await.expect("the connection is closed");
        drop(client);
    }
}
