//! The player's state for views to draw: the core's player state, mirrored on the UI
//! thread whenever it changes.

use gpui_kit::*;
use pinepods_core::api::EpisodeKey;
use pinepods_core::playback::{PlaybackState, PlayerState};

use crate::session::Session;

pub struct Player {
    state: PlayerState,
    _watch: Task<()>,
}

impl Player {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut updates = cx.global::<Session>().playback().subscribe();
        let state = updates.borrow().clone();
        let _watch = cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let state = updates.borrow_and_update().clone();
                if this
                    .update(cx, |player, cx| {
                        player.state = state;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self { state, _watch }
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.state.playback_state, PlaybackState::Playing)
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state.playback_state, PlaybackState::Loading) || self.state.buffering
    }

    /// The episode playing or paused.
    pub fn current(&self) -> Option<EpisodeKey> {
        self.state.current_episode.as_ref().map(|e| e.key())
    }
}
