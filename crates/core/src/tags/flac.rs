use super::vorbis::{Comments, picture};
use super::{Raw, Result, Source, be32, be64};

pub fn read(src: &mut Source) -> Result<Raw> {
    let h = src.read(0, 10)?;
    let mut pos = 4;
    if h.starts_with(b"ID3") && h.len() == 10 {
        pos = 14 + h[6..].iter().fold(0, |n, b| n << 7 | u64::from(b & 0x7f));
    }
    if src.read(pos - 4, 4)? != b"fLaC" {
        return Err("not a FLAC file".into());
    }
    let (mut duration, mut comments, mut pictures) = (None, None, Vec::new());
    loop {
        let h = src.exact(pos, 4)?;
        let (last, kind, size) = (h[0] & 0x80 != 0, h[0] & 0x7f, be32(&[0, h[1], h[2], h[3]]) as usize);
        pos += 4;
        let mut used = size;
        match kind {
            0 => {
                let d = src.exact(pos, size)?;
                let rate = if d.len() < 18 { 0 } else { be32(&[0, d[10], d[11], d[12]]) >> 4 };
                if rate == 0 {
                    return Err("wrong FLAC header".into());
                }
                let total = be64(&d[10..18]) & 0xf_ffff_ffff;
                duration.get_or_insert(total as f64 / f64::from(rate));
            }
            // some programs write wrong sizes for these two, so their contents say where they end
            4 => {
                let left = (src.len - pos) as usize;
                let (c, n) = Comments::parse(src.read(pos, size.max(64 * 1024).min(left))?, false)
                    .or_else(|_| Comments::parse(src.read(pos, left)?, false))?;
                used = n;
                comments.get_or_insert(c);
            }
            6 => {
                let left = (src.len - pos) as usize;
                let d = src.read(pos, left.min(size + 32))?;
                let found = picture(d);
                let (p, n) = match found {
                    Some(f) => f,
                    None => picture(src.read(pos, left)?).ok_or("damaged picture")?,
                };
                used = n;
                pictures.push(p);
            }
            _ => {
                src.exact(pos, 0)?;
            }
        }
        pos += used as u64;
        if last {
            break;
        }
    }
    Ok(comments.unwrap_or_default().into_raw(duration.ok_or("no FLAC header")?, pictures))
}
