//! ID3 tags: versions 2.2, 2.3 and 2.4, with version 1 for what they leave open.
use super::write::RawFrame;
use super::{Cover, Result, Source, Tags, be32, clean, front_cover, set};
use std::io::Read;

/// Names of all frames of versions 2.3 and 2.4. Which names are known decides how sizes are read.
const FRAMES: &str = "CHAP CTOC TALB TBPM TCOM TCON TCOP TCMP TDAT TDEN TDES TKWD TCAT MVNM MVIN GRP1 TDOR TDLY TDRC \
    TDRL TDTG TENC TEXT TFLT TGID TIME TIT1 TIT2 TIT3 TKEY TLAN TLEN TMED TMOO TOAL TOFN TOLY TOPE TORY TOWN TPE1 TPE2 \
    TPE3 TPE4 TPOS TPRO TPUB TRCK TRDA TRSN TRSO TSIZ TSO2 TSOA TSOC TSOP TSOT TSRC TSSE TSST TYER TXXX WCOM WCOP WFED \
    WOAF WOAR WOAS WORS WPAY WPUB WXXX TIPL TMCL IPLS MCDI ETCO MLLT SYTC USLT SYLT COMM RVA2 EQU2 RVAD RVRB APIC PCNT \
    PCST POPM GEOB RBUF AENC LINK POSS UFID USER OWNE COMR ENCR GRID PRIV SIGN SEEK ASPI";

/// Frames of version 2.2 that matter here, and what they are called later.
const OLD: [(&str, &str); 14] = [
    ("TT2", "TIT2"),
    ("TAL", "TALB"),
    ("TP1", "TPE1"),
    ("TP2", "TPE2"),
    ("TCM", "TCOM"),
    ("TCO", "TCON"),
    ("TRK", "TRCK"),
    ("TYE", "TYER"),
    ("TDA", "TDAT"),
    ("TIM", "TIME"),
    ("TXX", "TXXX"),
    ("MVN", "MVNM"),
    ("MVI", "MVIN"),
    ("PIC", "APIC"),
];

fn known(name: &str) -> bool {
    name.len() == 4 && FRAMES.split(' ').any(|f| f == name)
}

#[derive(Debug, Clone)]
enum Frame {
    Text(Vec<String>),
    /// Description and values of a TXXX frame.
    User(String, Vec<String>),
    Picture {
        kind: u32,
        mime: String,
        data: Vec<u8>,
    },
    Chapter {
        id: String,
        start_ms: u32,
        title: Option<String>,
    },
}

#[derive(Debug, Default)]
pub struct Id3 {
    /// Key and frame, in the order of the file. Text with the same key is one frame.
    frames: Vec<(String, Frame)>,
}

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub version: u8,
    pub unsynch: bool,
}

fn synchsafe(b: &[u8]) -> usize {
    b.iter().take(4).fold(0, |n, x| n << 7 | usize::from(x & 0x7f))
}

/// Undo the protection against false sync signals. None if the data was never protected.
fn undo_unsynch(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xff {
            match data.get(i + 1) {
                None => return None,
                Some(0) => i += 1,
                Some(b) if *b >= 0xe0 => return None,
                Some(_) => {}
            }
        }
        i += 1;
    }
    Some(out)
}

/// The text up to the first zero, and what follows. None if it isn't valid.
fn terminated(data: &[u8], encoding: u8) -> Option<(String, Vec<u8>)> {
    if encoding == 0 || encoding == 3 {
        let end = data.iter().position(|b| *b == 0);
        let (text, rest) = (&data[..end.unwrap_or(data.len())], end.map_or(&[][..], |e| &data[e + 1..]));
        let text = if encoding == 0 {
            text.iter().map(|b| char::from(*b)).collect()
        } else {
            String::from_utf8(text.to_vec()).ok()?
        };
        return Some((text, rest.to_vec()));
    }
    let utf16 = |data: &[u8], marked: bool| -> Option<(String, Vec<u8>)> {
        let (big, start) = match (marked, data) {
            (false, _) => (true, 0),
            (true, [0xfe, 0xff, ..]) => (true, 2),
            (true, [0xff, 0xfe, ..]) => (false, 2),
            _ => return None,
        };
        let (mut units, mut at) = (Vec::new(), start);
        while at < data.len() {
            let pair = [data[at], *data.get(at + 1)?];
            at += 2;
            match if big { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) } {
                0 => break,
                u => units.push(u),
            }
        }
        Some((String::from_utf16(&units).ok()?, data[at..].to_vec()))
    };
    let with_zero = [data, &[0]].concat();
    if encoding == 2 {
        return utf16(data, false).or_else(|| utf16(&with_zero, false));
    }
    let mark = |d: &[u8]| [&[0xff, 0xfe], d].concat();
    utf16(data, true)
        .or_else(|| utf16(&with_zero, true))
        .or_else(|| utf16(&mark(data), true))
        .or_else(|| utf16(&mark(&with_zero), true))
}

