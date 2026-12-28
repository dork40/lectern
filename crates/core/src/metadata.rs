//! What Lectern makes of tags, file names, chapter files and images.
use crate::consts::{AUDIO_EXTS, COVER_NAMES, IMAGE_EXTS};
use crate::pyjson::float_repr;
use crate::tags::{self, Cover, Tags};
use crate::text::{basename, casefold, join, natural_key, splitext, stem, strip};
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).expect("a valid pattern"));
    };
}

/// (start in seconds, title)
pub type Marks = Vec<(f64, String)>;

#[derive(Debug, Default, Clone)]
pub struct FileInfo {
    pub path: String,
    pub duration: f64,
    pub tags: Tags,
    pub chapters: Marks,
    pub cover: Option<Cover>,
}

/// Read one audio file. A damaged one gives an empty result.
pub fn read_file(path: &str) -> FileInfo {
    let raw = tags::read(path).unwrap_or_else(|e| {
        log::warn!("cannot read tags of {path}: {e}");
        tags::Raw::default()
    });
    FileInfo {
        path: path.into(),
        chapters: clean_chapters(raw.chapters, raw.duration),
        duration: raw.duration,
        tags: raw.tags,
        cover: raw.cover,
    }
}

// ---------------------------------------------------------------- chapters
re!(TIMESTAMP, r"^(?:(\d+):)?(\d+):(\d+(?:[.,]\d+)?)$");

/// "01:02:03.500", "02:03" or "123.5" in seconds.
pub fn parse_timestamp(text: &str) -> Option<f64> {
    let text = strip(text);
    if let Some(m) = TIMESTAMP.captures(text) {
        let n = |i: usize| m.get(i).map_or(Some(0.0), |g| g.as_str().replace(',', ".").parse::<f64>().ok());
        return Some(n(1)? * 3600.0 + n(2)? * 60.0 + n(3)?);
    }
    text.parse().ok()
}

/// CHAPTERxxx and CHAPTERxxxNAME comments. The first value of a key counts.
pub fn parse_vorbis_chapters(comments: &[(String, String)]) -> Marks {
    let get = |key: &str| comments.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
    let mut keys: Vec<String> = comments.iter().map(|(k, _)| k.to_ascii_uppercase()).collect();
    keys.sort();
    keys.dedup();
    let mut out = Marks::new();
    for key in keys {
        let Some(digits) =
            key.strip_prefix("CHAPTER").filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        if let Some(start) = get(&key).and_then(parse_timestamp) {
            let number = digits.trim_start_matches('0');
            let fallback = || format!("Chapter {}", if number.is_empty() { "0" } else { number });
            let title = get(&format!("{key}NAME")).filter(|t| !t.is_empty()).map_or_else(fallback, str::to_string);
            out.push((start, title));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out
}

/// Sort, drop doubles and those after the end, and let the first one start at 0.
pub fn clean_chapters(mut chapters: Marks, duration: f64) -> Marks {
    chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Marks::new();
    for (start, title) in chapters {
        if (duration != 0.0 && start >= duration) || out.last().is_some_and(|l| (l.0 - start).abs() < 0.01) {
            continue;
        }
        let title = strip(&title);
        let title = if title.is_empty() { format!("Chapter {}", out.len() + 1) } else { title.to_string() };
        out.push((start.max(0.0), title));
    }
    match out.first_mut() {
        Some(first) if first.0 > 0.5 => out.insert(0, (0.0, "Introduction".into())),
        Some(first) => first.0 = 0.0,
        None => {}
    }
    out
}

/// (lowercase name, name) of the chapters files among the names of a folder.
pub fn chapters_files(names: &[String]) -> Vec<(String, String)> {
    names.iter().map(|n| (n.to_lowercase(), n.clone())).filter(|(l, _)| l.ends_with("chapters.txt")).collect()
}

/// The chapters file of a book in one file: `<book>.chapters.txt`, or `chapters.txt` if the folder holds only
/// this book. `beside` is chapters_files of the folder.
pub fn find_chapters_file(audio: &str, exclusive: bool, beside: &[(String, String)]) -> Option<String> {
    let folder = crate::text::dirname(audio);
    let own = format!("{}.chapters.txt", splitext(basename(audio)).0.to_lowercase());
    let find = |want: &str| beside.iter().rev().find(|(l, _)| l == want).map(|(_, n)| join(folder, n));
    find(&own).or_else(|| if exclusive { find("chapters.txt") } else { None })
}

re!(CHAPTER_LINE, r"^\s*(\d+:\d{1,2}(?::\d{1,2})?(?:[.,]\d+)?)\s+(.*\S)\s*$");
re!(GENERIC_TITLE, r"(?i)^(?:chapter|track|part)?\s*\d+$");

/// `H:MM:SS[.mmm] Title` or `MM:SS Title` per line; minutes may pass 99.
pub fn parse_chapters_text(text: &str) -> Marks {
    let ends = |c: char| {
        matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}')
    };
    let line = |l: &str| {
        let m = CHAPTER_LINE.captures(l)?;
        let parts = m[1].replace(',', ".");
        let seconds = parts.split(':').try_fold(0.0, |s, p| p.parse::<f64>().ok().map(|p| s * 60.0 + p))?;
        Some((seconds, m[2].to_string()))
    };
    text.split(ends).filter_map(line).collect()
}

pub fn read_chapters_file(path: &str) -> Marks {
    let Ok(data) = std::fs::read(path) else { return vec![] };
    parse_chapters_text(&String::from_utf8_lossy(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)))
}

