//! Cards in even columns that fill the page's width.

use gpui_kit::component::h_flex;
use gpui_kit::*;

/// The page's padding on both sides.
const PADDING: f32 = 64.;

struct PageWidth(Pixels);

impl Global for PageWidth {}

/// The shell says how much room it leaves pages, before drawing them.
pub fn set_page_width(outer: Pixels, cx: &mut App) {
    cx.set_global(PageWidth(outer - px(PADDING)));
}

/// How wide a page's content is.
pub fn page_width(cx: &App) -> Pixels {
    cx.try_global::<PageWidth>().map_or(px(960.), |w| w.0)
}

/// As many columns as fit cards at least `card` wide, and the width each then gets.
pub fn columns(width: Pixels, card: Pixels, gap: Pixels) -> (usize, Pixels) {
    let count = (((width + gap) / (card + gap)).floor() as usize).max(1);
    let each = (width - gap * (count - 1) as f32) / count as f32;
    (count, each.floor())
}

/// A short set of cards; each fills its column.
pub fn cards(cards: impl IntoIterator<Item = AnyElement>, card: Pixels, cx: &App) -> Div {
    let gap = px(16.);
    let (_, each) = columns(page_width(cx), card, gap);
    h_flex()
        .flex_wrap()
        .items_start()
        .gap(gap)
        .children(cards.into_iter().map(|c| div().w(each).child(c)))
}

#[cfg(test)]
mod tests {
    use super::{columns, px};

    #[test]
    fn fills_the_width() {
        assert_eq!(columns(px(1000.), px(240.), px(16.)), (3, px(322.)));
        assert_eq!(columns(px(1008.), px(240.), px(16.)), (4, px(240.)));
        assert_eq!(columns(px(100.), px(240.), px(16.)), (1, px(100.)));
    }
}
