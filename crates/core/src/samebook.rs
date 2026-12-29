//! Is what lies in a known book's place now still that book? Only a clear no lets the listener's place go to rest;
//! other tags, another edition or another format are the same book, and so is everything where there is no telling.
use crate::db::{Scanned, StoredRow};
use crate::drives::inside;
use crate::metadata;
use crate::models::folder_of;
use crate::pyjson::loads;
use crate::text::{basename, casefold, stem};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

// letters and numbers as Python's \w has them: without the marks that Rust's includes
static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+").expect("a valid pattern"));
static NAME_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").expect("a valid pattern"));
static DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Nd}").expect("a valid pattern"));

/// Words that say nothing about which book it is.
static NO_NAME: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "unknown untitled title album artist artists author authors various audio audiobook audiobooks book \
     books new file copy recording download track tracks chapter chapters part parts disc disk volume edition unabridged \
     abridged opening ending closing credits intro introduction prologue epilogue preface foreword kbps \
     unbekannt horbuch kapitel teil ungekurzt gekurzt chapitre partie piste inconnu capitulo parte desconocido"
        .split_whitespace()
        .collect()
});

pub(crate) fn field<'a>(row: &'a StoredRow, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn number(row: &StoredRow, key: &str) -> f64 {
    row.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// What the listener wrote in place of a tag.
fn own(row: &StoredRow, key: &str) -> String {
    let all = loads(field(row, "overrides")).unwrap_or_default();
    all[key].as_str().unwrap_or("").to_string()
}

/// Path and length of the audio files. None if they can't be read.
fn tracks(row: &StoredRow) -> Option<Vec<(String, f64)>> {
    let text = Some(field(row, "tracks")).filter(|t| !t.is_empty()).unwrap_or("[]");
    let track = |t: &Value| Some((t["path"].as_str()?.to_string(), t["duration"].as_f64()?));
    loads(text).ok()?.as_array()?.iter().map(track).collect()
}

/// How many of the new files were there before, or None if there is no telling.
fn as_before(old: &StoredRow, new: &Scanned) -> Option<usize> {
    let before = tracks(old)?;
    Some(new.tracks.iter().filter(|t| before.iter().any(|(p, d)| *p == t.path && *d == t.duration)).count())
}

fn words(text: &str) -> HashSet<String> {
    let text = casefold(text);
    WORDS.find_iter(&text).map(|m| m.as_str().to_string()).collect()
}

/// The words of a book's title, or None if it only comes from the name of the file or folder.
fn title_words(path: &str, root: &str, title: &str) -> Option<HashSet<String>> {
    let path = folder_of(path);
    let guess = metadata::guess_from_path(path, root).title.unwrap_or_default();
    if title == metadata::split_series_suffix(&guess).0 || title == stem(path) || title == basename(path) {
        return None;
    }
    Some(words(title)).filter(|w| !w.is_empty())
}

fn title_words_of(row: &StoredRow) -> Option<HashSet<String>> {
    title_words(field(row, "path"), field(row, "root"), field(row, "title"))
}

/// True if the titles in the files are those of two books, false if they may be the same one ("Winter", "Winter
/// (Unabridged)"), None if there is no telling.
pub fn other_title(old: &StoredRow, new: &Scanned) -> Option<bool> {
    let now = title_words(&new.path, &new.root, &new.title);
    let own = words(&own(old, "title"));
    if let Some(now) = &now
        && !own.is_empty()
        && (own.is_subset(now) || now.is_subset(&own))
    {
        return Some(false); // the listener had corrected it
    }
    let (now, before) = (now?, title_words_of(old)?);
    Some(!(before.is_subset(&now) || now.is_subset(&before)))
}

/// True if the audio can't be the same with other tags or in another format.
pub fn other_audio(old: &StoredRow, new: &Scanned) -> bool {
    let (a, b) = (number(old, "duration"), new.duration);
    as_before(old, new) == Some(0) && a.min(b) > 0.0 && (a - b).abs() > 0.01 * a.max(b)
}

/// The words that tell a title or name from others: no numbers, accents, short or general words.
fn name_words(text: &str) -> Vec<String> {
    let text: String = text.nfkd().filter(|c| canonical_combining_class(*c) == 0).collect();
    let text = casefold(&text);
    let all = NAME_WORDS.find_iter(&text).map(|m| m.as_str());
    let words: Vec<String> = all.filter(|w| !NO_NAME.contains(w) && !DIGIT.is_match(w)).map(str::to_string).collect();
    let long: Vec<String> = words.iter().filter(|w| w.chars().count() > 3).cloned().collect();
    if long.is_empty() { words } else { long }
}

/// How many letters two words have in common, as Python's difflib counts them.
fn common(a: &[char], b: &[char]) -> usize {
    let (mut best, mut at) = (0, (0, 0));
    let mut before = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        let mut row = vec![0; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            if x == y {
                row[j + 1] = before[j] + 1;
                if row[j + 1] > best {
                    best = row[j + 1];
                    at = (i + 1 - best, j + 1 - best);
                }
            }
        }
        before = row;
    }
    if best == 0 {
        return 0;
    }
    best + common(&a[..at.0], &b[..at.1]) + common(&a[at.0 + best..], &b[at.1 + best..])
}

