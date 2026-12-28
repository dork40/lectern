//! Finds TVs and speakers: Chromecast and AirPlay by mDNS, Roku and DLNA by SSDP.
use super::{Device, Kind, dlna, roku};
use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use std::collections::{BTreeMap, BTreeSet};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

const CHROMECAST: &str = "_googlecast._tcp.local.";
const AIRPLAY: &str = "_airplay._tcp.local.";

/// Ask the network; returns sender and headers (in lower case) of all answers.
fn ssdp(target: &str, wait: Duration) -> std::io::Result<Vec<(String, BTreeMap<String, String>)>> {
    let question = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {target}\r\n\r\n"
    );
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.set_read_timeout(Some(Duration::from_millis(500)))?;
    s.set_multicast_ttl_v4(2)?;
    for _ in 0..2 {
        s.send_to(question.as_bytes(), "239.255.255.250:1900")?;
    }
    let (end, mut out, mut data) = (Instant::now() + wait, Vec::new(), [0; 65535]);
    while Instant::now() < end {
        let Ok((n, from)) = s.recv_from(&mut data) else { continue };
        let text = String::from_utf8_lossy(&data[..n]);
        let lines = text.split("\r\n").skip(1).filter_map(|l| l.split_once(':'));
        out.push((
            from.ip().to_string(),
            lines.map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect(),
        ));
    }
    Ok(out)
}

fn renderers() -> Vec<Device> {
    let answers = ssdp("urn:schemas-upnp-org:device:MediaRenderer:1", Duration::from_secs(3)).unwrap_or_else(|e| {
        log::info!("cannot look for DLNA devices: {e}");
        Vec::new()
    });
    let places: BTreeMap<String, String> =
        answers.into_iter().filter_map(|(ip, mut h)| Some((h.remove("location")?, ip))).collect();
    let device = |(place, ip): (String, String)| {
        let xml = place.starts_with("http://").then(|| super::get(&place, 3).ok()).flatten()?;
        let r = dlna::parse_description(&xml, &place)?;
        let model = if r.model.is_empty() { "Media renderer".into() } else { r.model };
        Some(Device {
            kind: Kind::Dlna { control: r.control, volume: r.volume },
            name: if r.name.is_empty() { ip.clone() } else { r.name },
            subtitle: format!("DLNA · {model}"),
            host: ip,
        })
    };
    places.into_iter().filter_map(device).collect()
}

fn from_mdns(kind: &str, s: &ResolvedService) -> Option<Device> {
    let host = s.get_addresses_v4().into_iter().next()?.to_string();
    let text = |key: &str| s.get_property_val_str(key).unwrap_or("").to_string();
    if kind == CHROMECAST {
        let model = text("md");
        let what = match model.as_str() {
            "Google Cast Group" => "Speaker group",
            "" => "TV",
            // bit 0: it has a screen
            _ if text("ca").parse::<u32>().is_ok_and(|c| c & 1 == 0) => "Speaker",
            m => m,
        };
        let name = Some(text("fn")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Chromecast".into());
        let subtitle = format!("Chromecast · {what}");
        return Some(Device { kind: Kind::Chromecast { port: s.get_port() }, name, subtitle, host });
    }
    let (id, model) = (text("deviceid"), text("model"));
    let name = s.get_fullname().split("._airplay").next()?.replace("\\", "");
    let subtitle = if model.is_empty() { "AirPlay".into() } else { format!("AirPlay · {model}") };
    Some(Device { kind: Kind::AirPlay { id, integrator: text("integrator") }, name, subtitle, host })
}

/// Look around for a few seconds. `airplay`: whether playing there is possible.
pub fn devices(airplay: bool) -> Vec<Device> {
    std::thread::scope(|s| {
        let dlna = s.spawn(renderers);
        let rokus = s.spawn(|| ssdp("roku:ecp", Duration::from_millis(2500)).unwrap_or_default());
        let mut announced = mdns(Duration::from_millis(3500));
        // Rokus answer as AirPlay devices even when they don't answer here
        let mut hosts: BTreeSet<String> = rokus.join().unwrap_or_default().into_iter().map(|(ip, _)| ip).collect();
        let airplay_hosts: BTreeSet<String> =
            announced.iter().filter(|d| matches!(d.kind, Kind::AirPlay { .. })).map(|d| d.host.clone()).collect();
        hosts.extend(airplay_hosts.iter().cloned());
        announced.retain(|d| match &d.kind {
            Kind::AirPlay { id, .. } => airplay && !id.is_empty(),
            _ => true,
        });
        let mut out = dlna.join().unwrap_or_default();
        for host in hosts {
            // over AirPlay it needs no extra channel on the TV
            let better = announced.iter().any(|d| d.host == host && matches!(d.kind, Kind::AirPlay { .. }));
            if !better && let Some((name, limited)) = roku::info(&host) {
                let subtitle = "Roku app (Media Assistant) · plays on the TV itself".into();
                out.push(Device { kind: Kind::Roku { limited }, name, subtitle, host });
            }
        }
        out.append(&mut announced);
        out.sort_by_key(|d| crate::text::casefold(&d.name));
        out
    })
}

fn mdns(wait: Duration) -> Vec<Device> {
    let mut out: BTreeMap<String, Device> = BTreeMap::new();
    let Ok(daemon) = ServiceDaemon::new() else { return Vec::new() };
    let end = Instant::now() + wait;
    let mut asked: Vec<_> = [CHROMECAST, AIRPLAY].iter().filter_map(|k| Some((*k, daemon.browse(k).ok()?))).collect();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        for (kind, events) in &mut asked {
            while let Ok(event) = events.try_recv() {
                if let ServiceEvent::ServiceResolved(s) = event
                    && let Some(d) = from_mdns(kind, &s)
                {
                    out.insert(s.get_fullname().to_string(), d);
                }
            }
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
    if let Ok(done) = daemon.shutdown() {
        let _ = done.recv_timeout(Duration::from_secs(1));
    }
    out.into_values().collect()
}