/// Audible-style files number every mark "Chapter 1, 2, 3...", the credits included, so the app said "Chapter
/// 35" in the narrator's chapter 33. When every name is just a number: a first mark under a minute is the
/// opening credits, a last one under two minutes the end credits, a short one right after the opening the
/// introduction, and the rest are numbered from 1.
pub fn name_credits(chapters: Marks, duration: f64) -> Marks {
    if chapters.len() < 4 || !chapters.iter().all(|(_, t)| GENERIC_TITLE.is_match(strip(t))) {
        return chapters;
    }
    let ends = chapters[1..].iter().map(|c| c.0).chain([duration]);
    let lengths: Vec<f64> = chapters.iter().zip(ends).map(|(c, e)| e - c.0).collect();
    let last = chapters.len() - 1;
    let (opening, ending) = (lengths[0] < 60.0, lengths[last] < 120.0);
    if !opening && !ending {
        return chapters;
    }
    let intro = opening && lengths[1] < 300.0 && lengths[2] >= 300.0;
    let mut n = 0;
    let name = |(i, (start, _)): (usize, (f64, String))| {
        let title = match i {
            0 if opening => "Opening credits".into(),
            1 if intro => "Introduction".into(),
            _ if i == last && ending => "End credits".into(),
            _ => {
                n += 1;
                format!("Chapter {n}")
            }
        };
        (start, title)
    };
    chapters.into_iter().enumerate().map(name).collect()
}

// ------------------------------------------------------------------- names
re!(JUNK, r"(?i)\s*[\(\[](?:unabridged|abridged|audiobook|mp3|m4b|\d+\s*k(?:bps)?|retail)[\)\]]");
re!(YEAR, r"\s*[\(\[]((?:19|20)\d\d)[\)\]]");
re!(BOOK_NUMBER, r"(?i)^(?:book|vol(?:ume)?|part|#)\.?\s*(\d+(?:\.\d+)?)\s*(?:[-:._]\s*|\s+)(.+)$");
re!(LEADING_NUMBER, r"^(\d{1,3}(?:\.\d+)?)\s*(?:[-._:)]\s*|\s+-\s+)(.+)$|^(0\d)\s+(\D.*)$");
re!(NARRATED, r"(?i)\s*[\(\[]?\s*(?:narrated|read)\s+by\s+([^\)\]]+)[\)\]]?\s*$");
re!(SERIES_NUMBER, r"(?i)^(.*?)[\s,]*(?:book|vol(?:ume)?|#)?\s*(\d+(?:\.\d+)?)$");
re!(SPACES, r"\s+");
re!(DASHES, r"\s+[-–—]\s+");
re!(ONLY_BOOK_NUMBER, r"(?i)^(?:book|vol(?:ume)?|#)\.?\s*\d+(?:\.\d+)?$");
re!(
    SERIES_SUFFIX,
    r"(?i)\s*[\(\[]\s*([^()\[\]]+?)[,:]?\s+(?:book|volume|vol\.?|part|#)\s*(\d+(?:\.\d+)?)\s*[\)\]]\s*$"
);
re!(GENERIC_DIR, r"(?i)^(?:audiobooks?|books|library|media|new|unsorted|downloads?)$");
re!(TRACK_NUMBER, r"^\d{1,3}\s*[-._)]\s*(.+)$");

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Guess {
    pub title: Option<String>,
    pub author: Option<String>,
    pub narrator: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<String>,
    pub year: Option<String>,
}

