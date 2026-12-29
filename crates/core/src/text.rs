//! Text rules shared by the whole app. They follow Python's to the letter where stored data depends on them.
use crate::unicode::{FOLD, ZEROS};

/// Python's `str.casefold`.
pub fn casefold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match FOLD.binary_search_by_key(&c, |p| p.0) {
            Ok(i) => out.push_str(FOLD[i].1),
            Err(_) => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Python's `str.strip`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// The value of a decimal digit of any script.
pub(crate) fn digit(c: char) -> Option<u8> {
    if c.is_ascii() {
        return c.to_digit(10).map(|d| d as u8);
    }
    let i = ZEROS.partition_point(|z| *z <= c).checked_sub(1)?;
    let d = c as u32 - ZEROS[i] as u32;
    (d < 10).then_some(d as u8)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Piece {
    /// Length and digits without leading zeros: compares like the number, however long it is.
    Number(usize, Vec<u8>),
    Text(String),
}

/// Sort key that puts "Part 2" before "Part 10". Text and numbers take turns, as in Python's version.
pub fn natural_key(s: &str) -> Vec<Piece> {
    let (mut out, mut text, mut number) = (Vec::new(), String::new(), Vec::new());
    let end = |number: &mut Vec<u8>, out: &mut Vec<Piece>| {
        let n: Vec<u8> = number.drain(..).skip_while(|d| *d == 0).collect();
        out.push(Piece::Number(n.len(), n));
    };
    for c in s.chars() {
        if let Some(d) = digit(c) {
            if number.is_empty() {
                out.push(Piece::Text(casefold(&std::mem::take(&mut text))));
            }
            number.push(d);
        } else {
            if !number.is_empty() {
                end(&mut number, &mut out);
            }
            text.push(c);
        }
    }
    if !number.is_empty() {
        end(&mut number, &mut out);
    }
    out.push(Piece::Text(casefold(&text)));
    out
}

pub fn format_time(seconds: f64, force_hours: bool) -> String {
    let s = seconds.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 || force_hours { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// "7 h 12 min"
pub fn format_duration(seconds: f64) -> String {
    let s = seconds as i64;
    let (h, m) = (s.div_euclid(3600), s.rem_euclid(3600) / 60);
    match (h, m) {
        (0, 0) => format!("{s} s"),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Python's `os.path.splitext`: the ending includes its dot, a leading dot doesn't start one.
pub fn splitext(path: &str) -> (&str, &str) {
    let name = path.rfind('/').map_or(0, |i| i + 1);
    match path[name..].rfind('.') {
        Some(dot) if path[name..name + dot].chars().any(|c| c != '.') => path.split_at(name + dot),
        _ => (path, ""),
    }
}

/// The last component of a path.
pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Python's `os.path.dirname`.
pub fn dirname(path: &str) -> &str {
    let head = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let cut = head.trim_end_matches('/');
    if cut.is_empty() { head } else { cut }
}

/// The file name without its ending.
pub fn stem(path: &str) -> &str {
    splitext(basename(path.trim_end_matches('/'))).0
}

pub fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() || folder.ends_with('/') { format!("{folder}{name}") } else { format!("{folder}/{name}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort() {
        let mut v = vec!["Part 10", "part 2", "Part 1", "Part 02b"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, ["Part 1", "part 2", "Part 02b", "Part 10"]);
        assert!(natural_key("a99999999999999999999999") < natural_key("a100000000000000000000000"));
        assert!(natural_key("٢") < natural_key("١٠"));
    }

    #[test]
    fn casefold_like_python() {
        assert_eq!(casefold("Straße ẞ ﬁ ΑΣ"), "strasse ss fi ασ");
        assert_eq!(casefold("İ"), "i\u{307}");
    }

    #[test]
    fn times_and_durations() {
        assert_eq!(format_time(59.9, false), "0:59");
        assert_eq!(format_time(3600.0, false), "1:00:00");
        assert_eq!(format_time(-3.0, true), "0:00:00");
        assert_eq!(format_duration(25920.0), "7 h 12 min");
        assert_eq!(format_duration(7200.0), "2 h");
        assert_eq!(format_duration(61.0), "1 min");
        assert_eq!(format_duration(9.0), "9 s");
    }

    #[test]
    fn paths_like_python() {
        assert_eq!(splitext("/a.b/c"), ("/a.b/c", ""));
        assert_eq!(splitext("/a/.hidden"), ("/a/.hidden", ""));
        assert_eq!(splitext("x.tar.gz"), ("x.tar", ".gz"));
        assert_eq!((dirname("/a/b"), dirname("/a"), dirname("a")), ("/a", "/", ""));
        assert_eq!(stem("/books/Dune.m4b"), "Dune");
    }
}
