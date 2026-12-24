//! PinePods for the desktop: a native client built on GPUI.

mod art_colors;
mod assets;
mod downloads;
mod i18n;
mod icons;
mod images;
mod offline;
mod platform;
mod runtime;
mod session;
mod settings;
mod theme;
mod ui;

use pinepods_core::identity::{self, Identity};

use crate::platform::single_instance::{self, Instance};
use crate::settings::Settings;

fn main() {
    identity::set(Identity {
        name: "PinePods",
        slug: "pinepods-desktop",
        device_type: "Desktop",
        version: env!("CARGO_PKG_VERSION"),
    });
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,pinepods=info,pinepods_core=info".into()),
        )
        .init();

    let link = platform::deep_link::from_args();
    let launches = match single_instance::claim(link.as_deref()) {
        Instance::First(launches) => launches,
        Instance::Other => {
            tracing::info!("PinePods is already running; handing over to it");
            return;
        }
    };
    // Links the system opens (macOS) and the one this launch was given join the
    // launches from other copies.
    let (links, system_links) = futures::channel::mpsc::unbounded();
    if let Some(link) = link {
        let _ = links.unbounded_send(Some(link));
    }
    let launches = futures::stream::select(launches, system_links);

    let art = images::ArtClient::new();
    let app = gpui_kit::application()
        .with_assets(assets::Assets)
        .with_http_client(art.clone());
    app.on_reopen(platform::on_reopen);
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = links.unbounded_send(Some(url));
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        if let Err(e) = cx.text_system().add_fonts(assets::fonts()) {
            tracing::warn!("couldn't load the bundled fonts: {e:#}");
        }
        icons::init(cx);
        let mut settings = Settings::load();
        settings.apply_downloads_folder();
        i18n::init(settings.language.as_deref(), cx);
        cx.set_reduce_motion(settings.reduce_motion);
        cx.set_global(settings);
        cx.set_global(session::Art(art.clone()));
        theme::apply_named(pinepods_core::theme::DEFAULT_THEME, cx);
        ui::shell::bind_keys(cx);
        platform::init(launches, cx);
    });
}
