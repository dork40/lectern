//! lectern.log, written as the Python version does: up to 1 MB, with three old ones.
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_BYTES: u64 = 1_000_000;

struct Logger {
    path: PathBuf,
    file: Mutex<Option<File>>,
    debug: bool,
}

impl Logger {
    fn numbered(&self, n: u32) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(format!(".{n}"));
        p.into()
    }

    fn open(&self) -> Option<File> {
        OpenOptions::new().create(true).append(true).open(&self.path).ok()
    }
}

impl Log for Logger {
    fn enabled(&self, m: &Metadata) -> bool {
        m.target().starts_with("lectern") || m.level() <= Level::Warn
    }

    fn log(&self, r: &Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let level = if r.level() == Level::Warn { "WARNING" } else { r.level().as_str() };
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S,%3f");
        let line = format!("{time} {level:7} {}: {}\n", r.target().replace("::", "."), r.args());
        if self.debug || r.level() <= Level::Warn {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if file.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() + line.len() as u64 > MAX_BYTES) {
            for n in (1..3).rev() {
                let _ = std::fs::rename(self.numbered(n), self.numbered(n + 1));
            }
            let _ = std::fs::rename(&self.path, self.numbered(1));
            *file = self.open();
        }
        if let Some(f) = file.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

pub fn set_up(state: &std::path::Path) {
    let _ = std::fs::create_dir_all(state);
    let debug = std::env::var_os("LECTERN_DEBUG").is_some_and(|v| !v.is_empty());
    let mut logger = Logger { path: state.join("lectern.log"), file: Mutex::new(None), debug };
    logger.file = Mutex::new(logger.open());
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(if debug { LevelFilter::Debug } else { LevelFilter::Info });
    }
}
