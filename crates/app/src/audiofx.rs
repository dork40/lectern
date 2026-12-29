//! The sound on its way to the speakers: silence skipping, speed, pitch, equalizer, boost, night mode, limiter, fade.
//!
//! With gst-plugins-bad's LADSPA bridge and swh-plugins:
//!
//! ```text
//! s16 ! silence ! scaletempo ! pitch ! F32 stereo ! equalizer-10bands ! equalizer-nbands ! level
//!   ! volume(dyn) ! SC4 compressor ! look-ahead limiter ! volume(fade)
//! ```
//!
//! The boost drives the look-ahead limiter, so it gets louder without clipping; the compressor in front evens out the
//! narration so the limiter doesn't pump. Without those plugins `audioamplify ! rglimiter` takes their place.
use gst::prelude::*;
use lectern_core::effects::{
    EffectSettings, FALLBACK_CEILING_DB, FALLBACK_MAX_DRIVE_DB, GainController, MAX_DRIVE_DB, VOICE_CLARITY_BANDS,
    boost_amount,
};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const LEVEL_INTERVAL_NS: u64 = 50_000_000;
/// A fixed rate: the LADSPA bridge can end up with a different one on each side.
const FX_RATE: i32 = 44100;
const LIMITER: &str = "ladspa-fast-lookahead-limiter-1913-so-fastlookaheadlimiter";
const COMPRESSOR: &str = "ladspa-sc4-1882-so-sc4";

/// Set a number, whatever kind of number the element wants.
fn set(object: &impl IsA<gst::glib::Object>, name: &str, v: f64) {
    use gst::glib::Type;
    let Some(spec) = object.find_property(name) else { return };
    match spec.value_type() {
        Type::F32 => object.set_property(name, v as f32),
        Type::F64 => object.set_property(name, v),
        Type::I32 => object.set_property(name, v as i32),
        Type::U32 => object.set_property(name, v as u32),
        Type::I64 => object.set_property(name, v as i64),
        Type::U64 => object.set_property(name, v as u64),
        _ => object.set_property_from_str(name, &(v as i64).to_string()),
    }
}

/// Shortens long pauses. Once the sound has stayed quiet for longer than `MAX_PAUSE`, further quiet buffers are
/// dropped and what follows is moved forward by as much. Starts over with every seek and every file.
struct SilenceSkipper {
    sink: gst::Pad,
    src: gst::Pad,
    state: Arc<Mutex<Silence>>,
    probe: RefCell<Option<gst::PadProbeId>>,
}

#[derive(Default)]
struct Silence {
    seconds: f64,
    removed_ns: i64,
}

const MAX_PAUSE: f64 = 0.4;
/// -40 dB of full scale
const QUIET: f64 = 327.68;

/// Loudness from every seventh sample, and the number of samples.
fn loudness(data: &[u8]) -> (f64, usize) {
    let (samples, _) = data.as_chunks::<2>();
    let seen = samples.iter().step_by(7).map(|s| f64::from(i16::from_le_bytes(*s)));
    let (sum, n) = seen.fold((0.0, 0u32), |(s, n), v| (s + v * v, n + 1));
    (if n > 0 { (sum / f64::from(n)).sqrt() } else { 0.0 }, samples.len())
}

impl SilenceSkipper {
    fn new(element: &gst::Element) -> Option<Self> {
        let (sink, src) = (element.static_pad("sink")?, element.static_pad("src")?);
        let state = Arc::new(Mutex::new(Silence::default()));
        let (s, out) = (state.clone(), src.clone());
        sink.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH, move |_, info| {
            if info.event().is_some_and(|e| matches!(e.type_(), gst::EventType::Segment | gst::EventType::FlushStop))
            {
                *s.lock().unwrap_or_else(|e| e.into_inner()) = Silence::default();
                out.set_offset(0);
            }
            gst::PadProbeReturn::Ok
        });
        Some(Self { sink, src, state, probe: RefCell::new(None) })
    }

    /// The buffers are only looked at while it is on.
    fn enable(&self, on: bool) {
        if on == self.probe.borrow().is_some() {
            return;
        }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).seconds = 0.0;
        if let Some(id) = self.probe.take() {
            self.sink.remove_probe(id);
            return;
        }
        let (state, src) = (self.state.clone(), self.src.clone());
        let look = move |pad: &gst::Pad, info: &mut gst::PadProbeInfo| -> Option<gst::PadProbeReturn> {
            let caps = pad.current_caps()?;
            let s = caps.structure(0)?;
            let per_second = s.get::<i32>("rate").ok()? * s.get::<i32>("channels").ok()?;
            if s.get::<&str>("format").ok()? != "S16LE" || per_second <= 0 {
                return None;
            }
            let map = info.buffer()?.map_readable().ok()?;
            if map.is_empty() {
                return None;
            }
            let (loud, n) = loudness(&map);
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            if loud >= QUIET {
                state.seconds = 0.0;
                return None;
            }
            let seconds = n as f64 / f64::from(per_second);
            state.seconds += seconds;
            if state.seconds <= MAX_PAUSE {
                return None;
            }
            state.removed_ns += (seconds * 1e9) as i64;
            src.set_offset(-state.removed_ns);
            Some(gst::PadProbeReturn::Drop)
        };
        let id = self.sink.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
            look(pad, info).unwrap_or(gst::PadProbeReturn::Ok)
        });
        self.probe.replace(id);
    }
}

