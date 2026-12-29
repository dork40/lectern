//! Covers the listener chose, kept beside those from inside audio files.
use crate::consts::{Dirs, write_atomic};
use crate::scanner::hex;
use sha1::{Digest, Sha1};
use std::path::PathBuf;

/// The ending for an image file, from what is in it. None if it isn't a picture that can be shown.
pub fn image_ending(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\xff\xd8\xff") {
        Some(".jpg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(".png")
    } else {
        (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")).then_some(".webp")
    }
}

/// The type of a picture that can be shown.
pub fn image_mime(data: &[u8]) -> Option<&'static str> {
    Some(match image_ending(data)? {
        ".jpg" => "image/jpeg",
        ".png" => "image/png",
        _ => "image/webp",
    })
}

/// Keep a chosen cover, in place of the one chosen before. Its name has the time in it, so that a new picture is
/// never taken for the old one. Not by the path alone: another book may be in the old place of one that was moved
/// and still has its cover.
pub fn keep(dirs: &Dirs, book: i64, book_path: &str, data: &[u8], time: u64) -> std::io::Result<PathBuf> {
    let ending = image_ending(data).unwrap_or(".jpg");
    let prefix = hex(&Sha1::digest(format!("{book} {book_path}"))) + "-";
    let folder = dirs.covers();
    let new = folder.join(format!("{prefix}{time}{ending}"));
    write_atomic(&new, data)?;
    for old in std::fs::read_dir(&folder)?.flatten() {
        if old.path() != new && old.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_cover_replaces_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let at = |d: &str| dir.path().join(d);
        let dirs = Dirs { data: at("d"), cache: at("c"), state: at("s") };
        dirs.create().unwrap();
        let other = keep(&dirs, 1, "/b/other", b"\xff\xd8\xff1", 5).unwrap();
        let old = keep(&dirs, 2, "/b/one", b"\xff\xd8\xff1", 5).unwrap();
        let new = keep(&dirs, 2, "/b/one", b"\x89PNG\r\n\x1a\n", 6).unwrap();
        let next = keep(&dirs, 3, "/b/one", b"\xff\xd8\xff2", 7).unwrap();
        assert!(next.exists() && new.exists(), "another book that is in the old place now");
        assert!(!old.exists() && other.exists() && new.exists());
        assert!(new.to_string_lossy().ends_with("-6.png"));
        assert_eq!(image_ending(b"RIFF1234WEBPVP8 "), Some(".webp"));
        assert_eq!(image_ending(b"GIF89a"), None);
    }
}