/// The next text of a frame. In old versions zeros at the end are filling, not empty texts.
fn next_text(h: Header, data: &[u8], encoding: u8) -> Option<(String, Vec<u8>)> {
    let (text, rest) = terminated(data, encoding)?;
    let filling = h.version < 4 && rest.iter().all(|b| *b == 0);
    Some((text, if filling { Vec::new() } else { rest }))
}

fn texts(h: Header, mut data: Vec<u8>, encoding: u8) -> Option<Vec<String>> {
    let mut out = Vec::new();
    if data.is_empty() {
        return None;
    }
    while !data.is_empty() {
        let (text, rest) = next_text(h, &data, encoding)?;
        out.push(text);
        data = rest;
    }
    Some(out)
}

fn latin1(data: &[u8]) -> (String, &[u8]) {
    let end = data.iter().position(|b| *b == 0);
    let text = data[..end.unwrap_or(data.len())].iter().map(|b| char::from(*b)).collect();
    (text, end.map_or(&[], |e| &data[e + 1..]))
}

fn parse(h: Header, name: &str, data: &[u8]) -> Option<(String, Frame)> {
    if name == "CHAP" {
        let (id, rest) = latin1(data);
        if rest.len() <= 12 {
            return None;
        }
        let sub = Id3::parse(h, rest.get(16..).unwrap_or(&[]).to_vec());
        let title = sub.texts("TIT2").and_then(|t| t.first().cloned());
        return Some((format!("CHAP:{id}"), Frame::Chapter { id, start_ms: be32(rest), title }));
    }
    let wanted = matches!(
        name,
        "TIT2"
            | "TALB"
            | "TPE1"
            | "TPE2"
            | "TCOM"
            | "TCON"
            | "TRCK"
            | "TYER"
            | "TDAT"
            | "TIME"
            | "TDRC"
            | "MVNM"
            | "MVIN"
    );
    if !wanted && name != "TXXX" && name != "APIC" {
        return None;
    }
    let (&encoding, rest) = data.split_first()?;
    if encoding > 3 {
        return None;
    }
    if name == "APIC" {
        let (mime, rest) = if h.version == 2 {
            let (m, rest) = rest.split_at_checked(3)?;
            (String::from_utf8(m.to_vec()).ok()?, rest)
        } else {
            if rest.is_empty() {
                return None;
            }
            latin1(rest)
        };
        let mime = match mime.as_str() {
            "PNG" => "image/png".into(),
            "JPG" => "image/jpeg".into(),
            _ => mime,
        };
        let (kind, rest) = rest.split_first()?;
        if rest.is_empty() {
            return None;
        }
        let (desc, data) = next_text(h, rest, encoding)?;
        return Some((format!("APIC:{desc}"), Frame::Picture { kind: u32::from(*kind), mime, data }));
    }
    if name == "TXXX" {
        if rest.is_empty() {
            return None;
        }
        let (desc, rest) = next_text(h, rest, encoding)?;
        return Some((format!("TXXX:{desc}"), Frame::User(desc, texts(h, rest, encoding)?)));
    }
    Some((name.into(), Frame::Text(texts(h, rest.to_vec(), encoding)?)))
}

