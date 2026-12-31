//! Cover art that fades in when it arrives instead of popping over the placeholder.

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(IntoElement)]
pub struct Cover {
    id: ElementId,
    url: SharedString,
    /// `None` fills the parent.
    size: Option<Pixels>,
    radius: Pixels,
}

impl Cover {
    pub fn new(id: impl Into<ElementId>, url: &str, size: Option<Pixels>, radius: Pixels) -> Self {
        Self {
            id: id.into(),
            url: url.trim().to_string().into(),
            size,
            radius,
        }
    }
}

const DEFAULT: &str = "images/default-podcast.png";

impl RenderOnce for Cover {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Local podcasts' covers are paths on the server.
        if self.url.starts_with('/')
            && let Some(session) = cx.try_global::<crate::session::Session>()
        {
            self.url = format!("{}{}", session.server(), self.url).into();
        }
        let radius = self.radius;
        // The frame clips square, so the picture rounds its own corners.
        let placeholder = move || {
            img(DEFAULT)
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        };
        let frame = div()
            .relative()
            .flex_shrink_0()
            .rounded(self.radius)
            .overflow_hidden()
            .bg(cx.theme().muted)
            .map(|d| match self.size {
                Some(size) => d.size(size),
                None => d.size_full(),
            });
        if self.url.is_empty() {
            return frame.child(placeholder());
        }

        // The same key `img()` loads under, to see whether it's here yet.
        let ready = match ImageSource::from(self.url.clone()) {
            ImageSource::Resource(resource) => matches!(
                window.get_asset::<ImgResourceLoader>(&resource, cx),
                Some(Ok(_))
            ),
            _ => true,
        };
        // Covers already on hand (back to a page, scrolled into view) just show; only
        // ones that were seen loading fade.
        let waited =
            window.use_keyed_state(ElementId::from((self.id.clone(), "waited")), cx, |_, _| {
                !ready
            });
        let fade = ready && *waited.read(cx);
        let image = img(self.url.clone())
            .id(self.id.clone())
            .size_full()
            .rounded(radius)
            .object_fit(ObjectFit::Cover)
            // The frame's muted fill while it loads; the default cover if it can't.
            .with_loading(|| div().into_any_element())
            .with_fallback(placeholder);
        if !fade {
            return frame.child(image);
        }
        frame.child(div().size_full().child(image).with_animation(
            ElementId::from((self.id, "fade")),
            Animation::new(Duration::from_millis(260)).with_easing(ease_in_out),
            |el, delta| el.opacity(delta),
        ))
    }
}
