//! DLNA and UPnP players: smart TVs, Sonos, Kodi.
use super::{Error, Result, agent, escape};
use std::collections::HashMap;
use std::time::Duration;

pub const TRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:1";
pub const RENDERING: &str = "urn:schemas-upnp-org:service:RenderingControl:1";

/// Ask for an action and return the texts of the answer by name.
pub fn soap(
    url: &str,
    service: &str,
    action: &str,
    args: &[(&str, &str)],
    seconds: u64,
) -> Result<HashMap<String, String>> {
    let body: String = args.iter().map(|(k, v)| format!("<{k}>{}</{k}>", escape(v))).collect();
    let envelope = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{service}\">{body}</u:{action}></s:Body></s:Envelope>"
    );
    let request = agent().post(url).config().timeout_global(Some(Duration::from_secs(seconds))).build();
    let request = request.header("Content-Type", "text/xml; charset=\"utf-8\"");
    let mut answer = request.header("SOAPACTION", format!("\"{service}#{action}\"")).send(&envelope)?;
    let data = answer.body_mut().with_config().limit(1 << 20).read_to_vec()?;
    let text = String::from_utf8_lossy(&data);
    let doc = roxmltree::Document::parse(&text).map_err(|e| Error::Other(e.to_string()))?;
    let leaves = doc.descendants().filter(|n| n.is_element() && !n.children().any(|c| c.is_element()));
    Ok(leaves.filter_map(|n| Some((n.tag_name().name().to_string(), n.text()?.to_string()))).collect())
}

/// "0:01:02.500" in seconds.
pub fn parse_time(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let whole = s.split('.').next()?;
    if parts.next().is_some() || !digits(h) || !digits(m) || m.len() != 2 || !digits(whole) || whole.len() != 2 {
        return None;
    }
    Some(h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?)
}

/// The description of a stream that goes along with it.
pub fn describe(url: &str, title: &str, artist: &str, album: &str, cover: Option<&str>) -> String {
    let cover = cover.map_or(String::new(), |c| format!("<upnp:albumArtURI>{}</upnp:albumArtURI>", escape(c)));
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
         <item id=\"1\" parentID=\"0\" restricted=\"1\"><dc:title>{}</dc:title><upnp:artist>{}</upnp:artist>\
         <upnp:album>{}</upnp:album><upnp:class>object.item.audioItem.musicTrack</upnp:class>{cover}\
         <res protocolInfo=\"http-get:*:audio/mpeg:DLNA.ORG_PN=MP3;DLNA.ORG_OP=00;DLNA.ORG_CI=1\">{}</res>\
         </item></DIDL-Lite>",
        escape(title),
        escape(artist),
        escape(album),
        escape(url)
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct Renderer {
    pub name: String,
    pub model: String,
    pub control: String,
    pub volume: Option<String>,
}

fn join(base: &str, path: &str) -> String {
    if path.contains("://") {
        return path.into();
    }
    let host = base.find("://").map_or(0, |i| i + 3);
    let end = base[host..].find('/').map_or(base.len(), |i| host + i);
    if path.starts_with('/') {
        return format!("{}{path}", &base[..end]);
    }
    let folder = base[end..].rfind('/').map_or("/", |i| &base[end..=end + i]);
    format!("{}{folder}{path}", &base[..end])
}

/// What a device says about itself. None if it can't play.
pub fn parse_description(xml: &str, address: &str) -> Option<Renderer> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let text = |n: roxmltree::Node, name: &str| {
        let child = n.children().find(|c| c.tag_name().name() == name)?;
        child.text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
    };
    let base = text(doc.root_element(), "URLBase").unwrap_or_else(|| address.into());
    let devices = || doc.descendants().filter(|n| n.tag_name().name() == "device");
    let service = |kind: &str| {
        let mut all = doc.descendants().filter(|n| n.tag_name().name() == "service");
        let found = all.find(|s| text(*s, "serviceType").is_some_and(|t| t.contains(kind)))?;
        Some(join(&base, &text(found, "controlURL")?))
    };
    Some(Renderer {
        name: devices().find_map(|d| text(d, "friendlyName")).unwrap_or_default(),
        model: devices().find_map(|d| text(d, "modelName")).unwrap_or_default(),
        control: service("AVTransport")?,
        volume: service("RenderingControl"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time("0:01:02"), Some(62.0));
        assert_eq!(parse_time("1:00:00.5"), Some(3600.5));
        assert_eq!((parse_time("NOT_IMPLEMENTED"), parse_time("1:2:3"), parse_time("")), (None, None, None));
    }

    #[test]
    fn titles_are_escaped() {
        let d = describe("http://x/a?b=1&c=2", "Tom & Jerry <3", "A", "B", None);
        assert!(d.contains("Tom &amp; Jerry &lt;3") && d.contains("b=1&amp;c=2"));
        assert!(roxmltree::Document::parse(&d).is_ok());
    }

    #[test]
    fn descriptions() {
        let xml = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device>
            <friendlyName>Kitchen</friendlyName><modelName>One</modelName><serviceList>
            <service><serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType><controlURL>rc</controlURL></service>
            <service><serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType><controlURL>/avt</controlURL></service>
            </serviceList></device></root>"#;
        let r = parse_description(xml, "http://1.2.3.4:80/a/desc.xml").unwrap();
        assert_eq!((r.name.as_str(), r.control.as_str()), ("Kitchen", "http://1.2.3.4:80/avt"));
        assert_eq!(r.volume.as_deref(), Some("http://1.2.3.4:80/a/rc"));
        assert_eq!(parse_description(&xml.replace("AVTransport", "Other"), "http://x/"), None);
        assert_eq!(join("http://x", "y"), "http://x/y");
    }
}
