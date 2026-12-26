//! Turning a file into samples: one audio track of it, whatever else it holds.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CODEC_TYPE_SPEEX,
    CodecRegistry, CodecType, Decoder as Codec, DecoderOptions,
};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::TimeBase;

use super::media::{Media, MediaReader};

struct Input {
    reader: MediaReader,
    len: Option<u64>,
    seekable: bool,
    /// Why it couldn't be read; the format readers don't pass that on.
    trouble: Arc<OnceLock<String>>,
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf).inspect_err(|e| {
            if e.kind() != io::ErrorKind::Interrupted {
                let _ = self.trouble.set(e.to_string());
            }
        })
    }
}

impl Seek for Input {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.reader.seek(pos)
    }
}

impl MediaSource for Input {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

pub struct AudioDecoder {
    format: Box<dyn FormatReader>,
    codec: Box<dyn Codec>,
    track: u32,
    time_base: Option<TimeBase>,
    duration: Option<Duration>,
    seek_mode: SeekMode,
    channels: ChannelCount,
    rate: SampleRate,
    samples: Vec<Sample>,
    at: usize,
}

static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_all::<symphonia_adapter_libopus::OpusDecoder>();
    codecs
});

fn unplayable(format: &str) -> String {
    format!("this app can't play this episode's audio format ({format})")
}

fn codec_name(codec: CodecType) -> Option<&'static str> {
    Some(match codec {
        CODEC_TYPE_ALAC => "Apple Lossless",
        CODEC_TYPE_AAC => "an unusual kind of AAC",
        CODEC_TYPE_OPUS => "surround Opus",
        CODEC_TYPE_SPEEX => "Speex",
        _ => return None,
    })
}

/// The name of a kind of file this can't open at all, going by its extension or type.
fn unopenable(media: &Media) -> Option<&'static str> {
    let mime = media.mime_type.as_deref().unwrap_or_default();
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let subtype = mime.rsplit('/').next().unwrap_or_default();
    [media.extension.as_deref().unwrap_or_default(), subtype]
        .iter()
        .find_map(|name| {
            Some(match name.to_ascii_lowercase().as_str() {
                "aac" | "aacp" | "x-aac" => "this kind of AAC",
                "aif" | "aiff" | "x-aiff" => "AIFF",
                "ac3" | "eac3" => "Dolby Digital",
                "amr" => "AMR",
                "mka" | "mkv" | "x-matroska" => "Matroska",
                "webm" => "WebM",
                "wma" | "x-ms-wma" => "WMA",
                _ => return None,
            })
        })
}

/// The first track with sound this can decode. A video's picture isn't one.
fn audio_track(format: &dyn FormatReader) -> Option<(&Track, Box<dyn Codec>)> {
    format
        .tracks()
        .iter()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .find_map(|t| {
            let codec = CODECS
                .make(&t.codec_params, &DecoderOptions::default())
                .ok()?;
            Some((t, codec))
        })
}

impl AudioDecoder {
    pub fn open(media: Media, exact_seek: bool) -> Result<Self, String> {
        let trouble = Arc::new(OnceLock::new());
        Self::open_noting(media, exact_seek, trouble.clone()).map_err(|e| match trouble.get() {
            Some(trouble) => format!("couldn't read the episode audio: {trouble}"),
            None => e,
        })
    }

    fn open_noting(
        media: Media,
        exact_seek: bool,
        trouble: Arc<OnceLock<String>>,
    ) -> Result<Self, String> {
        let kind = unopenable(&media);
        let describe = |e: Error| {
            tracing::debug!("couldn't open the audio: {e}");
            match kind {
                Some(name) => unplayable(name),
                None => "the episode's file is damaged or isn't audio".into(),
            }
        };
        let mut hint = Hint::new();
        if let Some(extension) = &media.extension {
            hint.with_extension(extension);
        }
        if let Some(mime) = &media.mime_type {
            hint.mime_type(mime);
        }
        let input = Input {
            seekable: media.stream.is_none(),
            len: media.byte_len,
            reader: media.reader,
            trouble,
        };
        let options = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let format = symphonia::default::get_probe()
            .format(
                &hint,
                MediaSourceStream::new(Box::new(input), Default::default()),
                &options,
                &MetadataOptions::default(),
            )
            .map_err(describe)?
            .format;
        let (track, codec) = audio_track(format.as_ref()).ok_or_else(|| {
            let codec = format
                .tracks()
                .iter()
                .map(|t| t.codec_params.codec)
                .find(|c| *c != CODEC_TYPE_NULL);
            match codec.and_then(codec_name) {
                Some(name) => unplayable(name),
                None => "this episode has no sound this app can play".to_string(),
            }
        })?;
        let time_base = track.codec_params.time_base;
        let duration = time_base
            .zip(track.codec_params.n_frames)
            .map(|(base, frames)| base.calc_time(frames).into())
            .filter(|d: &Duration| !d.is_zero());
        let track = track.id;
        let mut decoder = Self {
            format,
            codec,
            track,
            time_base,
            duration,
            seek_mode: if exact_seek {
                SeekMode::Accurate
            } else {
                SeekMode::Coarse
            },
            channels: ChannelCount::MIN,
            rate: SampleRate::MIN,
            samples: Vec::new(),
            at: 0,
        };
        // The first packet says how many channels there really are.
        decoder
            .fill()
            .ok_or("couldn't decode the episode audio: it has no sound in it")?;
        Ok(decoder)
    }

