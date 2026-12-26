//! Finding the pictures in an MP4: which codec, and where each frame is stored and
//! when it shows. The file comes from outside, so sizes and counts are checked before
//! anything is kept.

use std::io::{self, Read, Seek, SeekFrom};

/// The index of a file; three hours at 60 frames a second takes about 10 MB.
const MAX_MOOV: u64 = 64 * 1024 * 1024;
const MAX_SAMPLES: usize = 2_000_000;
const MAX_SAMPLE: u32 = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

pub struct Picture {
    pub codec: Codec,
    /// The decoder's settings: the body of the `avcC` or `hvcC` box.
    pub config: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub samples: Samples,
}

struct Stored {
    offset: u64,
    size: u32,
    /// Stands on its own.
    sync: bool,
    /// When it shows, in the track's units.
    time: i64,
}

/// The stored frames, in decoding order.
pub struct Samples {
    list: Vec<Stored>,
    scale: f64,
    shift: i64,
}

pub struct Sample {
    pub offset: u64,
    pub size: u32,
    pub time: f64,
}

impl Samples {
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn time(&self, index: usize) -> f64 {
        self.list.get(index).map_or(f64::MAX, |s| {
            s.time.saturating_sub(self.shift) as f64 / self.scale
        })
    }

    pub fn get(&self, index: usize) -> Option<Sample> {
        let stored = self.list.get(index)?;
        Some(Sample {
            offset: stored.offset,
            size: stored.size,
            time: self.time(index),
        })
    }

    /// Where decoding has to start to show `time`: the last frame before it that
    /// stands on its own.
    pub fn start_for(&self, time: f64) -> usize {
        // Decoding order is close enough to showing order to search by.
        let after = self
            .list
            .partition_point(|s| s.time.saturating_sub(self.shift) as f64 / self.scale <= time);
        (0..after.min(self.list.len()))
            .rev()
            .find(|i| self.list[*i].sync)
            .unwrap_or(0)
    }
}

fn bad(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// The boxes in `data`: name and body.
fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = be32(rest, 0)? as usize;
        let name = rest.get(4..8)?;
        let (head, size) = match size {
            0 => (8, rest.len()),
            1 => (16, usize::try_from(be64(rest, 8)?).ok()?),
            size => (8, size),
        };
        let body = rest.get(head..size)?;
        rest = &rest[size..];
        Some((name, body))
    })
}

fn child<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(n, _)| *n == name).map(|(_, body)| body)
}

fn path<'a>(data: &'a [u8], names: &[&[u8; 4]]) -> Option<&'a [u8]> {
    names.iter().try_fold(data, |data, name| child(data, name))
}

pub fn read(reader: &mut (impl Read + Seek + ?Sized)) -> io::Result<Picture> {
    let moov = find_moov(reader)?;
    boxes(&moov)
        .filter(|(name, _)| *name == b"trak")
        .find_map(|(_, trak)| track(trak))
        .ok_or_else(|| bad("no video this app can decode"))
}

fn find_moov(reader: &mut (impl Read + Seek + ?Sized)) -> io::Result<Vec<u8>> {
    let mut at = 0u64;
    // Files have a handful of boxes at the top; one with thousands isn't an MP4.
    for index in 0..1000 {
        reader.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 16];
        reader.read_exact(&mut head[..8])?;
        let name = [head[4], head[5], head[6], head[7]];
        if index == 0 && !matches!(&name, b"ftyp" | b"moov" | b"wide" | b"free" | b"mdat") {
            return Err(bad("not an MP4"));
        }
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut header = 8;
        if size == 1 {
            reader.read_exact(&mut head[8..])?;
            size = be64(&head, 8).unwrap_or(0);
            header = 16;
        }
        if size < header {
            return Err(bad("a broken MP4"));
        }
        if &name == b"moov" {
            if size > MAX_MOOV {
                return Err(bad("the MP4's index is too big"));
            }
            let mut moov = Vec::new();
            reader.take(size - header).read_to_end(&mut moov)?;
            return Ok(moov);
        }
        at = at.checked_add(size).ok_or_else(|| bad("a broken MP4"))?;
    }
    Err(bad("a broken MP4"))
}

/// A track's picture, if it's one that can be decoded.
fn track(trak: &[u8]) -> Option<Picture> {
    let mdia = child(trak, b"mdia")?;
    if child(mdia, b"hdlr")?.get(8..12)? != b"vide" {
        return None;
    }
    let mdhd = child(mdia, b"mdhd")?;
    let scale = be32(mdhd, if mdhd.first()? == &1 { 20 } else { 12 })?;
    let stbl = path(mdia, &[b"minf", b"stbl"])?;

    let (name, entry) = boxes(child(stbl, b"stsd")?.get(8..)?).next()?;
    let (codec, inner) = match name {
        b"avc1" | b"avc3" => (Codec::H264, b"avcC"),
        b"hvc1" | b"hev1" => (Codec::Hevc, b"hvcC"),
        _ => return None,
    };
    let side = |at: usize| {
        Some(u32::from(u16::from_be_bytes([
            *entry.get(at)?,
            *entry.get(at + 1)?,
        ])))
    };
    let (width, height) = (side(24)?, side(26)?);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || scale == 0 {
        return None;
    }
    let config = child(entry.get(78..)?, inner)?.to_vec();
    let list = samples(stbl)?;
    if list.is_empty() {
        return None;
    }
    // Encoders that reorder frames start the picture a frame or two in.
    let shift = path(trak, &[b"edts", b"elst"])
        .and_then(edit_start)
        .unwrap_or(0);
    Some(Picture {
        codec,
        config,
        width,
        height,
        samples: Samples {
            list,
            scale: f64::from(scale),
            shift,
        },
    })
}

