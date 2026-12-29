//! Roku TVs over their External Control Protocol.
use super::{Error, Result, agent};
use crate::coversearch::query;
use regex::Regex;
use std::time::Duration;

/// "Media Assistant", a free channel that plays an address it is given.
pub const MEDIA_ASSISTANT: u32 = 782_875;
/// Roku's own "Play on Roku", gone from newer ones.
pub const PLAY_ON_ROKU: u32 = 15985;
const PORT: u16 = 8060;

pub const NO_RECEIVER: &str = "This Roku needs the free “Media Assistant” channel to play books itself: on the TV, \
    Home → Streaming Store (or Search) → “Media Assistant” → Add channel. Then pick it again.";

fn address(host: &str, path: &str) -> String {
    // the tests' stand-in says its port
    if host.contains(':') { format!("http://{host}{path}") } else { format!("http://{host}:{PORT}{path}") }
}

/// HTTP 403 means the TV is in its limited mode, which allows starting and keys, but no questions about the player.
pub fn get(host: &str, path: &str) -> Result<String> {
    super::get(&address(host, path), 3)
}

pub fn post(host: &str, path: &str) -> Result<()> {
    let limit = Some(Duration::from_secs(4));
    agent().post(address(host, path)).config().timeout_global(limit).build().send_empty()?;
    Ok(())
}

pub fn press(host: &str, key: &str) -> Result<()> {
    post(host, &format!("/keypress/{key}"))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Playing {
    Play,
    Pause,
    Buffer,
    Nothing,
}

/// The answer to /query/media-player: state and seconds.
pub fn parse_player(xml: &str) -> (Playing, Option<f64>) {
    let find = |pattern: &str| {
        let found = Regex::new(pattern).ok()?.captures(xml)?;
        Some(found[1].to_string())
    };
    let state = match find(r#"<player[^>]*\bstate="(\w+)""#).as_deref() {
        Some("play") => Playing::Play,
        Some("pause") => Playing::Pause,
        Some("buffer" | "startup" | "open") => Playing::Buffer,
        _ => Playing::Nothing,
    };
    let ms = find(r"<position>\s*(\d+)\s*ms\s*</position>").and_then(|p| p.parse::<f64>().ok());
    (state, ms.map(|p| p / 1000.0))
}

pub fn app_on_screen(host: &str, app: u32) -> Result<bool> {
    Ok(get(host, "/query/active-app")?.contains(&format!("id=\"{app}\"")))
}

/// Let the TV play a stream. Returns the channel that does it, or None if the TV has none that can.
pub fn launch(
    host: &str,
    url: &str,
    title: &str,
    author: &str,
    album: &str,
    cover: Option<&str>,
) -> Result<Option<u32>> {
    let mut items = vec![("t", "a"), ("u", url), ("songName", title), ("artistName", author), ("songFormat", "mp3")];
    items.extend(cover.map(|c| ("albumArtUrl", c)));
    match post(host, &format!("/launch/{MEDIA_ASSISTANT}?{}", query(&items))) {
        Ok(()) => return Ok(Some(MEDIA_ASSISTANT)),
        Err(Error::Status(404)) => {} // not installed
        Err(e) => return Err(e),
    }
    let mut items = vec![("t", "a"), ("u", url), ("songname", title), ("artistname", author), ("albumname", album)];
    items.push(("songformat", "mp3"));
    items.extend(cover.map(|c| ("albumarturl", c)));
    match post(host, &format!("/input/{PLAY_ON_ROKU}?{}", query(&items))) {
        Ok(()) => Ok(Some(PLAY_ON_ROKU)),
        Err(Error::Status(404)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Name of the Roku at this address and whether it is in limited mode; None if it isn't one.
pub fn info(host: &str) -> Option<(String, bool)> {
    let xml = super::get(&address(host, "/query/device-info"), 2).ok()?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let tag = |name: &str| {
        let node = doc.descendants().find(|n| n.has_tag_name(name))?;
        node.text().map(str::to_string).filter(|t| !t.is_empty())
    };
    let names = ["user-device-name", "friendly-device-name", "default-device-name"];
    let name = names.iter().find_map(|n| tag(n)).unwrap_or_else(|| "Roku".into());
    Some((name, tag("ecp-setting-mode").as_deref() == Some("limited")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_state() {
        let xml = "<player error=\"false\" state=\"play\"><position>1500 ms</position></player>";
        assert_eq!(parse_player(xml), (Playing::Play, Some(1.5)));
        assert_eq!(parse_player("<player state=\"close\"/>"), (Playing::Nothing, None));
    }
}
