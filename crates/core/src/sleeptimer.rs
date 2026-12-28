//! When the sleep timer ends and how it fades. No clock and no player in here: times come in as seconds.
use crate::models::Chapter;

pub const PRESETS: [i64; 6] = [5, 10, 15, 30, 45, 60];
pub const EXTEND_SECONDS: f64 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Duration,
    Chapter,
}

#[derive(Debug, Default)]
pub struct TimerLogic {
    pub mode: Option<Mode>,
    fade_seconds: f64,
    /// Seconds left when it was last paused.
    left: f64,
    /// When it last went on; None while paused.
    started: Option<f64>,
    pub chapter: Option<usize>,
}

impl TimerLogic {
    pub fn active(&self) -> bool {
        self.mode.is_some()
    }

    pub fn start_duration(&mut self, now: f64, seconds: f64, fade_seconds: f64, running: bool) {
        self.mode = Some(Mode::Duration);
        self.fade_seconds = fade_seconds.max(0.0);
        self.left = seconds.max(0.0);
        self.started = running.then_some(now);
    }

    pub fn start_end_of_chapter(&mut self, chapter: Option<usize>, fade_seconds: f64) {
        self.mode = Some(Mode::Chapter);
        self.fade_seconds = fade_seconds.max(0.0);
        self.chapter = chapter;
        self.started = None;
    }

    pub fn cancel(&mut self) {
        self.mode = None;
        self.started = None;
    }

    pub fn pause(&mut self, now: f64) {
        if self.mode == Some(Mode::Duration) && self.started.is_some() {
            self.left = self.left_now(now);
            self.started = None;
        }
    }

    pub fn resume(&mut self, now: f64) {
        if self.mode == Some(Mode::Duration) {
            self.started.get_or_insert(now);
        }
    }

    fn left_now(&self, now: f64) -> f64 {
        self.started.map_or(self.left, |s| self.left - (now - s))
    }

    /// Seconds of real time left. `chapter_left`: real time until the chapter ends, at the speed it plays.
    pub fn remaining(&self, now: f64, chapter_left: Option<f64>) -> Option<f64> {
        self.mode.map(|m| match m {
            Mode::Duration => self.left_now(now).max(0.0),
            Mode::Chapter => chapter_left.unwrap_or(0.0).max(0.0),
        })
    }

    /// Add time. A chapter timer becomes a plain countdown from what it has left.
    pub fn extend(&mut self, now: f64, seconds: f64, chapter_left: Option<f64>) {
        if let Some(left) = self.remaining(now, chapter_left) {
            let running = self.mode == Some(Mode::Chapter) || self.started.is_some();
            self.start_duration(now, left + seconds, self.fade_seconds, running);
        }
    }

    /// Volume (0 to 1) for the fade-out.
    pub fn fade_level(&self, remaining: f64) -> f64 {
        if self.fade_seconds <= 0.0 || remaining >= self.fade_seconds {
            return 1.0;
        }
        (remaining / self.fade_seconds).max(0.0).powi(2) // sounds smoother than a straight line
    }

    pub fn expired(&self, now: f64, chapter_left: Option<f64>, chapter: Option<usize>) -> bool {
        match self.mode {
            Some(Mode::Duration) => self.left_now(now) <= 0.0,
            Some(Mode::Chapter) => {
                chapter.is_some_and(|c| Some(c) != self.chapter) || chapter_left.is_some_and(|l| l <= 0.25)
            }
            None => false,
        }
    }
}

/// How the listener wants to go back when the timer ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rewind {
    Seconds(f64),
    /// To where the timer was started, if that was in this book.
    Whole(Option<f64>),
}

/// The place to stop at. A chapter timer first goes exactly to the end of its chapter.
pub fn stop_position(position: f64, ended_chapter: Option<&Chapter>, rewind: Rewind, otherwise: f64) -> f64 {
    let at = ended_chapter.map_or(position, |c| c.end);
    match rewind {
        Rewind::Whole(Some(start)) => start.min(at),
        Rewind::Whole(None) => (at - otherwise).max(0.0),
        Rewind::Seconds(s) => (at - s.max(0.0)).max(0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_only_while_playing() {
        let mut t = TimerLogic::default();
        t.start_duration(0.0, 60.0, 0.0, true);
        assert_eq!(t.remaining(20.0, None), Some(40.0));
        t.pause(20.0);
        assert_eq!(t.remaining(500.0, None), Some(40.0));
        t.resume(500.0);
        assert!(!t.expired(539.0, None, None));
        assert!(t.expired(540.0, None, None));
    }

    #[test]
    fn end_of_chapter() {
        let mut t = TimerLogic::default();
        t.start_end_of_chapter(Some(3), 30.0);
        assert!(!t.expired(0.0, Some(10.0), Some(3)));
        assert!(t.expired(0.0, Some(0.2), Some(3)));
        assert!(t.expired(0.0, Some(100.0), Some(4)));
    }

    #[test]
    fn extending_a_chapter_timer_makes_it_a_countdown() {
        let mut t = TimerLogic::default();
        t.start_end_of_chapter(Some(0), 0.0);
        t.extend(0.0, EXTEND_SECONDS, Some(100.0));
        assert_eq!((t.mode, t.remaining(10.0, None)), (Some(Mode::Duration), Some(390.0)));
        t.cancel();
        t.extend(0.0, EXTEND_SECONDS, None);
        assert!(!t.active());
    }

    #[test]
    fn fades_smoothly() {
        let mut t = TimerLogic::default();
        t.start_duration(0.0, 60.0, 30.0, true);
        assert_eq!((t.fade_level(45.0), t.fade_level(15.0), t.fade_level(0.0)), (1.0, 0.25, 0.0));
    }

    #[test]
    fn where_it_stops() {
        let c = Chapter { title: "One".into(), start: 0.0, end: 100.0 };
        assert_eq!(stop_position(99.8, Some(&c), Rewind::Seconds(30.0), 0.0), 70.0);
        assert_eq!(stop_position(500.0, None, Rewind::Whole(Some(200.0)), 30.0), 200.0);
        assert_eq!(stop_position(500.0, None, Rewind::Whole(None), 30.0), 470.0);
        assert_eq!(stop_position(10.0, None, Rewind::Seconds(30.0), 0.0), 0.0);
    }
}