/// Where the first edit that shows something starts, in the track's units.
fn edit_start(elst: &[u8]) -> Option<i64> {
    let long = elst.first()? == &1;
    let count = be32(elst, 4)?;
    let entry = if long { 20 } else { 12 };
    (0..count.min(16) as usize)
        .filter_map(|i| {
            let at = 8 + i * entry;
            if long {
                Some(be64(elst, at + 8)? as i64)
            } else {
                Some(i64::from(be32(elst, at + 4)? as i32))
            }
        })
        .find(|start| *start >= 0)
}

/// Pairs of a count and a value, as most of the tables are.
fn runs(table: &[u8]) -> impl Iterator<Item = (u32, u32)> {
    let count = be32(table, 4).unwrap_or(0) as usize;
    (0..count).map_while(move |i| Some((be32(table, 8 + i * 8)?, be32(table, 12 + i * 8)?)))
}

fn samples(stbl: &[u8]) -> Option<Vec<Stored>> {
    let stsz = child(stbl, b"stsz")?;
    let (same, count) = (be32(stsz, 4)?, be32(stsz, 8)? as usize);
    if count > MAX_SAMPLES {
        return None;
    }
    let size = |i: usize| {
        if same > 0 {
            Some(same)
        } else {
            be32(stsz, 12 + i * 4)
        }
        .filter(|size| *size <= MAX_SAMPLE)
    };

    let mut list: Vec<Stored> = Vec::new();
    // Which chunk of the file each frame is in, and so where.
    let (chunks, wide) = match child(stbl, b"stco") {
        Some(table) => (table, false),
        None => (child(stbl, b"co64")?, true),
    };
    let chunk_count = be32(chunks, 4)? as usize;
    let stsc = child(stbl, b"stsc")?;
    let groups = be32(stsc, 4)? as usize;
    'groups: for group in 0..groups {
        let at = 8 + group * 12;
        let first = (be32(stsc, at)? as usize).checked_sub(1)?;
        let per_chunk = be32(stsc, at + 4)?;
        let end = if group + 1 < groups {
            (be32(stsc, at + 12)? as usize).checked_sub(1)?
        } else {
            chunk_count
        };
        for chunk in first..end.min(chunk_count) {
            let mut offset = if wide {
                be64(chunks, 8 + chunk * 8)?
            } else {
                u64::from(be32(chunks, 8 + chunk * 4)?)
            };
            for _ in 0..per_chunk {
                if list.len() == count {
                    break 'groups;
                }
                let size = size(list.len())?;
                list.push(Stored {
                    offset,
                    size,
                    sync: true,
                    time: 0,
                });
                offset = offset.checked_add(u64::from(size))?;
            }
        }
    }

    let mut clock = 0i64;
    let mut each = list.iter_mut();
    'times: for (count, delta) in runs(child(stbl, b"stts")?) {
        for _ in 0..count {
            let Some(sample) = each.next() else {
                break 'times;
            };
            sample.time = clock;
            clock += i64::from(delta);
        }
    }
    if let Some(ctts) = child(stbl, b"ctts") {
        let mut each = list.iter_mut();
        'offsets: for (count, offset) in runs(ctts) {
            for _ in 0..count {
                let Some(sample) = each.next() else {
                    break 'offsets;
                };
                sample.time += i64::from(offset as i32);
            }
        }
    }
    if let Some(stss) = child(stbl, b"stss") {
        list.iter_mut().for_each(|s| s.sync = false);
        for i in 0..be32(stss, 4)? as usize {
            let Some(number) = be32(stss, 8 + i * 4) else {
                break;
            };
            if let Some(sample) = (number as usize)
                .checked_sub(1)
                .and_then(|n| list.get_mut(n))
            {
                sample.sync = true;
            }
        }
    }
    Some(list)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const CLIP: &[u8] = include_bytes!("testdata/clip.mp4");

    #[test]
    fn reads_the_index() {
        let picture = read(&mut Cursor::new(CLIP)).unwrap();
        assert_eq!(picture.codec, Codec::H264);
        assert_eq!((picture.width, picture.height), (160, 90));
        // Four seconds at ten frames a second, a frame to start from every second.
        assert_eq!(picture.samples.len(), 40);
        let mut times: Vec<f64> = (0..40).map(|i| picture.samples.time(i)).collect();
        times.sort_by(f64::total_cmp);
        assert!(times[0].abs() < 0.001, "{}", times[0]);
        assert!((times[39] - 3.9).abs() < 0.001, "{}", times[39]);
        let start = picture.samples.start_for(2.5);
        assert!((picture.samples.time(start) - 2.0).abs() < 0.001);
        assert_eq!(picture.samples.start_for(-1.0), 0);
    }

    #[test]
    fn broken_files_are_refused_not_trusted() {
        for cut in (0..CLIP.len()).step_by(37) {
            let _ = read(&mut Cursor::new(&CLIP[..cut]));
        }
        let moov = CLIP.windows(4).position(|w| w == b"moov").unwrap();
        for i in moov..CLIP.len().min(moov + 3000) {
            let mut bad = CLIP.to_vec();
            bad[i] = 0xff;
            let _ = read(&mut Cursor::new(bad));
        }
    }
}
