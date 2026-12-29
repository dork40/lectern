//! Listening statistics.
use chrono::{Days, NaiveDate};
use std::collections::{HashMap, HashSet};

/// Days in a row with listening, up to today (or yesterday, if today hasn't started yet).
pub fn streak(days: &[String], today: NaiveDate) -> usize {
    let have: HashSet<NaiveDate> = days.iter().filter_map(|d| d.parse().ok()).collect();
    let start = if have.contains(&today) { Some(today) } else { today.pred_opt() };
    std::iter::successors(start, |d| d.pred_opt()).take_while(|d| have.contains(d)).count()
}

/// The last n days, oldest first, with zeros for days without listening.
pub fn last_days(by_day: &HashMap<String, f64>, n: u64, today: NaiveDate) -> Vec<(NaiveDate, f64)> {
    (0..n)
        .rev()
        .filter_map(|i| today.checked_sub_days(Days::new(i)))
        .map(|d| (d, by_day.get(&d.to_string()).copied().unwrap_or(0.0)))
        .collect()
}

pub fn hours_minutes(seconds: f64) -> String {
    let s = seconds as i64;
    if s >= 3600 { format!("{} h {} min", s / 3600, s % 3600 / 60) } else { format!("{} min", s % 3600 / 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn streaks() {
        let days: Vec<String> = ["2026-01-01", "2026-01-03", "2026-01-04", "2026-01-05"].map(String::from).into();
        assert_eq!(streak(&days, day("2026-01-05")), 3);
        assert_eq!(streak(&days, day("2026-01-06")), 3);
        assert_eq!(streak(&days, day("2026-01-07")), 0);
        assert_eq!(streak(&[], day("2026-01-07")), 0);
    }

    #[test]
    fn last_days_zero_filled_oldest_first() {
        let by_day = HashMap::from([("2026-03-01".to_string(), 90.0)]);
        let got = last_days(&by_day, 3, day("2026-03-02"));
        assert_eq!(got, [(day("2026-02-28"), 0.0), (day("2026-03-01"), 90.0), (day("2026-03-02"), 0.0)]);
        assert_eq!((hours_minutes(59.0), hours_minutes(3725.0)), ("0 min".into(), "1 h 2 min".into()));
    }
}
