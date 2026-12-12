//! Sound shaping, a sample at a time at 48kHz: the filters the web app gets from Web Audio, the
//! equalizer, and the voice changer's effects, made as `src/net/voice-effects.ts` makes them.

use std::f32::consts::PI;

use crate::audio::RATE;

const SR: f32 = RATE as f32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Lowpass,
    Highpass,
    Peaking,
    LowShelf,
    HighShelf,
}

/// A second order filter, with Web Audio's formulas: for low and high pass, Q is in dB.
#[derive(Clone, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    pub fn new(kind: Kind, freq: f32, q: f32, gain_db: f32) -> Self {
        let mut f = Self { b0: 1., b1: 0., b2: 0., a1: 0., a2: 0., x1: 0., x2: 0., y1: 0., y2: 0. };
        f.set(kind, freq, q, gain_db);
        f
    }

    /// New settings, keeping what the filter holds, so a moving filter does not click.
    pub fn set(&mut self, kind: Kind, freq: f32, q: f32, gain_db: f32) {
        let w0 = 2. * PI * (freq.clamp(10., SR * 0.49)) / SR;
        let (sin, cos) = w0.sin_cos();
        let a = 10f32.powf(gain_db / 40.);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            Kind::Lowpass => {
                let alpha = sin / 2. * 10f32.powf(-q / 20.);
                ((1. - cos) / 2., 1. - cos, (1. - cos) / 2., 1. + alpha, -2. * cos, 1. - alpha)
            }
            Kind::Highpass => {
                let alpha = sin / 2. * 10f32.powf(-q / 20.);
                ((1. + cos) / 2., -(1. + cos), (1. + cos) / 2., 1. + alpha, -2. * cos, 1. - alpha)
            }
            Kind::Peaking => {
                let alpha = sin / (2. * q.max(0.0001));
                (1. + alpha * a, -2. * cos, 1. - alpha * a, 1. + alpha / a, -2. * cos, 1. - alpha / a)
            }
            Kind::LowShelf => {
                let alpha = sin / 2. * 2f32.sqrt();
                let k = 2. * a.sqrt() * alpha;
                (a * ((a + 1.) - (a - 1.) * cos + k), 2. * a * ((a - 1.) - (a + 1.) * cos), a * ((a + 1.) - (a - 1.) * cos - k), (a + 1.) + (a - 1.) * cos + k, -2. * ((a - 1.) + (a + 1.) * cos), (a + 1.) + (a - 1.) * cos - k)
            }
            Kind::HighShelf => {
                let alpha = sin / 2. * 2f32.sqrt();
                let k = 2. * a.sqrt() * alpha;
                (a * ((a + 1.) + (a - 1.) * cos + k), -2. * a * ((a - 1.) + (a + 1.) * cos), a * ((a + 1.) + (a - 1.) * cos - k), (a + 1.) - (a - 1.) * cos + k, 2. * ((a - 1.) - (a + 1.) * cos), (a + 1.) - (a - 1.) * cos - k)
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        // Very small numbers are slow on some processors: let them go to nothing.
        self.y1 = if y.abs() < 1e-20 { 0. } else { y };
        y
    }
}

// ---------------------------------------------------------------------------------------------
// The rate and the loudest.

/// Changes the rate of a stream of samples, a piece at a time, with a windowed sinc: what the new
/// rate cannot hold is filtered out first, where straight lines between samples would fold it back
/// as a harsh hiss and dull the top of a voice.
pub struct Resampler {
    step: f64,
    /// Where the next sample is read from, in `held`.
    pos: f64,
    held: Vec<f32>,
    /// How many samples each side of it count.
    half: usize,
    /// One side of the filter, `PHASES` points to a sample.
    table: Vec<f32>,
}