/// Take a frame out of its compression and protection. None if that isn't possible.
fn unpack(h: Header, flags: u16, data: &[u8]) -> Option<Vec<u8>> {
    let inflate = |d: &[u8]| {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(d).read_to_end(&mut out).ok().map(|_| out)
    };
    let mut data = data.to_vec();
    if h.version >= 4 {
        let mut size = Vec::new();
        if flags & 0x9 != 0 {
            size = data.drain(..data.len().min(4)).collect();
        }
        if flags & 0x2 != 0 || h.unsynch {
            data = undo_unsynch(&data).unwrap_or(data);
        }
        if flags & 0x4 != 0 {
            return None; // encrypted
        }
        if flags & 0x8 != 0 {
            data = inflate(&data).or_else(|| inflate(&[size, data].concat()))?;
        }
    } else if h.version == 3 {
        if flags & 0x40 != 0 || (flags & 0x80 != 0 && data.len() < 4) {
            return None;
        }
        if flags & 0x80 != 0 {
            data = inflate(&data[4..])?;
        }
    }
    Some(data)
}

/// iTunes used to write plain sizes into version 2.4 tags. True if that explains the data better.
fn plain_sizes(data: &[u8]) -> bool {
    let count = |plain: bool| {
        let (mut at, mut good) = (0usize, 0);
        while at + 10 < data.len() {
            let part = &data[at..at + 10];
            if part == [0; 10] {
                return (good, -(((data.len() - at) % 10) as i64));
            }
            let size = if plain { be32(&part[4..]) as usize } else { synchsafe(&part[4..8]) };
            at += 10 + size;
            good += usize::from(std::str::from_utf8(&part[..4]).is_ok_and(known));
        }
        (good, at as i64 - data.len() as i64)
    };
    let ((safe, safe_off), (plain, plain_off)) = (count(false), count(true));
    plain > safe || (plain == safe && safe_off >= 1 && plain_off <= 1)
}

/// The frames of a tag: name as in version 2.4, or empty if unknown, name in the file, flags and contents.
fn split(h: Header, mut data: Vec<u8>) -> Vec<(String, Vec<u8>, u16, Vec<u8>)> {
    let mut out = Vec::new();
    if h.version < 4 && h.unsynch {
        data = undo_unsynch(&data).unwrap_or(data);
    }
    let plain = h.version < 4 || plain_sizes(&data);
    let head = if h.version == 2 { 6 } else { 10 };
    let mut rest = &data[..];
    while rest.len() >= head {
        let id = &rest[..if h.version == 2 { 3 } else { 4 }];
        if id.iter().all(|b| *b == 0) {
            break;
        }
        let (size, flags) = match h.version {
            2 => (be32(&[0, rest[3], rest[4], rest[5]]) as usize, 0),
            _ if plain => (be32(&rest[4..8]) as usize, u16::from_be_bytes([rest[8], rest[9]])),
            _ => (synchsafe(&rest[4..8]), u16::from_be_bytes([rest[8], rest[9]])),
        };
        let end = (head + size).min(rest.len());
        let body = &rest[head..end];
        let name = std::str::from_utf8(id).ok().filter(|n| n.is_ascii());
        rest = &rest[end..];
        let Some(name) = name.filter(|_| size > 0) else { continue };
        // some programs write version 2.3 frames with the names of 2.2
        let short = if h.version == 2 { Some(name) } else { name.strip_suffix('\0') };
        let known = match short {
            Some(s) => OLD.iter().find(|(old, _)| *old == s).map_or("", |(_, new)| *new),
            None => name,
        };
        out.push((known.to_string(), id.to_vec(), flags, body.to_vec()));
    }
    out
}

impl Id3 {
    fn parse(h: Header, data: Vec<u8>) -> Self {
        let mut out = Self::default();
        for (name, _, flags, body) in split(h, data) {
            if let Some((key, frame)) = unpack(h, flags, &body).and_then(|b| parse(h, &name, &b)) {
                out.add(key, frame);
            }
        }
        out.dates();
        out
    }

    fn add(&mut self, key: String, frame: Frame) {
        let old = self.frames.iter().position(|(k, _)| *k == key);
        let Some(old) = old.map(|i| &mut self.frames[i].1) else {
            self.frames.push((key, frame));
            return;
        };
        match (old, frame) {
            (Frame::Text(old) | Frame::User(_, old), Frame::Text(new) | Frame::User(_, new)) => {
                for t in new {
                    if !old.contains(&t) {
                        old.push(t);
                    }
                }
            }
            // two pictures with the same description
            (Frame::Picture { .. }, new @ Frame::Picture { .. }) => self.frames.push((key, new)),
            (old, new) => *old = new,
        }
    }

