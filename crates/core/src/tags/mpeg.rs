//! MP3: the length from the Xing/Info, LAME or VBRI header, or guessed from the first frame.
use super::{Raw, Result, Source, be32, id3};

struct Frame {
    offset: u64,
    length: u64,
    bitrate: f64,
    seconds: Option<f64>,
    /// Without a Xing or VBRI header it may be a chance find.
    sketchy: bool,
}

const V1: [[u32; 15]; 3] = [
    [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
];
const V2: [[u32; 15]; 2] = [
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];

fn frame(src: &mut Source, offset: u64) -> std::io::Result<Option<Frame>> {
    let h = src.read(offset, 4)?;
    if h.len() < 4 || h[0] != 0xff || h[1] & 0xe0 != 0xe0 {
        return Ok(None);
    }
    let (version, layer) = (h[1] >> 3 & 3, h[1] >> 1 & 3);
    let (bitrate, rate, padding) = (h[2] >> 4, h[2] >> 2 & 3, u32::from(h[2] >> 1 & 1));
    let mono = h[3] >> 6 == 3;
    if version == 1 || layer == 0 || rate == 3 || bitrate == 15 || bitrate == 0 {
        return Ok(None);
    }
    let layer = 4 - layer; // 1, 2 or 3
    let table = if version == 3 { V1[layer as usize - 1] } else { V2[usize::from(layer > 1)] };
    let bitrate = table[bitrate as usize] * 1000;
    let rates = match version {
        3 => [44100, 48000, 32000],
        2 => [22050, 24000, 16000],
        _ => [11025, 12000, 8000],
    };
    let rate: u32 = rates[rate as usize];
    let (samples, slot) = match (layer, version) {
        (1, _) => (384, 4),
        (3, 0 | 2) => (576, 1),
        _ => (1152, 1),
    };
    let length = u64::from((samples / 8 * bitrate / rate + padding) * slot);
    let mut f = Frame { offset, length, bitrate: f64::from(bitrate), seconds: None, sketchy: true };
    if layer == 3 {
        let xing = match (version == 3, mono) {
            (true, false) => 36,
            (true, true) | (false, false) => 21,
            (false, true) => 13,
        };
        vbr_header(src, &mut f, xing, samples, rate)?;
    }
    Ok(Some(f))
}

fn vbr_header(src: &mut Source, f: &mut Frame, xing: u64, samples: u32, rate: u32) -> std::io::Result<()> {
    if let Some(x) = xing_header(src, f.offset + xing)? {
        f.sketchy = false;
        if let Some(frames) = x.frames {
            let total = u64::from(samples) * u64::from(frames);
            if let Some(bytes) = x.bytes
                && total > 0
            {
                let audio = u64::from(bytes).saturating_sub(f.length);
                f.bitrate = ((audio * 8 * u64::from(rate)) as f64 / total as f64).round_ties_even();
            }
            // older versions of LAME wrote nonsense for short files
            f.seconds = Some(total.saturating_sub(x.trimmed) as f64 / f64::from(rate));
        }
        return Ok(());
    }
    let v = src.read(f.offset + 36, 26)?;
    if v.len() == 26 && v.starts_with(b"VBRI") && v[4..6] == [0, 1] {
        let frames = be32(&v[14..18]);
        let entries = usize::from(u16::from_be_bytes([v[18], v[19]]));
        let entry = usize::from(u16::from_be_bytes([v[22], v[23]]));
        let size = entries * entry;
        if (entry == 2 || entry == 4) && src.read(f.offset + 62, size)?.len() == size {
            f.sketchy = false;
            f.seconds = Some((u64::from(samples) * u64::from(frames)) as f64 / f64::from(rate));
        }
    }
    Ok(())
}

struct Xing {
    frames: Option<u32>,
    bytes: Option<u32>,
    /// Samples added by the encoder at both ends.
    trimmed: u64,
}

fn xing_header(src: &mut Source, at: u64) -> std::io::Result<Option<Xing>> {
    let h = src.read(at, 8)?;
    if h.len() < 8 || !(h.starts_with(b"Xing") || h.starts_with(b"Info")) {
        return Ok(None);
    }
    let flags = be32(&h[4..]);
    let mut pos = at + 8;
    let mut out = Xing { frames: None, bytes: None, trimmed: 0 };
    for (bit, size) in [(1, 4), (2, 4), (4, 100), (8, 4)] {
        if flags & bit == 0 {
            continue;
        }
        let d = src.read(pos, size)?;
        if d.len() < size {
            return Ok(None);
        }
        match bit {
            1 => out.frames = Some(be32(d)),
            2 => out.bytes = Some(be32(d)),
            _ => {}
        }
        pos += size as u64;
    }
    out.trimmed = lame_trim(src, pos)?.unwrap_or(0);
    Ok(Some(out))
}

/// Encoder delay plus padding from LAME's extension of the header.
fn lame_trim(src: &mut Source, at: u64) -> std::io::Result<Option<u64>> {
    let d = src.read(at, 20)?.to_vec();
    if d.len() < 20 || !(d.starts_with(b"LAME") || d.starts_with(b"L3.99")) {
        return Ok(None);
    }
    let skip = d.iter().take_while(|c| b"EMAL".contains(c)).count();
    let Some(major) = d.get(skip).filter(|c| c.is_ascii_digit()).map(|c| u32::from(c - b'0')) else {
        return Ok(None);
    };
    let mut rest = &d[skip + 1..];
    while let [b'.', tail @ ..] = rest {
        rest = tail;
    }
    let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let Some(minor) = std::str::from_utf8(&rest[..n]).ok().and_then(|s| s.parse::<u32>().ok()) else {
        return Ok(None);
    };
    let rest = &rest[n..];
    // the extended header came in the 3.90 cycle; "LAME3.90 (alpha)" doesn't have it yet
    let old =
        (major, minor) < (3, 90) || ((major, minor) == (3, 90) && rest.len() >= 11 && rest[rest.len() - 11] == b'(');
    if old || rest.len() < 11 {
        return Ok(None);
    }
    let h = src.read(at + 9, 27)?;
    if h.len() < 27 || h[0] >> 4 != 0 {
        return Ok(None);
    }
    let (a, b, c) = (u64::from(h[12]), u64::from(h[13]), u64::from(h[14]));
    Ok(Some((a << 4 | b >> 4) + ((b & 15) << 8 | c)))
}

fn synchsafe(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, x| n << 7 | u64::from(x & 0x7f))
}

