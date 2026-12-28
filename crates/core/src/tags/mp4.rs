//! MP4, M4A and M4B files.
use super::{Cover, Raw, Result, Source, Tags, be32, be64, clean, qtchapters, set};

pub(super) struct Atom {
    pub name: [u8; 4],
    pub start: u64,
    /// Place and size of the contents.
    pub at: u64,
    pub size: u64,
    pub end: u64,
    pub children: Option<Vec<Atom>>,
}

const CONTAINERS: [&[u8; 4]; 10] =
    [b"moov", b"udta", b"trak", b"mdia", b"meta", b"ilst", b"stbl", b"minf", b"moof", b"traf"];

fn atom(src: &mut Source, pos: u64, level: u32) -> Result<Atom> {
    if level > 32 {
        return Err("atoms nested too deeply".into());
    }
    let h = src.exact(pos, 8)?;
    let name: [u8; 4] = [h[4], h[5], h[6], h[7]];
    let (mut length, mut at) = (u64::from(be32(h)), pos + 8);
    match length {
        0 if level > 0 => return Err("only the last atom can be open".into()),
        0 => length = src.len - pos,
        1 => {
            length = be64(src.exact(at, 8)?);
            at += 8;
            if length < 16 {
                return Err("wrong atom length".into());
            }
        }
        2..8 => return Err("wrong atom length".into()),
        _ => {}
    }
    let end = pos.checked_add(length).ok_or("wrong atom length")?;
    let mut children = None;
    if CONTAINERS.contains(&&name) {
        let mut list = Vec::new();
        let mut next = at + if &name == b"meta" { 4 } else { 0 };
        while next < end {
            let child = atom(src, next, level + 1)?;
            next = child.end;
            list.push(child);
        }
        children = Some(list);
    }
    Ok(Atom { name, start: pos, at, size: end - at, end, children })
}

pub(super) fn find<'a>(list: &'a [Atom], path: &[&[u8; 4]]) -> Option<&'a Atom> {
    let (first, rest) = path.split_first()?;
    let a = list.iter().find(|a| a.name == **first)?;
    if rest.is_empty() { Some(a) } else { find(a.children.as_deref()?, rest) }
}

fn contents(src: &mut Source, a: &Atom) -> Result<Vec<u8>> {
    if a.size > src.len {
        return Err("the file ends too early".into());
    }
    Ok(src.exact(a.at, a.size as usize)?.to_vec())
}

fn length(d: &[u8]) -> Option<f64> {
    let (scale, duration) = match d.first()? {
        0 => (be32(d.get(12..16)?), u64::from(be32(d.get(16..20)?))),
        1 => (be32(d.get(20..24)?), be64(d.get(24..32)?)),
        _ => return None,
    };
    Some(if scale == 0 { 0.0 } else { duration as f64 / f64::from(scale) })
}

fn duration(src: &mut Source, moov: &[Atom]) -> Result<f64> {
    for trak in moov.iter().filter(|a| &a.name == b"trak") {
        let inside = trak.children.as_deref().unwrap_or(&[]);
        let hdlr = find(inside, &[b"mdia", b"hdlr"]).ok_or("a track without a description")?;
        if contents(src, hdlr)?.get(8..12) == Some(b"soun") {
            let mdhd = find(inside, &[b"mdia", b"mdhd"]).ok_or("a track without a length")?;
            return Ok(length(&contents(src, mdhd)?).ok_or("a track without a length")?);
        }
    }
    Ok(match find(moov, &[b"mvhd"]) {
        Some(mvhd) => length(&contents(src, mvhd)?).unwrap_or(0.0),
        None => 0.0,
    })
}

/// (flags, value) of each data atom. None if something else is in there.
fn values(d: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let (mut pos, mut out) = (0, Vec::new());
    while pos < d.len() {
        let head = d.get(pos..pos + 12)?;
        let n = be32(head) as usize;
        if &head[4..8] != b"data" || n < 16 {
            return None;
        }
        out.push((be32(&[0, head[9], head[10], head[11]]), d.get(pos + 16..pos + n)?));
        pos += n;
    }
    Some(out)
}

/// Texts of an atom; those of unknown atoms have to say that they are text.
fn texts(d: &[u8], known: bool) -> Option<Vec<String>> {
    let ok = |flags: u32| flags == 1 || (known && flags == 0);
    values(d)?
        .into_iter()
        .map(|(flags, v)| if ok(flags) { String::from_utf8(v.to_vec()).ok() } else { None })
        .collect()
}

/// Name and first value of a freeform atom ("----:com.apple.iTunes:NAME").
fn freeform(d: &[u8]) -> Option<(String, String)> {
    let latin = |b: &[u8]| b.iter().map(|c| char::from(*c)).collect::<String>();
    let n = be32(d.get(..4)?) as usize;
    let mean = d.get(12..n)?;
    let m = be32(d.get(n..n + 4)?) as usize;
    let name = d.get(n + 12..n + m)?;
    let first = values(d.get(n + m..)?)?.first().map(|(_, v)| String::from_utf8_lossy(v).into_owned())?;
    (mean == b"com.apple.iTunes").then(|| (latin(name), first))
}

