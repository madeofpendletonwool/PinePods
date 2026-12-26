//! Placeholders shaped like the content on its way, so a page settles into place
//! instead of jumping from a spinner.

use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

/// A bar of text `width` wide.
fn line(width: impl Into<Length>, height: Pixels) -> Skeleton {
    Skeleton::new().w(width.into()).h(height).rounded_full()
}

fn block(width: Pixels, height: Pixels, radius: Pixels) -> Skeleton {
    Skeleton::new().w(width).h(height).rounded(radius)
}

/// Widths that vary row to row, so the placeholder doesn't look like a barcode.
fn vary(i: usize, choices: &[f32]) -> f32 {
    choices[i % choices.len()]
}

/// Rows shaped like `EpisodeRow`.
pub fn episode_rows(count: usize, cx: &App) -> AnyElement {
    let row_height = crate::ui::episode_row::ROW_HEIGHT;
    v_flex()
        .w_full()
        .overflow_hidden()
        .children((0..count).map(|i| {
            h_flex()
                .h(row_height)
                .w_full()
                .px_3()
                .gap_4()
                .child(block(px(60.), px(60.), px(6.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(line(relative(vary(i, &[0.55, 0.7, 0.45, 0.62])), px(14.)))
                        .child(line(px(180.), px(10.)).secondary())
                        .child(line(relative(vary(i, &[0.85, 0.75, 0.9])), px(10.)).secondary()),
                )
                .child(Skeleton::new().size(px(32.)).rounded_full())
        }))
        .with_opacity_fade(cx)
}

/// Cards shaped like the podcast grid's.
pub fn podcast_grid(count: usize, cx: &App) -> AnyElement {
    h_flex()
        .flex_wrap()
        .items_start()
        .gap_2()
        .children((0..count).map(|i| {
            v_flex()
                .w(px(168.))
                .p_2()
                .gap_2()
                .child(block(px(152.), px(152.), px(12.)))
                .child(line(px(vary(i, &[120., 96., 136.])), px(12.)))
                .child(line(px(vary(i, &[72., 88., 60.])), px(10.)).secondary())
        }))
        .with_opacity_fade(cx)
}

/// Plain cards in a wrapping grid, as on Playlists.
pub fn cards(count: usize, width: Pixels, height: Pixels, cx: &App) -> AnyElement {
    h_flex()
        .flex_wrap()
        .gap_4()
        .children((0..count).map(move |_| block(width, height, px(12.))))
        .with_opacity_fade(cx)
}

/// A horizontal shelf of square tiles, as on Home.
pub fn shelf(count: usize, tile: Pixels) -> Div {
    h_flex()
        .gap_4()
        .overflow_hidden()
        .children((0..count).map(move |i| {
            v_flex()
                .w(tile)
                .flex_shrink_0()
                .gap_2()
                .child(block(tile, tile, px(12.)))
                .child(line(relative(vary(i, &[0.9, 0.7, 0.8])), px(12.)))
                .child(line(relative(0.5), px(10.)).secondary())
        }))
}

/// Home before the overview arrives: greeting, hero, chips and two shelves.
pub fn home(cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .size_full()
        .overflow_hidden()
        .px_8()
        .pt_6()
        .gap_6()
        .child(line(px(320.), px(30.)))
        .child(
            h_flex()
                .w_full()
                .p_5()
                .gap_5()
                .rounded(px(16.))
                .bg(theme.muted.opacity(0.5))
                .child(block(px(136.), px(136.), px(12.)))
                .child(
                    v_flex()
                        .flex_1()
                        .gap_3()
                        .child(line(px(140.), px(10.)).secondary())
                        .child(line(relative(0.6), px(20.)))
                        .child(line(px(200.), px(12.)).secondary())
                        .child(line(px(320.), px(4.)))
                        .child(Skeleton::new().w(px(120.)).h(px(36.)).rounded_full()),
                ),
        )
        .child(h_flex().gap_2().children((0..4).map(|i| {
            Skeleton::new()
                .w(px(vary(i, &[96., 120., 88.])))
                .h(px(30.))
                .rounded_full()
        })))
        .child(line(px(180.), px(18.)))
        .child(shelf(8, px(160.)))
        .child(line(px(160.), px(18.)))
        .child(shelf(8, px(160.)))
        .with_opacity_fade(cx)
}

/// Paragraph lines, for show notes still loading.
pub fn paragraph(lines: usize) -> Div {
    v_flex().gap_2p5().children((0..lines).map(|i| {
        line(
            relative(vary(i, &[0.96, 0.9, 0.98, 0.7, 0.93, 0.5])),
            px(12.),
        )
    }))
}

trait FadeIn {
    fn with_opacity_fade(self, cx: &App) -> AnyElement;
}

impl<E: IntoElement + Styled + 'static> FadeIn for E {
    /// Fades in after a beat, so a fast load never flashes a placeholder.
    fn with_opacity_fade(self, _: &App) -> AnyElement {
        self.with_animation(
            "skeleton-in",
            Animation::new(std::time::Duration::from_millis(450)),
            |el, delta| el.opacity(((delta - 0.35) / 0.65).clamp(0.0, 1.0)),
        )
        .into_any_element()
    }
}
