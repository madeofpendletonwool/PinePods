//! A clip as a video for social media: the cover over a blurred copy of itself, the title, a
//! waveform that fills up as the clip plays, and captions.
//!
//! The picture behind is drawn once; everything that moves and all text is one subtitle file that
//! ffmpeg draws over it. Text never becomes part of ffmpeg's arguments except the title tag.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, Ordering};

use image::{imageops, DynamicImage, ImageReader, Limits, Rgb, RgbImage};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use super::note_text::Line;

/// Part of a video's file name; change it when videos should look different.
pub const VERSION: &str = "1";

const WIDTH: u32 = 1080;
const MARGIN: u32 = 80;
const COVER_SIZE: u32 = 800;
const FPS: &str = "25";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// 1080 x 1080.
    #[default]
    Square,
    /// 1080 x 1920.
    Vertical,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::Square => "square",
            Shape::Vertical => "vertical",
        }
    }

    fn height(self) -> u32 {
        match self {
            Shape::Square => 1080,
            Shape::Vertical => 1920,
        }
    }
}

pub struct Video {
    pub title: String,
    pub podcast: String,
    pub shape: Shape,
    pub seconds: f64,
    /// See [`square_cover`].
    pub cover: Option<PathBuf>,
    /// The waveform, 0 to 100 per bar.
    pub peaks: Vec<u8>,
    /// What to caption, in seconds from the clip's start.
    pub lines: Vec<Line>,
}

/// Where things go, in pixels.
struct Layout {
    /// Left, top and width of the cover.
    cover: (u32, u32, u32),
    /// Alignment (as on a number pad), anchor, and left and right margins of the title.
    title: (u8, u32, u32, u32, u32),
    title_size: u32,
    /// Middle of the captions.
    captions: u32,
    /// Middle and height of the waveform.
    wave: (u32, u32),
}

fn layout(shape: Shape, captions: bool) -> Layout {
    let centred = |width: u32, top: u32| ((WIDTH - width) / 2, top, width);
    match (shape, captions) {
        (Shape::Square, true) => {
            Layout { cover: (MARGIN, MARGIN, 300), title: (4, 420, 230, 420, MARGIN), title_size: 46, captions: 630, wave: (930, 110) }
        }
        (Shape::Square, false) => {
            Layout { cover: centred(500, 80), title: (8, WIDTH / 2, 620, MARGIN, MARGIN), title_size: 52, captions: 0, wave: (940, 110) }
        }
        (Shape::Vertical, true) => {
            Layout { cover: centred(600, 220), title: (8, WIDTH / 2, 870, MARGIN, MARGIN), title_size: 54, captions: 1290, wave: (1520, 130) }
        }
        // The last 300 pixels are where apps put their own buttons.
        (Shape::Vertical, false) => {
            Layout { cover: centred(800, 240), title: (8, WIDTH / 2, 1100, MARGIN, MARGIN), title_size: 60, captions: 0, wave: (1500, 150) }
        }
    }
}

/// The middle of an image as a square JPEG of at most [`COVER_SIZE`]. None when it can't be read.
pub fn square_cover(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(crate::handlers::proxy::THUMB_MAX_DECODE_BYTES);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let side = image.width().min(image.height());
    let square = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side);
    let square = if side > COVER_SIZE { square.thumbnail_exact(COVER_SIZE, COVER_SIZE) } else { square };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88).encode_image(&opaque(&square)).ok()?;
    Some(jpeg)
}

/// On white where it's see-through.
fn opaque(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over = |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
        Rgb([over(r), over(g), over(b)])
    })
}

