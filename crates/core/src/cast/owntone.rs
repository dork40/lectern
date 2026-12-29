//! Lectern's own OwnTone, which brings the sound to AirPlay devices: separate settings, port and library. The player
//! writes finished sound into a pipe that OwnTone reads at the pace of the TV; title and cover go through a second one.
use super::airplay::{self, speaker_id};
use base64::Engine;
use rustix::fs::{CWD, FileType, Mode, OFlags, mknodat};
use serde_json::{Value, json};
use std::io::{Error, Result};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The preview must not talk to the OwnTone of the installed Lectern.
const PORT: u16 = if crate::consts::PREVIEW { 3691 } else { 3690 };
pub const RATE: u32 = 44100;
/// Seconds of sound OwnTone holds before the TV plays them: 96000 samples coming in, 2.25 s going out.
pub const BUFFERED: f64 = 96000.0 / RATE as f64 + 2.25;

pub fn find() -> Option<PathBuf> {
    let set = std::env::var_os("LECTERN_OWNTONE").filter(|v| !v.is_empty()).map(PathBuf::from);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).map(|d| d.join("owntone"));
    let usual = ["/usr/sbin/owntone", "/usr/bin/owntone"].map(PathBuf::from);
    let runs = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    set.into_iter().chain(dirs).chain(usual).find(runs)
}

/// Whether it has the fixes from packaging/owntone. Others crash when title and cover are sent.
fn has_fixes(program: &Path) -> bool {
    let mark = b"OWNTONE_AIRPLAY_SAMPLE_RATE";
    std::fs::read(program).is_ok_and(|d| d.windows(mark.len()).any(|w| w == mark))
}

/// 44.1 kHz for all; LECTERN_AIRPLAY_RATE=48000 for a device that needs it.
fn sample_rate() -> u32 {
    if std::env::var("LECTERN_AIRPLAY_RATE").is_ok_and(|r| r == "48000") { 48000 } else { RATE }
}

pub struct OwnTone {
    base: PathBuf,
    pairings: PathBuf,
    process: Mutex<Option<Child>>,
    /// Counts stops, so that whoever used an earlier run doesn't end a later one.
    round: AtomicU64,
}

fn other(e: impl std::fmt::Display) -> Error {
    Error::other(e.to_string())
}

impl OwnTone {
    /// `data`: Lectern's own data folder.
    pub fn new(data: &Path) -> Self {
        Self {
            base: data.join("owntone"),
            pairings: data.join("airplay-pairings.json"),
            process: Mutex::default(),
            round: AtomicU64::new(0),
        }
    }

    fn music(&self) -> PathBuf {
        self.base.join("music")
    }

    /// The ending matters: OwnTone cuts the name at the last dot to find the cover beside it.
    pub fn sound_pipe(&self) -> PathBuf {
        self.music().join("lectern.pcm")
    }

    pub fn text_pipe(&self) -> PathBuf {
        self.music().join("lectern.pcm.metadata")
    }

    fn settings(&self, names: &[String]) -> String {
        let quoted = |t: &str| t.replace(['"', '\\', '\n'], "");
        let devices: String =
            names.iter().map(|n| format!("airplay \"{}\" {{\n\traop_disable = true\n}}\n", quoted(n))).collect();
        let user = std::env::var("USER").unwrap_or_default();
        let level = std::env::var("LECTERN_OWNTONE_LOGLEVEL").unwrap_or_else(|_| "info".into());
        let (base, music) = (self.base.display(), self.music());
        format!(
            "general {{\n\tuid = \"{user}\"\n\tdb_path = \"{base}/owntone.db\"\n\tcache_dir = \"{base}\"\n\
             \tlogfile = \"{base}/owntone.log\"\n\tloglevel = {level}\n\twebsocket_port = 0\n\tipv6 = no\n\
             \ttrusted_networks = {{ \"localhost\" }}\n}}\nlibrary {{\n\tname = \"Lectern\"\n\tport = {PORT}\n\
             \tdirectories = {{ \"{}\" }}\n\tpipe_autostart = true\n\tpipe_sample_rate = {RATE}\n\
             \tpipe_bits_per_sample = 16\n}}\naudio {{\n\ttype = \"disabled\"\n}}\nairplay_shared {{\n\
             \tcontrol_port = 6001\n\ttiming_port = 6002\n}}\n{devices}mpd {{\n\tport = 0\n}}\n",
            music.display()
        )
    }