    /// Year, day and time of the older versions become one date.
    fn dates(&mut self) {
        let mut pop = |name: &str| {
            let i = self.frames.iter().position(|(k, _)| k == name)?;
            match self.frames.remove(i).1 {
                Frame::Text(t) => Some(t),
                _ => None,
            }
        };
        let years = pop("TYER").unwrap_or_default();
        pop("TDAT");
        pop("TIME");
        // only the year is used
        let digits = |y: &str| y.len() >= 4 && y.as_bytes()[..4].iter().all(u8::is_ascii_digit);
        let good = |y: &&String| digits(y) && (y.len() == 4 || (y.len() == 10 && y.as_bytes()[4] == b'-'));
        let stamps: Vec<String> = years.iter().filter(good).cloned().collect();
        if !stamps.is_empty() && self.texts("TDRC").is_none() {
            self.add("TDRC".into(), Frame::Text(stamps));
        }
    }

    fn texts(&self, name: &str) -> Option<&Vec<String>> {
        self.frames.iter().find(|(k, _)| k == name).and_then(|(_, f)| match f {
            Frame::Text(t) => Some(t),
            _ => None,
        })
    }

    pub fn tags(&self) -> Tags {
        let first = |name: &str| self.texts(name).and_then(|t| t.first()).and_then(|t| clean(t));
        let user = |names: &[&str]| {
            let found = self.frames.iter().find_map(|(_, f)| match f {
                Frame::User(desc, t) if names.contains(&desc.to_uppercase().as_str()) && !t.is_empty() => Some(t),
                _ => None,
            });
            found.and_then(|t| clean(&t[0]))
        };
        let mut out = Tags::new();
        set(&mut out, "title", first("TIT2"));
        set(&mut out, "album", first("TALB"));
        set(&mut out, "artist", first("TPE1"));
        set(&mut out, "albumartist", first("TPE2"));
        set(&mut out, "composer", first("TCOM"));
        set(&mut out, "narrator", user(&["NARRATOR", "NARRATEDBY", "READER"]));
        set(&mut out, "series", user(&["SERIES"]).or_else(|| first("MVNM")));
        set(&mut out, "series_index", user(&["SERIES-PART", "SERIES_PART", "SERIESPART"]).or_else(|| first("MVIN")));
        set(&mut out, "year", first("TDRC").and_then(|d| year(&d)));
        out
    }

    pub fn chapters(&self) -> Vec<(f64, String)> {
        let mut found: Vec<(u32, &str, Option<&String>)> = Vec::new();
        for (_, f) in &self.frames {
            if let Frame::Chapter { id, start_ms, title } = f {
                found.push((*start_ms, id, title.as_ref()));
            }
        }
        found.sort_by_key(|c| c.0);
        let title = |i: usize, t: Option<&String>| {
            t.filter(|t| !t.is_empty()).cloned().unwrap_or(format!("Chapter {}", i + 1))
        };
        found.iter().enumerate().map(|(i, (ms, _, t))| (f64::from(*ms) / 1000.0, title(i, *t))).collect()
    }

    pub fn cover(&self) -> Option<Cover> {
        let pictures = self.frames.iter().filter_map(|(_, f)| match f {
            Frame::Picture { kind, mime, data } => Some((*kind, mime.clone(), data.clone())),
            _ => None,
        });
        front_cover(pictures.collect())
    }
}

/// The year of a time stamp, with at least four digits.
fn year(stamp: &str) -> Option<String> {
    let first = stamp.split(|c: char| "-T:/.".contains(c) || c.is_whitespace()).next()?;
    first.parse::<u64>().ok().map(|y| format!("{y:04}"))
}