const PHASES: usize = 256;

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let step = from.max(1) as f64 / to.max(1) as f64;
        if from == to {
            return Self { step: 1.0, pos: 0.0, held: Vec::new(), half: 0, table: Vec::new() };
        }
        // Just under half of the lower rate.
        let cut = 0.94 * (1.0 / step).min(1.0);
        let half = (32.0 / cut).ceil() as usize;
        let bessel = |x: f64| {
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..30 {
                term *= (x / (2.0 * k as f64)).powi(2);
                sum += term;
            }
            sum
        };
        let beta = 8.0;
        let table = (0..=half * PHASES + 1)
            .map(|i| {
                let t = i as f64 / PHASES as f64;
                let across = t / half as f64;
                if across >= 1.0 {
                    return 0.0;
                }
                let x = std::f64::consts::PI * cut * t;
                let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
                (cut * sinc * bessel(beta * (1.0 - across * across).sqrt()) / bessel(beta)) as f32
            })
            .collect();
        Self { step, pos: half as f64, held: vec![0.0; half], half, table }
    }

    pub fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.half == 0 {
            out.extend_from_slice(input);
            return;
        }
        self.held.extend_from_slice(input);
        let at = |t: f64| {
            let t = t * PHASES as f64;
            let i = t as usize;
            let (a, b) = (self.table[i], self.table[i + 1]);
            a + (b - a) * (t - i as f64) as f32
        };
        while (self.pos as usize) + self.half < self.held.len() {
            let middle = self.pos as usize;
            let frac = self.pos - middle as f64;
            let mut sum = 0.0;
            for k in 0..self.half {
                sum += self.held[middle - k] * at(k as f64 + frac);
                sum += self.held[middle + 1 + k] * at(k as f64 + 1.0 - frac);
            }
            out.push(sum);
            self.pos += self.step;
        }
        let done = (self.pos as usize + 1).saturating_sub(self.half).min(self.held.len());
        self.held.drain(..done);
        self.pos -= done as f64;
    }

    /// The last of it, once no more comes.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        self.run(&vec![0.0; self.half], out);
    }
}

/// A whole sound at a new rate.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 {
        return samples.to_vec();
    }
    let mut by = Resampler::new(from, to);
    let mut out = Vec::with_capacity((samples.len() as f64 * to as f64 / from as f64) as usize + 64);
    by.run(samples, &mut out);
    by.finish(&mut out);
    out
}

/// Turns down what would go past full scale, and lets go slowly: cut off there, loud talking
/// crackles.
pub struct Limiter {
    gain: f32,
}