/// Makes `pitch` begin every file at zero. Otherwise it goes on counting from the file before, and in a change without
/// a gap the next file came late by everything played so far. When a new stream arrives, the element gets its last
/// samples out and is flushed; neither event leaves it.
fn fresh_start(element: &gst::Element) {
    let (Some(sink), Some(src)) = (element.static_pad("sink"), element.static_pad("src")) else { return };
    let kinds = gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH;
    let (inside, played) = (Arc::new(AtomicBool::new(false)), AtomicBool::new(false));
    let ours = inside.clone();
    sink.add_probe(kinds, move |pad, info| {
        let Some(kind) = info.event().map(|e| e.type_()) else { return gst::PadProbeReturn::Ok };
        if ours.load(Ordering::SeqCst) {
            return gst::PadProbeReturn::Ok;
        }
        if kind == gst::EventType::Segment {
            played.store(true, Ordering::SeqCst);
        } else if kind == gst::EventType::StreamStart && played.swap(false, Ordering::SeqCst) {
            ours.store(true, Ordering::SeqCst);
            pad.send_event(gst::event::Eos::new());
            pad.send_event(gst::event::FlushStop::new(false));
            ours.store(false, Ordering::SeqCst);
        }
        gst::PadProbeReturn::Ok
    });
    src.add_probe(kinds, move |_, info| {
        let ending =
            info.event().is_some_and(|e| matches!(e.type_(), gst::EventType::Eos | gst::EventType::FlushStop));
        if ending && inside.load(Ordering::SeqCst) { gst::PadProbeReturn::Drop } else { gst::PadProbeReturn::Ok }
    });
}

pub struct EffectsChain {
    pub bin: gst::Bin,
    /// With the compressor and the look-ahead limiter.
    pub pro: bool,
    controller: RefCell<GainController>,
    skipper: Option<SilenceSkipper>,
}

impl EffectsChain {
    /// `pro`: None uses the better plugins if they are there.
    pub fn new(pro: Option<bool>) -> Result<Self, gst::glib::BoolError> {
        let there = |f: &str| gst::ElementFactory::find(f).is_some();
        let pro = pro.unwrap_or_else(|| there(LIMITER) && there(COMPRESSOR));
        if !pro {
            log::warn!("swh-plugins (LADSPA) not found: using the basic boost/limiter");
        }
        let stages = if pro {
            [(COMPRESSOR, "compressor"), (LIMITER, "limiter")]
        } else {
            [("audioamplify", "boost"), ("rglimiter", "limiter")]
        };
        let bin = gst::Bin::with_name("lectern-fx");
        let mut chain: Vec<gst::Element> = Vec::new();
        let layout = [
            ("audioconvert", ""),
            ("capsfilter", "s16"),
            ("identity", "silence"),
            ("audioconvert", ""),
            ("scaletempo", "tempo"),
            ("pitch", "shifter"),
            ("audioconvert", ""),
            ("audioresample", ""),
            ("capsfilter", "caps"),
            ("equalizer-10bands", "eq"),
            ("equalizer-nbands", "tone"),
            ("level", "level"),
            ("volume", "dyn"),
            stages[0],
            stages[1],
            ("volume", "fade"),
            ("audioconvert", ""),
        ];
        for (factory, name) in layout {
            let mut make = gst::ElementFactory::make(factory);
            if !name.is_empty() {
                make = make.name(name);
            }
            match make.build() {
                Ok(e) => {
                    bin.add(&e)?;
                    chain.push(e);
                }
                Err(_) => log::info!("GStreamer element {factory} is not available"),
            }
        }
        gst::Element::link_many(&chain)?;
        for (name, e) in [("sink", chain.first()), ("src", chain.last())] {
            let pad = e.and_then(|e| e.static_pad(name)).ok_or(gst::glib::bool_error!("no audio elements"))?;
            bin.add_pad(&gst::GhostPad::with_target(&pad)?)?;
        }
        let fx = Self {
            skipper: bin.by_name("silence").as_ref().and_then(SilenceSkipper::new),
            bin,
            pro,
            controller: RefCell::default(),
        };
        fx.set_up();
        fx.apply(&EffectSettings::default());
        Ok(fx)
    }