fn version1(src: &mut Source, date: &'static str) -> Result<Vec<(&'static str, String)>> {
    let start = src.len.saturating_sub(131);
    let data = src.read(start, 131)?;
    let Some(at) = data.windows(3).position(|w| w == b"TAG") else { return Ok(vec![]) };
    if data.windows(8).position(|w| w == b"APETAGEX").is_some_and(|ape| at == ape + 3) {
        return Ok(vec![]);
    }
    let tag = &data[at..];
    if !(124..=128).contains(&tag.len()) {
        return Ok(vec![]);
    }
    let field = |from: usize, len: usize| -> String {
        let raw = &tag[from..from + len];
        let raw = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        raw.trim_ascii().iter().map(|b| char::from(*b)).collect()
    };
    let fields = [
        ("TIT2", field(3, 30)),
        ("TPE1", field(33, 30)),
        ("TALB", field(63, 30)),
        (date, field(93, tag.len() - 124)),
    ];
    Ok(fields.into_iter().filter(|(_, v)| !v.is_empty()).collect())
}

/// The version 2 tag with this header, without its own header and extended header.
fn contents(src: &mut Source, h: &[u8]) -> Result<(Header, Vec<u8>)> {
    let (version, mut flags) = (h[3], h[5]);
    if h[6..].iter().any(|b| b & 0x80 != 0) {
        return Err("the size of the ID3 tag is wrong".into());
    }
    if (version == 4 && flags & 0x0f != 0) || (version == 3 && flags & 0x1f != 0) {
        return Err("the ID3 tag has unknown flags".into());
    }
    let size = synchsafe(&h[6..]);
    let (mut at, mut left) = (10u64, size);
    if flags & 0x40 != 0 {
        let ext = src.exact(at, 4)?.to_vec();
        if std::str::from_utf8(&ext).is_ok_and(known) {
            flags ^= 0x40;
        } else {
            let n = if version == 4 {
                if ext.iter().any(|b| b & 0x80 != 0) {
                    return Err("the extended ID3 header is wrong".into());
                }
                synchsafe(&ext).checked_sub(4).ok_or("the extended ID3 header is too small")?
            } else {
                be32(&ext) as usize
            };
            src.exact(at + 4, n)?;
            at += 4 + n as u64;
            left = left.checked_sub(4 + n).ok_or("the extended ID3 header is too large")?;
        }
    }
    Ok((Header { version, unsynch: flags & 0x80 != 0 }, src.exact(at, left)?.to_vec()))
}

/// The tag, if there is one, and the size of its version 2 part at the start of the file.
pub fn read(src: &mut Source) -> Result<(Option<Id3>, u64)> {
    let h = src.read(0, 10)?.to_vec();
    if h.len() < 10 || !h.starts_with(b"ID3") || !(2..=4).contains(&h[3]) {
        let old = version1(src, "TDRC")?;
        if old.is_empty() {
            let unsupported = h.len() == 10 && h.starts_with(b"ID3");
            return if unsupported { Err(format!("ID3v2.{} isn't supported", h[3]).into()) } else { Ok((None, 0)) };
        }
        let mut tag = Id3::default();
        for (k, v) in old {
            tag.add(k.into(), Frame::Text(vec![v]));
        }
        return Ok((Some(tag), 0));
    }
    let (header, data) = contents(src, &h)?;
    let mut tag = Id3::parse(header, data);
    for (k, v) in version1(src, if header.version == 4 { "TDRC" } else { "TYER" })? {
        let there = tag.frames.iter().any(|(have, _)| have == k);
        if !there {
            tag.add(k.into(), Frame::Text(vec![v]));
        }
    }
    tag.dates();
    Ok((Some(tag), synchsafe(&h[6..]) as u64 + 10))
}

// ------------------------------------------------------------- for writing
/// Where the version 2 tag at the start ends.
pub(super) fn end(src: &mut Source) -> Result<u64> {
    let h = src.read(0, 10)?;
    if h.len() < 10 || !h.starts_with(b"ID3") {
        return Ok(0);
    }
    let footer = if h[3] == 4 && h[5] & 0x10 != 0 { 10 } else { 0 };
    Ok(synchsafe(&h[6..]) as u64 + 10 + footer)
}

/// The version 1 tag at the end.
pub(super) fn old_tag(src: &mut Source) -> Result<Option<Vec<u8>>> {
    let Some(at) = src.len.checked_sub(128) else { return Ok(None) };
    let ape = at >= 5 && src.read(at - 5, 8)? == b"APETAGEX";
    let d = src.read(at, 128)?;
    Ok((d.starts_with(b"TAG") && !ape).then(|| d.to_vec()))
}

