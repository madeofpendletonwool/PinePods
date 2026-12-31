//! Pulling the sound out of MPEG transport stream pieces: the bytes of the first AAC
//! or MP3 track, joined up as if they'd never been cut into packets.

const PACKET: usize = 188;
const SYNC: u8 = 0x47;

/// Two sync bytes a packet apart, or one in a lone packet.
pub fn is_ts(data: &[u8]) -> bool {
    data.first() == Some(&SYNC) && data.get(PACKET).is_none_or(|b| *b == SYNC)
}

/// `data` without the ID3 tag HLS puts in front of bare audio.
pub fn after_id3(data: &[u8]) -> &[u8] {
    let Some(header) = data.get(..10).filter(|h| h.starts_with(b"ID3")) else {
        return data;
    };
    let size = header[6..10]
        .iter()
        .fold(0usize, |n, b| (n << 7) | usize::from(b & 0x7f));
    data.get(10 + size..).unwrap_or(&[])
}

/// Which packets carry the sound; kept from piece to piece.
#[derive(Default)]
pub struct TsAudio {
    program: Option<u16>,
    audio: Option<u16>,
}

impl TsAudio {
    /// Appends the sound in `data` to `out`.
    pub fn read(&mut self, data: &[u8], out: &mut Vec<u8>) {
        for packet in data.as_chunks::<PACKET>().0 {
            if packet[0] != SYNC {
                continue;
            }
            let start = packet[1] & 0x40 != 0;
            let pid = u16::from(packet[1] & 0x1f) << 8 | u16::from(packet[2]);
            let mut at = 4;
            if packet[3] & 0x20 != 0 {
                at += 1 + usize::from(packet[4]);
            }
            if packet[3] & 0x10 == 0 || at >= PACKET {
                continue;
            }
            let payload = &packet[at..];
            if pid == 0 && start {
                self.program = table(payload).and_then(program_map).or(self.program);
            } else if Some(pid) == self.program && start {
                self.audio = table(payload).and_then(audio_track).or(self.audio);
            } else if Some(pid) == self.audio {
                let body = if start { after_pes(payload) } else { payload };
                out.extend_from_slice(body);
            }
        }
    }
}

/// A table's bytes, from its id to before its checksum.
fn table(payload: &[u8]) -> Option<&[u8]> {
    let table = payload.get(1 + usize::from(*payload.first()?)..)?;
    let length = usize::from(table.get(1)? & 0x0f) << 8 | usize::from(*table.get(2)?);
    table.get(..(3 + length).min(table.len()).checked_sub(4)?)
}

/// The first programme's map, from the list of programmes.
fn program_map(table: &[u8]) -> Option<u16> {
    table
        .get(8..)?
        .as_chunks::<4>()
        .0
        .iter()
        .find(|p| p[0] != 0 || p[1] != 0)
        .map(|p| u16::from(p[2] & 0x1f) << 8 | u16::from(p[3]))
}

/// The first AAC or MP3 track of a programme.
fn audio_track(table: &[u8]) -> Option<u16> {
    let info = usize::from(table.get(10)? & 0x0f) << 8 | usize::from(*table.get(11)?);
    let mut at = 12 + info;
    while let Some(entry) = table.get(at..at + 5) {
        // MPEG-1 and MPEG-2 audio, and AAC in ADTS.
        if matches!(entry[0], 0x03 | 0x04 | 0x0f) {
            return Some(u16::from(entry[1] & 0x1f) << 8 | u16::from(entry[2]));
        }
        at += 5 + (usize::from(entry[3] & 0x0f) << 8 | usize::from(entry[4]));
    }
    None
}

/// What follows the header of a packet of sound.
fn after_pes(payload: &[u8]) -> &[u8] {
    if !payload.starts_with(&[0, 0, 1]) || payload.len() < 9 {
        return payload;
    }
    payload.get(9 + usize::from(payload[8])..).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pid: u16, start: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![
            SYNC,
            (pid >> 8) as u8 | if start { 0x40 } else { 0 },
            pid as u8,
        ];
        let room = PACKET - 4;
        assert!(payload.len() <= room);
        if payload.len() == room {
            p.push(0x10);
        } else {
            // Fill the rest with an adaptation field.
            let fill = room - payload.len() - 1;
            p.extend([0x30, fill as u8]);
            if fill > 0 {
                p.push(0);
                p.extend(std::iter::repeat_n(0xff, fill - 1));
            }
        }
        p.extend_from_slice(payload);
        assert_eq!(p.len(), PACKET);
        p
    }

    fn piece() -> Vec<u8> {
        let pat = [
            0, 0x00, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe1, 0x00, 1, 2, 3, 4,
        ];
        // A picture on 0x101, sound on 0x102.
        let pmt = [
            0, 0x02, 0xb0, 23, 0, 1, 0xc1, 0, 0, 0xe1, 0x01, 0xf0, 0, 0x1b, 0xe1, 0x01, 0xf0, 0,
            0x0f, 0xe1, 0x02, 0xf0, 0, 1, 2, 3, 4,
        ];
        let mut data = packet(0, true, &pat);
        data.extend(packet(0x100, true, &pmt));
        data.extend(packet(
            0x101,
            true,
            &[0, 0, 1, 0xe0, 0, 0, 0x80, 0, 0, 9, 9],
        ));
        data.extend(packet(
            0x102,
            true,
            &[
                0, 0, 1, 0xc0, 0, 0, 0x80, 0x80, 5, 1, 1, 1, 1, 1, b'a', b'b',
            ],
        ));
        data.extend(packet(0x102, false, b"cd"));
        data
    }

    #[test]
    fn joins_the_sound_across_packets_and_pieces() {
        let piece = piece();
        assert!(is_ts(&piece));
        let mut ts = TsAudio::default();
        let mut out = Vec::new();
        ts.read(&piece, &mut out);
        ts.read(&packet(0x102, false, b"ef"), &mut out);
        assert_eq!(out, b"abcdef");
    }

    #[test]
    fn broken_pieces_are_harmless() {
        let piece = piece();
        for cut in [0, 1, 100, 189, 300, 400, 600] {
            let mut out = Vec::new();
            TsAudio::default().read(&piece[..cut], &mut out);
        }
        for i in 0..piece.len() {
            let mut bad = piece.clone();
            bad[i] = 0xff;
            TsAudio::default().read(&bad, &mut Vec::new());
        }
    }

    #[test]
    fn drops_the_id3_tag() {
        assert_eq!(after_id3(b"ID3\x04\0\0\0\0\0\x02xxabc"), b"abc");
        assert_eq!(after_id3(b"abc"), b"abc");
        assert_eq!(after_id3(b"ID3\x04\0\0\x7f\x7f\x7f\x7fxx"), b"");
    }
}
