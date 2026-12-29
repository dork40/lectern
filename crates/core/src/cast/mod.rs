//! Playing on other devices: the server they fetch the book from, how they are found, and what they are told.
//! No sound is made here: whoever starts the server says how a file becomes an MP3 stream.
pub mod airplay;
pub mod dlna;
pub mod find;
#[cfg(unix)]
pub mod owntone;
pub mod roku;
pub mod server;

use crate::text::splitext;
use std::net::{IpAddr, UdpSocket};
use std::sync::LazyLock;
use std::time::Duration;

/// Fixed, so that a firewall rule can allow it.
pub const PORT: u16 = 8765;

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Chromecast { port: u16 },
    Roku { limited: bool },
    Dlna { control: String, volume: Option<String> },
    AirPlay { id: String, integrator: String },
}

/// Something in the "Play On" menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub kind: Kind,
    pub name: String,
    pub subtitle: String,
    pub host: String,
}

impl Device {
    pub fn icon(&self) -> &'static str {
        if matches!(self.kind, Kind::Dlna { .. }) { "lectern-speakers-symbolic" } else { "lectern-cast-symbolic" }
    }
}

pub fn content_type(path: &str) -> &'static str {
    match splitext(path).1.to_lowercase().as_str() {
        ".m4b" | ".m4a" => "audio/mp4",
        ".mp3" => "audio/mpeg",
        ".ogg" | ".oga" | ".opus" => "audio/ogg",
        ".flac" => "audio/flac",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// The address of this computer on the way to a device. Nothing is sent.
pub fn local_ip_for(host: &str) -> std::io::Result<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect((host, 9))?;
    Ok(s.local_addr()?.ip())
}

/// A command that lets devices of the same network reach the media server, if a firewall probably keeps them out.
pub fn firewall_hint(ip: IpAddr, port: u16) -> Option<String> {
    let text = std::fs::read("/etc/ufw/ufw.conf").unwrap_or_default();
    if String::from_utf8_lossy(&text).lines().any(|l| l.starts_with("ENABLED=yes")) {
        return Some(ufw_rule(ip, port));
    }
    let path = std::env::var_os("PATH")?;
    let firewalld = std::env::split_paths(&path).any(|d| d.join("firewall-cmd").is_file());
    let rule = || format!("sudo firewall-cmd --permanent --add-port={port}/tcp && sudo firewall-cmd --reload");
    firewalld.then(rule)
}

fn ufw_rule(ip: IpAddr, port: u16) -> String {
    let net = match ip {
        IpAddr::V4(a) => format!("{}/24", std::net::Ipv4Addr::from(u32::from(a) & 0xffff_ff00)),
        IpAddr::V6(_) => "192.168.0.0/16".into(),
    };
    format!("sudo ufw allow from {net} to any port {port} proto tcp")
}

/// What can go wrong when talking to a device.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The device answered, but with this HTTP status.
    Status(u16),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Status(n) => write!(f, "HTTP {n}"),
            Self::Other(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::StatusCode(n) => Self::Status(n),
            e => Self::Other(e.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// For devices at home: no proxy.
fn agent() -> &'static ureq::Agent {
    static AGENT: LazyLock<ureq::Agent> =
        LazyLock::new(|| ureq::Agent::config_builder().proxy(None).max_redirects(2).build().into());
    &AGENT
}

fn get(url: &str, seconds: u64) -> Result<String> {
    let limit = Some(Duration::from_secs(seconds));
    let mut answer = agent().get(url).config().timeout_global(limit).build().call()?;
    let data = answer.body_mut().with_config().limit(1 << 20).read_to_vec()?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// `&`, `<`, `>` and quotes as XML wants them.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_for_this_network_only() {
        let rule = ufw_rule([10, 1, 2, 77].into(), PORT);
        assert_eq!(rule, "sudo ufw allow from 10.1.2.0/24 to any port 8765 proto tcp");
    }
}