fn index(s: &str) -> String {
    match s.parse::<f64>() {
        Ok(f) if f.fract() == 0.0 => format!("{f}"),
        Ok(f) => float_repr(f),
        Err(_) => s.into(),
    }
}

/// "Book 3 - Title", "03 - Title" or "03 Title" -> ("3", "Title")
fn split_number(text: &str) -> Option<(String, String)> {
    let m = BOOK_NUMBER.captures(text).or_else(|| LEADING_NUMBER.captures(text))?;
    let mut groups = m.iter().skip(1).flatten().map(|g| g.as_str());
    Some((index(groups.next()?), strip(groups.next()?).into()))
}

/// Author, title, series and more from a file or folder name, e.g. "Author - Series 3 - Title (2019)".
pub fn parse_name(name: &str) -> Guess {
    let mut info = Guess::default();
    let mut name = strip(&name.replace('_', " ")).to_string();
    if let Some(m) = YEAR.captures(&name) {
        info.year = Some(m[1].into());
        name = YEAR.replace_all(&name, "").into_owned();
    }
    name = JUNK.replace_all(&name, "").into_owned();
    if let Some(m) = NARRATED.captures(&name) {
        info.narrator = Some(strip(&m[1]).into());
        let start = m.get(0).map_or(0, |g| g.start());
        name.truncate(start);
    }
    name = SPACES.replace_all(&name, " ").trim_matches([' ', '-']).to_string();
    if let Some((number, rest)) = split_number(&name) {
        info.series_index = Some(number);
        name = rest;
    }
    let parts: Vec<&str> = DASHES.split(&name).map(strip).filter(|p| !p.is_empty()).collect();
    match parts[..] {
        [author, ref middle @ .., title] if !middle.is_empty() => {
            info.author = Some(author.into());
            let middle = middle.join(" - ");
            let series = SERIES_NUMBER.captures(&middle).filter(|m| !strip(&m[1]).is_empty());
            if let Some(m) = series {
                info.series = Some(m[1].trim_matches([' ', ',', '#']).into());
                info.series_index = Some(index(&m[2]));
            } else if let Some(m) = BOOK_NUMBER.captures(&format!("{middle} x")) {
                info.series_index = Some(index(&m[1]));
            } else {
                info.series = Some(middle);
            }
            info.title = Some(title.into());
        }
        [first, second] => {
            let numbered = format!("{second} x");
            let number = ONLY_BOOK_NUMBER.is_match(second).then(|| BOOK_NUMBER.captures(&numbered)).flatten();
            if let Some(m) = number {
                info.series = Some(first.into());
                info.series_index = Some(index(&m[1]));
                info.title = Some(first.into());
            } else {
                info.author = Some(first.into());
                info.title = Some(second.into());
            }
        }
        _ => info.title = Some(name.clone()),
    }
    if info.series_index.is_none()
        && let Some((number, title)) = info.title.as_deref().and_then(split_number)
    {
        info.series_index = Some(number);
        info.title = Some(title);
    }
    info
}

/// "Title: Subtitle (Some Series, Book 9)" -> ("Title: Subtitle", "Some Series", "9")
pub fn split_series_suffix(title: &str) -> (String, Option<(String, String)>) {
    match SERIES_SUFFIX.captures(title) {
        Some(m) if m.get(0).is_some_and(|g| g.start() > 0) => {
            let start = m.get(0).map_or(0, |g| g.start());
            let short = title[..start].trim_end_matches([' ', ':', '-']);
            (short.into(), Some((strip(&m[1]).into(), index(&m[2]))))
        }
        _ => (title.into(), None),
    }
}

