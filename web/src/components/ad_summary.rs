//! The ad-detection badge shown next to an episode's length: how many ads were found and how much
//! ad time skipping them cuts, or that detection ran and found none.

use crate::components::gen_funcs::{format_time, format_time_rm_hour};
use crate::components::i18n::use_translation;
use crate::requests::episode::Episode;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct AdSummaryProps {
    pub episode: Episode,
}

/// Renders nothing unless ad detection ran for the episode, nor when it found ads but none of
/// them are skipped (rejected, or waiting for confirmation).
#[function_component(AdSummaryBadge)]
pub fn ad_summary_badge(props: &AdSummaryProps) -> Html {
    let (i18n, _) = use_translation();
    let ep = &props.episode;
    if !ep.ads_detected {
        return html! {};
    }
    if ep.ads_found <= 0 {
        return html! {
            <span class="ep-ad-summary ep-ad-summary-none" title={i18n.t("episode.ad_summary_none_title")}>
                <i class="ph ph-check"></i>{ i18n.t("episode.ad_summary_none") }
            </span>
        };
    }
    if ep.ad_count <= 0 {
        return html! {};
    }
    let audio = ep.audio_duration.unwrap_or(ep.episodeduration as f64).max(0.0);
    let without = (audio - ep.ad_seconds).max(0.0).round() as i32;
    let key = if ep.ad_count == 1 { "episode.ad_summary_one" } else { "episode.ad_summary" };
    let text = i18n
        .t(key)
        .replace("{count}", &ep.ad_count.to_string())
        .replace("{time}", &format_time_rm_hour(ep.ad_seconds.round() as i32));
    let title = i18n
        .t("episode.ad_summary_title")
        .replace("{total}", &format_time(audio.round() as i32))
        .replace("{ads}", &format_time(ep.ad_seconds.round() as i32))
        .replace("{time}", &format_time(without));
    html! {
        <span class="ep-ad-summary" title={title}>
            <i class="ph ph-scissors"></i>{ text }
        </span>
    }
}
