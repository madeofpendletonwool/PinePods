//! H.264 decoding with OpenH264, where the system has no decoder to ask.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use openh264::OpenH264API;
use openh264::decoder::{DecodeOptions, Decoder as OpenH264, DecoderConfig, Flush};
use openh264::formats::YUVSource;

use super::{Codec, Decoder, Frame, Image, Picture};

pub struct Software {
    decoder: OpenH264,
    /// The stream's settings, ahead of the first frame after each start.
    headers: Vec<u8>,
    /// How many bytes a stored frame's lengths take.
    length_size: usize,
    fresh: bool,
    /// When the frames handed in show, soonest first: pictures come out in that order.
    times: BinaryHeap<Reverse<Time>>,
}

#[derive(PartialEq)]
struct Time(f64);

impl Eq for Time {}

impl PartialOrd for Time {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Time {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

const START: [u8; 4] = [0, 0, 0, 1];

fn open() -> Result<OpenH264, String> {
    OpenH264::with_api_config(OpenH264API::from_source(), DecoderConfig::new())
        .map_err(|e| e.to_string())
}

impl Software {
    pub fn new(picture: &Picture) -> Result<Self, String> {
        if picture.codec != Codec::H264 {
            return Err("only H.264 video can be shown on this system".into());
        }
        let (headers, length_size) =
            headers(&picture.config).ok_or("the video's settings are broken")?;
        Ok(Self {
            decoder: open()?,
            headers,
            length_size,
            fresh: true,
            times: BinaryHeap::new(),
        })
    }
}

/// The parameter sets of an `avcC` box with start codes, and the size of the lengths
/// in front of the stream's units.
fn headers(config: &[u8]) -> Option<(Vec<u8>, usize)> {
    let length_size = usize::from(config.get(4)? & 3) + 1;
    let mut out = Vec::new();
    let mut at = 5;
    for mask in [0x1f, 0xff] {
        let count = config.get(at)? & mask;
        at += 1;
        for _ in 0..count {
            let size = usize::from(u16::from_be_bytes([*config.get(at)?, *config.get(at + 1)?]));
            out.extend_from_slice(&START);
            out.extend_from_slice(config.get(at + 2..at + 2 + size)?);
            at += 2 + size;
        }
    }
    Some((out, length_size))
}

/// Swaps the lengths in front of each unit for start codes.
fn with_start_codes(mut data: &[u8], length_size: usize, out: &mut Vec<u8>) {
    while data.len() > length_size {
        let (length, rest) = data.split_at(length_size);
        let length = length.iter().fold(0usize, |n, b| n << 8 | usize::from(*b));
        let unit = &rest[..length.min(rest.len())];
        out.extend_from_slice(&START);
        out.extend_from_slice(unit);
        data = &rest[unit.len()..];
    }
}

impl Decoder for Software {
    fn decode(&mut self, data: &[u8], time: f64) -> Result<Vec<Frame>, String> {
        let mut packet = Vec::with_capacity(data.len() + 64);
        if std::mem::take(&mut self.fresh) {
            packet.extend_from_slice(&self.headers);
        }
        with_start_codes(data, self.length_size, &mut packet);
        self.times.push(Reverse(Time(time)));
        let options = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
        let decoded = self
            .decoder
            .decode_with_options(&packet, options)
            .map_err(|e| e.to_string())?;
        let Some(yuv) = decoded else {
            return Ok(Vec::new());
        };
        let time = self.times.pop().map_or(time, |Reverse(Time(t))| t);
        let (width, height) = yuv.dimensions();
        let mut data = vec![0; width * height * 4];
        yuv.write_rgba8(&mut data);
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(vec![Frame {
            time,
            image: Image::Bgra {
                width: width as u32,
                height: height as u32,
                data: Arc::new(data),
            },
        }])
    }

    fn reset(&mut self) {
        self.times.clear();
        self.fresh = true;
        if let Ok(decoder) = open() {
            self.decoder = decoder;
        }
    }
}
