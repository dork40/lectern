//! Covers from the internet: iTunes, Open Library and Google Books, without keys. Only title and author are sent.
//! Everything here waits for the network, so it belongs on another thread than the window.
use crate::consts::VERSION;
use crate::covers::image_mime;
use crate::text::strip;
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// From this score on a cover is taken without asking.
pub const AUTO_PICK: f64 = 0.62;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Nothing could be reached at all.
    Offline(String),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (Self::Offline(e) | Self::Other(e)) = self;
        f.write_str(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    ITunes,
    OpenLibrary,
    GoogleBooks,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::ITunes, Self::OpenLibrary, Self::GoogleBooks];

    pub fn name(self) -> &'static str {
        match self {
            Self::ITunes => "iTunes",
            Self::OpenLibrary => "Open Library",
            Self::GoogleBooks => "Google Books",
        }
    }

    fn bonus(self) -> f64 {
        match self {
            Self::ITunes => 0.06,
            Self::OpenLibrary => 0.02,
            Self::GoogleBooks => 0.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Found {
    pub title: String,
    pub author: String,
    pub source: Source,
    pub thumb: String,
    /// The best first.
    pub full: Vec<String>,
    pub square: bool,
    pub score: f64,
}

// ------------------------------------------------------------------ ranking
fn normalize(text: &str) -> String {
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[].*?[)\]]").expect("a good pattern"));
    static NOISE: LazyLock<Regex> = LazyLock::new(|| {
        let words = r"\b(?:unabridged|abridged|audiobook|audio book|a novel|the novel|edition|book \d+|volume \d+|vol \d+|narrated by .*)\b";
        Regex::new(words).expect("a good pattern")
    });
    let text: String = text.nfkd().filter(char::is_ascii).collect::<String>().to_ascii_lowercase();
    let text = BRACKETS.replace_all(&text, " ");
    let text = NOISE.replace_all(&text, " ");
    let text: String = text.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How alike two texts are, exactly as Python's `difflib.SequenceMatcher(None, a, b).ratio()` counts it.
fn ratio(a: &[u8], b: &[u8]) -> f64 {
    let mut places: HashMap<u8, Vec<usize>> = HashMap::new();
    for (i, c) in b.iter().enumerate() {
        places.entry(*c).or_default().push(i);
    }
    if b.len() >= 200 {
        places.retain(|_, at| at.len() <= b.len() / 100 + 1); // letters found everywhere don't start a match
    }
    let mut todo = vec![(0, a.len(), 0, b.len())];
    let mut same = 0;
    while let Some((a0, a1, b0, b1)) = todo.pop() {
        let (mut i, mut j, mut n) = (a0, b0, 0);
        let mut runs: HashMap<usize, usize> = HashMap::new();
        for (x, c) in a.iter().enumerate().take(a1).skip(a0) {
            let mut new = HashMap::new();
            for &y in places.get(c).map_or(&[][..], Vec::as_slice) {
                if y < b0 {
                    continue;
                }
                if y >= b1 {
                    break;
                }
                let k = y.checked_sub(1).and_then(|y| runs.get(&y)).copied().unwrap_or(0) + 1;
                new.insert(y, k);
                if k > n {
                    (i, j, n) = (x + 1 - k, y + 1 - k, k);
                }
            }
            runs = new;
        }
        while i > a0 && j > b0 && a[i - 1] == b[j - 1] {
            (i, j, n) = (i - 1, j - 1, n + 1);
        }
        while i + n < a1 && j + n < b1 && a[i + n] == b[j + n] {
            n += 1;
        }
        if n > 0 {
            same += n;
            todo.push((a0, i, b0, j));
            todo.push((i + n, a1, j + n, b1));
        }
    }
    let all = a.len() + b.len();
    if all == 0 { 1.0 } else { 2.0 * same as f64 / all as f64 }
}

/// 0 to 1, forgiving about word order, subtitles and extra words.
fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (normalize(a), normalize(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let words = |t: &str| t.split(' ').map(str::to_string).collect::<HashSet<_>>();
    let (wa, wb) = (words(&a), words(&b));
    let overlap = wa.intersection(&wb).count() as f64 / wa.len().min(wb.len()).max(1) as f64;
    // "Dune" and "Dune: Book One"
    let head = if a.starts_with(&b) || b.starts_with(&a) { 0.9 } else { 0.0 };
    ratio(a.as_bytes(), b.as_bytes()).max(0.85 * overlap).max(head)
}

fn author_similarity(a: &str, b: &str) -> f64 {
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(",|&| and |;").expect("a good pattern"));
    if a.is_empty() || b.is_empty() {
        return 0.5; // unknown says little
    }
    // of several authors the one that fits best
    let mut parts: Vec<&str> = BETWEEN.split(b).filter(|p| !strip(p).is_empty()).collect();
    if parts.is_empty() {
        parts.push(b);
    }
    let best = parts.iter().map(|p| similarity(a, p)).fold(0.0, f64::max);
    let last = |t: &str| normalize(t).split(' ').next_back().map(str::to_string);
    // "J. R. R. Tolkien" and "Tolkien"
    let (one, many) = (last(a).filter(|l| !l.is_empty()), parts.iter().any(|p| last(p) == last(a)));
    if one.is_some() && many { best.max(0.8) } else { best }
}

fn abridged(title: &str) -> bool {
    let t = title.to_lowercase();
    t.match_indices("abridged").any(|(i, _)| !t[..i].ends_with("un"))
}

fn score(f: &Found, title: &str, author: &str) -> f64 {
    let mut s = 0.65 * similarity(title, &f.title) + 0.30 * author_similarity(author, &f.author) + f.source.bonus();
    if f.square {
        s += 0.03;
    }
    if abridged(&f.title) && !abridged(title) {
        s -= 0.08;
    }
    format!("{:.4}", s.min(1.0)).parse().unwrap_or(0.0)
}

/// The best first; between equals the order of the sources stays.
pub fn rank(mut found: Vec<Found>, title: &str, author: &str) -> Vec<Found> {
    for f in &mut found {
        f.score = score(f, title, author);
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    found
}

// ------------------------------------------------------------------ network
fn agent() -> &'static ureq::Agent {
    static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        let name = format!("Lectern/{VERSION} (audiobook player; +https://github.com/dork40/lectern)");
        ureq::Agent::config_builder()
            .user_agent(name)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into()
    });
    &AGENT
}