    fn get(&self, name: &str) -> Option<gst::Element> {
        self.bin.by_name(name)
    }

    fn set(&self, element: &str, property: &str, v: f64) {
        if let Some(e) = self.get(element) {
            set(&e, property, v);
        }
    }

    fn set_up(&self) {
        let caps = |s: &str| s.parse::<gst::Caps>().ok();
        if let Some(e) = self.get("s16") {
            e.set_property("caps", caps("audio/x-raw,format=S16LE,layout=interleaved"));
        }
        if let Some(e) = self.get("caps") {
            let stereo = format!("audio/x-raw,format=F32LE,rate={FX_RATE},channels=2,layout=interleaved");
            e.set_property("caps", caps(if self.pro { &stereo } else { "audio/x-raw,format=F32LE" }));
        }
        self.set("level", "interval", LEVEL_INTERVAL_NS as f64);
        if let Some(e) = self.get("boost") {
            e.set_property_from_str("clipping-method", "none");
        }
        if self.pro {
            self.set("limiter", "limit", -1.0);
            self.set("limiter", "release-time", 0.12);
        }
        if let Some(e) = self.get("shifter") {
            fresh_start(&e);
        }
        // band 0: bass, 1 to 6: the equalizer, 7: treble
        if let Some(tone) = self.get("tone") {
            set(&tone, "num-bands", 8.0);
            let peaks = lectern_core::effects::EQ_FREQS.map(|f| (f, 0.0, f * 0.9));
            let bands = [(120.0, 1.0, 0.0)].into_iter().chain(peaks).chain([(5000.0, 2.0, 0.0)]);
            for (i, (freq, kind, width)) in bands.enumerate() {
                let Some(band) = tone.dynamic_cast_ref::<gst::ChildProxy>().and_then(|t| t.child_by_index(i as u32))
                else {
                    continue;
                };
                set(&band, "freq", freq);
                set(&band, "type", kind);
                if width > 0.0 {
                    set(&band, "bandwidth", width);
                }
                set(&band, "gain", 0.0);
            }
        }
    }

    pub fn apply(&self, s: &EffectSettings) {
        if let Some(tone) = self.get("tone").and_then(|t| t.dynamic_cast::<gst::ChildProxy>().ok()) {
            let gains = [s.bass].into_iter().chain(s.eq_gains()).chain([s.treble]);
            for (i, g) in gains.enumerate() {
                if let Some(band) = tone.child_by_index(i as u32) {
                    set(&band, "gain", g as f64);
                }
            }
        }
        self.set("shifter", "pitch", 2f64.powf(s.pitch / 12.0));
        for (i, g) in VOICE_CLARITY_BANDS.iter().enumerate() {
            self.set("eq", &format!("band{i}"), if s.voice_clarity { *g } else { 0.0 });
        }
        let mut c = self.controller.borrow_mut();
        c.night_mode = s.night_mode;
        c.voice_clarity = s.voice_clarity;
        let t = boost_amount(s.boost);
        if self.pro {
            c.post_gain_db = 0.0;
            c.ceiling_db = None;
            self.apply_pro(s, t);
        } else {
            let drive = FALLBACK_MAX_DRIVE_DB * t;
            self.set("boost", "amplification", 10f64.powf(drive / 20.0));
            if let Some(l) = self.get("limiter") {
                l.set_property("enabled", s.active());
            }
            c.post_gain_db = drive;
            c.ceiling_db = Some(if drive > 0.0 { FALLBACK_CEILING_DB } else { -1.0 });
        }
        if let Some(l) = self.get("level") {
            l.set_property("post-messages", s.night_mode || (!self.pro && s.active()));
        }
        if !s.night_mode && (self.pro || !s.active()) {
            c.gain_db = 0.0;
            self.set("dyn", "volume", 1.0);
        }
    }