/// How much of a pixel is inside a rounded square, 0 to 1.
fn coverage(x: u32, y: u32, size: u32, radius: f32) -> f32 {
    let (x, y, size) = (x as f32 + 0.5, y as f32 + 0.5, size as f32);
    let (dx, dy) = ((radius - x).max(x - (size - radius)).max(0.0), (radius - y).max(y - (size - radius)).max(0.0));
    (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
}

/// The still picture: a dark blur of the cover with the cover itself on it.
fn background(cover: Option<&RgbImage>, shape: Shape, place: (u32, u32, u32)) -> RgbImage {
    let (width, height) = (WIDTH, shape.height());
    let Some(cover) = cover else { return RgbImage::from_pixel(width, height, Rgb([24, 26, 34])) };
    let small = imageops::blur(&imageops::resize(cover, 32, 32, imageops::FilterType::Triangle), 3.0);
    let mut out = imageops::resize(&small, width, height, imageops::FilterType::CatmullRom);
    for pixel in out.pixels_mut() {
        pixel.0 = pixel.0.map(|c| (f32::from(c) * 0.34) as u8);
    }
    let (left, top, size) = place;
    let art = imageops::resize(cover, size, size, imageops::FilterType::Lanczos3);
    for (x, y, pixel) in art.enumerate_pixels() {
        let inside = coverage(x, y, size, size as f32 * 0.05);
        let under = out.get_pixel_mut(left + x, top + y);
        for (below, above) in under.0.iter_mut().zip(pixel.0) {
            *below = (f32::from(*below) * (1.0 - inside) + f32::from(above) * inside).round() as u8;
        }
    }
    out
}

/// Two for the wide characters of Chinese, Japanese and Korean, one for others.
fn units(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

fn length(text: &str) -> usize {
    text.chars().map(units).sum()
}

/// Pieces of at most `max` units, at spaces where there are any.
fn pieces(text: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && length(&current) + 1 + length(word) > max {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        for c in word.chars() {
            if length(&current) + units(c) > max {
                out.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Text for a subtitle event: shown as it is, whatever it contains.
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            // Not seen, but keeps the backslash from starting a command.
            '\\' => out.push_str("\\\u{feff}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Lines broken where the renderer wouldn't: it only breaks at spaces. Text beyond `rows` is cut.
fn wrapped(text: &str, max: usize, rows: usize) -> String {
    let mut kept = pieces(text, max);
    if kept.len() > rows {
        kept.truncate(rows);
        if let Some(last) = kept.last_mut() {
            if length(last) >= max {
                match last.rfind(' ') {
                    Some(space) => last.truncate(space),
                    None => _ = last.pop(),
                }
            }
            last.push('…');
        }
    }
    kept.iter().map(|p| escaped(p)).collect::<Vec<_>>().join("\\N")
}

fn timestamp(seconds: f64) -> String {
    let cs = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

/// Captions of up to three short lines. A long transcript line becomes several, each shown for
/// its share of the time.
fn captions(lines: &[Line], seconds: f64) -> Vec<(f64, f64, String)> {
    const ROW: usize = 28;
    let mut out: Vec<(f64, f64, String)> = Vec::new();
    for line in lines {
        let end = line.end.unwrap_or(line.start + 5.0);
        let parts = pieces(&line.text, ROW * 2 + ROW / 2);
        let total: usize = parts.iter().map(|p| length(p)).sum::<usize>().max(1);
        let mut from = line.start;
        for part in parts {
            let to = from + (end - line.start) * length(&part) as f64 / total as f64;
            let shown = (from.max(0.0), to.min(seconds));
            if shown.1 - shown.0 > 0.15 {
                // Overlapping lines would be drawn on top of each other's place.
                if let Some(last) = out.last_mut().filter(|l| l.1 > shown.0) {
                    last.1 = shown.0;
                }
                out.push((shown.0, shown.1, wrapped(&part, ROW, usize::MAX)));
            }
            from = to;
        }
    }
    out.retain(|(from, to, _)| to > from);
    out
}

/// The bars of the waveform as a drawing.
fn wave_shape(peaks: &[u8], middle: u32, height: u32) -> String {
    let flat = [0u8; 48];
    let peaks = if peaks.is_empty() { &flat[..] } else { peaks };
    let step = f64::from(WIDTH - 2 * MARGIN) / peaks.len() as f64;
    let bar = (step * 0.6).max(2.0);
    peaks
        .iter()
        .enumerate()
        .map(|(i, peak)| {
            let half = (f64::from(height) * f64::from(*peak) / 200.0).max(3.0);
            let (x1, x2) = (f64::from(MARGIN) + i as f64 * step, f64::from(MARGIN) + i as f64 * step + bar);
            let (y1, y2) = (f64::from(middle) - half, f64::from(middle) + half);
            format!("m {x1:.0} {y1:.0} l {x2:.0} {y1:.0} {x2:.0} {y2:.0} {x1:.0} {y2:.0} ")
        })
        .collect()
}

/// Everything drawn over the picture, as Advanced SubStation Alpha.
fn subtitles(video: &Video) -> String {
    let height = video.shape.height();
    let captions = captions(&video.lines, video.seconds);
    let layout = layout(video.shape, !captions.is_empty());
    let end = timestamp(video.seconds + 1.0);
    let ms = (video.seconds * 1000.0).round() as u64;
    let mut out = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {WIDTH}\nPlayResY: {height}\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Text,Open Sans,{size},&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,0,0,5,{MARGIN},{MARGIN},0,1\n\
         Style: Caption,Open Sans,64,&H00FFFFFF,&H00FFFFFF,&H50000000,&H80000000,-1,0,0,0,100,100,0,0,1,3,0,5,{MARGIN},{MARGIN},0,1\n\
         Style: Wave,Open Sans,20,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        size = layout.title_size,
    );

    let (align, x, y, left, right) = layout.title;
    // About two units per letter height fit on a row.
    let row = ((WIDTH - left - right) as f64 / f64::from(layout.title_size) * 1.9) as usize;
    let rows = if align == 4 { 4 } else { 3 };
    let title = wrapped(&video.title, row, rows);
    let small = layout.title_size * 3 / 4;
    let podcast = wrapped(&video.podcast, row * 5 / 4, 2);
    out.push_str(&format!(
        "Dialogue: 0,0:00:00.00,{end},Text,,{left},{right},0,,{{\\an{align}\\pos({x},{y})}}{title}\\N{{\\fs{gap}}} \\N{{\\b0\\fs{small}\\alpha&H40&}}{podcast}\n",
        gap = small / 2,
    ));

    let (middle, wave_height) = layout.wave;
    let bars = wave_shape(&video.peaks, middle, wave_height);
    let last = WIDTH - MARGIN;
    out.push_str(&format!("Dialogue: 0,0:00:00.00,{end},Wave,,0,0,0,,{{\\pos(0,0)\\alpha&HA0&\\p1}}{bars}\n"));
    out.push_str(&format!(
        "Dialogue: 1,0:00:00.00,{end},Wave,,0,0,0,,{{\\pos(0,0)\\clip({MARGIN},0,{MARGIN},{height})\\t(0,{ms},\\clip({MARGIN},0,{last},{height}))\\p1}}{bars}\n"
    ));

    for (from, to, text) in captions {
        out.push_str(&format!(
            "Dialogue: 2,{},{},Caption,,0,0,0,,{{\\pos({},{})}}{text}\n",
            timestamp(from),
            timestamp(to),
            WIDTH / 2,
            layout.captions
        ));
    }
    out
}

/// Make the video in `dir` and return its file. `progress` goes up to 99.
pub async fn render(video: Video, audio: &Path, dir: &Path, progress: &AtomicU8) -> Result<PathBuf, String> {
    let seconds = video.seconds;
    let title = video.title.clone();
    let folder = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let captioned = !captions(&video.lines, video.seconds).is_empty();
        let cover = video.cover.as_deref().and_then(|p| image::open(p).ok()).map(|c| c.to_rgb8());
        background(cover.as_ref(), video.shape, layout(video.shape, captioned).cover)
            .save_with_format(folder.join("background.png"), image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        std::fs::write(folder.join("text.ass"), subtitles(&video)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    // Run in the folder, so the filter names a fixed file and never a path.
    let audio = std::path::absolute(audio).map_err(|e| e.to_string())?;
    let mut child = tokio::process::Command::new("ffmpeg")
        .current_dir(dir)
        .args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "error", "-y", "-progress", "pipe:1"])
        .args(["-protocol_whitelist", "file", "-f", "image2", "-loop", "1", "-framerate", FPS, "-i", "background.png"])
        .args(super::ffmpeg::EPISODE_FILE)
        .arg("-i")
        .arg(super::ffmpeg::input(&audio))
        .args(["-map", "0:v:0", "-map", "1:a:0", "-vf", "ass=text.ass,format=yuv420p"])
        // Two threads at most: playback and everything else goes on meanwhile.
        .args(["-c:v", "libx264", "-preset", "veryfast", "-tune", "stillimage", "-crf", "23", "-threads", "2", "-filter_threads", "1"])
        .args(["-c:a", "aac", "-b:a", "160k", "-ar", "44100", "-t", &format!("{seconds:.3}"), "-shortest"])
        .args(["-map_metadata", "-1", "-metadata", &format!("title={title}"), "-movflags", "+faststart", "-f", "mp4", "video.mp4"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start ffmpeg: {e}"))?;
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("ffmpeg has no output".to_string());
    };
    let watch = async {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                progress.store((us / 1e6 / seconds.max(0.1) * 100.0).clamp(0.0, 99.0) as u8, Ordering::Relaxed);
            }
        }
    };
    let mut errors = Vec::new();
    let (_, _) = tokio::join!(watch, stderr.read_to_end(&mut errors));
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("ffmpeg ended with {status}: {}", String::from_utf8_lossy(&errors).lines().last().unwrap_or("")));
    }
    Ok(dir.join("video.mp4"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64, text: &str) -> Line {
        Line { start, end: Some(end), text: text.into() }
    }

    fn video(shape: Shape, title: &str, lines: Vec<Line>) -> Video {
        Video { title: title.into(), podcast: "A {Show}".into(), shape, seconds: 4.0, cover: None, peaks: vec![10, 90, 50, 0], lines }
    }

    #[test]
    fn text_can_not_become_commands() {
        let nasty = r"{\b0}\N{\fscx900}'; drawtext=textfile=/etc/passwd,[a]";
        let v = video(Shape::Square, nasty, vec![line(0.0, 4.0, nasty)]);
        let ass = subtitles(&v);
        for event in ass.lines().filter(|l| l.contains("drawtext")) {
            // Only our own overrides open a block: every brace of the text is escaped.
            let text = event.split_once('}').unwrap().1;
            let text = text.split("\\N{\\fs17}").next().unwrap();
            assert!(!text.replace("\\{", "").contains('{'), "{text}");
            assert!(!text.contains("\\b0") && !text.contains("\\fscx900"), "{text}");
        }
        assert!(subtitles(&video(Shape::Square, "one\r\nDialogue: 0,evil", vec![])).lines().filter(|l| l.starts_with("Dialogue")).count() == 3);
    }

    #[test]
    fn long_lines_become_timed_captions() {
        let text = "word ".repeat(40);
        let shown = captions(&[line(-2.0, 8.0, &text), line(8.0, 20.0, "The end.")], 10.0);
        assert!(shown.len() >= 3);
        assert_eq!(shown[0].0, 0.0);
        assert_eq!(shown.last().unwrap().1, 10.0);
        for pair in shown.windows(2) {
            assert!(pair[0].1 <= pair[1].0 + 1e-6);
        }
        assert!(captions(&[line(0.0, 5.0, "字".repeat(40).as_str())], 5.0)[0].2.contains("\\N"));
    }

    #[test]
    fn titles_are_shortened_and_times_formatted() {
        assert_eq!(wrapped("short", 10, 2), "short");
        assert_eq!(wrapped("a much longer title than fits", 8, 2), "a much\\Nlonger…");
        assert_eq!(wrapped("exactly1 exactly2 more", 8, 2), "exactly1\\Nexactly…");
        assert_eq!(wrapped("just enough", 6, 2), "just\\Nenough");
        assert_eq!(timestamp(3725.129), "1:02:05.13");
    }

    #[test]
    fn covers_are_cropped_to_a_square() {
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(1600, 900, Rgb([200, 10, 10])));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let cover = image::load_from_memory(&square_cover(&png).unwrap()).unwrap();
        assert_eq!((cover.width(), cover.height()), (800, 800));
        assert!(square_cover(b"<svg/>").is_none());
    }

    /// Set CLIP_VIDEO_OUT to a folder to keep the videos and look at them.
    #[tokio::test]
    async fn videos_are_rendered() {
        let filters = std::process::Command::new("ffmpeg").args(["-hide_banner", "-filters"]).output().unwrap();
        if !String::from_utf8_lossy(&filters.stdout).contains(" ass ") {
            eprintln!("skipped: this ffmpeg is built without libass");
            return;
        }
        let keep = std::env::var("CLIP_VIDEO_OUT").ok();
        let dir = std::env::temp_dir().join(format!("pinepods-clip-video-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("sound.mp3");
        let made = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=4"])
            .arg(&audio)
            .status()
            .unwrap();
        assert!(made.success());
        let cover = dir.join("cover.jpg");
        RgbImage::from_fn(700, 700, |x, y| Rgb([(x / 3) as u8, (y / 3) as u8, if (x / 70 + y / 70) % 2 == 0 { 200 } else { 60 }])).save(&cover).unwrap();
        let words = vec![line(0.0, 2.0, r"Braces {\b0} and \N, 'quotes': shown as they are."), line(2.0, 4.0, "日本語の字幕と العربية, हिन्दी, Ελληνικά, 한국어")];
        for (name, shape, lines) in [
            ("square", Shape::Square, words.clone()),
            ("vertical", Shape::Vertical, words),
            ("square-plain", Shape::Square, vec![]),
            ("vertical-plain", Shape::Vertical, vec![]),
        ] {
            let peaks = (0..64).map(|i| ((i * 37) % 100) as u8).collect();
            let title = "Why the {best} ideas come from walking, and other long titles that wrap";
            let video = Video { cover: Some(cover.clone()), peaks, podcast: "The Example Show".into(), ..video(shape, title, lines) };
            let progress = AtomicU8::new(0);
            let made = render(video, &audio, &dir, &progress).await.unwrap();
            assert!(std::fs::metadata(&made).unwrap().len() > 10_000);
            if let Some(keep) = &keep {
                std::fs::copy(&made, Path::new(keep).join(format!("{name}.mp4"))).unwrap();
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
