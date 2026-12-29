use std::path::PathBuf;

/// Built with the feature `preview` it is another program with folders of its own, to be tried beside the installed one
/// (scripts/preview.py). It can't change audio files.
pub const PREVIEW: bool = cfg!(feature = "preview");
pub const APP_ID: &str = if PREVIEW { "io.github.dork40.Lectern.Preview" } else { ICON };
pub const APP_NAME: &str = if PREVIEW { "Lectern Preview" } else { "Lectern" };
/// Also the name of its folders.
pub const APP_SLUG: &str = if PREVIEW { "lectern-preview" } else { "lectern" };
pub const ICON: &str = "io.github.dork40.Lectern";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Higher when the rules for scanning change: every library is then read once more. Shared with the Python version.
pub const SCAN_VERSION: i64 = 4;

pub const AUDIO_EXTS: [&str; 7] = [".m4b", ".m4a", ".mp3", ".ogg", ".oga", ".opus", ".flac"];
pub const IMAGE_EXTS: [&str; 4] = [".jpg", ".jpeg", ".png", ".webp"];
pub const COVER_NAMES: [&str; 6] = ["cover", "folder", "front", "album", "art", "poster"];

/// Where Lectern keeps its files. The same places as the Python version.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub state: PathBuf,
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

fn base(var: &str, fallback: &str) -> PathBuf {
    let set = std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    set.unwrap_or_else(|| home().join(fallback)).join(APP_SLUG)
}

impl Dirs {
    pub fn from_env() -> Self {
        Self {
            data: base("XDG_DATA_HOME", ".local/share"),
            cache: base("XDG_CACHE_HOME", ".cache"),
            state: base("XDG_STATE_HOME", ".local/state"),
        }
    }

    pub fn db(&self) -> PathBuf {
        self.data.join("library.db")
    }

    pub fn covers(&self) -> PathBuf {
        self.cache.join("covers")
    }

    pub fn thumbs(&self) -> PathBuf {
        self.cache.join("thumbs")
    }

    pub fn albums(&self) -> PathBuf {
        self.cache.join("albums.json")
    }

    pub fn create(&self) -> std::io::Result<()> {
        for d in [&self.data, &self.cache, &self.state, &self.covers(), &self.thumbs()] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

/// Write a file so that there is always a whole one: the old or the new.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let done = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}
