//! The listener's audio settings, and the numbers worked out from them. The sound itself is made in the app crate.
use crate::pyjson::truthy;
use serde_json::{Map, Value, json};

/// Centre frequencies: 29 59 119 237 474 947 1889 3770 7523 15011 Hz
pub const VOICE_CLARITY_BANDS: [f64; 10] = [-9.0, -6.0, -2.0, 0.0, 0.0, 0.5, 2.5, 4.0, 1.5, 0.0];
pub const PITCH_RANGE: f64 = 6.0;
pub const TONE_RANGE: i64 = 12;
pub const EQ_FREQS: [f64; 6] = [60.0, 170.0, 1000.0, 3000.0, 6000.0, 12000.0];
pub const EQ_LABELS: [&str; 6] = ["60 Hz", "170 Hz", "1 kHz", "3 kHz", "6 kHz", "12 kHz"];
/// The most the look-ahead limiter takes.
pub const MAX_DRIVE_DB: f64 = 20.0;
/// The basic limiter only clips softly.
pub const FALLBACK_MAX_DRIVE_DB: f64 = 9.0;
pub const FALLBACK_CEILING_DB: f64 = 3.0;

#[derive(Debug, Clone, PartialEq)]
pub struct EffectSettings {
    /// 1 to 3
    pub boost: f64,
    pub voice_clarity: bool,
    pub night_mode: bool,
    /// Semitones in half steps
    pub pitch: f64,
    pub bass: i64,
    pub treble: i64,
    pub eq: [i64; 6],
    /// Off keeps the curve but doesn't use it.
    pub eq_on: bool,
}

impl Default for EffectSettings {
    fn default() -> Self {
        Self {
            boost: 1.0,
            voice_clarity: false,
            night_mode: false,
            pitch: 0.0,
            bass: 0,
            treble: 0,
            eq: [0; 6],
            eq_on: false,
        }
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n| !n.is_nan())
}

fn db(v: &Value) -> Option<i64> {
    let range = TONE_RANGE as f64;
    number(v).map(|n| n.round_ties_even().clamp(-range, range) as i64)
}

impl EffectSettings {
    /// Values out of range are pulled in, unusable ones count as not set.
    pub fn from_json(v: &Value) -> Self {
        let get = |k: &str| v.get(k).unwrap_or(&Value::Null);
        let eq: Option<Vec<i64>> = get("eq").as_array().and_then(|a| a.iter().map(db).collect());
        Self {
            boost: number(get("boost")).unwrap_or(1.0).clamp(1.0, 3.0),
            voice_clarity: truthy(get("voice_clarity")),
            night_mode: truthy(get("night_mode")),
            pitch: (number(get("pitch")).unwrap_or(0.0).clamp(-PITCH_RANGE, PITCH_RANGE) * 2.0).round_ties_even()
                / 2.0,
            bass: db(get("bass")).unwrap_or(0),
            treble: db(get("treble")).unwrap_or(0),
            eq: eq.and_then(|e| e.try_into().ok()).unwrap_or([0; 6]),
            eq_on: truthy(get("eq_on")),
        }
    }

    /// Written over `old`, so keys this version doesn't know stay.
    pub fn to_json(&self, old: &Value) -> Value {
        let mut out: Map<String, Value> = old.as_object().cloned().unwrap_or_default();
        for (k, v) in [
            ("boost", json!(self.boost)),
            ("voice_clarity", json!(self.voice_clarity)),
            ("night_mode", json!(self.night_mode)),
            ("pitch", json!(self.pitch)),
            ("bass", json!(self.bass)),
            ("treble", json!(self.treble)),
            ("eq", json!(self.eq)),
            ("eq_on", json!(self.eq_on)),
        ] {
            out.insert(k.into(), v);
        }
        Value::Object(out)
    }

    pub fn tone_neutral(&self) -> bool {
        self.pitch.abs() < 0.01 && self.bass == 0 && self.treble == 0 && (!self.eq_on || self.eq == [0; 6])
    }

    pub fn active(&self) -> bool {
        self.boost > 1.001 || self.voice_clarity || self.night_mode || !self.tone_neutral()
    }

    pub fn eq_gains(&self) -> [i64; 6] {
        if self.eq_on { self.eq } else { [0; 6] }
    }
}

/// 100 to 300 % as 0 to 1, even steps in loudness.
pub fn boost_amount(boost: f64) -> f64 {
    (boost.max(1.0).log2() / 3f64.log2()).min(1.0)
}

/// Slow gain for night mode; without a real limiter behind it, it also holds peaks down.
#[derive(Debug, Default)]
pub struct GainController {
    pub gain_db: f64,
    pub night_mode: bool,
    pub voice_clarity: bool,
    /// Gain that comes after this stage.
    pub post_gain_db: f64,
    pub ceiling_db: Option<f64>,
}

impl GainController {
    fn desired(&self, rms: f64, peak: f64) -> f64 {
        let mut desired = match (self.night_mode, rms > -50.0) {
            (true, true) => (-18.0 - rms).clamp(-12.0, 12.0),
            (true, false) => self.gain_db, // hold through pauses
            _ => 0.0,
        };
        if let Some(ceiling) = self.ceiling_db {
            let peak = peak + self.post_gain_db + desired + if self.voice_clarity { 2.0 } else { 0.0 };
            desired -= (peak - ceiling).max(0.0);
        }
        desired
    }

    /// Takes a measurement and returns the volume to set.
    pub fn update(&mut self, rms: f64, peak: f64, dt: f64) -> f64 {
        let desired = self.desired(rms, peak);
        let tau = match (desired < self.gain_db, self.night_mode) {
            (true, _) => 0.03,
            (false, true) => 1.5,
            (false, false) => 0.6,
        };
        self.gain_db += (desired - self.gain_db) * (1.0 - (-dt / tau).exp());
        10f64.powf(self.gain_db / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back_with_unknown_keys() {
        let old =
            json!({"boost": 9, "pitch": -0.3, "eq": [1, 2, 3, 4, 5, 60], "eq_on": 1, "bass": "x", "later": [1]});
        let s = EffectSettings::from_json(&old);
        assert_eq!((s.boost, s.pitch, s.eq, s.bass), (3.0, -0.5, [1, 2, 3, 4, 5, 12], 0));
        let new = s.to_json(&old);
        assert_eq!(new["later"], json!([1]));
        assert_eq!(EffectSettings::from_json(&new), s);
        assert_eq!(EffectSettings::from_json(&Value::Null), EffectSettings::default());
    }

    #[test]
    fn boost_is_even_in_loudness() {
        assert_eq!((boost_amount(1.0), boost_amount(3.0), boost_amount(9.0)), (0.0, 1.0, 1.0));
        assert!((boost_amount(2.0) * MAX_DRIVE_DB - 12.6).abs() < 0.05);
    }

    #[test]
    fn night_mode_lifts_quiet_and_holds_through_silence() {
        let mut g = GainController { night_mode: true, ..GainController::default() };
        for _ in 0..200 {
            g.update(-28.0, -20.0, 0.05);
        }
        assert!((g.gain_db - 10.0).abs() < 0.1);
        g.update(-80.0, -70.0, 0.05);
        assert!((g.gain_db - 10.0).abs() < 0.1);
        for _ in 0..10 {
            g.update(-8.0, -1.0, 0.05);
        }
        assert!((g.gain_db + 10.0).abs() < 0.1);
    }
}