    /// Copy the pairings into OwnTone's list of speakers, while it doesn't run.
    fn install_keys(&self, pairings: &serde_json::Map<String, Value>) -> rusqlite::Result<()> {
        if pairings.is_empty() {
            return Ok(());
        }
        let mut db = rusqlite::Connection::open(self.base.join("owntone.db"))?;
        let db = db.transaction()?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS speakers(id INTEGER PRIMARY KEY NOT NULL, selected INTEGER NOT NULL, \
             volume INTEGER NOT NULL, name VARCHAR(255) DEFAULT NULL, auth_key VARCHAR(2048) DEFAULT NULL, \
             format INTEGER DEFAULT 0, offset_ms INTEGER DEFAULT 0)",
            [],
        )?;
        for (device, p) in pairings {
            let (Some(id), Some(name), Some(key)) = (speaker_id(device), p["name"].as_str(), p["auth_key"].as_str())
            else {
                continue;
            };
            let id = id as i64;
            let volume: i64 =
                db.query_row("SELECT volume FROM speakers WHERE id=?", [id], |r| r.get(0)).unwrap_or(60);
            db.execute(
                "INSERT OR REPLACE INTO speakers(id, selected, volume, name, auth_key, format, offset_ms) \
                 VALUES(?, 0, ?, ?, ?, 0, 0)",
                rusqlite::params![id, volume, name, key],
            )?;
        }
        db.commit()
    }

    fn process(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.process.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn running(&self) -> bool {
        self.process().as_mut().is_some_and(|p| p.try_wait().is_ok_and(|s| s.is_none()))
    }

    pub fn start(&self) -> Result<()> {
        if self.running() {
            return Ok(());
        }
        let program = find().ok_or_else(|| other("OwnTone isn't installed (AUR package: owntone-server)"))?;
        std::fs::create_dir_all(self.music())?;
        let pairings = airplay::load(&self.pairings).map_err(other)?;
        let names: Vec<String> = pairings.values().filter_map(|p| Some(p["name"].as_str()?.to_string())).collect();
        std::fs::write(self.base.join("owntone.conf"), self.settings(&names))?;
        self.install_keys(&pairings).map_err(other)?;
        let fixed = has_fixes(&program);
        for old in ["lectern", "lectern.metadata"] {
            let _ = std::fs::remove_file(self.music().join(old)); // names before Lectern 0.7.4
        }
        let pipe = |p: PathBuf| match mknodat(CWD, p, FileType::Fifo, Mode::from_raw_mode(0o600), 0) {
            Err(rustix::io::Errno::EXIST) | Ok(()) => Ok(()),
            Err(e) => Err(Error::from(e)),
        };
        pipe(self.sound_pipe())?;
        if fixed {
            pipe(self.text_pipe())?;
        } else {
            let _ = std::fs::remove_file(self.text_pipe());
        }
        log::info!("starting OwnTone ({})", if fixed { "with Lectern's fixes" } else { "stock: no title and cover" });
        let mut c = Command::new(program);
        c.arg("-f").arg("-c").arg(self.base.join("owntone.conf")).process_group(0);
        c.env("OWNTONE_AIRPLAY_SAMPLE_RATE", sample_rate().to_string());
        let child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        self.process().replace(child);
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if !self.running() {
                let log = self.base.join("owntone.log");
                return Err(other(format!("OwnTone stopped right after starting; see {}", log.display())));
            }
            if self.call("GET", "/config", None).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(other("OwnTone didn't start"))
    }

    pub fn pairings(&self) -> &Path {
        &self.pairings
    }

    pub fn round(&self) -> u64 {
        self.round.load(Relaxed)
    }

    /// Stop it, unless that happened already and it runs for somebody else now.
    pub fn stop_round(&self, round: u64) {
        if self.round() == round {
            self.stop();
        }
    }

    pub fn stop(&self) {
        self.round.fetch_add(1, Relaxed);
        if self.running() {
            let _ = self.call("PUT", "/player/stop", None);
            let _ = self.call("PUT", "/outputs/set", Some(json!({"outputs": []})));
        }
        let mut process = self.process(); // held until it is gone: who else stops it waits too
        let Some(mut p) = process.take() else { return };
        if let Some(pid) = rustix::process::Pid::from_raw(p.id() as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if !matches!(p.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = p.kill();
        let _ = p.wait();
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("http://127.0.0.1:{PORT}/api{path}");
        let limit = Some(Duration::from_secs(5));
        let agent = super::agent();
        let answer = match method {
            "GET" => agent.get(&url).config().timeout_global(limit).build().call(),
            m => {
                let r = if m == "PUT" { agent.put(&url) } else { agent.post(&url) };
                r.config().timeout_global(limit).build().send(body.map_or(String::new(), |b| b.to_string()))
            }
        };
        let mut answer = answer.map_err(|e| other(format!("OwnTone {method} {path}: {e}")))?;
        let data = answer.body_mut().read_to_vec().map_err(other)?;
        Ok(serde_json::from_slice(&data).unwrap_or(Value::Null))
    }

    fn pipe_track(&self) -> Result<Option<i64>> {
        let found = self.call("GET", "/search?type=tracks&query=lectern", None)?;
        let mut items = found["tracks"]["items"].as_array().into_iter().flatten();
        Ok(items.find(|t| t["data_kind"] == "pipe").and_then(|t| t["id"].as_i64()))
    }

    /// Wait until OwnTone knows the pipe and the device, then play the pipe there.
    pub fn play_on(&self, speaker: u64, name: &str) -> Result<()> {
        let wait = |ready: &dyn Fn() -> Result<bool>| {
            let end = Instant::now() + Duration::from_secs(20);
            while Instant::now() < end {
                if ready().unwrap_or(false) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            false
        };
        if !wait(&|| Ok(self.pipe_track()?.is_some())) {
            return Err(other("OwnTone didn't pick up Lectern's audio feed"));
        }
        if !wait(&|| Ok(self.volume(speaker)?.is_some())) {
            return Err(other(format!("OwnTone can't see {name} on the network")));
        }
        let track = self.pipe_track()?.ok_or_else(|| other("OwnTone hasn't picked up Lectern's audio pipe"))?;
        self.call("PUT", "/outputs/set", Some(json!({"outputs": [speaker.to_string()]})))?;
        self.call("POST", &format!("/queue/items/add?uris=library:track:{track}&clear=true&playback=start"), None)?;
        Ok(())
    }

    /// The volume of a device, if OwnTone sees it.
    pub fn volume(&self, speaker: u64) -> Result<Option<i64>> {
        let all = self.call("GET", "/outputs", None)?;
        let mut outputs = all["outputs"].as_array().into_iter().flatten();
        let id = speaker.to_string();
        Ok(outputs
            .find(|o| o["id"] == json!(id) || o["id"].as_u64() == Some(speaker))
            .and_then(|o| o["volume"].as_i64()))
    }

    pub fn set_volume(&self, speaker: u64, volume: i64) -> Result<()> {
        self.call("PUT", &format!("/outputs/{speaker}"), Some(json!({"volume": volume.clamp(0, 100)}))).map(|_| ())
    }

    /// The cover beside the pipe, which OwnTone takes when it has no other.
    pub fn set_cover(&self, jpeg: Option<&[u8]>) {
        let file = self.music().join("lectern.jpg");
        let done = match jpeg {
            Some(d) => crate::consts::write_atomic(&file, d),
            None => std::fs::remove_file(&file).or_else(|e| if file.exists() { Err(e) } else { Ok(()) }),
        };
        if let Err(e) = done {
            log::info!("couldn't write the AirPlay cover: {e}");
        }
    }
}

impl Drop for OwnTone {
    fn drop(&mut self) {
        self.stop();
    }
}

// --------------------------------------------------------------------- pipes
/// Open for reading and writing, which never waits for the other side.
pub fn open_pipe(path: &Path) -> Result<OwnedFd> {
    Ok(rustix::fs::open(path, OFlags::RDWR | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?)
}

/// Bytes waiting in a pipe.
pub fn queued(pipe: &OwnedFd) -> u64 {
    rustix::io::ioctl_fionread(pipe).unwrap_or(0)
}

/// Throw away what waits in a pipe: old sound after a jump.
pub fn drain(pipe: &OwnedFd) {
    let mut part = vec![0; 1 << 16];
    while rustix::io::read(pipe, &mut part).is_ok_and(|n| n > 0) {}
}

/// Writes whole messages or nothing: after half a message OwnTone would never read this pipe again.
pub struct Messages(OwnedFd);

impl Messages {
    pub fn open(path: &Path) -> Result<Self> {
        let pipe = open_pipe(path)?;
        let _ = rustix::pipe::fcntl_setpipe_size(&pipe, 1 << 20); // room for a cover
        Ok(Self(pipe))
    }

    fn room(&self) -> u64 {
        (rustix::pipe::fcntl_getpipe_size(&self.0).unwrap_or(0) as u64).saturating_sub(queued(&self.0))
    }

    /// False if there was no room for all of it in time.
    pub fn write(&self, mut data: &[u8], wait: Duration) -> bool {
        let end = Instant::now() + wait;
        while self.room() < data.len() as u64 {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        while !data.is_empty() {
            match rustix::io::write(&self.0, data) {
                Ok(n) => data = &data[n..],
                Err(rustix::io::Errno::AGAIN) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => return false,
            }
        }
        true
    }
}

/// One item in the form of shairport-sync, which OwnTone reads.
pub fn message(kind: &str, code: &str, data: &[u8]) -> Vec<u8> {
    let hex = |t: &str| crate::scanner::hex(t.as_bytes());
    let mut out =
        format!("<item><type>{}</type><code>{}</code><length>{}</length>", hex(kind), hex(code), data.len());
    if !data.is_empty() {
        let text = base64::engine::general_purpose::STANDARD.encode(data);
        out += &format!("\n<data encoding=\"base64\">\n{text}</data>");
    }
    (out + "</item>\n").into_bytes()
}

// ------------------------------------------------------------------- advice
/// ufw is on and has no rules for the ports the TV has to reach.
pub fn firewall_in_the_way() -> bool {
    let read = |f: &str| std::fs::read_to_string(f).ok();
    let on = read("/etc/ufw/ufw.conf").is_some_and(|c| c.contains("ENABLED=yes"));
    on && read("/etc/ufw/user.rules").is_some_and(|r| !r.contains("6001:6002") || !r.contains("319:320"))
}

/// OwnTone may not open the ports of the exact clock. Some TVs then play too fast and stutter.
pub fn no_exact_clock() -> bool {
    let Some(program) = find() else { return false };
    let Ok(out) =
        Command::new("getcap").arg(program).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    else {
        return false;
    };
    let start = std::fs::read_to_string("/proc/sys/net/ipv4/ip_unprivileged_port_start");
    let start: u32 = start.ok().and_then(|s| s.trim().parse().ok()).unwrap_or(1024);
    !out.contains("cap_net_bind_service") && start > 319
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_messages_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pipe");
        mknodat(CWD, &path, FileType::Fifo, Mode::from_raw_mode(0o600), 0).unwrap();
        let m = Messages::open(&path).unwrap();
        let room = m.room() as usize;
        assert!(room >= 65536);
        assert!(m.write(&vec![b'a'; room - 10], Duration::ZERO));
        assert!(!m.write(&[b'b'; 100], Duration::from_millis(100)));
        assert_eq!(queued(&m.0), room as u64 - 10);
        drain(&m.0);
        assert_eq!(queued(&m.0), 0);
    }

    #[test]
    fn messages_look_like_shairports() {
        let m = String::from_utf8(message("core", "minm", b"Harbour")).unwrap();
        assert!(m.starts_with("<item><type>636f7265</type><code>6d696e6d</code><length>7</length>\n<data"));
        assert!(m.ends_with("SGFyYm91cg==</data></item>\n"));
        assert!(message("ssnc", "pfls", b"").ends_with(b"<length>0</length></item>\n"));
    }

    #[test]
    fn keys_reach_owntone_and_volumes_stay() {
        let dir = tempfile::tempdir().unwrap();
        let o = OwnTone::new(dir.path());
        std::fs::create_dir_all(&o.base).unwrap();
        let list = |key: &str| {
            let all = json!({"00:00:00:00:00:2A": {"name": "TV", "auth_key": key}, "odd": 1});
            all.as_object().unwrap().clone()
        };
        o.install_keys(&list("aa")).unwrap();
        let db = rusqlite::Connection::open(o.base.join("owntone.db")).unwrap();
        db.execute("UPDATE speakers SET volume=33", []).unwrap();
        o.install_keys(&list("bb")).unwrap();
        let row = db.query_row("SELECT id, volume, name, auth_key FROM speakers", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        });
        assert_eq!(row.unwrap(), (42i64, 33i64, "TV".to_string(), "bb".to_string()));
        assert!(o.settings(&["A \"quoted\" TV".into()]).contains("airplay \"A quoted TV\" {"));
    }
}