fn integer(d: &[u8]) -> Option<i64> {
    let (flags, v) = *values(d)?.first()?;
    if flags != 0 && flags != 21 {
        return None;
    }
    let n = v.iter().fold(0i64, |n, b| n << 8 | i64::from(*b));
    matches!(v.len(), 1..=4 | 8).then(|| {
        let bits = 64 - 8 * v.len() as u32;
        n << bits >> bits
    })
}

fn picture(d: &[u8]) -> Option<Cover> {
    let mut pos = 0;
    while pos + 16 <= d.len() {
        let n = be32(&d[pos..]) as usize;
        match &d[pos + 4..pos + 8] {
            b"data" if n >= 16 => {
                let mime = if be32(&d[pos + 8..]) == 14 { "image/png" } else { "image/jpeg" };
                return Some((d[pos + 16..(pos + n).min(d.len())].to_vec(), mime.into()));
            }
            b"name" if n > 0 => pos += n,
            _ => return None,
        }
    }
    None
}

/// Chapters the way Nero writes them.
fn nero_chapters(d: &[u8]) -> Option<Vec<(f64, String)>> {
    let mut pos = 9;
    (0..*d.get(8)?)
        .map(|_| {
            let start = be64(d.get(pos..pos + 8)?) as f64 / 10_000_000.0;
            let n = usize::from(*d.get(pos + 8)?);
            let title = String::from_utf8(d.get(pos + 9..(pos + 9 + n).min(d.len()))?.to_vec()).ok()?;
            pos += 9 + n;
            Some((start, title))
        })
        .collect()
}

pub(super) fn atoms(src: &mut Source) -> Result<Vec<Atom>> {
    let (mut atoms, mut pos) = (Vec::new(), 0);
    while pos + 8 <= src.len {
        let a = atom(src, pos, 0)?;
        pos = a.end;
        atoms.push(a);
    }
    Ok(atoms)
}

pub fn read(src: &mut Source) -> Result<Raw> {
    let atoms = atoms(src)?;
    let moov = find(&atoms, &[b"moov"]).and_then(|a| a.children.as_deref()).ok_or("not an MP4 file")?;
    let mut raw = Raw { duration: duration(src, moov)?, ..Raw::default() };

    let mut found: Vec<([u8; 4], String)> = Vec::new();
    let mut free: Vec<(String, String)> = Vec::new();
    for a in find(moov, &[b"udta", b"meta", b"ilst"]).and_then(|a| a.children.as_deref()).unwrap_or(&[]) {
        match &a.name {
            b"covr" if raw.cover.is_none() => raw.cover = picture(&contents(src, a)?),
            b"----" => free.extend(freeform(&contents(src, a)?)),
            b"\xa9mvi" => found.extend(integer(&contents(src, a)?).map(|n| (a.name, n.to_string()))),
            b"\xa9nam" | b"\xa9alb" | b"\xa9ART" | b"aART" | b"\xa9wrt" | b"\xa9day" => {
                let d = contents(src, a)?;
                found.extend(texts(&d, true).and_then(|t| t.into_iter().next()).map(|t| (a.name, t)));
            }
            b"\xa9nrt" | b"\xa9mvn" => {
                let d = contents(src, a)?;
                found.extend(texts(&d, false).and_then(|t| t.into_iter().next()).map(|t| (a.name, t)));
            }
            _ => {}
        }
    }
    let get = |name: &[u8; 4]| found.iter().find(|(n, _)| n == name).and_then(|(_, v)| clean(v));
    let ff = |name: &str| free.iter().find(|(n, _)| n == name).and_then(|(_, v)| clean(v));
    let mut tags = Tags::new();
    set(&mut tags, "title", get(b"\xa9nam"));
    set(&mut tags, "album", get(b"\xa9alb"));
    set(&mut tags, "artist", get(b"\xa9ART"));
    set(&mut tags, "albumartist", get(b"aART"));
    set(&mut tags, "composer", get(b"\xa9wrt"));
    set(&mut tags, "narrator", get(b"\xa9nrt").or_else(|| ff("NARRATOR")).or_else(|| ff("narrator")));
    set(&mut tags, "series", ff("SERIES").or_else(|| get(b"\xa9mvn")).or_else(|| ff("series")));
    set(&mut tags, "series_index", ff("SERIES-PART").or_else(|| ff("series-part")).or_else(|| get(b"\xa9mvi")));
    set(&mut tags, "year", get(b"\xa9day"));
    raw.tags = tags;

    if let (Some(chpl), Some(_)) = (find(moov, &[b"udta", b"chpl"]), find(moov, &[b"mvhd"])) {
        let d = contents(src, chpl)?;
        raw.chapters = nero_chapters(&d).unwrap_or_else(|| {
            log::warn!("damaged chapter list");
            Vec::new()
        });
    }
    if raw.chapters.is_empty() {
        raw.chapters = qtchapters::read(src).unwrap_or_default();
    }
    Ok(raw)
}
