//! Which drives and network folders are there. Needed to tell a deleted book from one on a stick that isn't
//! plugged in. Other systems than Linux have no list of mounts here yet; a drive then counts as unknown.
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub fn inside(path: &str, folder: &str) -> bool {
    path == folder || path.strip_prefix(folder.trim_end_matches('/')).is_some_and(|r| r.starts_with('/'))
}

/// The path without links, also if its end doesn't exist.
pub fn realpath(path: &str) -> String {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let (mut base, mut rest) = (full.clone(), PathBuf::new());
    loop {
        if let Ok(real) = base.canonicalize() {
            let out = if rest.as_os_str().is_empty() { real } else { real.join(rest) };
            return out.to_string_lossy().into_owned();
        }
        let Some(name) = base.file_name().map(PathBuf::from) else { return full.to_string_lossy().into_owned() };
        rest = if rest.as_os_str().is_empty() { name } else { name.join(rest) };
        base.pop();
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Mount {
    folder: String,
    kind: String,
    device: String,
}

/// Spaces and the like are written as \040.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let code = rest.get(i + 1..i + 4).and_then(|c| u8::from_str_radix(c, 8).ok());
        match code {
            Some(c) => {
                out.push(char::from(c));
                rest = &rest[i + 4..];
            }
            None => {
                out.push('\\');
                rest = &rest[i + 1..];
            }
        }
    }
    out + rest
}

fn parse_mounts(text: &str) -> Vec<Mount> {
    let line = |l: &str| {
        let (fields, source) = l.split_once(" - ")?;
        let mut source = source.split(' ');
        let (kind, device) = (source.next()?, source.next()?);
        // autofs only waits for the real one
        (kind != "autofs").then(|| Mount {
            folder: unescape(fields.split(' ').nth(4).unwrap_or("")),
            kind: kind.into(),
            device: unescape(device),
        })
    };
    text.lines().filter_map(line).collect()
}

/// Where Linux lists what is mounted.
pub const MOUNTINFO: &str = "/proc/self/mountinfo";

/// The list of mounts, read again for every question.
#[derive(Debug, Clone)]
pub struct Drives {
    pub table: PathBuf,
}

impl Default for Drives {
    fn default() -> Self {
        Self { table: MOUNTINFO.into() }
    }
}

impl Drives {
    fn mounts(&self) -> Vec<Mount> {
        let data = std::fs::read(&self.table).unwrap_or_default();
        parse_mounts(&String::from_utf8_lossy(&data))
    }

    /// The folders in `root` (or `root` itself) that a drive or network folder is mounted on now.
    pub fn mounts_in(&self, root: &str) -> BTreeSet<String> {
        let base = root.trim_end_matches('/');
        let real = realpath(root);
        let real = real.trim_end_matches('/');
        self.mounts()
            .into_iter()
            .filter(|m| inside(&m.folder, real))
            .map(|m| format!("{base}{}", &m.folder[real.len()..]))
            .collect()
    }

    /// [mount folder, name] of the drive or network folder `path` is on now.
    pub fn drive_of(&self, path: &str) -> Value {
        let mut best: Option<Mount> = None;
        for m in self.mounts() {
            // of two on one folder the later one is seen
            if inside(path, &m.folder) && best.as_ref().is_none_or(|b| m.folder.len() >= b.folder.len()) {
                best = Some(m);
            }
        }
        let Some(m) = best else { return Value::Null };
        if m.kind == "fuse.gvfsd-fuse" && path != m.folder {
            // the file manager's network folders, all in one mount
            let first = path[m.folder.len()..].trim_matches('/').split('/').next().unwrap_or("");
            return json!([crate::text::join(&m.folder, first), m.device]);
        }
        let mut device = m.device;
        if device.starts_with("/dev/") {
            // sdb1 may be another stick tomorrow
            let real = realpath(&device);
            let id = std::fs::read_dir("/dev/disk/by-uuid").ok().and_then(|ids| {
                ids.flatten().find(|e| realpath(&e.path().to_string_lossy()) == real).map(|e| e.file_name())
            });
            device = id.map_or(device, |i| i.to_string_lossy().into_owned());
        }
        json!([m.folder, device])
    }

    pub fn is_here(&self, drive: &Value, path: &str) -> bool {
        match drive.get(0).and_then(Value::as_str) {
            // not known: a drive's folder usually goes with it
            None => Path::new(crate::text::dirname(path)).is_dir(),
            Some(folder) => Path::new(folder).is_dir() && self.drive_of(folder) == *drive,
        }
    }
}

/// [inode, creation time in ns] of a folder: stays when it is renamed, differs for a copy, another drive or
/// the empty folder a drive is mounted on. The time is 0 where it isn't recorded.
pub fn folder_id(path: &str) -> Value {
    let Ok(meta) = std::fs::metadata(path) else { return Value::Null };
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    let created = meta.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    json!([inode, created.map_or(0, |d| d.as_nanos() as u64)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_table() {
        let text = "22 1 0:20 / /mnt/my\\040stick rw - vfat /dev/sdb1 rw\n23 1 0:21 / /auto rw - autofs x rw\n";
        let got = parse_mounts(text);
        assert_eq!(got, [Mount { folder: "/mnt/my stick".into(), kind: "vfat".into(), device: "/dev/sdb1".into() }]);
    }

    #[test]
    fn inside_a_folder() {
        assert!(inside("/a/b", "/a/") && inside("/a", "/a") && inside("/a", "/"));
        assert!(!inside("/ab", "/a"));
    }
}