fn get(url: &str) -> Result<Vec<u8>, Error> {
    // tests ask a stand-in: https://host/path becomes SERVER/host/path
    let stand_in = std::env::var("LECTERN_COVER_SERVER").ok().filter(|s| !s.is_empty());
    let url = match stand_in {
        Some(s) => format!("{s}/{}", url.split_once("://").map_or(url, |(_, rest)| rest)),
        None => url.to_string(),
    };
    let mut answer = agent().get(&url).call().map_err(|e| match e {
        ureq::Error::StatusCode(n) => Error::Other(format!("HTTP {n}")),
        e => Error::Offline(e.to_string()),
    })?;
    answer.body_mut().with_config().limit(50 << 20).read_to_vec().map_err(|e| Error::Offline(e.to_string()))
}

pub(crate) fn query(items: &[(&str, &str)]) -> String {
    let encode = |t: &str| -> String {
        t.bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => char::from(b).to_string(),
                b' ' => "+".into(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    items.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect::<Vec<_>>().join("&")
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn names(v: &Value) -> String {
    let all: Vec<&str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).take(3).collect();
    all.join(", ")
}

fn itunes(answer: &Value) -> Vec<Found> {
    static SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+x\d+bb").expect("a good pattern"));
    let found = answer["results"].as_array().into_iter().flatten().filter_map(|item| {
        let art =
            ["artworkUrl100", "artworkUrl60"].iter().find_map(|k| item[k].as_str().filter(|u| !u.is_empty()))?;
        let sized = |s: &str| SIZE.replace_all(art, s).into_owned();
        Some(Found {
            title: text(&item["collectionName"]),
            author: text(&item["artistName"]),
            source: Source::ITunes,
            thumb: sized("300x300bb"),
            full: vec![sized("3000x3000bb"), sized("1400x1400bb"), sized("600x600bb"), art.into()],
            square: true,
            score: 0.0,
        })
    });
    found.collect()
}

fn open_library(answer: &Value) -> Vec<Found> {
    let found = answer["docs"].as_array().into_iter().flatten().filter_map(|doc| {
        let id = doc["cover_i"].as_i64().filter(|i| *i != 0)?;
        let image = |size: &str| format!("https://covers.openlibrary.org/b/id/{id}-{size}.jpg?default=false");
        Some(Found {
            title: text(&doc["title"]),
            author: names(&doc["author_name"]),
            source: Source::OpenLibrary,
            thumb: image("M"),
            full: vec![image("L")],
            square: false,
            score: 0.0,
        })
    });
    found.collect()
}

fn google(answer: &Value) -> Vec<Found> {
    let found = answer["items"].as_array().into_iter().flatten().filter_map(|item| {
        let info = &item["volumeInfo"];
        let link = |k: &str| {
            let url = info["imageLinks"][k].as_str().filter(|u| !u.is_empty())?;
            Some(url.replace("http://", "https://").replace("&edge=curl", ""))
        };
        let thumb = link("thumbnail").or_else(|| link("smallThumbnail"))?;
        let mut full: Vec<String> = ["extraLarge", "large", "medium"].iter().filter_map(|k| link(k)).collect();
        full.extend([format!("{thumb}&fife=w1200-h1200"), thumb.replace("zoom=1", "zoom=0"), thumb.clone()]);
        Some(Found {
            title: text(&info["title"]),
            author: names(&info["authors"]),
            source: Source::GoogleBooks,
            thumb,
            full,
            square: false,
            score: 0.0,
        })
    });
    found.collect()
}

fn ask(source: Source, title: &str, author: &str) -> Result<Vec<Found>, Error> {
    let (url, read): (String, fn(&Value) -> Vec<Found>) = match source {
        Source::ITunes => {
            let term = [title, author].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" ");
            let q = query(&[("term", &term), ("media", "audiobook"), ("entity", "audiobook"), ("limit", "12")]);
            (format!("https://itunes.apple.com/search?{q}"), itunes)
        }
        Source::OpenLibrary => {
            let mut items = vec![("title", title), ("limit", "12"), ("fields", "title,author_name,cover_i")];
            if !author.is_empty() {
                items.push(("author", author));
            }
            (format!("https://openlibrary.org/search.json?{}", query(&items)), open_library)
        }
        Source::GoogleBooks => {
            let by = if author.is_empty() { String::new() } else { format!(" inauthor:\"{author}\"") };
            let q =
                query(&[("q", &format!("intitle:\"{title}\"{by}")), ("maxResults", "12"), ("printType", "books")]);
            (format!("https://www.googleapis.com/books/v1/volumes?{q}"), google)
        }
    };
    let data = get(&url)?;
    let answer = serde_json::from_slice(&data).map_err(|e| Error::Other(e.to_string()))?;
    Ok(read(&answer))
}

/// What was found, and whether the source could be reached.
fn outcome(source: Source, title: &str, author: &str) -> (Vec<Found>, bool) {
    match ask(source, title, author) {
        Ok(found) => (found, true),
        Err(e) => {
            log::info!("{}: {e}", source.name());
            (Vec::new(), matches!(e, Error::Other(_)))
        }
    }
}

/// Ask all three at once. Fails only if none of them could be reached.
pub fn search(title: &str, author: &str) -> Result<Vec<Found>, Error> {
    let outcomes: Vec<_> = std::thread::scope(|s| {
        let asked = Source::ALL.map(|source| s.spawn(move || outcome(source, title, author)));
        asked.into_iter().map(|t| t.join().unwrap_or_default()).collect()
    });
    finish(outcomes, title, author)
}

fn finish(outcomes: Vec<(Vec<Found>, bool)>, title: &str, author: &str) -> Result<Vec<Found>, Error> {
    if !outcomes.iter().any(|o| o.1) {
        return Err(Error::Offline("no cover source could be reached".into()));
    }
    let mut all = rank(outcomes.into_iter().flat_map(|o| o.0).collect(), title, author);
    all.truncate(12);
    Ok(all)
}

/// For books without a cover: ask one after the other and stop at the first good answer, to be gentle with free
/// services. None if nothing fits well enough.
pub fn best(title: &str, author: &str) -> Result<Option<Found>, Error> {
    let mut outcomes = Vec::new();
    for source in Source::ALL {
        let (found, reached) = outcome(source, title, author);
        let good = rank(found.clone(), title, author).first().is_some_and(|f| f.score >= 0.8);
        outcomes.push((found, reached));
        if good {
            break;
        }
    }
    Ok(finish(outcomes, title, author)?.into_iter().next().filter(|f| f.score >= AUTO_PICK))
}

/// The first of these addresses that gives a real picture.
pub fn fetch_image(urls: &[String], min_bytes: usize) -> Result<Vec<u8>, Error> {
    let mut last = None;
    for url in urls {
        match get(url) {
            Ok(data) if image_mime(&data).is_some() && data.len() >= min_bytes => return Ok(data),
            Ok(_) => {}
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(Error::Offline(e)) => Error::Offline(e),
        _ => Error::Other("no usable image found".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(title: &str, author: &str, source: Source) -> Found {
        let square = source == Source::ITunes;
        Found {
            title: title.into(),
            author: author.into(),
            source,
            thumb: String::new(),
            full: vec![],
            square,
            score: 0.0,
        }
    }

    #[test]
    fn titles_are_compared_without_noise() {
        assert_eq!(normalize("Dune (Unabridged)"), "dune");
        assert_eq!(normalize("Café Society"), "cafe society");
        assert!(similarity("Dune", "Dune: Book One") >= 0.9);
        assert!(similarity("Dune", "Children of Time") < 0.4);
        assert!(author_similarity("Andy Weir", "Ray Porter, Andy Weir") > 0.9);
        assert_eq!(author_similarity("", "Anyone"), 0.5);
    }

    #[test]
    fn best_match_comes_first() {
        let list = vec![
            found("The Martian", "Andy Weir", Source::ITunes),
            found("Project Hail Mary (Abridged)", "Andy Weir", Source::ITunes),
            found("Project Hail Mary", "Andy Weir", Source::OpenLibrary),
            found("Project Hail Mary (Unabridged)", "Andy Weir", Source::ITunes),
        ];
        let ranked = rank(list, "Project Hail Mary", "Andy Weir");
        assert!(ranked[0].title.contains("Unabridged"));
        assert_eq!(ranked[3].title, "The Martian");
    }

    #[test]
    fn addresses_are_made_like_pythons() {
        assert_eq!(query(&[("q", "a b&ü\"~/"), ("n", "1")]), "q=a+b%26%C3%BC%22~%2F&n=1");
    }
}
