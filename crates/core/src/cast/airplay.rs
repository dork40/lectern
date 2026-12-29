//! Pairing with AirPlay 2 devices: HomeKit's pair-setup with the code the TV shows (SRP-6a with SHA-512 and the 3072-bit
//! group, Ed25519, ChaCha20-Poly1305). Lectern pairs as the OwnTone it runs, and hands the keys over to that.
use crate::consts::write_atomic;
use crate::db::now;
use crate::scanner::hex;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use num_bigint::BigUint;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Where AirPlay devices listen.
pub const PORT: u16 = 7000;

pub type Result<T> = std::result::Result<T, String>;

const IDENTIFIER: u8 = 1;
const SALT: u8 = 2;
const PUBLIC_KEY: u8 = 3;
const PROOF: u8 = 4;
const ENCRYPTED: u8 = 5;
const STEP: u8 = 6;
const ERROR: u8 = 7;
const SIGNATURE: u8 = 10;

/// Pack items as type, length and value; long ones in pieces.
fn pack(items: &[(u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (kind, value) in items {
        if value.is_empty() {
            out.extend([*kind, 0]);
        }
        for part in value.chunks(255) {
            out.extend([*kind, part.len() as u8]);
            out.extend(part);
        }
    }
    out
}

fn unpack(mut d: &[u8]) -> HashMap<u8, Vec<u8>> {
    let (mut out, mut last): (HashMap<u8, Vec<u8>>, _) = (HashMap::new(), None);
    while let [kind, n, rest @ ..] = d {
        let (value, after) = rest.split_at((*n as usize).min(rest.len()));
        if last == Some(*kind) {
            out.entry(*kind).or_default().extend(value);
        } else {
            out.insert(*kind, value.to_vec());
        }
        (last, d) = (Some(*kind), after);
    }
    out
}

/// The 3072-bit group of RFC 5054.
static N: LazyLock<BigUint> = LazyLock::new(|| {
    let hex = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DD\
        EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED\
        EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F\
        83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3B\
        E39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA0510\
        15728E5A8AAAC42DAD33170D04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7DB3970F85A6E1E4C7\
        ABF5AE8CDB0933D71E8C94E04A25619DCEE3D2261AD2EE6BF12FFA06D98A0864D87602733EC86A64521F2B18177B200C\
        BBE117577A615D6C770988C0BAD946E208E24FA074E5AB3143DB5BFCE0FD108E4B82D120A93AD2CAFFFFFFFFFFFFFFFF";
    BigUint::parse_bytes(hex.as_bytes(), 16).expect("a number")
});

fn hash(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha512::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().to_vec()
}

fn padded(n: &BigUint) -> Vec<u8> {
    let d = n.to_bytes_be();
    [vec![0; 384 - d.len()], d].concat()
}

struct Srp {
    public: Vec<u8>,
    proof: Vec<u8>,
    answer: Vec<u8>,
    key: Vec<u8>,
}

fn srp(code: &str, salt: &[u8], server: &[u8], secret: &[u8; 32]) -> Result<Srp> {
    let (g, a, b) = (BigUint::from(5u8), BigUint::from_bytes_be(secret), BigUint::from_bytes_be(server));
    if &b % &*N == BigUint::ZERO || server.len() > 384 {
        return Err("bad server public key".into());
    }
    let name = b"Pair-Setup";
    let public = g.modpow(&a, &N);
    let k = BigUint::from_bytes_be(&hash(&[&N.to_bytes_be(), &padded(&g)]));
    let u = BigUint::from_bytes_be(&hash(&[&padded(&public), &padded(&b)]));
    let x = BigUint::from_bytes_be(&hash(&[salt, &hash(&[name, b":", code.as_bytes()])]));
    let base = (&b % &*N + &*N * &k - &k * g.modpow(&x, &N)) % &*N;
    let shared = base.modpow(&(a + u * x), &N);
    let key = hash(&[&shared.to_bytes_be()]);
    let (hn, hg) = (hash(&[&N.to_bytes_be()]), hash(&[&g.to_bytes_be()]));
    let mixed: Vec<u8> = hn.iter().zip(hg).map(|(a, b)| a ^ b).collect();
    let public = public.to_bytes_be();
    let proof = hash(&[&mixed, &hash(&[name]), salt, &public, server, &key]);
    let answer = hash(&[&public, &proof, &key]);
    Ok(Srp { public, proof, answer, key })
}

fn derive(what: &str, secret: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    let hk = hkdf::Hkdf::<Sha512>::new(Some(format!("Pair-Setup-{what}-Salt").as_bytes()), secret);
    hk.expand(format!("Pair-Setup-{what}-Info").as_bytes(), &mut out).expect("32 bytes are few enough");
    out
}

/// MurmurHash64A, from which OwnTone makes its identity out of its library's name.
fn murmur(data: &[u8]) -> u64 {
    const M: u64 = 0xc6a4_a793_5bd1_e995;
    let mut h = (data.len() as u64).wrapping_mul(M);
    let (blocks, tail) = data.as_chunks::<8>();
    for b in blocks {
        let mut k = u64::from_le_bytes(*b).wrapping_mul(M);
        k ^= k >> 47;
        h = (h ^ k.wrapping_mul(M)).wrapping_mul(M);
    }
    for (i, b) in tail.iter().enumerate() {
        h ^= u64::from(*b) << (8 * i);
    }
    if !tail.is_empty() {
        h = h.wrapping_mul(M);
    }
    h ^= h >> 47;
    h = h.wrapping_mul(M);
    h ^ h >> 47
}

/// Who Lectern's OwnTone is for AirPlay devices.
pub fn own_id() -> String {
    format!("{:016X}", murmur(b"Lectern"))
}

/// OwnTone's number for a device: its "deviceid", a MAC address, read as a number.
pub fn speaker_id(device: &str) -> Option<u64> {
    u64::from_str_radix(&device.replace(':', ""), 16).ok()
}

/// One connection for the whole pairing, as the TV expects it.
pub struct Pairing {
    stream: TcpStream,
    host: String,
    buf: Vec<u8>,
    salt: Vec<u8>,
    server: Vec<u8>,
}

/// Keys from a pairing, in the form OwnTone stores them: own secret and public key, and the device's public key.
pub struct Paired {
    pub auth_key: String,
    pub device: Vec<u8>,
}

impl Pairing {
    /// Afterwards the device shows its code.
    pub fn begin(host: &str, port: u16) -> Result<Self> {
        let text = |e: std::io::Error| e.to_string();
        let address = (host, port).to_socket_addrs().map_err(text)?.next().ok_or("no address")?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(10)).map_err(text)?;
        let mut me = Self { stream, host: host.into(), buf: vec![], salt: vec![], server: vec![] };
        me.send("/pair-pin-start", &[])?;
        let _ = me.receive(2.5); // some TVs (Roku) never answer this
        me.send("/pair-setup", &pack(&[(0, &[0]), (STEP, &[1])]))?;
        let mut m2 = me.answer()?;
        if m2.contains_key(&ERROR) {
            return Err("the device refused pairing (it may be busy, or locked after wrong codes)".into());
        }
        let missing = "the device's answer was incomplete";
        (me.salt, me.server) = (m2.remove(&SALT).ok_or(missing)?, m2.remove(&PUBLIC_KEY).ok_or(missing)?);
        Ok(me)
    }

    fn send(&mut self, path: &str, body: &[u8]) -> Result<()> {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: AirPlay/320.20\r\nConnection: keep-alive\r\n\
             X-Apple-HKP: 3\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            self.host,
            body.len()
        );
        self.stream.write_all(&[head.as_bytes(), body].concat()).map_err(|e| e.to_string())
    }

    fn fill(&mut self, end: Instant) -> Result<()> {
        let left = end.saturating_duration_since(Instant::now()).max(Duration::from_millis(100));
        self.stream.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
        let mut part = [0; 4096];
        match self.stream.read(&mut part) {
            Ok(0) => Err("the device closed the connection".into()),
            Ok(n) if self.buf.len() < 1 << 20 => {
                self.buf.extend(&part[..n]);
                Ok(())
            }
            Ok(_) => Err("the device's answer is too long".into()),
            Err(_) => Err("the device didn't answer".into()),
        }
    }

    fn receive(&mut self, seconds: f64) -> Result<(u16, Vec<u8>)> {
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        let at = loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            self.fill(end)?;
        };
        let head = String::from_utf8_lossy(&self.buf[..at]).into_owned();
        let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or("a strange answer")?;
        let mut lines = head.lines().filter_map(|l| l.split_once(':'));
        let length = lines.find(|(k, _)| k.eq_ignore_ascii_case("content-length"));
        let length = length.and_then(|(_, v)| v.trim().parse::<usize>().ok()).unwrap_or(0).min(1 << 20);
        while self.buf.len() < at + 4 + length {
            self.fill(end)?;
        }
        let body = self.buf[at + 4..at + 4 + length].to_vec();
        self.buf.drain(..at + 4 + length);
        Ok((status, body))
    }

    fn answer(&mut self) -> Result<HashMap<u8, Vec<u8>>> {
        loop {
            match self.receive(20.0)? {
                (200, body) if !body.is_empty() => return Ok(unpack(&body)),
                (200, _) => {} // the late answer to /pair-pin-start
                (status, _) => return Err(format!("device answered HTTP {status}")),
            }
        }
    }

    pub fn finish(mut self, code: &str) -> Result<Paired> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| e.to_string())?;
        let s = srp(code, &self.salt, &self.server, &secret)?;
        self.send("/pair-setup", &pack(&[(STEP, &[3]), (PUBLIC_KEY, &s.public), (PROOF, &s.proof)]))?;
        let m4 = self.answer()?;
        if m4.contains_key(&ERROR) || m4.get(&PROOF) != Some(&s.answer) {
            return Err("wrong code".into());
        }
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
        let own = SigningKey::from_bytes(&seed);
        let (id, public) = (own_id(), own.verifying_key().to_bytes());
        let sign = own.sign(&[&derive("Controller-Sign", &s.key)[..], id.as_bytes(), &public].concat());
        let inner = pack(&[(IDENTIFIER, id.as_bytes()), (PUBLIC_KEY, &public), (SIGNATURE, &sign.to_bytes())]);
        let cipher = ChaCha20Poly1305::new(&Key::from(derive("Encrypt", &s.key)));
        let nonce = |n: &[u8; 8]| Nonce::from(<[u8; 12]>::try_from([&[0; 4][..], n].concat()).expect("twelve bytes"));
        let sealed = cipher.encrypt(&nonce(b"PS-Msg05"), &inner[..]).map_err(|e| e.to_string())?;
        self.send("/pair-setup", &pack(&[(STEP, &[5]), (ENCRYPTED, &sealed)]))?;
        let m6 = self.answer()?;
        if m6.contains_key(&ERROR) {
            return Err("the device rejected the pairing".into());
        }
        let wrong = "the device's answer didn't check out";
        let inner = cipher.decrypt(&nonce(b"PS-Msg06"), &m6.get(&ENCRYPTED).ok_or(wrong)?[..]).map_err(|_| wrong)?;
        let inner = unpack(&inner);
        let part = |k: u8| inner.get(&k).ok_or(wrong);
        let (device, theirs) = (part(IDENTIFIER)?, part(PUBLIC_KEY)?);
        let key: [u8; 32] = theirs[..].try_into().map_err(|_| wrong)?;
        let sign = Signature::from_slice(part(SIGNATURE)?).map_err(|_| wrong)?;
        let said = [&derive("Accessory-Sign", &s.key)[..], device, theirs].concat();
        VerifyingKey::from_bytes(&key).and_then(|k| k.verify_strict(&said, &sign)).map_err(|_| wrong)?;
        Ok(Paired { auth_key: hex(&[&seed[..], &public, theirs].concat()), device: device.clone() })
    }
}

