//! Tags, durations, chapters and covers of audio files.
//!
//! The results have to be the ones the Python version gets from mutagen: places in books of several files
//! depend on the exact durations. So the readers here follow mutagen's rules (https://github.com/quodlibet/mutagen,
//! GPL-2.0-or-later, by Joe Wreschnig, Michael Urman, Christoph Reiter and others), its order of deciding what a
//! file is included. Two things are more forgiving: a damaged codec description or chapter list in an MP4 file
//! doesn't make the rest of the file unreadable.
mod flac;
mod id3;
mod mp4;
mod mpeg;
mod ogg;
mod qtchapters;
mod vorbis;
mod write;

pub use write::{Change, write};

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

pub type Tags = HashMap<&'static str, String>;

/// An image and its type, e.g. image/png.
pub type Cover = (Vec<u8>, String);

/// What is inside one file, before Lectern's own rules are applied.
#[derive(Debug, Default)]
pub struct Raw {
    pub duration: f64,
    pub tags: Tags,
    pub chapters: Vec<(f64, String)>,
    pub cover: Option<Cover>,
}

/// A file read in small pieces at any place.
pub struct Source {
    file: File,
    pub len: u64,
    start: u64,
    buf: Vec<u8>,
}

const WINDOW: usize = 32 * 1024;

impl Source {
    pub fn open(path: &str) -> std::io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len, start: 0, buf: Vec::new() })
    }

    /// Up to `n` bytes from `pos`; fewer at the end of the file.
    pub fn read(&mut self, pos: u64, n: usize) -> std::io::Result<&[u8]> {
        let n = (self.len.saturating_sub(pos)).min(n as u64) as usize;
        let inside = pos >= self.start && pos + n as u64 <= self.start + self.buf.len() as u64;
        if !inside {
            let want = n.max(WINDOW).min((self.len - pos.min(self.len)) as usize);
            self.buf.resize(want, 0);
            self.start = pos;
            self.file.seek(SeekFrom::Start(pos))?;
            let mut got = 0;
            while got < want {
                match self.file.read(&mut self.buf[got..])? {
                    0 => break,
                    k => got += k,
                }
            }
            self.buf.truncate(got);
        }
        let at = (pos - self.start) as usize;
        Ok(&self.buf[at.min(self.buf.len())..(at + n).min(self.buf.len())])
    }

    /// Exactly `n` bytes, or an error.
    pub fn exact(&mut self, pos: u64, n: usize) -> Result<&[u8]> {
        let got = self.read(pos, n)?;
        if got.len() == n { Ok(got) } else { Err("the file ends too early".into()) }
    }
}

pub(crate) fn be32(b: &[u8]) -> u32 {
    b.iter().take(4).fold(0, |n, x| n << 8 | u32::from(*x))
}

pub(crate) fn be64(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |n, x| n << 8 | u64::from(*x))
}

pub(crate) fn set(tags: &mut Tags, key: &'static str, value: Option<String>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        tags.insert(key, v);
    }
}

pub(crate) fn clean(value: &str) -> Option<String> {
    let v = crate::text::strip(value);
    (!v.is_empty()).then(|| v.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Format {
    // in the order of mutagen's class names, which decides between equal scores
    Flac,
    Id3Only,
    Mp3,
    Mp4,
    OggFlac,
    OggOpus,
    OggSpeex,
    OggTheora,
    OggVorbis,
}

fn detect(path: &str, head: &[u8]) -> Option<Format> {
    let name = path.to_lowercase();
    let has = |what: &[u8]| i32::from(head.windows(what.len()).any(|w| w == what));
    let starts = |what: &[u8]| i32::from(head.starts_with(what));
    let mpeg = [&b"ID3"[..], b"\xff\xf2", b"\xff\xf3", b"\xff\xfa", b"\xff\xfb"].iter().any(|h| head.starts_with(h));
    let ends = |ending: &str| i32::from(name.ends_with(ending));
    let ogg = starts(b"OggS");
    let scores = [
        (starts(b"fLaC") + 3 * ends(".flac"), Format::Flac),
        (starts(b"ID3"), Format::Id3Only),
        (2 * i32::from(mpeg) + ends(".mp3"), Format::Mp3),
        (has(b"ftyp") + has(b"mp4"), Format::Mp4),
        (ogg * (has(b"FLAC") + has(b"fLaC")), Format::OggFlac),
        (ogg * has(b"OpusHead"), Format::OggOpus),
        (ogg * has(b"Speex   "), Format::OggSpeex),
        (ogg * 2 * (has(b"\x80theora") + has(b"\x81theora")), Format::OggTheora),
        (ogg * has(b"\x01vorbis"), Format::OggVorbis),
    ];
    scores.into_iter().max().filter(|(score, _)| *score > 0).map(|(_, f)| f)
}

/// Read one file. Files of an unknown kind give empty results, damaged ones an error.
pub fn read(path: &str) -> Result<Raw> {
    let mut src = Source::open(path)?;
    let head = src.read(0, 128)?.to_vec();
    detect(path, &head).map_or_else(|| Ok(Raw::default()), |f| read_as(&mut src, f))
}

fn read_as(src: &mut Source, format: Format) -> Result<Raw> {
    match format {
        Format::Mp3 => mpeg::read(src),
        Format::Mp4 => mp4::read(src),
        Format::Flac => flac::read(src),
        Format::OggOpus => ogg::read(src, true),
        Format::OggVorbis => ogg::read(src, false),
        Format::OggFlac => ogg::read_flac(src),
        Format::OggSpeex => ogg::read_speex(src),
        other => Err(format!("{other:?} files aren't supported").into()),
    }
}

/// Front cover first, otherwise in the order of the file.
pub(crate) fn front_cover(mut pictures: Vec<(u32, String, Vec<u8>)>) -> Option<Cover> {
    pictures.sort_by_key(|p| p.0 != 3);
    let (_, mime, data) = pictures.into_iter().next()?;
    Some((data, if mime.is_empty() { "image/jpeg".into() } else { mime }))
}