    /// Tried out on real narration: 300 % gives a quiet recording 19 dB, a mastered one 10 dB, with peaks at -1 dB.
    fn apply_pro(&self, s: &EffectSettings, t: f64) {
        let mut drive = MAX_DRIVE_DB * t;
        let (mut ratio, mut makeup) = (1.0, 0.0);
        if t > 0.0 {
            (ratio, makeup) = (1.5 + 2.5 * t, 12.0 * t);
        }
        let shape = if s.night_mode {
            // stronger and slower
            (ratio, makeup, drive) = (f64::max(ratio, 3.0), f64::max(makeup, 8.0), drive.max(3.0));
            Some((-30.0, 10.0, 300.0, 0.5))
        } else {
            (t > 0.0).then_some((-18.0 - 8.0 * t, 5.0, 150.0, 0.3))
        };
        self.set("compressor", "ratio", ratio);
        self.set("compressor", "makeup-gain", makeup);
        if let Some((threshold, attack, release, rms_peak)) = shape {
            self.set("compressor", "threshold-level", threshold);
            self.set("compressor", "attack-time", attack);
            self.set("compressor", "release-time", release);
            self.set("compressor", "knee-radius", 6.0);
            self.set("compressor", "rms-peak", rms_peak);
        }
        self.set("limiter", "input-gain", drive.min(MAX_DRIVE_DB));
    }

    /// A measurement from the `level` element.
    pub fn handle_level(&self, s: &gst::StructureRef) {
        let max = |name: &str| {
            let list = s.get::<gst::glib::ValueArray>(name).ok()?;
            list.iter().filter_map(|v| v.get::<f64>().ok()).reduce(f64::max)
        };
        if let (Some(rms), Some(peak)) = (max("rms"), max("peak")) {
            let gain = self.controller.borrow_mut().update(rms, peak, LEVEL_INTERVAL_NS as f64 / 1e9);
            self.set("dyn", "volume", gain.min(10.0));
        }
    }

    pub fn can_skip_silence(&self) -> bool {
        self.skipper.is_some()
    }

    pub fn set_skip_silence(&self, on: bool) {
        if let Some(s) = &self.skipper {
            s.enable(on);
        }
    }

    pub fn set_fade(&self, v: f64) {
        self.set("fade", "volume", v.clamp(0.0, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 44100;

    /// A sine of `volume` (0 to 1) for some seconds.
    fn tone(volume: f64, seconds: f64) -> Vec<f64> {
        tone_of(300.0, volume, seconds)
    }

    fn tone_of(pitch: f64, volume: f64, seconds: f64) -> Vec<f64> {
        let step = pitch * std::f64::consts::TAU / RATE as f64;
        (0..(seconds * RATE as f64) as usize).map(|i| (i as f64 * step).sin() * volume).collect()
    }

    /// Send sound through the chain and return the left channel of what comes out.
    fn through(sound: &[f64], s: &EffectSettings, skip_silence: bool, pro: Option<bool>) -> Vec<f64> {
        // GStreamer's equalizer crashes if two threads make the first one at the same time; the app makes only one
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        gst::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("in"), dir.path().join("out"));
        let bytes: Vec<u8> = sound.iter().flat_map(|v| ((v * 32767.0) as i16).to_le_bytes()).collect();
        std::fs::write(&from, bytes).unwrap();
        let fx = EffectsChain::new(pro).unwrap();
        fx.apply(s);
        fx.set_skip_silence(skip_silence);
        let pipeline = gst::Pipeline::new();
        let make = |text: String| gst::parse::bin_from_description(&text, true).unwrap();
        let input = make(format!(
            "filesrc blocksize=2048 location={} ! rawaudioparse format=pcm pcm-format=s16le sample-rate={RATE} num-channels=1",
            from.display()
        ));
        let caps = format!("audio/x-raw,format=F32LE,channels=2,rate={RATE}");
        let output = make(format!("audioconvert ! audioresample ! {caps} ! filesink location={}", to.display()));
        pipeline.add_many([&input, &fx.bin, &output]).unwrap();
        gst::Element::link_many([&input, &fx.bin, &output]).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let ends = [gst::MessageType::Eos, gst::MessageType::Error];
        let m = pipeline.bus().unwrap().timed_pop_filtered(gst::ClockTime::from_seconds(30), &ends).expect("the end");
        assert_eq!(m.type_(), gst::MessageType::Eos, "{m:?}");
        pipeline.set_state(gst::State::Null).unwrap();
        let data = std::fs::read(&to).unwrap();
        let (samples, _) = data.as_chunks::<8>();
        samples.iter().map(|b| f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))).collect()
    }

