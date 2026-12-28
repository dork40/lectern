//! Vorbis comments, used by FLAC, Ogg Vorbis and Opus.
use super::{Cover, Raw, Result, Tags, clean, front_cover, set};
use crate::metadata::parse_vorbis_chapters;
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

#[derive(Debug, Default)]
pub struct Comments(pub Vec<(String, String)>);

fn le32(d: &[u8], at: usize) -> Option<usize> {
    let b = d.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

impl Comments {
    /// Returns the comments and the number of bytes they took. Ogg Vorbis ends them with a set bit.
    pub fn parse(d: &[u8], framing: bool) -> Result<(Self, usize)> {
        let broken = "damaged Vorbis comments";
        let mut at = 4 + le32(d, 0).ok_or(broken)?;
        let count = le32(d, at).ok_or(broken)?;
        at += 4;
        let mut out = Vec::new();
        for i in 0..count {
            let n = le32(d, at).ok_or(broken)?;
            let text = String::from_utf8_lossy(d.get(at + 4..at + 4 + n).ok_or(broken)?);
            at += 4 + n;
            let (key, value) = match text.split_once('=') {
                Some((k, v)) => (k.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect(), v.to_string()),
                None => (format!("unknown{i}"), text.to_string()),
            };
            if !key.is_empty() && key.chars().all(|c| (' '..='}').contains(&c)) {
                out.push((key.to_ascii_lowercase(), value));
            }
        }
        if framing && d.get(at).ok_or(broken)? & 1 == 0 {
            return Err(broken.into());
        }
        Ok((Self(out), at))
    }

    /// The first value of the first of these keys that is there.
    fn get(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| self.0.iter().find(|(have, _)| have == k)).and_then(|(_, v)| clean(v))
    }

    pub fn tags(&self) -> Tags {
        let mut out = Tags::new();
        set(&mut out, "title", self.get(&["title"]));
        set(&mut out, "album", self.get(&["album"]));
        set(&mut out, "artist", self.get(&["artist"]));
        set(&mut out, "albumartist", self.get(&["albumartist", "album artist"]));
        set(&mut out, "composer", self.get(&["composer"]));
        set(&mut out, "narrator", self.get(&["narrator", "performer", "reader"]));
        set(&mut out, "series", self.get(&["series", "grouping"]));
        set(&mut out, "series_index", self.get(&["series-part", "seriespart", "series_part"]));
        set(&mut out, "year", self.get(&["date", "year"]));
        out
    }

    fn pictures(&self) -> impl Iterator<Item = Picture> {
        let config = GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true);
        let engine = GeneralPurpose::new(&base64::alphabet::STANDARD, config);
        self.0.iter().filter(|(k, _)| k == "metadata_block_picture").filter_map(move |(_, v)| {
            let text: String = v.chars().filter(|c| c.is_ascii_alphanumeric() || "+/".contains(*c)).collect();
            picture(&engine.decode(text).ok()?).map(|p| p.0)
        })
    }

    pub fn cover(&self, mut pictures: Vec<Picture>) -> Option<Cover> {
        pictures.extend(self.pictures());
        front_cover(pictures)
    }

    pub fn into_raw(self, duration: f64, pictures: Vec<Picture>) -> Raw {
        Raw { duration, tags: self.tags(), chapters: parse_vorbis_chapters(&self.0), cover: self.cover(pictures) }
    }
}

/// Kind, type and data of an image.
pub type Picture = (u32, String, Vec<u8>);

/// A FLAC picture block and the number of bytes it took.
pub fn picture(d: &[u8]) -> Option<(Picture, usize)> {
    let be = |at: usize| Some(super::be32(d.get(at..at + 4)?) as usize);
    let kind = be(0)? as u32;
    let mime_end = 8 + be(4)?;
    let mime = String::from_utf8_lossy(d.get(8..mime_end)?).into_owned();
    let at = mime_end + 4 + be(mime_end)? + 16;
    let end = at + 4 + be(at)?;
    Some(((kind, mime, d.get(at + 4..end)?.to_vec()), end))
}

/// Comments as they are in the file, for changing some of them.
#[derive(Debug, Default)]
pub struct RawComments {
    maker: Vec<u8>,
    list: Vec<Vec<u8>>,
}

impl RawComments {
    pub fn parse(d: &[u8]) -> Result<(Self, usize)> {
        let broken = "damaged Vorbis comments";
        let part = |at: usize| le32(d, at).and_then(|n| d.get(at + 4..at + 4 + n)).ok_or(broken);
        let maker = part(0)?.to_vec();
        let mut at = 8 + maker.len();
        let mut list = Vec::new();
        for _ in 0..le32(d, at - 4).ok_or(broken)? {
            list.push(part(at)?.to_vec());
            at += 4 + list[list.len() - 1].len();
        }
        Ok((Self { maker, list }, at))
    }

    /// One value for this key, at the place of the first one it had.
    pub fn set(&mut self, key: &str, value: &str) {
        let has =
            |c: &Vec<u8>| c.get(key.len()) == Some(&b'=') && c[..key.len()].eq_ignore_ascii_case(key.as_bytes());
        let place = self.list.iter().position(has).unwrap_or(self.list.len());
        self.list.retain(|c| !has(c));
        self.list.insert(place, format!("{key}={value}").into_bytes());
    }

    pub fn bytes(&self) -> Vec<u8> {
        let size = |n: usize| (n as u32).to_le_bytes();
        let mut out = [&size(self.maker.len())[..], &self.maker, &size(self.list.len())].concat();
        for c in &self.list {
            out.extend(size(c.len()));
            out.extend(c);
        }
        out
    }
}
