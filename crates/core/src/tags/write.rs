//! Writes details and covers into audio files.
//!
//! A new file is made beside the old one and takes its place only after its sound, length and chapters have proven to
//! be the same. So a full disk, a crash or a bug here can't damage a book. Everything this version doesn't know stays
//! in the tags as it was, byte for byte.
use super::id3::Header;
use super::mp4::{Atom, atoms, find};
use super::ogg::{Page, page, starting_with};
use super::vorbis::RawComments;
use super::{Cover, Format, Raw, Result, Source, be32, be64, detect, id3};
use base64::Engine;
use sha1::{Digest, Sha1};
use std::fs::File;
use std::io::{BufWriter, Write};

type Out = BufWriter<File>;

/// What to change in a file.
#[derive(Debug, Default)]
pub struct Change<'a> {
    /// Names as in `models::FIELDS`. Empty values are left as they are in the file.
    pub fields: &'a [(&'a str, String)],
    /// The book is this one file, so its title is the title of the track too.
    pub single: bool,
    pub cover: Option<&'a Cover>,
}

impl Change<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|(k, v)| *k == key && !v.is_empty()).map(|(_, v)| v.as_str())
    }
}

/// Change the file at this path.
pub fn write(path: &str, change: &Change) -> Result<()> {
    if crate::consts::PREVIEW {
        return Err("the preview doesn't change audio files".into());
    }
    let path = std::fs::canonicalize(path)?; // the file itself, not a link to it
    let name = path.to_str().ok_or("the file has an unreadable name")?;
    let mut src = Source::open(name)?;
    let head = src.read(0, 128)?.to_vec();
    let format = detect(name, &head).ok_or("this kind of file isn't supported")?;
    let before = parse(&mut src, format)?;
    let sound = fingerprint(&mut src, format)?;

    // hidden, without the ending of a book, and always the same one: what a crash left behind is used again
    let file = crate::scanner::hex(&Sha1::digest(path.file_name().unwrap_or_default().as_encoded_bytes()));
    let new = path.with_file_name(format!(".lectern-new-{}", &file[..16]));
    let done = (|| {
        let made = File::create(&new).map_err(|e| format!("no new file can be made in the folder: {e}"))?;
        made.set_permissions(std::fs::metadata(&path)?.permissions())?;
        let mut out = BufWriter::with_capacity(1 << 20, made);
        match format {
            Format::Mp3 => mp3(&mut src, &mut out, change)?,
            Format::Mp4 => mp4(&mut src, &mut out, change)?,
            Format::Flac => flac(&mut src, &mut out, change)?,
            Format::OggVorbis | Format::OggOpus | Format::OggFlac | Format::OggSpeex => {
                ogg(&mut src, &mut out, change, format)?
            }
            _ => return Err("this kind of file isn't supported".into()),
        }
        out.into_inner().map_err(|e| e.to_string())?.sync_all()?;
        let mut made = Source::open(new.to_str().ok_or("the file has an unreadable name")?)?;
        let after = parse(&mut made, format)?;
        check(&before, &after, change)?;
        if fingerprint(&mut made, format)? != sound {
            return Err("the sound would have changed".into());
        }
        std::fs::rename(&new, &path)?;
        if let Some(folder) = path.parent().and_then(|p| File::open(p).ok()) {
            let _ = folder.sync_all();
        }
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

fn parse(src: &mut Source, format: Format) -> Result<Raw> {
    super::read_as(src, format)
}

fn check(before: &Raw, after: &Raw, change: &Change) -> Result<()> {
    if before.duration != after.duration || before.chapters != after.chapters {
        return Err("length or chapters would have changed".into());
    }
    let cover = change.cover.map(|c| &c.0).or(before.cover.as_ref().map(|c| &c.0));
    if after.cover.as_ref().map(|c| &c.0) != cover {
        return Err("the cover wasn't written".into());
    }
    let tag = |key: &str| after.tags.get(key).map(String::as_str);
    for (field, key) in [("title", "album"), ("author", "artist"), ("narrator", "narrator"), ("series", "series")] {
        if let Some(v) = change.get(field)
            && tag(key) != Some(crate::text::strip(v))
        {
            return Err(format!("the {field} wasn't written").into());
        }
    }
    Ok(())
}

fn copy(src: &mut Source, mut from: u64, to: u64, out: &mut impl Write) -> Result<()> {
    while from < to {
        let part = src.read(from, (to - from).min(1 << 20) as usize)?;
        if part.is_empty() {
            return Err("the file ends too early".into());
        }
        out.write_all(part)?;
        from += part.len() as u64;
    }
    Ok(())
}

// ------------------------------------------------------------ the same sound
/// Describes everything that is played, found the way a player finds it.
fn fingerprint(src: &mut Source, format: Format) -> Result<Vec<u8>> {
    let mut hash = Sha1::new();
    match format {
        Format::Mp3 => {
            let (start, end) = (id3::end(src)?, src.len - id3::old_tag(src)?.map_or(0, |t| t.len() as u64));
            copy(src, start, end.max(start), &mut Hashing(&mut hash))?;
        }
        Format::Flac => {
            let (_, blocks, sound) = flac_blocks(src)?;
            blocks.iter().filter(|b| b.0 == 0).for_each(|b| hash.update(&b.1));
            copy(src, sound, src.len, &mut Hashing(&mut hash))?;
        }
        Format::Mp4 => {
            for (from, size) in samples(src)? {
                hash.update(size.to_be_bytes());
                copy(src, from.min(src.len), (from + size).min(src.len), &mut Hashing(&mut hash))?;
            }
        }
        _ => {
            let (packets, mut pos, serial) = ogg_headers(src, format)?;
            packets.iter().enumerate().filter(|(i, _)| *i != 1).for_each(|(_, p)| hash.update(p));
            let mut count = 0u32;
            while pos < src.len {
                let Ok(p) = page(src, pos) else { break };
                let mut data = src.exact(pos, (p.end - pos) as usize)?.to_vec();
                if p.serial == serial {
                    data[18..22].copy_from_slice(&count.to_be_bytes()); // numbers may change, but not their order
                    data[22..26].fill(0);
                    count += 1;
                }
                hash.update(&data);
                pos = p.end;
            }
            copy(src, pos, src.len, &mut Hashing(&mut hash))?;
        }
    }
    Ok(hash.finalize().to_vec())
}

struct Hashing<'a>(&'a mut Sha1);

impl Write for Hashing<'_> {
    fn write(&mut self, d: &[u8]) -> std::io::Result<usize> {
        self.0.update(d);
        Ok(d.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Place and size of all chunks of sound, pictures and texts of an MP4 file, from its tables.
fn samples(src: &mut Source) -> Result<Vec<(u64, u64)>> {
    let list = atoms(src)?;
    if list.iter().any(|a| &a.name == b"moof") {
        return Ok(list.iter().filter(|a| &a.name == b"mdat").map(|a| (a.at, a.size)).collect());
    }
    let moov = find(&list, &[b"moov"]).and_then(|a| a.children.as_deref()).ok_or("not an MP4 file")?;
    let mut out = Vec::new();
    for trak in moov.iter().filter(|a| &a.name == b"trak") {
        let stbl = find(trak.children.as_deref().unwrap_or(&[]), &[b"mdia", b"minf", b"stbl"]);
        let Some(stbl) = stbl.and_then(|a| a.children.as_deref()) else { continue };
        let mut table = |name: &[u8; 4]| match stbl.iter().find(|a| a.name == *name) {
            Some(a) => src.exact(a.at, a.size as usize).map(<[u8]>::to_vec),
            None => Ok(Vec::new()),
        };
        let (stsc, stsz, stco, co64) = (table(b"stsc")?, table(b"stsz")?, table(b"stco")?, table(b"co64")?);
        let mut chunks: Vec<u64> =
            stco.get(8..).unwrap_or(&[]).as_chunks::<4>().0.iter().map(|b| be32(b).into()).collect();
        chunks.extend(co64.get(8..).unwrap_or(&[]).as_chunks::<8>().0.iter().map(|b| be64(b)));
        let all = stsz.get(4..8).map_or(0, |b| u64::from(be32(b)));
        let mut sizes = stsz.get(12..).unwrap_or(&[]).as_chunks::<4>().0.iter().map(|b| u64::from(be32(b)));
        let runs: Vec<(u32, u32)> =
            stsc.get(8..).unwrap_or(&[]).as_chunks::<12>().0.iter().map(|b| (be32(b), be32(&b[4..]))).collect();
        let mut run = 0;
        for (i, at) in chunks.into_iter().enumerate() {
            while runs.get(run + 1).is_some_and(|r| r.0 as usize <= i + 1) {
                run += 1;
            }
            let n = runs.get(run).map_or(0, |r| r.1);
            let size = if all > 0 { all * u64::from(n) } else { sizes.by_ref().take(n as usize).sum() };
            out.push((at, size));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------- MP3
fn mp3(src: &mut Source, out: &mut Out, change: &Change) -> Result<()> {
    let start = id3::end(src)?;
    let (h, frames) = id3::raw_frames(src)?;
    let old = h.version < 4;
    let text = |t: &str| {
        if old {
            [&[1, 0xff, 0xfe][..], &t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()].concat()
        } else {
            [&[3], t.as_bytes()].concat()
        }
    };
    // which frames go, and the new ones
    let (mut gone, mut new): (Vec<String>, Vec<(&str, Vec<u8>)>) = (Vec::new(), Vec::new());
    let mut set = |name: &'static str, value: Vec<u8>| {
        gone.push(name.into());
        new.push((name, value));
    };
    if let Some(t) = change.get("title") {
        set("TALB", text(t));
        if change.single {
            set("TIT2", text(t));
        }
    }
    if let Some(t) = change.get("author") {
        set("TPE1", text(t));
    }
    if let Some(t) = change.get("year") {
        let digits = |r: std::ops::Range<usize>| t.get(r).filter(|d| d.bytes().all(|b| b.is_ascii_digit()));
        if let (true, Some(year)) = (old, digits(0..4)) {
            set("TYER", text(year));
            if let (10, Some(month), Some(day)) = (t.len(), digits(5..7), digits(8..10)) {
                set("TDAT", text(&format!("{day}{month}")));
            }
        } else {
            set("TDRC", text(t));
        }
        gone.extend(["TYER", "TDAT", "TIME", "TDRC"].map(String::from));
    }
    for (desc, key) in [("NARRATOR", "narrator"), ("SERIES", "series"), ("SERIES-PART", "series_index")] {
        if let Some(t) = change.get(key) {
            gone.push(format!("TXXX:{desc}"));
            let zero: &[u8] = if old { &[0, 0] } else { &[0] };
            let value = text(t);
            new.push(("TXXX", [&text(desc), zero, &value[1..]].concat()));
        }
    }
    if let Some((data, mime)) = change.cover {
        gone.push("APIC".into());
        let kind = match (h.version, mime.as_str()) {
            (2, "image/png") => b"PNG".to_vec(),
            (2, _) => b"JPG".to_vec(),
            _ => [mime.as_bytes(), &[0]].concat(),
        };
        new.push(("APIC", [&[0], &kind[..], &[3], b"Cover\0", data].concat()));
    }
    // the new ones first: they win if another program wrote the same thing under a second name
    let mut body = Vec::new();
    for (name, value) in new {
        id3::put(&mut body, h, name, &value)?;
    }
    for f in frames {
        let same = |g: &String| f.key.eq_ignore_ascii_case(g) || (g == "APIC" && f.key.starts_with("APIC:"));
        if !gone.iter().any(same) {
            body.extend(&f.head(h)?);
            body.extend(&f.body);
        }
    }
    // room for later changes, or the size it had
    let size = if start as usize >= body.len() + 10 && start as usize <= body.len() + 65536 {
        start as usize - 10
    } else {
        body.len() + 1024
    };
    if size >= 1 << 28 {
        return Err("too much for one tag".into());
    }
    body.resize(size, 0);
    // protection of the whole tag was undone, and extra headers are left out
    let flags = if h.version == 4 && h.unsynch { 0x80 } else { 0 };
    out.write_all(&[b'I', b'D', b'3', h.version, 0, flags])?;
    out.write_all(&id3::safe_size(size))?;
    out.write_all(&body)?;
    let Some(mut last) = id3::old_tag(src)? else { return copy(src, start, src.len, out) };
    copy(src, start, src.len - 128, out)?;
    for (field, at, n) in [("title", 63, 30), ("author", 33, 30), ("year", 93, 4), ("title", 3, 30)] {
        if let Some(t) = change.get(field).filter(|_| at != 3 || change.single) {
            let mut v: Vec<u8> = t.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
            v.resize(n, 0);
            last[at..at + n].copy_from_slice(&v);
        }
    }
    out.write_all(&last)?;
    Ok(())
}

// ------------------------------------------------------------ FLAC and Vorbis
fn comments(old: &mut RawComments, change: &Change) {
    let keys = [
        ("title", "album"),
        ("author", "artist"),
        ("narrator", "narrator"),
        ("year", "date"),
        ("series", "series"),
        ("series_index", "series-part"),
    ];
    for (field, key) in keys {
        if let Some(v) = change.get(field) {
            old.set(key, v);
        }
    }
    if let Some(v) = change.get("title").filter(|_| change.single) {
        old.set("title", v);
    }
}

fn picture_block((data, mime): &Cover) -> Vec<u8> {
    let size = |n: usize| (n as u32).to_be_bytes();
    [&size(3)[..], &size(mime.len()), mime.as_bytes(), &size(5), b"Cover", &[0; 16], &size(data.len()), data].concat()
}

/// Everything before the sound: a tag in front, the kinds and contents of the blocks, and where the sound starts.
type FlacBlocks = (u64, Vec<(u8, Vec<u8>)>, u64);

fn flac_blocks(src: &mut Source) -> Result<FlacBlocks> {
    let h = src.read(0, 10)?;
    let tag = h.starts_with(b"ID3") && h.len() == 10;
    let start = if tag { 10 + h[6..].iter().fold(0, |n, b| n << 7 | u64::from(b & 0x7f)) } else { 0 };
    if src.exact(start, 4)? != b"fLaC" {
        return Err("not a FLAC file".into());
    }
    let (mut pos, mut out) = (start + 4, Vec::new());
    loop {
        let h = src.exact(pos, 4)?.to_vec();
        let (kind, size) = (h[0] & 0x7f, be32(&[0, h[1], h[2], h[3]]) as usize);
        pos += 4;
        // where sizes are wrong the contents count, as in the reader
        let left = (src.len - pos) as usize;
        let used = match kind {
            4 => {
                RawComments::parse(src.read(pos, left.min(size.max(1 << 16)))?)
                    .or_else(|_| RawComments::parse(src.read(pos, left)?))?
                    .1
            }
            6 => {
                let near = super::vorbis::picture(src.read(pos, left.min(size + 32))?);
                near.or_else(|| super::vorbis::picture(src.read(pos, left).ok()?)).ok_or("damaged picture")?.1
            }
            _ => size,
        };
        out.push((kind, src.exact(pos, used)?.to_vec()));
        pos += used as u64;
        if h[0] & 0x80 != 0 {
            return Ok((start, out, pos));
        }
    }
}

fn flac(src: &mut Source, out: &mut Out, change: &Change) -> Result<()> {
    let (start, mut blocks, sound) = flac_blocks(src)?;
    let mut old = match blocks.iter().find(|b| b.0 == 4) {
        Some(b) => RawComments::parse(&b.1)?.0,
        None => RawComments::default(),
    };
    comments(&mut old, change);
    let old = (4, old.bytes());
    match blocks.iter_mut().find(|b| b.0 == 4) {
        Some(b) => *b = old,
        None => blocks.insert(1.min(blocks.len()), old),
    }
    if let Some(c) = change.cover {
        blocks.retain(|b| b.0 != 6);
        blocks.push((6, picture_block(c)));
    }
    let used: usize = blocks.iter().filter(|b| b.0 != 1).map(|b| b.1.len() + 4).sum();
    blocks.retain(|b| b.0 != 1);
    let had = (sound - start) as usize - 4;
    let room = had.checked_sub(used + 4).filter(|r| *r <= 65536).unwrap_or(1024);
    blocks.push((1, vec![0; room]));
    copy(src, 0, start + 4, out)?;
    for (i, (kind, data)) in blocks.iter().enumerate() {
        let size = u32::try_from(data.len()).ok().filter(|n| *n < 1 << 24).ok_or("the picture is too large")?;
        out.write_all(&[kind | if i + 1 == blocks.len() { 0x80 } else { 0 }])?;
        out.write_all(&size.to_be_bytes()[1..])?;
        out.write_all(data)?;
    }
    copy(src, sound, src.len, out)
}

// ---------------------------------------------------------------------- Ogg
fn crc(data: &[u8]) -> u32 {
    static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| {
            (0..8).fold((i as u32) << 24, |c, _| if c >> 31 == 1 { c << 1 ^ 0x04c1_1db7 } else { c << 1 })
        })
    });
    data.iter().fold(0, |c, b| c << 8 ^ TABLE[(c >> 24) as usize ^ usize::from(*b)])
}

fn seal(data: &mut [u8]) {
    data[22..26].fill(0);
    let sum = crc(data);
    data[22..26].copy_from_slice(&sum.to_le_bytes());
}

/// The header packets, the place after them, and the number of the stream.
fn ogg_headers(src: &mut Source, format: Format) -> Result<(Vec<Vec<u8>>, u64, u32)> {
    let (mark, count): (&[u8], _) = match format {
        Format::OggOpus => (b"OpusHead", 2),
        Format::OggFlac => (b"\x7fFLAC", 2),
        Format::OggSpeex => (b"Speex   ", 2),
        _ => (b"\x01vorbis", 3),
    };
    let head = starting_with(src, 0, mark, None)?;
    let first = head.end - page_size(src, &head)?;
    if first != 0 {
        return Err("another stream comes first".into());
    }
    let (serial, mut pos, mut packets, mut open) = (head.serial, 0, Vec::new(), false);
    while packets.len() < count || open {
        let p = page(src, pos)?;
        if p.serial != serial {
            return Err("several streams in one file".into());
        }
        let parts = p.packets.len();
        for (i, (at, n)) in p.packets.iter().enumerate() {
            let part = src.exact(*at, *n)?;
            if open && i == 0 {
                packets.last_mut().map(|l: &mut Vec<u8>| l.extend(part)).ok_or("damaged Ogg stream")?;
            } else {
                packets.push(part.to_vec());
            }
        }
        open = !p.complete && parts > 0;
        pos = p.end;
    }
    if packets.len() != count {
        return Err("sound starts inside the header".into());
    }
    Ok((packets, pos, serial))
}

fn page_size(src: &mut Source, p: &Page) -> Result<u64> {
    let (at, _) = *p.packets.first().ok_or("an empty Ogg page")?;
    // header and lacing are directly before the first packet
    for n in 1..=255u64 {
        if let Some(start) = at.checked_sub(27 + n)
            && src.read(start, 4)? == b"OggS"
            && src.read(start + 26, 1)? == [n as u8]
        {
            return Ok(p.end - start);
        }
    }
    Err("damaged Ogg page".into())
}

fn ogg(src: &mut Source, out: &mut Out, change: &Change, format: Format) -> Result<()> {
    let (mut packets, mut pos, serial) = ogg_headers(src, format)?;
    let before = match format {
        Format::OggOpus => 8,
        Format::OggFlac => 4,
        Format::OggSpeex => 0,
        _ => 7,
    };
    let packet = std::mem::take(&mut packets[1]);
    let (head, body) = packet.split_at_checked(before).ok_or("damaged Vorbis comments")?;
    let (mut old, used) = RawComments::parse(body)?;
    comments(&mut old, change);
    if let Some(c) = change.cover {
        old.set("metadata_block_picture", &base64::engine::general_purpose::STANDARD.encode(picture_block(c)));
    }
    let new = old.bytes();
    let mut head = head.to_vec();
    if format == Format::OggFlac {
        let size = u32::try_from(new.len()).ok().filter(|n| *n < 1 << 24).ok_or("the picture is too large")?;
        head[1..4].copy_from_slice(&size.to_be_bytes()[1..]);
    }
    packets[1] = [&head, &new, &body[used..]].concat(); // what follows the comments stays

    let first = page(src, 0)?;
    copy(src, 0, first.end, out)?;
    // lay the other header packets out anew: at most 255 pieces of 255 bytes on a page
    let (mut lacing, mut data) = (Vec::new(), Vec::new());
    for p in &packets[1..] {
        lacing.extend(std::iter::repeat_n(255, p.len() / 255));
        lacing.push((p.len() % 255) as u8);
        data.extend(p);
    }
    let (mut at, mut number, mut open) = (0, first.sequence, false);
    for part in lacing.chunks(255) {
        number = number.wrapping_add(1);
        let size: usize = part.iter().map(|l| usize::from(*l)).sum();
        let ends = part.iter().any(|l| *l < 255);
        let position = if ends { 0i64 } else { -1 };
        let mut p = [b"OggS\0", &[u8::from(open)][..], &position.to_le_bytes(), &serial.to_le_bytes()].concat();
        p.extend(number.to_le_bytes());
        p.extend([0, 0, 0, 0, part.len() as u8]);
        p.extend(part);
        p.extend(&data[at..at + size]);
        seal(&mut p);
        out.write_all(&p)?;
        at += size;
        open = part.last() == Some(&255);
    }
    // the pages with sound follow with new numbers
    let next = number.wrapping_add(1);
    let shift = match page(src, pos) {
        Ok(p) => next.wrapping_sub(p.sequence),
        Err(_) => 0,
    };
    while shift != 0 && pos < src.len {
        let Ok(p) = page(src, pos) else { break };
        let mut data = src.exact(pos, (p.end - pos) as usize)?.to_vec();
        if p.serial == serial {
            if p.first() {
                break; // a new stream that happens to have the same number
            }
            data[18..22].copy_from_slice(&p.sequence.wrapping_add(shift).to_le_bytes());
            seal(&mut data);
        }
        out.write_all(&data)?;
        pos = p.end;
    }
    copy(src, pos, src.len, out)
}

// ---------------------------------------------------------------------- MP4
fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Result<Vec<u8>> {
    let size = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = u32::try_from(size).map_err(|_| "too much for one tag")?.to_be_bytes().to_vec();
    out.extend(name);
    parts.iter().for_each(|p| out.extend(*p));
    Ok(out)
}

fn data(kind: u32, value: &[u8]) -> Result<Vec<u8>> {
    boxed(b"data", &[&kind.to_be_bytes(), &[0; 4], value])
}

/// A new atom, and the key it replaces: its name, or for freeform atoms where it's from and what it's called.
type Item = (Vec<u8>, Vec<u8>);

fn mp4_items(change: &Change) -> Result<Vec<Item>> {
    let mut out: Vec<Item> = Vec::new();
    let text =
        |name: &[u8; 4], t: &str| Ok::<_, super::Error>((name.to_vec(), boxed(name, &[&data(1, t.as_bytes())?])?));
    let single = change.single.then(|| change.get("title")).flatten();
    for (name, value) in [
        (b"\xa9alb", change.get("title")),
        (b"\xa9ART", change.get("author")),
        (b"\xa9nrt", change.get("narrator")),
        (b"\xa9day", change.get("year")),
        (b"aART", change.get("author")),
        (b"\xa9nam", single),
    ] {
        if let Some(v) = value {
            out.push(text(name, v)?);
        }
    }
    for (name, key) in [("SERIES", "series"), ("SERIES-PART", "series_index")] {
        if let Some(v) = change.get(key) {
            let mean = boxed(b"mean", &[&[0; 4], b"com.apple.iTunes"])?;
            let label = boxed(b"name", &[&[0; 4], name.as_bytes()])?;
            let key = format!("com.apple.iTunes:{name}").into_bytes();
            out.push((key, boxed(b"----", &[&mean, &label, &data(1, v.as_bytes())?])?));
        }
    }
    if let Some((image, mime)) = change.cover {
        let kind = if mime == "image/png" { 14 } else { 13 };
        out.push((b"covr".to_vec(), boxed(b"covr", &[&data(kind, image)?])?));
    }
    Ok(out)
}

fn item_key(src: &mut Source, a: &Atom) -> Result<Vec<u8>> {
    if &a.name != b"----" {
        return Ok(a.name.to_vec());
    }
    let d = src.exact(a.at, a.size as usize)?;
    let part = |at: usize| {
        let n = be32(d.get(at..at + 4)?) as usize;
        Some((d.get(at + 12..at + n)?, at + n))
    };
    let key = part(0).and_then(|(mean, at)| Some([mean, b":", part(at)?.0].concat()));
    Ok(key.unwrap_or_else(|| b"----".to_vec()))
}

/// The atom with the new items in the list at the end of `path`, which is made if it's missing.
fn with_items(
    src: &mut Source,
    a: Option<&Atom>,
    name: &[u8; 4],
    path: &[&[u8; 4]],
    new: &[Item],
) -> Result<Vec<u8>> {
    let children = a.and_then(|a| a.children.as_deref()).unwrap_or(&[]);
    let mut body = Vec::new();
    if name == b"meta" {
        match a {
            Some(a) => body.extend(src.exact(a.at, 4)?),
            None => {
                body.extend([0; 4]);
                body.extend(boxed(b"hdlr", &[&[0; 8], b"mdirappl", &[0; 9]])?);
            }
        }
    }
    if let Some((next, rest)) = path.split_first() {
        let mut found = false;
        for c in children {
            if c.name == **next && !found {
                body.extend(with_items(src, Some(c), next, rest, new)?);
                found = true;
            } else {
                copy(src, c.start, c.end, &mut body)?;
            }
        }
        if !found {
            body.extend(with_items(src, None, next, rest, new)?);
        }
    } else {
        let mut left: Vec<&Item> = new.iter().collect();
        for c in children {
            let key = item_key(src, c)?;
            if !new.iter().any(|(k, _)| *k == key) {
                copy(src, c.start, c.end, &mut body)?;
            } else if let Some(i) = left.iter().position(|(k, _)| *k == key) {
                body.extend(&left.remove(i).1);
            }
        }
        left.iter().for_each(|(_, atom)| body.extend(atom));
    }
    boxed(name, &[&body])
}

/// Name, start, contents and end of the atoms between two places.
fn inside(d: &[u8], mut at: usize, end: usize) -> Result<Vec<([u8; 4], usize, usize)>> {
    let mut out = Vec::new();
    while at + 8 <= end {
        let (mut n, mut head) = (be32(&d[at..]) as usize, 8);
        if n == 1 {
            n = be64(d.get(at + 8..at + 16).ok_or("wrong atom length")?) as usize;
            head = 16;
        }
        if n < head || at + n > end {
            return Err("wrong atom length".into());
        }
        out.push(([d[at + 4], d[at + 5], d[at + 6], d[at + 7]], at + head, at + n));
        at += n;
    }
    Ok(out)
}

/// Correct all places in the file named between two places of `d`. `moved` gives the new place for an old one.
fn relocate(d: &mut [u8], at: usize, end: usize, moved: &dyn Fn(u64) -> u64) -> Result<()> {
    let long = |d: &mut [u8], at: usize| {
        let new = moved(be64(&d[at..at + 8]));
        d[at..at + 8].copy_from_slice(&new.to_be_bytes());
    };
    let short = |d: &mut [u8], at: usize| -> Result<()> {
        let new = u32::try_from(moved(be32(&d[at..at + 4]).into())).map_err(|_| "the file would be too large")?;
        d[at..at + 4].copy_from_slice(&new.to_be_bytes());
        Ok(())
    };
    for (name, at, end) in inside(d, at, end)? {
        let entries = |d: &[u8], from: usize, size: usize| -> Result<usize> {
            let n = d.get(from..from + 4).map_or(0, be32) as usize;
            if from + 4 + n * size > end { Err("damaged table".into()) } else { Ok(n) }
        };
        match &name {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"moof" | b"traf" | b"mfra" => {
                relocate(d, at, end, moved)?
            }
            b"stco" => (0..entries(d, at + 4, 4)?).try_for_each(|i| short(d, at + 8 + 4 * i))?,
            b"co64" => (0..entries(d, at + 4, 8)?).for_each(|i| long(d, at + 8 + 8 * i)),
            b"tfhd" if d[at + 3] & 1 != 0 && end >= at + 16 => long(d, at + 8),
            b"tfra" if end >= at + 16 => {
                let wide = d[at] == 1;
                let numbers = d[at + 11];
                let rest: usize = [4, 2, 0].iter().map(|s| usize::from(numbers >> s & 3) + 1).sum();
                let size = rest + if wide { 16 } else { 8 };
                for i in 0..entries(d, at + 12, size)? {
                    let entry = at + 16 + i * size;
                    if wide { long(d, entry + 8) } else { short(d, entry + 4)? }
                }
            }
            b"saio" => return Err("protected files can't be changed".into()),
            _ => {}
        }
    }
    Ok(())
}

fn mp4(src: &mut Source, out: &mut Out, change: &Change) -> Result<()> {
    let list = atoms(src)?;
    let moov = list.iter().find(|a| &a.name == b"moov").ok_or("not an MP4 file")?;
    let mut new = with_items(src, Some(moov), b"moov", &[b"udta", b"meta", b"ilst"], &mp4_items(change)?)?;
    let grown = new.len() as i64 - (moov.end - moov.start) as i64;
    let behind = moov.end;
    let moved = move |place: u64| if place >= behind { place.wrapping_add_signed(grown) } else { place };
    if grown != 0 {
        let end = new.len();
        relocate(&mut new, 0, end, &moved)?;
    }
    for a in &list {
        match &a.name {
            b"moov" if a.start == moov.start => out.write_all(&new)?,
            b"moof" | b"mfra" if grown != 0 => {
                let mut d = src.exact(a.start, (a.end - a.start) as usize)?.to_vec();
                let end = d.len();
                relocate(&mut d, 0, end, &moved)?;
                out.write_all(&d)?;
            }
            _ => copy(src, a.start, a.end.min(src.len), out)?,
        }
    }
    let end = list.last().map_or(0, |a| a.end);
    copy(src, end.min(src.len), src.len, out)
}

/// For ID3: what the writer needs to know of a frame it leaves alone.
pub(super) struct RawFrame {
    pub key: String,
    pub id: Vec<u8>,
    pub flags: u16,
    pub body: Vec<u8>,
}

impl RawFrame {
    fn head(&self, h: Header) -> Result<Vec<u8>> {
        id3::head(h, &self.id, self.flags, self.body.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn flac_file(sound: &[u8]) -> Vec<u8> {
        let mut info = [0u8; 34];
        info[10..13].copy_from_slice(&[0x0a, 0xc4, 0x40]); // 44100 a second
        info[17] = 200;
        let mut note = RawComments::default();
        note.set("title", "Old");
        note.set("odd key", "stays");
        let note = note.bytes();
        [b"fLaC\0\0\0\x22", &info[..], b"\x84\0\0", &[note.len() as u8], &note, sound].concat()
    }

    fn change(fields: &[(&'static str, String)], single: bool) -> impl Fn(&str) -> Result<()> {
        move |path| write(path, &Change { fields, single, cover: None })
    }

    #[test]
    fn a_link_stays_a_link_and_rights_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (file, link) = (dir.path().join("a.flac"), dir.path().join("link.flac"));
        std::fs::write(&file, flac_file(b"the sound")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&file, &link).unwrap();
        change(&[("title", "New".into()), ("series", String::new())], true)(link.to_str().unwrap()).unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        let d = std::fs::read(&file).unwrap();
        assert!(d.ends_with(b"the sound"));
        let has = |t: &[u8]| d.windows(t.len()).any(|w| w == t);
        assert!(
            has(b"title=New") && has(b"album=New") && has(b"odd key=stays") && !has(b"title=Old") && !has(b"series")
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_failure_leaves_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.flac");
        let old = flac_file(b"the sound");
        std::fs::write(&file, &old).unwrap();
        let path = file.to_str().unwrap();
        let large = (vec![1u8; 1 << 24], "image/png".to_string());
        assert!(write(path, &Change { cover: Some(&large), ..Change::default() }).is_err());
        // a folder in which nothing can be made
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let made = File::create(dir.path().join("x")).is_ok(); // root may do everything
        let done = change(&[("title", "New".into())], true)(path);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(made || done.is_err());
        if !made {
            assert_eq!(std::fs::read(&file).unwrap(), old);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn ogg_checksums() {
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }
}
