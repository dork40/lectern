//! Gives devices the files of the book they play, and nothing else. The addresses can't be guessed, and it listens only
//! on the network the device is in.
use super::{PORT, content_type};
use crate::effects::EffectSettings;
use crate::text::splitext;
use base64::Engine;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// Part of a file as an MP3 stream, with speed and effects already in it.
#[derive(Debug, Clone)]
pub struct Stream {
    pub path: String,
    pub start: f64,
    pub rate: f64,
    pub effects: Option<EffectSettings>,
}

type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> std::io::Result<()>;
/// Makes the stream; returns early when writing fails.
pub type Encoder = Box<dyn Fn(&Stream, Sink) -> Result<(), String> + Send + Sync>;

#[derive(Default)]
struct Offers {
    /// With the time the file was written.
    files: HashMap<String, (String, Option<SystemTime>)>,
    streams: HashMap<String, Stream>,
    /// When a device began to read a stream.
    begun: HashMap<String, Instant>,
    last_request: Option<Instant>,
}

struct Shared {
    offers: Mutex<Offers>,
    encode: Encoder,
}

impl Shared {
    fn offers(&self) -> MutexGuard<'_, Offers> {
        self.offers.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Listening {
    address: SocketAddr,
    closed: Arc<AtomicBool>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.closed.store(true, Relaxed);
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(300)); // wakes it up
    }
}

pub struct MediaServer {
    shared: Arc<Shared>,
    port: u16,
    listening: Mutex<Option<Listening>>,
}

fn token() -> String {
    let mut random = [0u8; 18];
    getrandom::fill(&mut random).expect("the system has random numbers");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random)
}

/// "bytes=100-199" of a file with `size` bytes. None if it can't be done.
pub fn parse_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let (from, to) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let number = |t: &str| t.bytes().all(|b| b.is_ascii_digit()).then(|| t.parse::<u64>().ok()).flatten();
    let last = size.checked_sub(1)?;
    let (start, end) = match (from, to) {
        ("", n) => (size.saturating_sub(number(n)?), last),
        (n, "") => (number(n)?, last),
        (a, b) => (number(a)?, number(b)?),
    };
    (start < size && start <= end).then(|| (start, end.min(last)))
}

impl MediaServer {
    pub fn new(port: u16, encode: Encoder) -> Self {
        let shared = Arc::new(Shared { offers: Mutex::default(), encode });
        Self { shared, port, listening: Mutex::new(None) }
    }

    fn listening(&self) -> MutexGuard<'_, Option<Listening>> {
        self.listening.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Listen on this address only.
    fn bind(&self, ip: IpAddr) -> std::io::Result<SocketAddr> {
        let mut now = self.listening();
        if let Some(l) = now.as_ref().filter(|l| l.address.ip() == ip) {
            return Ok(l.address);
        }
        let want = now.as_ref().map_or(self.port, |l| l.address.port());
        let listener = TcpListener::bind((ip, want)).or_else(|_| {
            log::warn!("port {want} is taken; using another one (a firewall rule for {want} won't count)");
            TcpListener::bind((ip, 0))
        })?;
        let (address, closed) = (listener.local_addr()?, Arc::new(AtomicBool::new(false)));
        let (shared, stop) = (self.shared.clone(), closed.clone());
        std::thread::Builder::new().name("cast-http".into()).spawn(move || {
            for connection in listener.incoming() {
                if stop.load(Relaxed) {
                    return;
                }
                let (Ok(c), shared) = (connection, shared.clone()) else { continue };
                let _ = std::thread::Builder::new().name("cast-http".into()).spawn(move || {
                    if let Err(e) = serve(&shared, &c) {
                        log::debug!("a device hung up: {e}"); // normal when it seeks
                    }
                });
            }
        })?;
        *now = Some(Listening { address, closed });
        Ok(address)
    }

    /// Where a device can fetch this file, also in parts.
    pub fn file_url(&self, path: &str, ip: IpAddr) -> std::io::Result<String> {
        let address = self.bind(ip)?;
        let mut offers = self.shared.offers();
        // another picture in the same file gets another address: devices keep what they have fetched
        let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let known = offers.files.iter().find(|(_, (p, w))| p == path && *w == written).map(|(t, _)| t.clone());
        let token = known.unwrap_or_else(|| {
            let t = token() + &splitext(path).1.to_lowercase();
            offers.files.insert(t.clone(), (path.to_string(), written));
            t
        });
        Ok(format!("http://{address}/media/{token}"))
    }