    fn seconds(sound: &[f64]) -> f64 {
        sound.len() as f64 / RATE as f64
    }

    /// Loudness of the middle part in dB.
    fn loudness_db(sound: &[f64]) -> f64 {
        let part = &sound[sound.len() / 3..sound.len() * 2 / 3];
        10.0 * (part.iter().map(|v| v * v).sum::<f64>() / part.len() as f64).log10()
    }

    fn peak(sound: &[f64]) -> f64 {
        sound[sound.len() / 3..].iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    #[test]
    fn nothing_switched_on_changes_nothing() {
        let sound = tone(0.3, 3.0);
        let out = through(&sound, &EffectSettings::default(), false, None);
        assert!(
            (loudness_db(&out) - loudness_db(&sound)).abs() < 0.3,
            "{} {}",
            loudness_db(&out),
            loudness_db(&sound)
        );
        assert!((seconds(&out) - 3.0).abs() < 0.1);
    }

    #[test]
    fn long_pauses_get_shorter_only_when_wanted() {
        let sound = [tone(0.3, 2.0), vec![0.0; 3 * RATE], tone(0.3, 2.0)].concat();
        let settings = EffectSettings::default();
        let plain = seconds(&through(&sound, &settings, false, None));
        let short = seconds(&through(&sound, &settings, true, None));
        assert!((plain - 7.0).abs() < 0.15, "{plain}");
        // the Python version makes 4.77 s of it too
        assert!((short - 4.77).abs() < 0.05, "{short}");
    }

    #[test]
    fn boost_is_louder_without_clipping() {
        let quiet = tone(0.05, 3.0);
        for pro in [None, Some(false)] {
            let boost = EffectSettings { boost: 3.0, ..EffectSettings::default() };
            let out = through(&quiet, &boost, false, pro);
            let gain = loudness_db(&out) - loudness_db(&quiet);
            assert!(gain > 7.0, "{gain} dB");
            let loud = through(&tone(0.9, 3.0), &boost, false, pro);
            assert!(peak(&loud) <= 1.0, "{}", peak(&loud));
        }
    }

    #[test]
    fn pitch_and_equalizer() {
        let sound = tone(0.2, 3.0);
        let crossings = |s: &[f64]| {
            let part = &s[RATE / 2..RATE * 2];
            part.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / 1.5
        };
        let high = through(&sound, &EffectSettings { pitch: 6.0, ..EffectSettings::default() }, false, None);
        assert!((crossings(&high) - 300.0 * 2f64.sqrt()).abs() < 6.0, "{} Hz", crossings(&high));
        assert!((seconds(&high) - 3.0).abs() < 0.15, "same speed");
        let bass = EffectSettings { bass: -12, eq: [-12, -12, 0, 0, 0, 0], ..EffectSettings::default() };
        let off = loudness_db(&through(&sound, &bass, false, None));
        let on = loudness_db(&through(&sound, &EffectSettings { eq_on: true, ..bass }, false, None));
        assert!(on < off - 1.0, "{on} {off}");
    }

    /// The numbers are what the Python version makes of the same tones.
    #[test]
    fn effects_change_the_sound_as_in_the_python_version() {
        let normal = EffectSettings::default;
        let clarity = EffectSettings { voice_clarity: true, ..normal() };
        let night = EffectSettings { night_mode: true, ..normal() };
        let (treble, bass) = (EffectSettings { treble: 12, ..normal() }, EffectSettings { bass: -12, ..normal() });
        for (name, settings, pitch, volume, wanted) in [
            ("clarity", &clarity, 60.0, 0.1, -4.54),
            ("clarity", &clarity, 300.0, 0.1, -0.16),
            ("clarity", &clarity, 3000.0, 0.1, 3.72),
            ("night", &night, 300.0, 0.02, 10.99),
            ("night", &night, 300.0, 0.5, -3.9),
            ("treble", &treble, 300.0, 0.05, 0.18),
            ("treble", &treble, 10000.0, 0.05, 8.17),
            ("bass", &bass, 60.0, 0.1, -16.45),
        ] {
            let sound = tone_of(pitch, volume, 3.0);
            let change = loudness_db(&through(&sound, settings, false, None)) - loudness_db(&sound);
            assert!((change - wanted).abs() < 0.1, "{name} at {pitch} Hz: {change:.2} dB, not {wanted}");
        }
    }
}
