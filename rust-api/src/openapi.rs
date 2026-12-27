//! OpenAPI document definition for the PinePods API.
//!
//! The concrete paths/schemas are collected automatically from the
//! `#[utoipa::path]`-annotated handlers registered on the `OpenApiRouter`
//! (see `openapi_router()` in `main.rs`). This module only seeds the static
//! pieces: API info, tags, and the `Api-Key` security scheme.

use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "PinePods API",
        version = env!("CARGO_PKG_VERSION"),
        description = "HTTP API for the PinePods podcast server. Most endpoints require an \
            `Api-Key` header tied to a user account; admin-only endpoints additionally \
            require an admin (or web) key. This reference is generated directly from the \
            backend source, so it stays in sync with the running code.",
        license(name = "GPL-3.0-or-later"),
    ),
    servers(
        (url = "/", description = "This PinePods server (same origin as the API)"),
    ),
    modifiers(&SecurityAddon),
    tags(
        (name = "health", description = "Health and instance checks (no auth)"),
        (name = "auth", description = "Authentication, sessions, MFA, and OIDC"),
        (name = "podcasts", description = "Podcast subscriptions, episodes, queue, and playback"),
        (name = "people", description = "Hosts and guests on podcasts and episodes, person pages, follows, and contributing to PodPeopleDB"),
        (name = "episodes", description = "Episode actions: download, save, share, bulk ops"),
        (name = "playlists", description = "Smart and manual playlists"),
        (name = "inbox", description = "The inbox of new episodes not dealt with yet, and episode labels"),
        (name = "notes", description = "Private listening notes: marks, highlights and notes on episodes and podcasts"),
        (name = "ask", description = "Questions about podcast transcripts, and episode summaries, chapters and recaps. Only there while AI is on and a language model is set up"),
        (name = "settings", description = "User and server settings"),
        (name = "sync", description = "gpodder / Nextcloud synchronization"),
        (name = "tasks", description = "Background tasks and progress"),
        (name = "notifications", description = "Durable in-app notifications (Activity center)"),
        (name = "feed", description = "Public RSS feed generation"),
        (name = "proxy", description = "Media and image proxying"),
        (name = "local", description = "Local podcasts and media"),
        (name = "plugins", description = "Plugins: outside programs that act for one user with a token of their own. Routes under `/api/plugin/v1` take that token as `Authorization: Bearer`, never an API key"),
        (name = "youtube", description = "YouTube channel integration"),
    ),
)]
pub struct ApiDoc;

/// Registers the `Api-Key` header used across the API, and the token plugins use instead.
struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "api_key",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::new("Api-Key"))),
        );
        components.add_security_scheme(
            "plugin_token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some("A plugin's token (`ppl_...`), for `/api/plugin/v1` only"))
                    .build(),
            ),
        );
    }
}