    pub fn stream_url(&self, stream: Stream, ip: IpAddr) -> std::io::Result<String> {
        let address = self.bind(ip)?;
        let token = token() + ".mp3";
        self.shared.offers().streams.insert(token.clone(), stream);
        Ok(format!("http://{address}/stream/{token}"))
    }

    /// When a device began to read from this address.
    pub fn begun(&self, url: &str) -> Option<Instant> {
        self.shared.offers().begun.get(url.rsplit('/').next()?).copied()
    }

    pub fn last_request(&self) -> Option<Instant> {
        self.shared.offers().last_request
    }

    pub fn port(&self) -> u16 {
        self.listening().as_ref().map_or(self.port, |l| l.address.port())
    }

    /// All addresses given out stop working.
    pub fn clear(&self) {
        let mut o = self.shared.offers();
        (o.files, o.streams, o.begun) = Default::default();
    }

    pub fn close(&self) {
        self.clear();
        self.listening().take();
    }
}

impl Default for MediaServer {
    fn default() -> Self {
        Self::new(PORT, Box::new(|_, _| Err("no encoder".into())))
    }
}

fn serve(shared: &Shared, connection: &TcpStream) -> std::io::Result<()> {
    connection.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut reader = BufReader::new(connection);
    let mut out = connection;
    loop {
        let mut lines = Vec::new();
        let mut left = 16 * 1024;
        loop {
            let mut line = Vec::new();
            let n = reader.by_ref().take(left).read_until(b'\n', &mut line)? as u64;
            left -= n;
            if !line.ends_with(b"\n") {
                return Ok(()); // closed, or far too long
            }
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if line.is_empty() {
                break;
            }
            lines.push(line);
        }
        let mut first = lines.first().map_or("", String::as_str).split(' ');
        let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
        let old = first.next() != Some("HTTP/1.1");
        let header = |name: &str| {
            let mut found = lines[1..].iter().filter_map(|l| l.split_once(':'));
            found.find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
        };
        let close = old || header("Connection").is_some_and(|c| c.eq_ignore_ascii_case("close"));
        let head = method == "HEAD";
        let token = path.split('?').next().unwrap_or("").trim_matches('/').rsplit('/').next().unwrap_or("");
        let (stream, file) = {
            let mut o = shared.offers();
            o.last_request = Some(Instant::now());
            let found = (o.streams.get(token).cloned(), o.files.get(token).map(|f| f.0.clone()));
            if found.0.is_some() && method == "GET" {
                o.begun.entry(token.to_string()).or_insert_with(Instant::now);
            }
            found
        };
        let known = head || method == "GET";
        if let Some(s) = stream.filter(|_| known) {
            out.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\
                  transferMode.dlna.org: Streaming\r\ncontentFeatures.dlna.org: DLNA.ORG_PN=MP3;DLNA.ORG_OP=00;\
                  DLNA.ORG_CI=1;DLNA.ORG_FLAGS=01700000000000000000000000000000\r\n\r\n",
            )?;
            if !head && let Err(e) = (shared.encode)(&s, &mut |d| out.write_all(d)) {
                log::warn!("a stream ended early: {e}");
            }
            return Ok(());
        }
        let file = file.filter(|_| known).and_then(|p| Some((File::open(&p).ok()?, p)));
        let Some((mut file, path)) = file.filter(|(f, _)| f.metadata().is_ok_and(|m| m.is_file())) else {
            out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            return Ok(());
        };
        let size = file.metadata()?.len();
        let asked = header("Range").filter(|r| !r.is_empty());
        let range = asked.and_then(|r| parse_range(r, size));
        if asked.is_some() && range.is_none() {
            let answer = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\n\r\n"
            );
            out.write_all(answer.as_bytes())?;
        } else {
            let (start, end) = range.map_or((0, size), |(a, b)| (a, b + 1));
            let mut answer = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\n",
                if range.is_some() { "206 Partial Content" } else { "200 OK" },
                content_type(&path),
                end - start
            );
            if range.is_some() {
                answer += &format!("Content-Range: bytes {start}-{}/{size}\r\n", end - 1);
            }
            out.write_all((answer + "\r\n").as_bytes())?;
            if !head {
                file.seek(SeekFrom::Start(start))?;
                let sent = std::io::copy(&mut file.take(end - start), &mut out)?;
                if sent != end - start {
                    return Ok(()); // the file got shorter; the device notices by the closed line
                }
            }
        }
        if close {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(url: &str, more: &str) -> (String, Vec<u8>) {
        let (host, path) = url.trim_start_matches("http://").split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        let method = if more.starts_with("HEAD") { "HEAD" } else { "GET" };
        let more = more.trim_start_matches("HEAD");
        write!(s, "{method} /{path} HTTP/1.1\r\nHost: x\r\n{more}Connection: close\r\n\r\n").unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&all[..at]).into_owned(), all[at + 4..].to_vec())
    }

    #[test]
    fn ranges() {
        let r = |h| parse_range(h, 1000);
        assert_eq!(
            (r("bytes=0-99"), r("bytes=100-"), r("bytes=-100")),
            (Some((0, 99)), Some((100, 999)), Some((900, 999)))
        );
        assert_eq!(r("bytes=990-5000"), Some((990, 999)));
        for bad in ["bytes=1000-", "bytes=5-2", "", "junk", "bytes=-", "bytes=+1-2", "bytes=1-2,4-5"] {
            assert_eq!(r(bad), None, "{bad}");
        }
        assert_eq!(parse_range("bytes=0-", 0), None);
    }

    #[test]
    fn only_what_is_offered_and_only_while_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (book, secret) = (dir.path().join("book.mp3"), dir.path().join("secret.txt"));
        let data: Vec<u8> = (0..=255).cycle().take(1024).collect();
        std::fs::write(&book, &data).unwrap();
        std::fs::write(&secret, "no").unwrap();
        let encode: Encoder = Box::new(|s, out| {
            out(format!("{} {} {}", s.path, s.start, s.rate).as_bytes()).map_err(|e| e.to_string())
        });
        let server = MediaServer::new(0, encode);
        let ip = IpAddr::from([127, 0, 0, 1]);
        let url = server.file_url(book.to_str().unwrap(), ip).unwrap();
        assert!(url.ends_with(".mp3") && url.contains("/media/"));
        assert_eq!(server.file_url(book.to_str().unwrap(), ip).unwrap(), url, "the same address for the same file");
        let later = SystemTime::now() + Duration::from_secs(5);
        File::options().write(true).open(&book).unwrap().set_modified(later).unwrap();
        assert_ne!(server.file_url(book.to_str().unwrap(), ip).unwrap(), url, "another one after it was replaced");
        let (head, body) = ask(&url, "");
        assert!(head.contains("200 OK") && head.contains("audio/mpeg") && !head.contains("Access-Control"));
        assert_eq!(body, data);
        let (head, body) = ask(&url, "Range: bytes=256-511\r\n");
        assert!(head.contains("206") && head.contains("Content-Range: bytes 256-511/1024"));
        assert_eq!(body, data[..256]);
        assert!(ask(&url, "Range: bytes=5000-\r\n").0.contains("416"));
        let (head, body) = ask(&url, "HEAD");
        assert!(head.contains("Content-Length: 1024") && body.is_empty());
        let base = url.rsplit_once('/').unwrap().0;
        for bad in ["secret.txt", "..%2Fsecret.txt", "book.mp3", "../secret.txt", ""] {
            assert!(ask(&format!("{base}/{bad}"), "").0.contains("404"), "{bad}");
        }
        let stream = Stream { path: "x".into(), start: 1.5, rate: 2.0, effects: None };
        let live = server.stream_url(stream, ip).unwrap();
        assert!(server.begun(&live).is_none());
        ask(&live, "HEAD");
        assert!(server.begun(&live).is_none(), "looking isn't playing");
        assert_eq!(ask(&live, "").1, b"x 1.5 2");
        assert!(server.begun(&live).is_some() && server.last_request().is_some());
        server.clear();
        assert!(ask(&url, "").0.contains("404") && ask(&live, "").0.contains("404"));
        let address = base.trim_start_matches("http://").split('/').next().unwrap().to_string();
        server.close();
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect(address).is_err());
    }
}
