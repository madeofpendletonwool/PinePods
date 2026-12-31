//! The picture of a video episode, in step with the sound.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::video::{Frame, Image as Picture, Status, Video, VideoFile};

use crate::ui::player::Player;

/// The player's position between its updates.
struct Clock {
    position: f64,
    at: Instant,
    /// Seconds per second; 0 while paused.
    speed: f64,
}

/// Differences up to this are the clock settling, evened out over a few updates.
const DRIFT: f64 = 0.25;

impl Clock {
    fn now(&self, now: Instant) -> f64 {
        self.position + now.saturating_duration_since(self.at).as_secs_f64() * self.speed
    }

    fn update(&mut self, position: f64, speed: f64, now: Instant) {
        let guess = self.now(now);
        let off = position - guess;
        self.position = if self.speed > 0.0 && speed > 0.0 && off.abs() < DRIFT {
            guess + off * 0.2
        } else {
            position
        };
        self.at = now;
        self.speed = speed;
    }
}

pub struct VideoPane {
    player: Entity<Player>,
    playing: Option<(VideoFile, Video)>,
    clock: Clock,
    /// What's on screen, which stays until the next frame is ready.
    frame: Option<Frame>,
    /// The frame above as something to draw, when it isn't already.
    drawn: Option<(f64, Arc<RenderImage>)>,
    /// Decode only while someone can see it.
    watched: bool,
    _opening: Task<()>,
    _observe: Subscription,
}

impl VideoPane {
    pub fn new(player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |pane, _, cx| pane.sync(cx));
        Self {
            player,
            playing: None,
            clock: Clock {
                position: 0.0,
                at: Instant::now(),
                speed: 0.0,
            },
            frame: None,
            drawn: None,
            watched: false,
            _opening: Task::ready(()),
            _observe,
        }
    }

    /// Starts or stops decoding as the picture comes and goes from view.
    pub fn set_watched(&mut self, watched: bool, cx: &mut Context<Self>) {
        if self.watched != watched {
            self.watched = watched;
            self.sync(cx);
        }
    }

    /// The picture's width over its height, once it's known there is one.
    pub fn shape(&self) -> Option<f32> {
        match self.playing.as_ref()?.1.status() {
            Status::Ready { width, height } => Some(width as f32 / height as f32),
            _ => None,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let player = self.player.read(cx);
        let state = player.state();
        let position = state.current_position.as_secs_f64();
        let speed = if player.is_playing() && !state.buffering {
            f64::from(state.speed)
        } else {
            0.0
        };
        self.clock.update(position, speed, Instant::now());
        let file = state.video.clone().filter(|_| self.watched);
        let same = match (&self.playing, &file) {
            (Some((old, _)), Some(new)) => old.same(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.frame = None;
            self.playing = file.map(|file| {
                let video = Video::open(&file, Duration::from_secs_f64(position));
                (file, video)
            });
            self.await_status(cx);
            cx.notify();
        }
        if speed == 0.0 {
            cx.notify();
        }
    }

    /// Draws again once it's known whether there's a picture, and once the first frame
    /// is ready. Animation frames don't come while the window is covered.
    fn await_status(&mut self, cx: &mut Context<Self>) {
        self._opening = cx.spawn(async move |this, cx| {
            let mut seen = Status::Opening;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                let done = this.update(cx, |pane, cx| {
                    let before = pane.frame.is_some();
                    let status = pane.look();
                    let done = match status {
                        Status::Opening => false,
                        Status::Ready { .. } => pane.frame.is_some(),
                        Status::Nothing => true,
                    };
                    if done || pane.frame.is_some() != before || status != seen {
                        cx.notify();
                    }
                    seen = status;
                    done
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
        });
    }

    /// Takes the frame for now, if it's ready.
    fn look(&mut self) -> Status {
        let Some((_, video)) = &self.playing else {
            return Status::Nothing;
        };
        let now = self.clock.now(Instant::now()).max(0.0);
        if let Some(frame) = video.frame(Duration::from_secs_f64(now)) {
            self.frame = Some(frame);
        }
        video.status()
    }

    /// Frames from the software decoder go through GPUI's image atlas; the one shown
    /// before is dropped from it.
    fn software(
        &mut self,
        time: f64,
        (width, height): (u32, u32),
        data: &[u8],
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        if let Some((at, image)) = &self.drawn
            && *at == time
        {
            return Some(image.clone());
        }
        let pixels = image::RgbaImage::from_raw(width, height, data.to_vec())?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        if let Some((_, old)) = self.drawn.replace((time, image.clone())) {
            let _ = window.drop_image(old);
        }
        Some(image)
    }
}

impl Render for VideoPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.clock.now(Instant::now());
        let waiting = match self.look() {
            Status::Nothing => false,
            Status::Opening => true,
            Status::Ready { .. } => self
                .frame
                .as_ref()
                .is_none_or(|f| (f.time - now).abs() > 0.5),
        };
        if waiting || self.clock.speed > 0.0 {
            window.request_animation_frame();
        }
        let picture = match self.frame.clone().map(|f| (f.time, f.image)) {
            #[cfg(target_os = "macos")]
            Some((_, Picture::Native(buffer))) => Some(
                surface(buffer.pixels())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            ),
            Some((
                time,
                Picture::Bgra {
                    width,
                    height,
                    data,
                },
            )) => self
                .software(time, (width, height), &data, window)
                .map(|image| {
                    img(image)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                }),
            None => None,
        };
        div()
            .size_full()
            .bg(black())
            .flex()
            .items_center()
            .justify_center()
            .when(picture.is_none(), |d| {
                d.child(Spinner::new().color(crate::theme::accent(cx)))
            })
            .children(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, Duration, Instant};

    #[test]
    fn the_clock_runs_on_and_settles_without_jumping() {
        let start = Instant::now();
        let mut clock = Clock {
            position: 10.0,
            at: start,
            speed: 2.0,
        };
        let later = start + Duration::from_millis(500);
        assert!((clock.now(later) - 11.0).abs() < 1e-9);
        clock.update(11.1, 2.0, later);
        assert!((clock.now(later) - 11.02).abs() < 1e-9);
        // A seek counts at once, and so does a pause.
        clock.update(60.0, 2.0, later);
        assert_eq!(clock.now(later), 60.0);
        clock.update(60.1, 0.0, later);
        assert_eq!(clock.now(later + Duration::from_secs(5)), 60.1);
    }
}
