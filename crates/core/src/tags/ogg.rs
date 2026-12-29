//! Ogg files with Vorbis or Opus inside.
use super::vorbis::Comments;
use super::{Raw, Result, Source};

pub(super) struct Page {
    flags: u8,
    position: i64,
    pub serial: u32,
    pub sequence: u32,
    /// Place and length of each packet or part of one.
    pub packets: Vec<(u64, usize)>,
    /// The last packet ends on this page.
    pub complete: bool,
    pub end: u64,
}

impl Page {
    fn continued(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn first(&self) -> bool {
        self.flags & 2 != 0
    }

    fn last(&self) -> bool {
        self.flags & 4 != 0
    }
}

pub(super) fn page(src: &mut Source, pos: u64) -> Result<Page> {
    let h = src.exact(pos, 27)?;
    if &h[..4] != b"OggS" || h[4] != 0 {
        return Err("not an Ogg page".into());
    }
    let le = |at: usize| u32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
    let position = (u64::from(le(6)) | u64::from(le(10)) << 32) as i64;
    let (flags, serial, sequence, segments) = (h[5], le(14), le(18), usize::from(h[26]));
    let lacing = src.exact(pos + 27, segments)?;
    let (mut at, mut size, mut packets) = (pos + 27 + segments as u64, 0, Vec::new());
    for l in lacing {
        size += usize::from(*l);
        if *l < 255 {
            packets.push((at, size));
            at += size as u64;
            size = 0;
        }
    }
    let complete = size == 0;
    if !complete {
        packets.push((at, size));
        at += size as u64;
    }
    if at > src.len {
        return Err("the file ends too early".into());
    }
    Ok(Page { flags, position, serial, sequence, packets, complete, end: at })
}

/// The first page whose first packet starts like this.
pub(super) fn starting_with(src: &mut Source, mut pos: u64, what: &[u8], serial: Option<u32>) -> Result<Page> {
    loop {
        let p = page(src, pos)?;
        let (at, n) = *p.packets.first().ok_or("an empty Ogg page")?;
        if serial.is_none_or(|s| s == p.serial) && src.read(at, n.min(what.len()))? == what {
            return Ok(p);
        }
        pos = p.end;
    }
}

/// The whole first packet, which may go on over the following pages.
fn whole_packet(src: &mut Source, first: Page) -> Result<Vec<u8>> {
    let (at, n) = first.packets[0];
    let mut data = src.exact(at, n)?.to_vec();
    let (mut done, mut pos, mut sequence) = (first.complete || first.packets.len() > 1, first.end, first.sequence);
    while !done {
        let p = page(src, pos)?;
        pos = p.end;
        if p.serial != first.serial {
            continue;
        }
        sequence = sequence.wrapping_add(1);
        if p.sequence != sequence {
            return Err("an Ogg page is missing".into());
        }
        if !p.continued() {
            break;
        }
        if let Some((at, n)) = p.packets.first() {
            data.extend(src.exact(*at, *n)?);
        }
        done = p.complete || p.packets.len() > 1;
    }
    Ok(data)
}

/// Samples up to the last page of the stream.
fn last_position(src: &mut Source, serial: u32) -> Result<i64> {
    let start = src.len.saturating_sub(65536);
    let tail = src.read(start, 65536)?;
    let at = tail.windows(4).rposition(|w| w == b"OggS").ok_or("no end of the Ogg stream")?;
    let mut best = None;
    if let Ok(p) = page(src, start + at as u64)
        && p.serial == serial
        && p.position != -1
    {
        if p.last() {
            return Ok(p.position);
        }
        best = Some(p.position);
    }
    // several streams in one file, or no end mark: go through all pages
    let mut pos = 0;
    while let Ok(p) = page(src, pos) {
        pos = p.end;
        if p.serial == serial {
            if p.position != -1 {
                best = Some(p.position);
            }
            if p.last() {
                break;
            }
        }
    }
    Ok(best.ok_or("no end of the Ogg stream")?)
}

/// FLAC inside Ogg: the first packet holds the stream header, the second the comments.
pub fn read_flac(src: &mut Source) -> Result<Raw> {
    let head = starting_with(src, 0, b"\x7fFLAC", None)?;
    let (at, n) = head.packets[0];
    let h = src.exact(at, n)?.to_vec();
    if h.len() < 35 || h[5..7] != [1, 0] || &h[9..13] != b"fLaC" {
        return Err("unknown version of Ogg FLAC".into());
    }
    let info = &h[17..];
    let rate = super::be32(&[0, info[10], info[11], info[12]]) >> 4;
    if rate == 0 {
        return Err("wrong FLAC header".into());
    }
    let mut samples = (super::be64(&info[10..18]) & 0xf_ffff_ffff) as i64;
    let packet = next_packet(src, &head)?;
    let (comments, _) = Comments::parse(packet.get(4..).ok_or("damaged Vorbis comments")?, false)?;
    if samples == 0 {
        samples = last_position(src, head.serial)?;
    }
    Ok(comments.into_raw(samples as f64 / f64::from(rate), vec![]))
}

pub fn read_speex(src: &mut Source) -> Result<Raw> {
    let head = starting_with(src, 0, b"Speex   ", None)?;
    let (at, n) = head.packets[0];
    let h = src.exact(at, n)?.to_vec();
    let rate = h.get(36..40).map_or(0, |r| u32::from_le_bytes([r[0], r[1], r[2], r[3]]));
    if !head.first() || rate == 0 {
        return Err("damaged Speex header".into());
    }
    let (comments, _) = Comments::parse(&next_packet(src, &head)?, false)?;
    Ok(comments.into_raw(last_position(src, head.serial)? as f64 / f64::from(rate), vec![]))
}

/// The packet that starts on the page after `head` in the same stream.
fn next_packet(src: &mut Source, head: &Page) -> Result<Vec<u8>> {
    let mut pos = head.end;
    let next = loop {
        let p = page(src, pos)?;
        if p.serial == head.serial {
            break p;
        }
        pos = p.end;
    };
    if next.packets.is_empty() {
        return Err("an empty Ogg page".into());
    }
    whole_packet(src, next)
}

pub fn read(src: &mut Source, opus: bool) -> Result<Raw> {
    let head = starting_with(src, 0, if opus { b"OpusHead" } else { b"\x01vorbis" }, None)?;
    if !head.first() {
        return Err("the Ogg stream doesn't start with its header".into());
    }
    let (serial, (at, n)) = (head.serial, head.packets[0]);
    let h = src.exact(at, n)?.to_vec();
    if opus {
        if h.len() < 19 || h[8] >> 4 != 0 {
            return Err("unknown version of Opus".into());
        }
        let tags = starting_with(src, head.end, b"OpusTags", Some(serial))?;
        let (comments, _) = Comments::parse(&whole_packet(src, tags)?[8..], false)?;
        let skip = i64::from(u16::from_le_bytes([h[10], h[11]]));
        let duration = (last_position(src, serial)? - skip) as f64 / 48000.0;
        return Ok(comments.into_raw(duration, vec![]));
    }
    if h.len() < 28 {
        return Err("damaged Vorbis header".into());
    }
    let rate = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
    if rate == 0 {
        return Err("damaged Vorbis header".into());
    }
    let packet = next_packet(src, &head)?;
    let (comments, _) = Comments::parse(packet.get(7..).ok_or("damaged Vorbis comments")?, true)?;
    Ok(comments.into_raw(last_position(src, serial)? as f64 / f64::from(rate), vec![]))
}
