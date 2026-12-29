use crate::text::{casefold, dirname};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub path: String,
    pub duration: f64,
    pub offset: f64,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub start: f64,
    pub end: f64,
}

impl Chapter {
    pub fn duration(&self) -> f64 {
        self.end - self.start
    }
}

impl Track {
    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "duration": self.duration, "offset": self.offset, "title": self.title})
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            path: v.get("path")?.as_str()?.into(),
            duration: v.get("duration")?.as_f64()?,
            offset: v.get("offset").and_then(Value::as_f64).unwrap_or(0.0),
            title: v.get("title").and_then(Value::as_str).unwrap_or("").into(),
        })
    }
}

impl Chapter {
    pub fn to_json(&self) -> Value {
        json!({"title": self.title, "start": self.start, "end": self.end})
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            title: v.get("title")?.as_str()?.into(),
            start: v.get("start")?.as_f64()?,
            end: v.get("end")?.as_f64()?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Folder => "folder",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotStarted,
    InProgress,
    Finished,
}

impl Status {
    /// The name the library filter is stored under.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::NotStarted => "not-started",
            Status::InProgress => "in-progress",
            Status::Finished => "finished",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub id: i64,
    pub path: String,
    pub kind: Kind,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    pub series_index: String,
    pub year: String,
    pub duration: f64,
    pub cover_path: Option<String>,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub added: f64,
    pub position: f64,
    pub last_played: f64,
    pub finished: bool,
    /// Effect settings of this book; None: the ones for all books.
    pub audio: Option<Value>,
    /// What the listener changed in the details, with keys this version doesn't know.
    pub overrides: Map<String, Value>,
    /// Speed of this book; None: the default speed.
    pub rate: Option<f64>,
}

impl Book {
    pub fn progress(&self) -> f64 {
        if self.finished {
            1.0
        } else if self.duration > 0.0 {
            (self.position / self.duration).min(1.0)
        } else {
            0.0
        }
    }

    pub fn status(&self) -> Status {
        if self.finished {
            Status::Finished
        } else if self.position > 1.0 {
            Status::InProgress
        } else {
            Status::NotStarted
        }
    }

    pub fn chapter_index(&self, pos: f64) -> Option<usize> {
        if self.chapters.is_empty() {
            return None;
        }
        Some(self.chapters.partition_point(|c| c.start <= pos + 1e-6).saturating_sub(1))
    }

    /// Place in the book -> (file, place in that file).
    pub fn locate(&self, pos: f64) -> (usize, f64) {
        for (i, t) in self.tracks.iter().enumerate() {
            if pos < t.offset + t.duration || i + 1 == self.tracks.len() {
                return (i, (pos - t.offset).max(0.0));
            }
        }
        (0, 0.0)
    }

    /// The folder with the book's files.
    pub fn folder(&self) -> &str {
        match self.kind {
            Kind::Folder => folder_of(&self.path),
            Kind::File => dirname(&self.path),
        }
    }

    pub fn field(&self, name: &str) -> &str {
        match name {
            "title" => &self.title,
            "author" => &self.author,
            "narrator" => &self.narrator,
            "series" => &self.series,
            "series_index" => &self.series_index,
            "year" => &self.year,
            _ => "",
        }
    }

    pub fn search_text(&self) -> String {
        let parts: Vec<&str> = [&self.title, &self.author, &self.narrator, &self.series]
            .into_iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        casefold(&parts.join(" "))
    }

    pub fn time_left_text(&self) -> String {
        use crate::text::format_duration;
        if self.finished {
            "Finished".into()
        } else if self.position <= 1.0 {
            format_duration(self.duration)
        } else {
            format!("{} left", format_duration(self.duration - self.position))
        }
    }
}

/// A second book in one folder is stored as `folder::name`.
pub fn folder_of(path: &str) -> &str {
    path.split("::").next().unwrap_or(path)
}

#[cfg(test)]
pub(crate) fn sample() -> Book {
    let track = |i: usize| Track {
        path: format!("/b/{i}.mp3"),
        duration: 100.0,
        offset: 100.0 * i as f64,
        title: format!("T{i}"),
    };
    let chapter = |i: usize| Chapter { title: format!("C{i}"), start: 100.0 * i as f64, end: 100.0 * (i + 1) as f64 };
    Book {
        id: 1,
        path: "/b".into(),
        kind: Kind::Folder,
        title: "Title".into(),
        author: "Author".into(),
        narrator: String::new(),
        series: String::new(),
        series_index: String::new(),
        year: String::new(),
        duration: 300.0,
        cover_path: None,
        tracks: (0..3).map(track).collect(),
        chapters: (0..3).map(chapter).collect(),
        added: 0.0,
        position: 0.0,
        last_played: 0.0,
        finished: false,
        audio: None,
        overrides: Map::new(),
        rate: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate() {
        let b = sample();
        assert_eq!(b.locate(0.0), (0, 0.0));
        assert_eq!(b.locate(100.0), (1, 0.0));
        assert_eq!(b.locate(250.5), (2, 50.5));
        assert_eq!(b.locate(999.0), (2, 799.0));
    }

    #[test]
    fn chapter_index() {
        let mut b = sample();
        assert_eq!(b.chapter_index(0.0), Some(0));
        assert_eq!(b.chapter_index(99.999_999_9), Some(1));
        assert_eq!(b.chapter_index(5000.0), Some(2));
        b.chapters.clear();
        assert_eq!(b.chapter_index(5.0), None);
    }
}
