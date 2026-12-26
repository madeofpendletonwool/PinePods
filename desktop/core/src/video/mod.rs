//! The picture of a video episode. The audio engine keeps playing the sound and is the
//! clock; a thread here reads the same file, decodes frames a little ahead of it and
//! hands out the one that belongs to the moment asked for.
//!
//! H.264 everywhere, and HEVC on macOS. Anything else shows its cover instead.

mod mp4;
#[cfg(any(not(target_os = "macos"), test))]
mod software;
#[cfg(target_os = "macos")]
mod videotoolbox;

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use mp4::{Codec, Picture};

/// Frames kept ready ahead of the one showing. Software ones are bigger.
const AHEAD: usize = if cfg!(target_os = "macos") { 12 } else { 8 };

/// Further behind than this, decoding jumps on to the next frame it can start from.
const LATE: f64 = 1.5;

/// Going back by more than this is a seek rather than the clock settling.
const BACK: f64 = 0.4;

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

type Open = dyn Fn() -> io::Result<Box<dyn ReadSeek>> + Send + Sync;

/// The file being played, for reading its picture alongside its sound.
#[derive(Clone)]
pub struct VideoFile(Arc<Open>);

impl VideoFile {
    pub fn new(open: impl Fn() -> io::Result<Box<dyn ReadSeek>> + Send + Sync + 'static) -> Self {
        Self(Arc::new(open))
    }

    /// The same playback of the same file.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for VideoFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VideoFile")
    }
}

/// One decoded picture.
#[derive(Clone)]
pub struct Frame {
    /// When it shows, in seconds.
    pub time: f64,
    pub image: Image,
}

#[derive(Clone)]
pub enum Image {
    /// A GPU-ready buffer from the system's decoder.
    #[cfg(target_os = "macos")]
    Native(videotoolbox::Buffer),
    /// Rows of blue, green, red, alpha.
    Bgra {
        width: u32,
        height: u32,
        data: Arc<Vec<u8>>,
    },
}

/// What's known about the file's picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Opening,
    /// There's a picture of this size.
    Ready {
        width: u32,
        height: u32,
    },
    /// No picture, or none that can be shown here.
    Nothing,
}

trait Decoder {
    /// Decodes one stored frame; pictures come back in whatever order they're done.
    fn decode(&mut self, data: &[u8], time: f64) -> Result<Vec<Frame>, String>;
    /// Forgets what came before, for starting somewhere else.
    fn reset(&mut self);
}

fn decoder(picture: &Picture) -> Result<Box<dyn Decoder>, String> {
    #[cfg(target_os = "macos")]
    return Ok(Box::new(videotoolbox::System::new(picture)?));
    #[cfg(not(target_os = "macos"))]
    return Ok(Box::new(software::Software::new(picture)?));
}

struct State {
    status: Status,
    /// The moment showing now.
    want: f64,
    /// By time.
    frames: VecDeque<Frame>,
    /// Start again from a frame that stands on its own.
    seek: bool,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Decodes the picture of one file until dropped.
pub struct Video {
    shared: Arc<Shared>,
}

impl Video {
    pub fn open(file: &VideoFile, at: Duration) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                status: Status::Opening,
                want: at.as_secs_f64(),
                frames: VecDeque::new(),
                seek: true,
                closed: false,
            }),
            changed: Condvar::new(),
        });
        let (file, worker) = (file.clone(), shared.clone());
        let started = thread::Builder::new().name("video".into()).spawn(move || {
            if let Err(e) = run(&file, &worker) {
                tracing::info!("no picture for this episode: {e}");
                let mut state = worker.lock();
                if state.frames.is_empty() {
                    state.status = Status::Nothing;
                }
            }
        });
        if started.is_err() {
            shared.lock().status = Status::Nothing;
        }
        Self { shared }
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status
    }

    /// The picture for `time`. `None` while it's still on its way after a seek; keep
    /// showing the last one then.
    pub fn frame(&self, time: Duration) -> Option<Frame> {
        let time = time.as_secs_f64();
        let mut state = self.shared.lock();
        // Going forward, the decoder catches up by itself.
        if time < state.want - BACK {
            state.seek = true;
            state.frames.clear();
        }
        state.want = time;
        while state.frames.get(1).is_some_and(|next| next.time <= time) {
            state.frames.pop_front();
        }
        let frame = state
            .frames
            .front()
            .filter(|f| f.time <= time + 0.05)
            .cloned();
        drop(state);
        self.shared.changed.notify_all();
        frame
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.changed.notify_all();
    }
}

