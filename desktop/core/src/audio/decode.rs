//! Turning a file into samples: one audio track of it, whatever else it holds.

use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder as Codec, DecoderOptions};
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
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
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

/// The first track with sound this can decode. A video's picture isn't one.
fn audio_track(format: &dyn FormatReader) -> Option<(&Track, Box<dyn Codec>)> {
    format
        .tracks()
        .iter()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .find_map(|t| {
            let codec = symphonia::default::get_codecs()
                .make(&t.codec_params, &DecoderOptions::default())
                .ok()?;
            Some((t, codec))
        })
}

impl AudioDecoder {
    pub fn open(media: Media, exact_seek: bool) -> Result<Self, String> {
        let describe = |e: Error| format!("couldn't decode the episode audio: {e}");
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
        let (track, codec) = audio_track(format.as_ref())
            .ok_or("couldn't decode the episode audio: it has no sound this app can play")?;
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
}