/// All frames of the version 2 tag, for a new tag of the same version.
pub(super) fn raw_frames(src: &mut Source) -> Result<(Header, Vec<RawFrame>)> {
    let h = src.read(0, 10)?.to_vec();
    if h.len() < 10 || !h.starts_with(b"ID3") {
        return Ok((Header { version: 4, unsynch: false }, Vec::new()));
    }
    let (header, data) = contents(src, &h)?;
    let frames = split(header, data).into_iter().map(|(name, id, flags, body)| {
        let key = unpack(header, flags, &body).and_then(|b| parse(header, &name, &b)).map_or(name, |(key, _)| key);
        RawFrame { key, id, flags, body }
    });
    Ok((Header { unsynch: header.unsynch && header.version == 4, ..header }, frames.collect()))
}

pub(super) fn safe_size(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|s| (n >> s & 0x7f) as u8)
}

pub(super) fn head(h: Header, id: &[u8], flags: u16, size: usize) -> Result<Vec<u8>> {
    if size >= 1 << if h.version == 2 { 24 } else { 28 } {
        return Err("too much for one tag".into());
    }
    let plain = (size as u32).to_be_bytes();
    Ok(match h.version {
        2 => [id, &plain[1..]].concat(),
        3 => [id, &plain, &flags.to_be_bytes()].concat(),
        _ => [id, &safe_size(size), &flags.to_be_bytes()].concat(),
    })
}

/// Add a new frame. `name` is the one of version 2.4.
pub(super) fn put(out: &mut Vec<u8>, h: Header, name: &str, value: &[u8]) -> Result<()> {
    let name = match h.version {
        2 if name == "TDRC" => "TYE",
        2 => OLD.iter().find(|(_, new)| *new == name).map_or(name, |(old, _)| *old),
        _ => name,
    };
    if !h.unsynch {
        out.extend(head(h, name.as_bytes(), 0, value.len())?);
        out.extend(value);
        return Ok(());
    }
    // the whole tag says that its frames are protected
    let mut safe = Vec::with_capacity(value.len() + 16);
    for (i, b) in value.iter().enumerate() {
        safe.push(*b);
        if *b == 0xff && value.get(i + 1).is_none_or(|n| *n == 0 || *n >= 0xe0) {
            safe.push(0);
        }
    }
    out.extend(head(h, name.as_bytes(), 2, safe.len())?);
    out.extend(safe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(version: u8, frames: &[(&str, &[u8])]) -> Id3 {
        let mut data = Vec::new();
        for (name, body) in frames {
            data.extend(name.as_bytes());
            data.extend((body.len() as u32).to_be_bytes());
            data.extend([0, 0]);
            data.extend(*body);
        }
        Id3::parse(Header { version, unsynch: false }, data)
    }

    #[test]
    fn id3_chapters() {
        let chap = |id: &str, ms: u32, title: &str| {
            let mut sub =
                [b"TIT2".as_slice(), &(title.len() as u32 + 1).to_be_bytes(), &[0, 0, 3], title.as_bytes()].concat();
            if title.is_empty() {
                sub.clear();
            }
            [id.as_bytes(), &[0], &ms.to_be_bytes(), &[0; 12], &sub].concat()
        };
        let (a, b) = (chap("b", 90_500, "Two"), chap("a", 0, ""));
        let t = tag(3, &[("CHAP", &a), ("CHAP", &b)]);
        assert_eq!(t.chapters(), [(0.0, "Chapter 1".to_string()), (90.5, "Two".to_string())]);
    }

    #[test]
    fn encodings_and_missing_marks() {
        let t = tag(
            3,
            &[
                ("TIT2", b"\x01\xff\xfeA\0\xe4\0"),
                ("TALB", b"\x01B\0C\0"),
                ("TPE1", b"\x00J\xf6rg\0\0\0"),
                ("TYER", b"\x002019"),
                ("TXXX", b"\x03Narrator\0Sam"),
            ],
        );
        let tags = t.tags();
        assert_eq!((tags["title"].as_str(), tags["album"].as_str(), tags["artist"].as_str()), ("Aä", "BC", "Jörg"));
        assert_eq!((tags["year"].as_str(), tags["narrator"].as_str()), ("2019", "Sam"));
    }
}