/// The name, together with the folders Author/Series/Book above it.
pub fn guess_from_path(book: &str, root: &str) -> Guess {
    let name = basename(book.trim_end_matches('/'));
    let audio = AUDIO_EXTS.contains(&splitext(name).1.to_lowercase().as_str());
    let mut info = parse_name(if audio || Path::new(book).is_file() { stem(book) } else { name });
    let parts: Vec<&str> = match Path::new(book).strip_prefix(root) {
        Ok(rel) => rel.iter().filter_map(|c| c.to_str()).collect(),
        Err(_) => vec![name],
    };
    let parents: Vec<&str> =
        parts[..parts.len().saturating_sub(1)].iter().copied().filter(|p| !GENERIC_DIR.is_match(p)).collect();
    if let Some(first) = parents.first() {
        info.author.get_or_insert_with(|| first.to_string());
        if let (Some(second), None) = (parents.get(1), &info.series) {
            info.series = Some(parse_name(second).title.unwrap_or_else(|| second.to_string()));
        }
    }
    info
}

/// "01 - Intro" -> "Intro"; "Part 3" stays "Part 3".
pub fn clean_track_title(stem: &str) -> String {
    let s = stem.replace('_', " ");
    let short = TRACK_NUMBER.captures(&s).map(|m| m[1].to_string());
    strip(&short.unwrap_or(s)).into()
}

// ------------------------------------------------------------------ images
/// (lowercase name without ending, path) of the images in a folder.
pub type Images = Vec<(String, String)>;

pub fn images_in(folder: &str, names: &[String]) -> Images {
    let mut out = Images::new();
    for n in names {
        let (name, ext) = splitext(n);
        let path = join(folder, n);
        if IMAGE_EXTS.contains(&ext.to_lowercase().as_str()) && Path::new(&path).is_file() {
            let key = casefold(name);
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some(old) => old.1 = path,
                None => out.push((key, path)),
            }
        }
    }
    out
}

pub fn list_names(folder: &str) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(folder) else { return vec![] };
    dir.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()
}