// ----------------------------------------------------------------- the file
/// All pairings, by device. Empty if there is no file; an error if there is one that can't be read.
pub fn load(file: &Path) -> Result<Map<String, Value>> {
    match std::fs::read(file) {
        Ok(d) => serde_json::from_slice(&d).map_err(|e| format!("{} can't be read: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("{} can't be read: {e}", file.display())),
    }
}

/// Add a pairing. Everything else in the file stays.
pub fn save(file: &Path, device: &str, name: &str, auth_key: &str) -> Result<()> {
    let mut all = load(file)?;
    let mut entry = all.get(device).and_then(Value::as_object).cloned().unwrap_or_default();
    entry.extend(
        [("name", json!(name)), ("auth_key", json!(auth_key)), ("paired", json!(now()))].map(|(k, v)| (k.into(), v)),
    );
    all.insert(device.into(), Value::Object(entry));
    let mut text = Vec::new();
    let style = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut writer = serde_json::Serializer::with_formatter(&mut text, style);
    serde::Serialize::serialize(&all, &mut writer).map_err(|e| e.to_string())?;
    // plain ASCII like the Python version's
    let mut out = String::new();
    for c in String::from_utf8_lossy(&text).chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            c.encode_utf16(&mut [0; 2]).iter().for_each(|u| out += &format!("\\u{u:04x}"));
        }
    }
    private(file)?;
    write_atomic(file, out.as_bytes()).map_err(|e| e.to_string())?;
    private(file)
}

