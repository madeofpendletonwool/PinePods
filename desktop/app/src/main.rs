//! PinePods for the desktop: a native client built on GPUI.

mod art_colors;
mod assets;
mod i18n;
mod icons;
mod images;
mod runtime;
mod session;
mod settings;
mod theme;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use pinepods_core::identity::{self, Identity};

use crate::settings::Settings;
use crate::ui::actions::Quit;
use crate::ui::root::RootView;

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
                .unwrap_or_else(|_| "warn,pinepods_desktop=info,pinepods_core=info".into()),
        )
        .init();

    let art = images::ArtClient::new();
    gpui_kit::application()
        .with_assets(assets::Assets)
        .with_http_client(art.clone())
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(e) = cx.text_system().add_fonts(assets::fonts()) {
                tracing::warn!("couldn't load the bundled fonts: {e:#}");
            }
            icons::init(cx);
            let settings = Settings::load();
            i18n::init(settings.language.as_deref(), cx);
            cx.set_reduce_motion(settings.reduce_motion);
            cx.set_global(settings);
            cx.set_global(session::Art(art.clone()));
            theme::apply_named(pinepods_core::theme::DEFAULT_THEME, cx);
            ui::shell::bind_keys(cx);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.set_menus(vec![Menu {
                name: "PinePods".into(),
                items: vec![MenuItem::action("Quit PinePods", Quit)],
                disabled: false,
            }]);

            let mut options = TitleBar::window_options();
            options.window_bounds = Some(WindowBounds::centered(None, window_size(), cx));
            options.window_min_size = Some(size(px(900.), px(600.)));
            options.app_id = Some("com.gooseberrydevelopment.pinepods.desktop".into());
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| RootView::new(window, cx))
            })
            .expect("couldn't open the window");
            cx.activate(true);
        });
}

/// 1280×820, or `PINEPODS_WINDOW=900x600` for checking narrow layouts.
fn window_size() -> Size<Pixels> {
    std::env::var("PINEPODS_WINDOW")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some(size(px(w.trim().parse().ok()?), px(h.trim().parse().ok()?)))
        })
        .unwrap_or(size(px(1280.), px(820.)))
}