/// The cover beside the audio. In a folder with only this book (`exclusive`) any image will do, the usual names
/// first; otherwise only one named like the book.
pub fn find_local_cover(name: Option<&str>, exclusive: bool, images: &Images) -> Option<String> {
    let get = |key: &str| images.iter().find(|(k, _)| k == key).map(|(_, p)| p.clone());
    if let Some(found) = name.filter(|n| !n.is_empty()).and_then(|n| get(&casefold(n))) {
        return Some(found);
    }
    if !exclusive || images.is_empty() {
        return None;
    }
    if let Some(found) = COVER_NAMES.iter().find_map(|n| get(n)) {
        return Some(found);
    }
    let mut sorted: Vec<&(String, String)> = images.iter().collect();
    sorted.sort_by_cached_key(|(_, p)| natural_key(basename(p)));
    if let Some((_, p)) = sorted.iter().find(|(k, _)| COVER_NAMES.iter().any(|n| k.contains(n))) {
        return Some(p.clone());
    }
    let mut best: Option<(u64, &String)> = None;
    for (_, p) in images {
        let size = std::fs::metadata(p).ok()?.len();
        if best.is_none_or(|(b, _)| size > b) {
            best = Some((size, p));
        }
    }
    best.map(|(_, p)| p.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(m: &[(f64, &str)]) -> Marks {
        m.iter().map(|(s, t)| (*s, t.to_string())).collect()
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_timestamp("01:02:03.500"), Some(3723.5));
        assert_eq!(parse_timestamp("02:03"), Some(123.0));
        assert_eq!(parse_timestamp(" 123.5 "), Some(123.5));
        assert_eq!(parse_timestamp("1:02:03,25"), Some(3723.25));
        assert_eq!(parse_timestamp("abc"), None);
    }

    #[test]
    fn vorbis_chapters_sorted_and_named() {
        let c =
            [("chapter002", "00:10:00"), ("chapter001", "0:0:0.000"), ("chapter001name", "Start"), ("title", "x")];
        let c = c.map(|(k, v)| (k.to_string(), v.to_string()));
        assert_eq!(parse_vorbis_chapters(&c), marks(&[(0.0, "Start"), (600.0, "Chapter 2")]));
    }

    #[test]
    fn chapters_are_cleaned() {
        let got = clean_chapters(marks(&[(50.0, " B "), (10.0, ""), (50.001, "again"), (500.0, "late")]), 100.0);
        assert_eq!(got, marks(&[(0.0, "Introduction"), (10.0, "Chapter 1"), (50.0, "B")]));
        assert_eq!(clean_chapters(marks(&[(0.3, "A")]), 0.0), marks(&[(0.0, "A")]));
    }

    #[test]
    fn chapters_text() {
        let t = "\n0:00 Opening\n# note\n 1:02:03.5  The  End \n125:10 Late\r\nnope 1:00\n";
        assert_eq!(parse_chapters_text(t), marks(&[(0.0, "Opening"), (3723.5, "The  End"), (7510.0, "Late")]));
    }

    #[test]
    fn chapters_file_saved_by_notepad_keeps_its_first_chapter() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.txt");
        std::fs::write(&p, b"\xef\xbb\xbf0:00 One\r\n1:00 Two\r\n").unwrap();
        assert_eq!(read_chapters_file(p.to_str().unwrap()), marks(&[(0.0, "One"), (60.0, "Two")]));
    }

    #[test]
    fn credits_are_named_and_the_rest_renumbered() {
        let m: Marks = [0.0, 20.0, 140.0, 1400.0, 2900.0]
            .iter()
            .enumerate()
            .map(|(i, s)| (*s, format!("Chapter {}", i + 1)))
            .collect();
        let titles: Vec<String> = name_credits(m.clone(), 2960.0).into_iter().map(|c| c.1).collect();
        assert_eq!(titles, ["Opening credits", "Introduction", "Chapter 1", "Chapter 2", "End credits"]);
        let mut real = m;
        real[2].1 = "The Storm".into();
        assert_eq!(name_credits(real.clone(), 2960.0), real);
    }

    #[test]
    fn names() {
        let g = |t, a: Option<&str>, s: Option<&str>, i: Option<&str>| {
            (Some(String::from(t)), a.map(String::from), s.map(String::from), i.map(String::from))
        };
        let p = |n| {
            let x = parse_name(n);
            (x.title, x.author, x.series, x.series_index)
        };
        assert_eq!(p("Frank Herbert - Dune"), g("Dune", Some("Frank Herbert"), None, None));
        assert_eq!(p("A - Saga 3 - T"), g("T", Some("A"), Some("Saga"), Some("3")));
        assert_eq!(p("Book 3 - The End"), g("The End", None, None, Some("3")));
        assert_eq!(p("03 Title"), g("Title", None, None, Some("3")));
        assert_eq!(p("1984"), g("1984", None, None, None));
        let x = parse_name("Title (2019) [Unabridged] (Narrated by Sam Reyes)");
        assert_eq!(
            (x.title.as_deref(), x.year.as_deref(), x.narrator.as_deref()),
            (Some("Title"), Some("2019"), Some("Sam Reyes"))
        );
    }

    #[test]
    fn series_suffix_and_track_titles() {
        assert_eq!(
            split_series_suffix("T: S (Some Series, Book 9)"),
            ("T: S".into(), Some(("Some Series".into(), "9".into())))
        );
        assert_eq!(split_series_suffix("Plain"), ("Plain".into(), None));
        assert_eq!((clean_track_title("01 - Intro"), clean_track_title("Part 3")), ("Intro".into(), "Part 3".into()));
    }

    #[test]
    fn folders_above_give_author_and_series() {
        let g = guess_from_path("/lib/Audiobooks/Jo Pike/Harbor/Book 2 - Lantern", "/lib");
        assert_eq!((g.title.as_deref(), g.author.as_deref()), (Some("Lantern"), Some("Jo Pike")));
        assert_eq!((g.series.as_deref(), g.series_index.as_deref()), (Some("Harbor"), Some("2")));
    }
}