fn run(file: &VideoFile, shared: &Shared) -> Result<(), String> {
    let mut reader = (file.0)().map_err(|e| e.to_string())?;
    let picture = mp4::read(&mut reader).map_err(|e| e.to_string())?;
    let mut decoder = decoder(&picture)?;
    shared.lock().status = Status::Ready {
        width: picture.width,
        height: picture.height,
    };
    let samples = &picture.samples;
    let mut next = 0;
    let mut data = Vec::new();
    let mut failures = 0;
    loop {
        let want = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return Ok(());
                }
                if state.seek {
                    state.seek = false;
                    state.frames.clear();
                    next = samples.start_for(state.want);
                    decoder.reset();
                    break;
                }
                if state.frames.len() < AHEAD && next < samples.len() {
                    break;
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
            state.want
        };
        // Too slow to keep up: skip on to the last frame that stands on its own.
        let jump = samples.start_for(want);
        if jump > next && samples.time(next) < want - LATE {
            next = jump;
            decoder.reset();
        }
        let Some(sample) = samples.get(next) else {
            continue;
        };
        next += 1;
        data.resize(sample.size as usize, 0);
        reader
            .seek(SeekFrom::Start(sample.offset))
            .and_then(|_| reader.read_exact(&mut data))
            .map_err(|e| e.to_string())?;
        match decoder.decode(&data, sample.time) {
            Ok(frames) => {
                failures = 0;
                let mut state = shared.lock();
                if state.seek {
                    continue;
                }
                for frame in frames {
                    let at = state.frames.partition_point(|f| f.time <= frame.time);
                    state.frames.insert(at, frame);
                }
                // On the way from a seek's starting frame, only the last one counts.
                let want = state.want;
                while state.frames.get(1).is_some_and(|next| next.time <= want) {
                    state.frames.pop_front();
                }
            }
            Err(e) => {
                failures += 1;
                if failures > 60 {
                    return Err(e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Instant;

    use super::*;

    const CLIP: &[u8] = include_bytes!("testdata/clip.mp4");

    fn clip() -> VideoFile {
        VideoFile::new(|| Ok(Box::new(Cursor::new(CLIP))))
    }

    fn wait(video: &Video, at: f64) -> Frame {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(frame) = video.frame(Duration::from_secs_f64(at))
                && (frame.time - at).abs() < 0.11
            {
                return frame;
            }
            assert!(Instant::now() < deadline, "no frame for {at}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn shows_the_frame_of_the_moment_asked_for() {
        let video = Video::open(&clip(), Duration::ZERO);
        for at in [0.0, 0.4, 1.0, 3.1, 0.5] {
            wait(&video, at);
        }
        assert_eq!(
            video.status(),
            Status::Ready {
                width: 160,
                height: 90
            }
        );
    }

    /// This one has a single frame to start from, so getting to the end takes a while.
    #[test]
    fn asking_again_and_again_does_not_start_it_over() {
        let long: &'static [u8] = include_bytes!("../audio/testdata/video.mp4");
        let video = Video::open(
            &VideoFile::new(move || Ok(Box::new(Cursor::new(long)))),
            Duration::from_millis(2500),
        );
        wait(&video, 2.5);
    }

    #[test]
    fn a_file_without_a_picture_says_so() {
        let video = Video::open(
            &VideoFile::new(|| Ok(Box::new(Cursor::new(vec![0u8; 500])))),
            Duration::ZERO,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while video.status() == Status::Opening {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(video.status(), Status::Nothing);
    }

    /// The clip gets steadily brighter, so a frame's brightness says when it's from.
    #[test]
    fn software_frames_come_out_with_the_right_times() {
        let mut reader = Cursor::new(CLIP);
        let picture = mp4::read(&mut reader).unwrap();
        let mut decoder = software::Software::new(&picture).unwrap();
        let mut seen = Vec::new();
        for i in 0..picture.samples.len() {
            let sample = picture.samples.get(i).unwrap();
            let range = sample.offset as usize..sample.offset as usize + sample.size as usize;
            for frame in decoder.decode(&CLIP[range], sample.time).unwrap() {
                // Elsewhere there's only this kind.
                #[cfg_attr(not(target_os = "macos"), allow(irrefutable_let_patterns))]
                let Image::Bgra { data, .. } = &frame.image else {
                    panic!()
                };
                seen.push((frame.time, data[4 * 80 * 160 / 2]));
            }
        }
        assert!(seen.len() + 4 > picture.samples.len(), "{}", seen.len());
        seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        for pair in seen.windows(2) {
            assert!(pair[1].1 >= pair[0].1, "{pair:?}");
        }
        assert!(seen.last().unwrap().1 > seen[0].1 + 100);
    }
}