/// The length in seconds of the MPEG stream that starts at or after `start`.
fn seconds(src: &mut Source, start: u64) -> Result<f64> {
    // some programs write several ID3 tags, one after the other
    let mut pos = start;
    loop {
        let h = src.read(pos, 10)?;
        let size = if h.len() == 10 && h.starts_with(b"ID3") { synchsafe(&h[6..]) } else { 0 };
        if size == 0 {
            break;
        }
        pos += 10 + size;
    }
    const MAX_READ: usize = 1024 * 1024;
    let (mut read, mut size, mut last) = (0, 2, 0u8);
    let mut tries = 1500;
    let mut first: Option<Frame> = None;
    'search: while read < MAX_READ {
        let at = pos;
        let data = src.read(at, size.min(MAX_READ - read))?.to_vec();
        if data.is_empty() {
            break;
        }
        read += data.len();
        size *= 2;
        pos = at + data.len() as u64;
        let mut syncs = Vec::new();
        if last == 0xff && data[0] & 0xe0 == 0xe0 {
            syncs.push(at - 1);
        }
        last = data[data.len() - 1];
        let pairs = data.windows(2).enumerate().filter(|(_, w)| w[0] == 0xff && w[1] & 0xe0 == 0xe0);
        syncs.extend(pairs.map(|(i, _)| at + i as u64));
        for sync in syncs {
            tries -= 1;
            if tries <= 0 {
                break 'search;
            }
            let (mut found, mut next) = (Vec::new(), sync);
            while found.len() < 4 {
                let Some(f) = frame(src, next)? else { break };
                next = f.offset + f.length;
                let sure = !f.sketchy;
                found.push(f);
                if sure {
                    break;
                }
            }
            if found.last().is_some_and(|f| !f.sketchy) {
                first = found.pop();
                break 'search;
            }
            if found.len() >= 4 {
                first = found.into_iter().next();
                break 'search;
            }
            if found.len() >= 2 && first.is_none() {
                first = found.into_iter().next();
            }
        }
    }
    let f = first.ok_or("no MPEG audio found")?;
    Ok(f.seconds.unwrap_or_else(|| (8 * (src.len - f.offset)) as f64 / f.bitrate))
}

pub fn read(src: &mut Source) -> Result<Raw> {
    let (tag, size) = id3::read(src)?;
    let duration = seconds(src, size)?;
    Ok(match tag {
        Some(t) => Raw { duration, tags: t.tags(), chapters: t.chapters(), cover: t.cover() },
        None => Raw { duration, ..Raw::default() },
    })
}