impl Limiter {
    const MOST: f32 = 0.97;

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self { gain: 1.0 }
    }

    pub fn run(&mut self, frame: &mut [f32]) {
        for s in frame.iter_mut() {
            // Back to full over about a tenth of a second.
            self.gain += (1.0 - self.gain) / (SR * 0.1);
            let loud = s.abs();
            if loud * self.gain > Self::MOST {
                self.gain = Self::MOST / loud;
            }
            *s *= self.gain;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The equalizer.

/// The bands, as a person sees them: the middle of each, and its name.
pub const BANDS: [(f32, &str); 5] = [(80., "Bass"), (300., "Low mids"), (1000., "Mids"), (3500., "Presence"), (10_000., "Air")];
/// Each band goes this far up or down, in dB.
pub const EQ_RANGE: f32 = 12.;

/// Ready-made settings, from flat.
pub const PRESETS: &[(&str, [f32; 5])] = &[
    ("Flat", [0., 0., 0., 0., 0.]),
    ("Voice clarity", [-3., -2., 0., 4., 2.]),
    ("Bass boost", [7., 2., 0., 0., 0.]),
    ("Warm", [3., 2., 0., -2., -3.]),
    ("Bright", [-2., 0., 0., 3., 5.]),
    ("Less hiss", [0., 0., 0., -2., -9.]),
    ("Less boom", [-8., -3., 0., 0., 0.]),
];

pub fn is_flat(gains: &[f32; 5]) -> bool {
    gains.iter().all(|g| g.abs() < 0.05)
}

/// Five bands: shelves at the ends, peaks between.
#[derive(Clone, Debug)]
pub struct Equalizer {
    gains: [f32; 5],
    filters: [Biquad; 5],
}

impl Equalizer {
    pub fn new(gains: [f32; 5]) -> Self {
        let filters = std::array::from_fn(|i| {
            let (freq, _) = BANDS[i];
            Biquad::new(Self::kind(i), freq, 1.0, gains[i])
        });
        Self { gains, filters }
    }

    fn kind(i: usize) -> Kind {
        match i {
            0 => Kind::LowShelf,
            4 => Kind::HighShelf,
            _ => Kind::Peaking,
        }
    }

    pub fn set(&mut self, gains: [f32; 5]) {
        if gains == self.gains {
            return;
        }
        self.gains = gains;
        for (i, f) in self.filters.iter_mut().enumerate() {
            f.set(Self::kind(i), BANDS[i].0, 1.0, gains[i].clamp(-EQ_RANGE, EQ_RANGE));
        }
    }

    pub fn run(&mut self, samples: &mut [f32]) {
        if is_flat(&self.gains) {
            return;
        }
        for s in samples.iter_mut() {
            let mut x = *s;
            for f in self.filters.iter_mut() {
                x = f.run(x);
            }
            *s = x;
        }
    }
}

/// Gains from saved JSON: five numbers, each within the range. Anything else is flat.
pub fn gains_from(value: Option<&serde_json::Value>) -> [f32; 5] {
    let mut out = [0.; 5];
    if let Some(list) = value.and_then(|v| v.as_array()) {
        for (i, v) in list.iter().take(5).enumerate() {
            out[i] = v.as_f64().filter(|v| v.is_finite()).map(|v| (v as f32).clamp(-EQ_RANGE, EQ_RANGE)).unwrap_or(0.);
        }
    }
    out
}

pub fn gains_json(gains: &[f32; 5]) -> serde_json::Value {
    serde_json::Value::Array(gains.iter().map(|g| serde_json::json!((g * 10.).round() / 10.)).collect())
}

// ---------------------------------------------------------------------------------------------
// The pieces the voice changer is made of.

/// Moves the pitch, as the web app's worklet does: two readers walk a 50ms ring half a ring
/// apart, each fading out near the end of the ring, the two fades adding up to one.
struct Pitch {
    ring: Vec<f32>,
    span: f32,
    head: usize,
    lag: f32,
}

impl Pitch {
    fn new() -> Self {
        let span = (SR * 0.05).round();
        Self { ring: vec![0.; span as usize * 2], span, head: 0, lag: 0. }
    }

    fn read(&self, lag: f32) -> f32 {
        let size = self.ring.len() as f32;
        let mut at = self.head as f32 - lag;
        if at < 0. {
            at += size;
        }
        let first = at.floor() as usize % self.ring.len();
        let part = at - at.floor();
        let next = (first + 1) % self.ring.len();
        let fade = 0.5 - 0.5 * (2. * PI * lag / self.span).cos();
        (self.ring[first] * (1. - part) + self.ring[next] * part) * fade
    }

    fn run(&mut self, x: f32, ratio: f32) -> f32 {
        self.ring[self.head] = x;
        let mut other = self.lag + self.span / 2.;
        if other >= self.span {
            other -= self.span;
        }
        let out = self.read(self.lag) + self.read(other);
        self.lag += 1. - ratio;
        if self.lag >= self.span {
            self.lag -= self.span;
        } else if self.lag < 0. {
            self.lag += self.span;
        }
        self.head = (self.head + 1) % self.ring.len();
        out
    }
}

/// An old game's sound: each sample held for a few, and rounded to a few levels.
struct Crush {
    held: f32,
    step: f32,
}

impl Crush {
    fn run(&mut self, x: f32, bits: f32, rate: f32) -> f32 {
        let levels = 2f32.powf(bits - 1.);
        self.step += 1.;
        if self.step >= SR / rate {
            self.step -= SR / rate;
            self.held = (x * levels).round() / levels;
        }
        self.held
    }
}

/// A soft bend, so a loud voice is rounded and not cut flat.
fn bend(x: f32, amount: f32) -> f32 {
    (x.clamp(-1., 1.) * amount).tanh() / amount.tanh()
}

/// A tone, `rate` times a second.
struct Osc {
    phase: f32,
}

impl Osc {
    fn new() -> Self {
        Self { phase: 0. }
    }

    fn run(&mut self, rate: f32) -> f32 {
        let v = (2. * PI * self.phase).sin();
        self.phase += rate / SR;
        if self.phase >= 1. {
            self.phase -= 1.;
        }
        v
    }
}

struct Delay {
    line: Vec<f32>,
    at: usize,
}

impl Delay {
    fn new(seconds: f32) -> Self {
        Self { line: vec![0.; (SR * seconds).round().max(1.) as usize], at: 0 }
    }

    /// What went in `seconds` ago; `x` goes in.
    fn run(&mut self, x: f32) -> f32 {
        let out = self.line[self.at];
        self.line[self.at] = x;
        self.at = (self.at + 1) % self.line.len();
        out
    }
}

/// An empty room the voice rings in for about `seconds`: four combs side by side, then two
/// all-passes, in place of the web app's noise convolver.
struct Hall {
    combs: Vec<(Delay, f32, f32)>,
    passes: Vec<Delay>,
}

impl Hall {
    fn new(seconds: f32) -> Self {
        let combs = [0.0297, 0.0371, 0.0411, 0.0437]
            .iter()
            .map(|d| {
                let feedback = 10f32.powf(-3. * d / seconds);
                (Delay::new(*d), feedback, 0.)
            })
            .collect();
        let passes = [0.005, 0.0017].iter().map(|d| Delay::new(*d)).collect();
        Self { combs, passes }
    }

    fn run(&mut self, x: f32) -> f32 {
        let mut sum = 0.;
        for (line, feedback, damp) in self.combs.iter_mut() {
            let out = line.line[line.at];
            // A little softening on each pass round, as a room swallows the highs.
            *damp = out * 0.7 + *damp * 0.3;
            line.run(x + *damp * *feedback);
            sum += out;
        }
        let mut y = sum * 0.25;
        for pass in self.passes.iter_mut() {
            let held = pass.line[pass.at];
            let into = y + held * 0.5;
            pass.run(into);
            y = held - into * 0.5;
        }
        y
    }
}

// ---------------------------------------------------------------------------------------------
// The voices.

/// What the voice changer can make of a voice, as the web app lists them. `off` is not here.
pub const VOICES: &[(&str, &str, &str)] = &[
    ("off", "Off", "Your own voice"),
    ("deep", "Deep", "Lower, like a bigger person"),
    ("high", "High", "Higher, lighter"),
    ("chipmunk", "Chipmunk", "Much higher and quick"),
    ("monster", "Monster", "Very low and rough"),
    ("robot", "Robot", "A buzz in the voice"),
    ("radio", "Radio", "Thin, like a walkie-talkie"),
    ("echo", "Echo", "Your voice comes back after you"),
    ("alien", "Alien", "A wobbling ring, from far away"),
    ("underwater", "Underwater", "Muffled, with bubbles"),
    ("drunk", "Drunk", "Slides up and down, slowly"),
    ("goat", "Goat", "Bleats every word"),
    ("fan", "Fan", "Talking into a desk fan"),
    ("clones", "Clones", "Three of you, all at once"),
    ("demon", "Demon", "An octave down, and angry"),
    ("ghost", "Ghost", "Wavers in an empty hall"),
    ("retro", "8-bit", "Like an old video game"),
    ("kazoo", "Kazoo", "A buzz with every word"),
];

pub fn clean_voice(raw: &str) -> &'static str {
    VOICES.iter().find(|v| v.0 == raw).map(|v| v.0).unwrap_or("off")
}

/// One voice, running. Each holds the pieces it needs.
pub struct VoiceChanger {
    id: &'static str,
    pitches: Vec<Pitch>,
    filters: Vec<Biquad>,
    oscs: Vec<Osc>,
    delays: Vec<Delay>,
    hall: Option<Hall>,
    crush: Crush,
    /// Samples since start, for filters that move: they are set again every so often.
    t: u32,
}

impl VoiceChanger {
    pub fn new(id: &str) -> Option<Self> {
        let id = clean_voice(id);
        if id == "off" {
            return None;
        }
        use Kind::*;
        let f = Biquad::new;
        let (pitches, filters, oscs, delays, hall): (usize, Vec<Biquad>, usize, Vec<Delay>, Option<Hall>) = match id {
            "deep" | "high" | "chipmunk" => (1, vec![], 0, vec![], None),
            "monster" => (1, vec![f(Lowpass, 2200., 1., 0.)], 0, vec![], None),
            "robot" => (0, vec![], 1, vec![], None),
            "radio" => (0, vec![f(Highpass, 600., 1., 0.), f(Lowpass, 3200., 1., 0.)], 0, vec![], None),
            "echo" => (0, vec![], 0, vec![Delay::new(0.24)], None),
            "alien" => (1, vec![], 2, vec![], None),
            "underwater" => (1, vec![f(Lowpass, 600., 4., 0.)], 2, vec![], None),
            "drunk" => (1, vec![f(Lowpass, 3800., 1., 0.)], 1, vec![], None),
            "goat" => (1, vec![f(Peaking, 1400., 1., 8.)], 1, vec![], None),
            "fan" => (0, vec![], 1, vec![], None),
            "clones" => (2, vec![], 0, vec![Delay::new(0.035), Delay::new(0.06)], None),
            "demon" => (2, vec![f(Lowpass, 2600., 1., 0.)], 0, vec![], Some(Hall::new(1.2))),
            "ghost" => (1, vec![f(Highpass, 250., 1., 0.)], 1, vec![], Some(Hall::new(3.))),
            "retro" => (0, vec![f(Highpass, 150., 1., 0.)], 0, vec![], None),
            "kazoo" => (0, vec![f(Highpass, 350., 1., 0.), f(Peaking, 1800., 2., 9.), f(Lowpass, 5000., 1., 0.)], 0, vec![], None),
            _ => return None,
        };
        Some(Self { id, pitches: (0..pitches).map(|_| Pitch::new()).collect(), filters, oscs: (0..oscs).map(|_| Osc::new()).collect(), delays, hall, crush: Crush { held: 0., step: 1. }, t: 0 })
    }

    pub fn id(&self) -> &'static str {
        self.id
    }

    pub fn run(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.one(*s).clamp(-1., 1.);
            self.t = self.t.wrapping_add(1);
        }
    }

    fn one(&mut self, x: f32) -> f32 {
        // A moving filter is set again every 32 samples, as Web Audio moves its settings.
        let retune = self.t % 32 == 0;
        match self.id {
            "deep" => self.pitches[0].run(x, 0.74),
            "high" => self.pitches[0].run(x, 1.32),
            "chipmunk" => self.pitches[0].run(x, 1.85),
            "monster" => {
                let p = self.pitches[0].run(x, 0.55);
                self.filters[0].run(bend(p, 3.))
            }
            "robot" => x * self.oscs[0].run(52.) * 1.8,
            "radio" => {
                let a = self.filters[0].run(x);
                let y = self.filters[1].run(a);
                bend(y, 6.) * 0.8
            }
            "echo" => {
                let d = &mut self.delays[0];
                let late = d.line[d.at];
                d.run(x + late * 0.4);
                x + late * 0.6
            }
            "alien" => {
                let up = self.pitches[0].run(x, 1.2);
                let sweep = self.oscs[1].run(2.5);
                let tone = self.oscs[0].run(320. + 160. * sweep);
                up * tone * 0.9 + up * 0.45
            }
            "underwater" => {
                let bob = self.oscs[0].run(3.);
                let muffle = self.oscs[1].run(1.7);
                if retune {
                    self.filters[0].set(Kind::Lowpass, 600. + 280. * muffle, 4., 0.);
                }
                let p = self.pitches[0].run(x, 0.93 + 0.03 * bob);
                self.filters[0].run(p) * 1.1
            }
            "drunk" => {
                let slide = self.oscs[0].run(0.5);
                let p = self.pitches[0].run(x, 0.94 + 0.12 * slide);
                self.filters[0].run(p)
            }
            "goat" => {
                let bleat = self.oscs[0].run(7.);
                let p = self.pitches[0].run(x, 1.06 + 0.09 * bleat);
                self.filters[0].run(p) * 0.8
            }
            "fan" => x * (0.55 + 0.45 * self.oscs[0].run(16.)),
            "clones" => {
                let low = self.pitches[0].run(x, 0.79);
                let high = self.pitches[1].run(x, 1.26);
                let a = self.delays[0].run(low);
                let b = self.delays[1].run(high);
                x * 0.55 + a * 0.5 + b * 0.5
            }
            "demon" => {
                let both = self.pitches[0].run(x, 0.5) * 0.9 + self.pitches[1].run(x, 0.75) * 0.4;
                let dark = self.filters[0].run(bend(both, 4.));
                let ring = self.hall.as_mut().map(|h| h.run(dark)).unwrap_or(0.);
                (dark + ring * 0.3) * 0.8
            }
            "ghost" => {
                let waver = self.oscs[0].run(5.);
                let p = self.pitches[0].run(x, 1.1 + 0.035 * waver);
                let thin = self.filters[0].run(p);
                let ring = self.hall.as_mut().map(|h| h.run(thin)).unwrap_or(0.);
                thin * 0.4 + ring * 0.9
            }
            "retro" => {
                let c = self.crush.run(x, 4., 5500.);
                self.filters[0].run(c) * 0.9
            }
            "kazoo" => {
                let y = bend(self.filters[0].run(x), 25.);
                let z = self.filters[1].run(y);
                self.filters[2].run(z) * 0.35
            }
            _ => x,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2. * PI * freq * i as f32 / SR).sin() * 0.5).collect()
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
    }

    #[test]
    fn a_flat_equalizer_changes_nothing() {
        let mut eq = Equalizer::new([0.; 5]);
        let mut s = tone(440., 4800);
        let before = s.clone();
        eq.run(&mut s);
        assert_eq!(s, before);
    }

    #[test]
    fn a_bass_boost_makes_bass_louder_and_leaves_highs() {
        let mut eq = Equalizer::new([9., 0., 0., 0., 0.]);
        let mut low = tone(50., 48_000);
        eq.run(&mut low);
        assert!(rms(&low[24_000..]) > 0.5 / 2f32.sqrt() * 2.0, "bass {}", rms(&low[24_000..]));
        let mut eq = Equalizer::new([9., 0., 0., 0., 0.]);
        let mut high = tone(8000., 48_000);
        eq.run(&mut high);
        assert!((rms(&high[24_000..]) - 0.5 / 2f32.sqrt()).abs() < 0.05);
    }

    #[test]
    fn every_voice_makes_sound_and_stays_in_range() {
        for (id, _, _) in VOICES.iter().skip(1) {
            let mut v = VoiceChanger::new(id).expect(id);
            let mut s = tone(220., 48_000);
            v.run(&mut s);
            let level = rms(&s[12_000..]);
            assert!(level > 0.01, "{id} is silent");
            assert!(s.iter().all(|x| x.is_finite() && x.abs() <= 1.), "{id} went out of range");
        }
    }

    fn resampled(s: &[f32], from: u32, to: u32, piece: usize) -> Vec<f32> {
        let mut r = Resampler::new(from, to);
        let mut out = Vec::new();
        s.chunks(piece).for_each(|c| r.run(c, &mut out));
        r.finish(&mut out);
        out
    }

    fn at_rate(freq: f32, rate: u32) -> Vec<f32> {
        (0..rate).map(|i| (2. * std::f64::consts::PI * freq as f64 * i as f64 / rate as f64).sin() as f32 * 0.5).collect()
    }

    #[test]
    fn a_new_rate_keeps_the_sound_and_its_length() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (192_000, 48_000), (96_000, 48_000)] {
            for freq in [200., 6_000.] {
                let out = resampled(&at_rate(freq, from), from, to, 441);
                assert!((out.len() as i64 - to as i64).abs() < 3, "{from} to {to}: {}", out.len());
                let want = at_rate(freq, to);
                let off: Vec<f32> = out.iter().zip(&want).map(|(a, b)| a - b).collect();
                let mid = 1000..to as usize - 1000;
                assert!(rms(&off[mid.clone()]) < 0.001, "{from} to {to} at {freq}: off by {}", rms(&off[mid]));
            }
        }
    }

    #[test]
    fn what_a_lower_rate_cannot_hold_goes() {
        // 30kHz, which straight lines between samples would turn into a loud 18kHz.
        let out = resampled(&at_rate(30_000., 192_000), 192_000, 48_000, 1920);
        assert!(rms(&out[1000..47_000]) < 0.0005, "{}", rms(&out[1000..47_000]));
    }

    #[test]
    fn too_loud_is_turned_down_and_the_rest_left() {
        let mut loud: Vec<f32> = tone(300., 48_000).iter().map(|s| s * 4.).collect();
        Limiter::new().run(&mut loud);
        assert!(loud.iter().all(|s| s.abs() <= 0.971));
        let mut fine = tone(300., 48_000);
        let before = fine.clone();
        Limiter::new().run(&mut fine);
        assert_eq!(fine, before);
    }

    #[test]
    fn off_is_no_voice() {
        assert!(VoiceChanger::new("off").is_none());
        assert!(VoiceChanger::new("nonsense").is_none());
    }
}
