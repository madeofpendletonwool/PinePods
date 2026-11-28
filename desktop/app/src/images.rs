//! Cover art for `img(url)`: GPUI loads remote images through the app's HTTP client,
//! and this one answers from the core's art cache, which goes through the server's
//! image proxy, shrinks covers and keeps them on disk.

use std::sync::{Arc, RwLock};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui_kit::http_client::http::HeaderValue;
use gpui_kit::http_client::{AsyncBody, HttpClient, Request, Response, Url};
use pinepods_core::art::Artwork;

use crate::runtime;

#[derive(Default)]
pub struct ArtClient {
    artwork: RwLock<Option<Artwork>>,
}

impl ArtClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Covers come from this server's cache once signed in.
    pub fn set_artwork(&self, artwork: Option<Artwork>) {
        *self
            .artwork
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = artwork;
    }
}

impl HttpClient for ArtClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let url = req.uri().to_string();
        let artwork = self
            .artwork
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        async move {
            let Some(artwork) = artwork else {
                anyhow::bail!("not signed in");
            };
            let bytes = runtime::spawn(async move { artwork.bytes(&url).await })
                .await?
                .map_err(anyhow::Error::msg)?;
            Ok(Response::builder()
                .status(200)
                .body(AsyncBody::from(bytes))?)
        }
        .boxed()
    }
}
