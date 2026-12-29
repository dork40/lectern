//! Which books the library shows, and in what order.
use crate::models::Book;
use crate::text::{Piece, casefold, natural_key, strip};
use std::cmp::{Ordering, Reverse};

pub const FILTERS: [(&str, &str); 4] =
    [("all", "All"), ("in-progress", "In Progress"), ("not-started", "Not Started"), ("finished", "Finished")];
pub const SORTS: [(&str, &str); 5] = [
    ("recent", "Recently Played"),
    ("title", "Title"),
    ("author", "Author"),
    ("progress", "Progress"),
    ("added", "Recently Added"),
];
pub const GROUPS: [(&str, &str); 4] =
    [("none", "No Grouping"), ("author", "Author"), ("series", "Series"), ("narrator", "Narrator")];

/// Without a leading article.
fn title_key(title: &str) -> Vec<Piece> {
    let short = title
        .split_once(char::is_whitespace)
        .filter(|(first, _)| ["the", "a", "an"].iter().any(|a| first.eq_ignore_ascii_case(a)));
    natural_key(short.map_or(title, |(_, rest)| rest.trim_start()))
}

fn series_number(b: &Book) -> f64 {
    b.series_index.trim().parse().ok().filter(|n: &f64| !n.is_nan()).unwrap_or(1e9)
}

/// The books to show for a filter and a search text.
pub fn visible<'a>(books: &'a [Book], filter: &str, query: &str, sort: &str) -> Vec<&'a Book> {
    let query = casefold(strip(query));
    let terms: Vec<&str> = query.split_whitespace().collect();
    let mut out: Vec<&Book> = books
        .iter()
        .filter(|b| filter == "all" || b.status().as_str() == filter)
        .filter(|b| {
            terms.is_empty() || {
                let text = b.search_text();
                terms.iter().all(|t| text.contains(t))
            }
        })
        .collect();
    match sort {
        "title" => out.sort_by_cached_key(|b| title_key(&b.title)),
        "author" => out.sort_by(|a, b| {
            let key = |b: &Book| natural_key(if b.author.is_empty() { "~" } else { &b.author });
            key(a)
                .cmp(&key(b))
                .then_with(|| natural_key(&a.series).cmp(&natural_key(&b.series)))
                .then_with(|| series_number(a).total_cmp(&series_number(b)))
                .then_with(|| title_key(&a.title).cmp(&title_key(&b.title)))
        }),
        "progress" => out.sort_by(|a, b| falling((a.progress(), a.last_played), (b.progress(), b.last_played))),
        "added" => out.sort_by(|a, b| b.added.total_cmp(&a.added)),
        _ => out.sort_by(|a, b| falling((a.last_played, a.added), (b.last_played, b.added))),
    }
    out
}

fn falling(a: (f64, f64), b: (f64, f64)) -> Ordering {
    b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1))
}

/// Split the books into titled groups. Without grouping there is one without a title.
pub fn grouped<'a>(books: Vec<&'a Book>, group: &str) -> Vec<(Option<String>, Vec<&'a Book>)> {
    let fallback = match group {
        "author" => "Unknown Author",
        "series" => "Standalone",
        "narrator" => "Unknown Narrator",
        _ => return vec![(None, books)],
    };
    let mut groups: Vec<(&str, Vec<&Book>)> = Vec::new();
    for b in books {
        let key = b.field(group);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(b),
            None => groups.push((key, vec![b])),
        }
    }
    groups.sort_by_cached_key(|(k, _)| (k.is_empty(), natural_key(k)));
    let finish = |(key, mut list): (&str, Vec<&'a Book>)| {
        if group == "series" && !key.is_empty() {
            list.sort_by(|a, b| {
                series_number(a)
                    .total_cmp(&series_number(b))
                    .then_with(|| title_key(&a.title).cmp(&title_key(&b.title)))
            });
        }
        (Some(if key.is_empty() { fallback } else { key }.to_string()), list)
    };
    groups.into_iter().map(finish).collect()
}

/// Started books, last played first.
pub fn in_progress(books: &[Book]) -> Vec<&Book> {
    let mut out: Vec<&Book> = books.iter().filter(|b| b.status().as_str() == "in-progress").collect();
    out.sort_by_key(|b| Reverse(b.last_played.to_bits()));
    out.truncate(12);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::sample;

    fn book(id: i64, title: &str, author: &str, series: &str, number: &str) -> Book {
        Book {
            id,
            title: title.into(),
            author: author.into(),
            series: series.into(),
            series_index: number.into(),
            added: id as f64,
            ..sample()
        }
    }

    fn ids(books: &[&Book]) -> Vec<i64> {
        books.iter().map(|b| b.id).collect()
    }

    #[test]
    fn sorting() {
        let books = [
            book(1, "The Zebra", "Bo", "Saga", "10"),
            book(2, "An Apple", "", "", ""),
            book(3, "Part 10", "Bo", "Saga", "2"),
            Book { position: 200.0, last_played: 5.0, ..book(4, "part 9", "al", "", "") },
        ];
        assert_eq!(ids(&visible(&books, "all", "", "title")), [2, 4, 3, 1]);
        assert_eq!(ids(&visible(&books, "all", "", "author")), [4, 3, 1, 2]);
        assert_eq!(ids(&visible(&books, "all", "", "recent")), [4, 3, 2, 1]);
        assert_eq!(ids(&visible(&books, "all", "", "progress"))[0], 4);
    }

    #[test]
    fn filter_and_search() {
        let books =
            [Book { finished: true, ..book(1, "Straße", "Bo", "", "") }, book(2, "Other", "Bo Strass", "", "")];
        assert_eq!(ids(&visible(&books, "all", " STRASS  bo", "added")), [2, 1]);
        assert_eq!(ids(&visible(&books, "finished", "", "added")), [1]);
        assert!(visible(&books, "in-progress", "", "added").is_empty());
    }

    #[test]
    fn groups_in_series_order() {
        let books = [book(1, "B", "x", "Saga", "10"), book(2, "A", "y", "Saga", "9"), book(3, "C", "z", "", "")];
        let got = grouped(books.iter().collect(), "series");
        let got: Vec<(Option<&str>, Vec<i64>)> = got.iter().map(|(t, b)| (t.as_deref(), ids(b))).collect();
        assert_eq!(got, [(Some("Saga"), vec![2, 1]), (Some("Standalone"), vec![3])]);
    }
}
