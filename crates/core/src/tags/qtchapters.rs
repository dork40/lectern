//! QuickTime chapter tracks: many audiobook programs write the chapters as a text track that the audio track
//! points to, instead of (or besides) Nero's chapter list.
use super::{Source, be32, be64};

type Span = (u64, u64);

fn atoms(src: &mut Source, (start, end): Span) -> Option<Vec<([u8; 4], Span)>> {
    let (mut pos, mut out) = (start, Vec::new());
    while pos + 8 <= end {
        let h = src.read(pos, 8).ok()?;
        if h.len() < 8 {
            break;
        }
        let kind = [h[4], h[5], h[6], h[7]];
        let (mut size, mut head) = (u64::from(be32(h)), 8);
        match size {
            0 => size = end - pos,
            1 => {
                size = be64(src.exact(pos + 8, 8).ok()?);
                head = 16;
            }
            _ => {}
        }
        if size < head {
            break;
        }
        out.push((kind, (pos + head, pos.checked_add(size)?)));
        pos += size;
    }
    Some(out)
}

fn find(src: &mut Source, span: Span, path: &[&[u8; 4]]) -> Option<Span> {
    path.iter().try_fold(span, |span, kind| atoms(src, span)?.into_iter().find(|(k, _)| k == *kind).map(|(_, s)| s))
}

fn data(src: &mut Source, (start, end): Span) -> Option<Vec<u8>> {
    let size = end.checked_sub(start).filter(|n| *n <= src.len)?;
    Some(src.read(start, size as usize).ok()?.to_vec())
}

#[derive(Default)]
struct Trak {
    id: Option<u32>,
    chap: Vec<u32>,
    timescale: u32,
    stbl: Option<Span>,
}

fn trak(src: &mut Source, span: Span) -> Option<Trak> {
    let mut t = Trak::default();
    if let Some(s) = find(src, span, &[b"tkhd"]) {
        let d = data(src, s)?;
        t.id = Some(be32(if *d.first()? == 0 { d.get(12..16)? } else { d.get(20..24)? }));
    }
    if let Some(s) = find(src, span, &[b"tref", b"chap"]) {
        t.chap = data(src, s)?.as_chunks::<4>().0.iter().map(|c| be32(c)).collect();
    }
    if let Some(s) = find(src, span, &[b"mdia", b"mdhd"]) {
        let d = data(src, s)?;
        t.timescale = be32(if *d.first()? == 1 { d.get(20..24)? } else { d.get(12..16)? });
    }
    t.stbl = find(src, span, &[b"mdia", b"minf", b"stbl"]);
    Some(t)
}

/// (duration, size, place in the file) of every sample of a track.
fn samples(src: &mut Source, stbl: Span) -> Option<Vec<(u64, usize, u64)>> {
    let mut table = |name: &[u8; 4]| find(src, stbl, &[name]).and_then(|s| data(src, s));
    let entries = |d: &[u8], at: usize, width: usize| -> Option<Vec<Vec<u8>>> {
        let n = be32(d.get(at..at + 4)?) as usize;
        let body = d.get(at + 4..)?;
        (body.len() / width >= n).then(|| body.chunks_exact(width).take(n).map(<[u8]>::to_vec).collect())
    };
    let stts = entries(&table(b"stts")?, 4, 8)?;
    let stsz = table(b"stsz")?;
    let fixed = be32(stsz.get(4..8)?);
    let sizes: Vec<usize> = if fixed != 0 {
        vec![fixed as usize; (be32(stsz.get(8..12)?) as usize).min(1 << 20)]
    } else {
        entries(&stsz, 8, 4)?.iter().map(|e| be32(e) as usize).collect()
    };
    let offsets: Vec<u64> = match table(b"stco") {
        Some(d) => entries(&d, 4, 4)?.iter().map(|e| u64::from(be32(e))).collect(),
        None => entries(&table(b"co64")?, 4, 8)?.iter().map(|e| be64(e)).collect(),
    };
    let stsc = entries(&table(b"stsc")?, 4, 12)?;
    let mut durations = stts.iter().flat_map(|e| std::iter::repeat_n(u64::from(be32(&e[4..])), be32(e) as usize));
    let mut sizes = sizes.into_iter();
    let mut out = Vec::new();
    for (i, chunk) in offsets.into_iter().enumerate() {
        let run = stsc.iter().rev().find(|e| be32(e) as usize <= i + 1);
        let mut at = chunk;
        for _ in 0..run.map_or(1, |e| be32(&e[4..])) {
            let Some(size) = sizes.next() else { break };
            let Some(duration) = durations.next() else { return Some(out) };
            out.push((duration, size, at));
            at += size as u64;
        }
    }
    Some(out)
}

fn text(raw: &[u8]) -> String {
    let Some(head) = raw.get(..2) else { return String::new() };
    let n = usize::from(u16::from_be_bytes([head[0], head[1]]));
    let t = &raw[2..(2 + n).min(raw.len())];
    let wide = |f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = t[2..].as_chunks::<2>().0.iter().map(|c| f(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    let s = match t {
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        _ => return crate::text::strip(String::from_utf8_lossy(t).trim_matches('\0')).to_string(),
    };
    crate::text::strip(&s).to_string()
}

/// (start, title) of every chapter; None if there is no chapter track.
pub fn read(src: &mut Source) -> Option<Vec<(f64, String)>> {
    let whole = (0, src.len);
    let moov = find(src, whole, &[b"moov"])?;
    let mut traks = Vec::new();
    for (kind, span) in atoms(src, moov)? {
        if &kind == b"trak" {
            traks.push(trak(src, span)?);
        }
    }
    let wanted: Vec<u32> = traks.iter().flat_map(|t| t.chap.clone()).collect();
    let t =
        traks.iter().find(|t| t.id.is_some_and(|i| wanted.contains(&i)) && t.stbl.is_some() && t.timescale > 0)?;
    let (mut out, mut time) = (Vec::new(), 0u64);
    for (duration, size, at) in samples(src, t.stbl?)? {
        let title = text(src.read(at, size).ok()?);
        out.push((time as f64 / f64::from(t.timescale), title));
        time += duration;
    }
    Some(out)
}
