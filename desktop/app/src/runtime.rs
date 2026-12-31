//! The Tokio runtime the core runs on. GPUI has its own executors, so network and
//! audio work is spawned here and awaited from GPUI tasks.

use std::future::Future;
use std::sync::LazyLock;

use tokio::runtime::Runtime;

pub static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("pinepods-io")
        .enable_all()
        .build()
        .expect("couldn't start the Tokio runtime")
});

/// Runs `future` on the Tokio runtime; await the result from anywhere.
pub fn spawn<F>(future: F) -> impl Future<Output = anyhow::Result<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handle = RUNTIME.spawn(future);
    async move { handle.await.map_err(anyhow::Error::from) }
}