    /// Decodes until there are samples. Packets that can't be are passed over.
    fn fill(&mut self) -> Option<()> {
        loop {
            let packet = self.format.next_packet().ok()?;
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = match self.codec.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_)) => continue,
                Err(_) => return None,
            };
            if decoded.frames() == 0 {
                continue;
            }
            let spec = *decoded.spec();
            let mut buffer = SampleBuffer::<Sample>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            self.channels = ChannelCount::new(u16::try_from(spec.channels.count()).ok()?)?;
            self.rate = SampleRate::new(spec.rate)?;
            self.samples.clear();
            self.samples.extend_from_slice(buffer.samples());
            self.at = 0;
            return Some(());
        }
    }
}

impl Iterator for AudioDecoder {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if self.at >= self.samples.len() {
            self.fill()?;
        }
        let sample = *self.samples.get(self.at)?;
        self.at += 1;
        Some(sample)
    }
}

impl Source for AudioDecoder {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.samples.len())
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let pos = self.duration.map_or(pos, |d| pos.min(d));
        let other = |e: Error| SeekError::Other(std::sync::Arc::new(io::Error::other(e)));
        let landed = self
            .format
            .seek(
                self.seek_mode,
                SeekTo::Time {
                    time: pos.into(),
                    track_id: Some(self.track),
                },
            )
            .map_err(other)?;
        self.codec.reset();
        self.samples.clear();
        self.at = 0;
        let _ = self.fill();
        // The container lands on a packet; drop what's in it before the target.
        if let (SeekMode::Accurate, Some(base)) = (self.seek_mode, self.time_base) {
            let early: Duration = base
                .calc_time(landed.required_ts.saturating_sub(landed.actual_ts))
                .into();
            let frames = (early.as_secs_f64() * f64::from(self.rate.get())) as usize;
            for _ in 0..frames * usize::from(self.channels.get()) {
                if self.next().is_none() {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &[u8] = include_bytes!("testdata/video.mp4");

    #[test]
    fn a_videos_sound_plays_whole() {
        let media = Media::from_bytes(VIDEO.to_vec(), Some("mp4"));
        let mut decoder = AudioDecoder::open(media, true).unwrap();
        let per_second = usize::from(decoder.channels().get()) * decoder.rate.get() as usize;
        let seconds = |samples: usize| samples as f64 / per_second as f64;
        assert!((decoder.total_duration().unwrap().as_secs_f64() - 3.0).abs() < 0.2);
        let whole = decoder.by_ref().count();
        assert!((seconds(whole) - 3.0).abs() < 0.2, "{}", seconds(whole));
        decoder.try_seek(Duration::from_secs(2)).unwrap();
        let rest = decoder.count();
        assert!((seconds(rest) - 1.0).abs() < 0.15, "{}", seconds(rest));
    }

    #[test]
    fn opus_plays_whole() {
        let opus = include_bytes!("testdata/tone.opus").to_vec();
        let mut decoder = AudioDecoder::open(Media::from_bytes(opus, Some("opus")), true).unwrap();
        let rate = decoder.rate.get() as usize;
        assert_eq!(decoder.channels().get(), 1);
        let whole: Vec<Sample> = decoder.by_ref().collect();
        assert!((whole.len() as f64 / rate as f64 - 2.0).abs() < 0.05);
        let waves = whole.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0);
        assert!((waves.count() as i64 - 880).abs() < 20);
        decoder.try_seek(Duration::from_secs(1)).unwrap();
        let rest = decoder.count() as f64 / rate as f64;
        assert!((rest - 1.0).abs() < 0.1, "{rest}");
    }

    #[test]
    fn a_format_it_cannot_play_is_named() {
        let error = |bytes: Vec<u8>, extension: &'static str| {
            AudioDecoder::open(Media::from_bytes(bytes, Some(extension)), true)
                .err()
                .unwrap()
        };
        let wma = error(vec![0x30; 4000], "wma");
        assert!(wma.contains("can't play") && wma.contains("WMA"), "{wma}");
        // The right name for the wrong thing: a web page saved as an episode, say.
        let page = error(b"<html>gone</html>".repeat(100), "mp3");
        assert!(page.contains("isn't audio"), "{page}");
    }

    #[test]
    fn he_aac_plays() {
        let bytes = include_bytes!("testdata/he-aac.m4a").to_vec();
        let decoder = AudioDecoder::open(Media::from_bytes(bytes, Some("m4a")), true).unwrap();
        let (rate, channels) = (decoder.rate.get() as f64, decoder.channels().get() as usize);
        let sound: Vec<Sample> = decoder.step_by(channels).collect();
        let secs = sound.len() as f64 / rate;
        assert!((secs - 1.0).abs() < 0.25, "{secs}");
        let half = (rate / 2.0) as usize;
        let waves = sound[half / 2..half * 3 / 2]
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0);
        let waves = waves.count() as i64;
        assert!((waves - 220).abs() < 5, "{waves} {rate} {secs}");
    }

    #[test]
    fn a_lost_connection_is_not_a_damaged_file() {
        use crate::audio::media::MediaReader;
        struct Lost;
        impl Read for Lost {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("connection lost"))
            }
        }
        impl Seek for Lost {
            fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
                Ok(0)
            }
        }
        let mut media = Media::from_bytes(Vec::new(), Some("mp3"));
        media.reader = MediaReader::new(Lost);
        let error = AudioDecoder::open(media, true).err().unwrap();
        assert!(error.contains("connection lost"), "{error}");
    }
}