/// These are keys: nobody else may read them.
#[cfg(unix)]
fn private(file: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(not(unix))]
fn private(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_long_values() {
        let long: Vec<u8> = (0..=255).cycle().take(512).collect();
        let d = pack(&[(6, &[1]), (3, &long), (7, &[])]);
        assert_eq!(d[..5], [6, 1, 1, 3, 255]);
        let back = unpack(&d);
        assert_eq!((&back[&6], &back[&3], &back[&7]), (&vec![1], &long, &vec![]));
        unpack(&[1, 200, 3]); // cut off
    }

    #[test]
    fn identity_as_owntone_has_it() {
        assert_eq!(own_id(), "929D3B75E92FEDA6");
        assert_eq!(speaker_id("C7:C1:8D:67:A9:19"), Some(219_634_114_996_505));
        assert_eq!(speaker_id("x"), None);
    }

    #[test]
    fn pairings_keep_what_they_dont_know() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("airplay-pairings.json");
        std::fs::write(&file, r#"{"A": {"name": "TV", "auth_key": "00", "paired": 1.5, "new": [1]}, "B": 7}"#)
            .unwrap();
        save(&file, "C", "Küche ☃", "ff").unwrap();
        save(&file, "A", "TV 2", "01").unwrap();
        let all = load(&file).unwrap();
        assert_eq!((&all["A"]["new"], &all["A"]["name"], &all["B"]), (&json!([1]), &json!("TV 2"), &json!(7)));
        assert_eq!(all["C"]["name"], "Küche ☃");
        assert!(std::fs::read(&file).unwrap().is_ascii());
        std::fs::write(&file, "{ damaged").unwrap();
        assert!(save(&file, "D", "x", "y").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ damaged", "a file it can't read is left alone");
    }
}