fn alike(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    2.0 * common(&a, &b) as f64 / (a.len() + b.len()) as f64 >= 0.8
}

/// How many words of `a` are in `b`, give or take a letter.
fn shared(a: &[String], b: &[String]) -> usize {
    a.iter().filter(|x| b.iter().any(|y| alike(x, y))).count()
}

/// For two lists of name_words: true unless they clearly name two things.
fn may_be_same_name(a: &[String], b: &[String]) -> bool {
    let (one, two) = (a.concat(), b.concat());
    let latin = |s: &str| s.bytes().any(|c| c.is_ascii_lowercase());
    if two.contains(&one) || one.contains(&two) || latin(&one) != latin(&two) {
        return true; // part of the other, or written in other letters
    }
    let (a, b) = if b.len() < a.len() { (b, a) } else { (a, b) };
    shared(a, b) * 2 > a.len()
}

/// True only if it is clear that a different book was saved over the files of `old`: the files say title and author,
/// the title has nothing to do with the one before, and the length is another one too.
pub fn another_book(old: &StoredRow, new: &Scanned) -> bool {
    let (a, b) = (number(old, "duration"), new.duration);
    if !other_audio(old, new) || (a - b).abs() <= 0.05 * a.max(b) {
        return false;
    }
    let author = Some(own(old, "author")).filter(|a| !a.is_empty()).unwrap_or_else(|| field(old, "author").into());
    if name_words(&new.tagged.author).is_empty() || name_words(&author).is_empty() {
        return false;
    }
    let named = |titles: &[&str]| -> Vec<Vec<String>> {
        titles.iter().map(|t| name_words(t)).filter(|w| !w.is_empty()).collect()
    };
    let before = named(&[field(old, "title"), &own(old, "title")]);
    let now = named(&new.tagged.titles.iter().map(String::as_str).collect::<Vec<_>>());
    if before.is_empty() || now.is_empty() || before.iter().any(|x| now.iter().any(|y| may_be_same_name(x, y))) {
        return false;
    }
    let (path, root) = (folder_of(field(old, "path")), field(old, "root"));
    if title_words_of(old).is_none() && before[0].len() < 2 {
        // called like the file: that may be anything, unless there were tags
        let g = metadata::guess_from_path(path, root);
        let guessed = [("author", g.author), ("narrator", g.narrator), ("series", g.series), ("year", g.year)];
        if guessed.iter().all(|(k, g)| ["", g.as_deref().unwrap_or("")].contains(&field(old, k))) {
            return false;
        }
    }
    let below =
        if !root.is_empty() && inside(path, root) { path.strip_prefix(root.trim_end_matches('/')) } else { None };
    let names = below.unwrap_or_else(|| basename(path)).split('/').map(name_words).collect::<Vec<_>>();
    // the file was called like the new title all along: the tags were wrong before
    !now.iter().any(|w| names.iter().any(|name| shared(w, name) == w.len()))
}

/// True if the files are probably still being replaced: unreadable, or only some of them are others.
pub fn half_written(old: &StoredRow, new: &Scanned) -> bool {
    new.duration == 0.0 || as_before(old, new).is_some_and(|n| 0 < n && n < new.tracks.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_in_common_like_difflib() {
        let n = |a: &str, b: &str| common(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        assert_eq!((n("winter", "wintr"), n("abxcd", "abcd"), n("", "a"), n("tide", "diet")), (5, 4, 0, 1));
        assert!(alike("winter", "wintr") && !alike("winter", "summer"));
    }

    #[test]
    fn names_without_what_every_book_has() {
        assert_eq!(name_words("Hörbuch: Die Straße 2 (Ungekürzt)"), ["strasse"]);
        assert_eq!(name_words("It"), ["it"]);
        assert!(name_words("Track 01").is_empty());
        let same = |a: &str, b: &str| may_be_same_name(&name_words(a), &name_words(b));
        assert!(same("The Winter Road", "Winterroad") && same("The Winter Road", "Зимняя дорога"));
        assert!(!same("The Winter Road", "Summer Fields"));
    }
}
