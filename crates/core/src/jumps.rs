//! Notices when the book moves on its own. While playing, the place should move by about the time that passed times
//! the speed; a jump nobody asked for is logged and can be undone.
use std::io::Write;
use std::path::Path;

const THRESHOLD: f64 = 5.0;
/// A seek of our own this short ago explains any jump.
const OWN_SEEK_GRACE: f64 = 1.5;
const LOG_MAX_BYTES: u64 = 200_000;

#[derive(Debug, Default)]
pub struct JumpLogic {
    /// Time and place of the last look while playing.
    pub prev: Option<(f64, f64)>,
    last_seek: Option<f64>,
}

impl JumpLogic {
    pub fn seeked(&mut self, now: f64) {
        self.last_seek = Some(now);
        self.prev = None;
    }

    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// The unexplained jump in seconds, ahead if positive.
    pub fn sample(&mut self, now: f64, position: f64, playing: bool, rate: f64, slack: f64) -> Option<f64> {
        let prev = if playing { self.prev.replace((now, position)) } else { self.prev.take().and(None) }?;
        if self.last_seek.is_some_and(|s| now - s < OWN_SEEK_GRACE) {
            return None;
        }
        let dt = now - prev.0;
        if dt <= 0.0 || dt > 10.0 {
            return None; // the computer slept or was stuck: no telling
        }
        let jump = position - prev.1 - dt * rate;
        (jump > THRESHOLD + slack || jump < -THRESHOLD).then_some(jump)
    }
}

pub fn write_log(path: &Path, line: &str) {
    let write = || -> std::io::Result<()> {
        if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
            let old = std::fs::read(path)?;
            let half = String::from_utf8_lossy(&old[old.len() - LOG_MAX_BYTES as usize / 2..]).into_owned();
            crate::consts::write_atomic(path, half.as_bytes())?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(f, "{} {line}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"))
    };
    if let Err(e) = write() {
        log::debug!("jump log: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_jumps_nobody_asked_for() {
        let mut j = JumpLogic::default();
        assert_eq!(j.sample(0.0, 100.0, true, 2.0, 0.0), None);
        assert_eq!(j.sample(1.0, 102.0, true, 2.0, 0.0), None);
        assert_eq!(j.sample(2.0, 134.0, true, 2.0, 0.0), Some(30.0));
        j.seeked(2.5);
        assert_eq!(j.sample(3.0, 500.0, true, 2.0, 0.0), None);
        assert_eq!(j.sample(3.5, 900.0, true, 2.0, 0.0), None);
        assert_eq!(j.sample(60.0, 2000.0, true, 2.0, 0.0), None);
        assert_eq!(j.sample(61.0, 2000.0, false, 2.0, 0.0), None);
        assert_eq!(j.sample(62.0, 3000.0, true, 2.0, 0.0), None);
    }

    #[test]
    fn log_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("jumps.log");
        std::fs::write(&p, "x".repeat(250_000)).unwrap();
        write_log(&p, "a jump");
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.len() < 101_000 && text.ends_with(" a jump\n"));
    }
}
