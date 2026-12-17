//! The listening orb: what VYOM shows above its bar while the microphone is
//! on. A glowing core that swells with the voice, a ring of 48 bars that
//! dance with it, and ripples going out. Drawn here, pixel by pixel, into
//! premultiplied BGRA (what a layered window takes); no OS calls, so it is
//! tested on any OS.

use std::f32::consts::TAU;

/// Bars in the ring.
pub const BARS: usize = 48;

/// Colours along the ring, as (r, g, b) in 0..=1: cyan, blue, violet, pink.
const STOPS: [(f32, f32, f32); 4] = [
    (0.133, 0.827, 0.933),
    (0.145, 0.388, 1.0),
    (0.545, 0.361, 0.965),
    (0.925, 0.282, 0.600),
];

/// The orb's moving parts, advanced once a frame.
pub struct Orb {
    /// Seconds since it opened.
    t: f32,
    /// The voice level, smoothed: 0 silent, 1 loud.
    level: f32,
    /// How much it is shown: 0 hidden, 1 fully (fades in and out).
    shown: f32,
    bars: [f32; BARS],
}

impl Default for Orb {
    fn default() -> Self {
        Orb {
            t: 0.0,
            level: 0.0,
            shown: 0.0,
            bars: [0.0; BARS],
        }
    }
}

impl Orb {
    /// One frame: `dt` seconds passed, the microphone's `rms` (0..1 of full
    /// scale), and whether it should be on screen.
    pub fn step(&mut self, dt: f32, rms: f32, on: bool) {
        let dt = dt.clamp(0.0, 0.1);
        self.t += dt;
        // Speech sits around 0.02 to 0.2 RMS: stretch it to 0..1.
        let target = (rms * 7.0).clamp(0.0, 1.0).powf(0.6);
        // Rise fast, fall slowly: it looks like it is listening.
        let rate = if target > self.level { 18.0 } else { 4.0 };
        self.level += (target - self.level) * (rate * dt).min(1.0);
        let goal = if on { 1.0 } else { 0.0 };
        self.shown += (goal - self.shown) * (9.0 * dt).min(1.0);
        if !on && self.shown < 0.01 {
            self.shown = 0.0;
        }
        let t = self.t;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            // Mirror the two halves so the ring is symmetric left to right.
            let k = i.min(BARS - i) as f32;
            let wave = 0.5 + 0.5 * (t * 6.3 + k * 1.7).sin() * (t * 2.9 + k * 0.53).cos();
            let goal = 0.12 + 0.88 * self.level * wave + 0.05 * (t * 1.3 + k * 0.4).sin().abs();
            let rate = if goal > *bar { 22.0 } else { 7.0 };
            *bar += (goal - *bar) * (rate * dt).min(1.0);
        }
    }

    /// True while there is something to draw.
    pub fn visible(&self) -> bool {
        self.shown > 0.0
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    /// Draw into `px`, `size` x `size` pixels of premultiplied BGRA, top-down.
    pub fn draw(&self, px: &mut [u8], size: usize) {
        assert!(px.len() >= size * size * 4);
        let half = size as f32 / 2.0;
        // One pixel, in units of the radius: for soft edges.
        let aa = 1.5 / half;
        let l = self.level;
        let t = self.t;
        // A small pop as it opens.
        let grow = 0.75 + 0.25 * self.shown;
        let core = (0.24 + 0.05 * l + 0.008 * (t * 2.2).sin()) * grow;
        let ring = core + 0.07;
        let spin = t * 0.35;
        for y in 0..size {
            for x in 0..size {
                let dx = (x as f32 + 0.5 - half) / half;
                let dy = (y as f32 + 0.5 - half) / half;
                let r = (dx * dx + dy * dy).sqrt();
                let at = (y * size + x) * 4;
                if r > 1.0 {
                    px[at..at + 4].copy_from_slice(&[0, 0, 0, 0]);
                    continue;
                }
                // Angle from the top, clockwise, as 0..1.
                let turn = (dx.atan2(-dy) / TAU).rem_euclid(1.0);
                let hue = colour((turn + spin * 0.15).rem_euclid(1.0));
                let mut out = [0.0f32; 4];

                // Ripples going out, three at a time.
                for k in 0..3 {
                    let p = (t * 0.55 + k as f32 / 3.0).fract();
                    let rr = core + p * (0.98 - core);
                    let width = 0.012 + 0.01 * p;
                    let a = (1.0 - p).powi(2) * (0.25 + 0.45 * l) * band(r, rr, width, aa);
                    over(&mut out, hue, a);
                }

                // The glow around the core.
                if r > core {
                    let a = (0.6 + 0.4 * l) * (-(r - core) / (0.07 + 0.05 * l)).exp() * 0.8;
                    over(&mut out, colour((turn + 0.25 + spin * 0.1).rem_euclid(1.0)), a);
                }

                // The ring of bars.
                let slot = (turn + spin / TAU).rem_euclid(1.0) * BARS as f32;
                let i = (slot as usize).min(BARS - 1);
                let within = slot.fract();
                let tall = 0.03 + 0.26 * self.bars[i];
                let side = (within - 0.5).abs();
                // Edges along the angle, in radius units at this distance.
                let arc = 0.3 - side;
                let across = (arc * TAU * r / BARS as f32 / aa).clamp(0.0, 1.0);
                let along = edge(r - ring, aa) * edge(ring + tall - r, aa);
                if across > 0.0 && along > 0.0 {
                    // Brighter towards the tip.
                    let lift = ((r - ring) / tall).clamp(0.0, 1.0);
                    let c = mix(hue, (1.0, 1.0, 1.0), 0.25 * lift);
                    over(&mut out, c, across * along * 0.95);
                }

                // The core: white-hot in the middle, blue to violet out.
                if r < core + aa {
                    let d = (r / core).clamp(0.0, 1.0);
                    let inner = mix((0.85, 0.97, 1.0), (0.145, 0.388, 1.0), d.powf(0.8));
                    let c = mix(inner, (0.545, 0.361, 0.965), d.powi(3) * 0.8);
                    // A highlight up and to the left.
                    let hx = dx / core + 0.35;
                    let hy = dy / core + 0.4;
                    let shine = (1.0 - (hx * hx + hy * hy).sqrt() * 1.6).clamp(0.0, 1.0) * 0.5;
                    let c = mix(c, (1.0, 1.0, 1.0), shine);
                    over(&mut out, c, edge(core - r, aa));
                }

                let a = (out[3] * self.shown).clamp(0.0, 1.0);
                let s = self.shown;
                px[at] = to_byte(out[2] * s);
                px[at + 1] = to_byte(out[1] * s);
                px[at + 2] = to_byte(out[0] * s);
                px[at + 3] = to_byte(a);
            }
        }
    }
}

/// 0 outside, 1 inside, soft over `aa` (distance > 0 is inside).
fn edge(d: f32, aa: f32) -> f32 {
    (d / aa + 0.5).clamp(0.0, 1.0)
}

/// A thin circle of radius `at`, `width` wide.
fn band(r: f32, at: f32, width: f32, aa: f32) -> f32 {
    edge(width / 2.0 - (r - at).abs(), aa)
}

fn mix(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// The ring's colour at `u` (0..1 round it), looping back to the start.
fn colour(u: f32) -> (f32, f32, f32) {
    let n = STOPS.len() as f32;
    let x = u * n;
    let i = (x as usize) % STOPS.len();
    mix(STOPS[i], STOPS[(i + 1) % STOPS.len()], x.fract())
}

/// Paint `c` with opacity `a` over premultiplied `out`.
fn over(out: &mut [f32; 4], c: (f32, f32, f32), a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let keep = 1.0 - a;
    out[0] = c.0 * a + out[0] * keep;
    out[1] = c.1 * a + out[1] * keep;
    out[2] = c.2 * a + out[2] * keep;
    out[3] = a + out[3] * keep;
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The RMS of PCM16 little-endian samples, as 0..1 of full scale.
pub fn rms(pcm: &[u8]) -> f32 {
    let n = pcm.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = pcm
        .chunks_exact(2)
        .map(|b| {
            let v = i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0;
            v * v
        })
        .sum();
    (sum / n as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(orb: &Orb, size: usize) -> Vec<u8> {
        let mut px = vec![0u8; size * size * 4];
        orb.draw(&mut px, size);
        px
    }

    fn alpha_at(px: &[u8], size: usize, x: usize, y: usize) -> u8 {
        px[(y * size + x) * 4 + 3]
    }

    #[test]
    fn hidden_until_it_fades_in_and_gone_after_it_fades_out() {
        let mut orb = Orb::default();
        assert!(!orb.visible());
        for _ in 0..30 {
            orb.step(1.0 / 60.0, 0.1, true);
        }
        assert!(orb.visible());
        let px = frame(&orb, 96);
        assert!(alpha_at(&px, 96, 48, 48) > 240, "the core is solid");
        assert_eq!(alpha_at(&px, 96, 0, 0), 0, "the corners stay clear");
        for _ in 0..120 {
            orb.step(1.0 / 60.0, 0.0, false);
        }
        assert!(!orb.visible());
        assert!(frame(&orb, 96).iter().all(|b| *b == 0));
    }

    #[test]
    fn colour_is_premultiplied() {
        let mut orb = Orb::default();
        for _ in 0..40 {
            orb.step(1.0 / 60.0, 0.2, true);
        }
        let px = frame(&orb, 128);
        for p in px.chunks_exact(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "{p:?}");
        }
    }

    #[test]
    fn a_louder_voice_makes_a_bigger_brighter_orb() {
        let quiet = {
            let mut o = Orb::default();
            for _ in 0..60 {
                o.step(1.0 / 60.0, 0.0, true);
            }
            o
        };
        let loud = {
            let mut o = Orb::default();
            for _ in 0..60 {
                o.step(1.0 / 60.0, 0.25, true);
            }
            o
        };
        assert!(loud.level() > 0.8 && quiet.level() < 0.01);
        let lit = |o: &Orb| frame(o, 128).chunks_exact(4).map(|p| p[3] as u64).sum::<u64>();
        assert!(lit(&loud) > lit(&quiet) * 11 / 10);
    }

    #[test]
    fn rms_of_silence_and_full_scale() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0, 0, 0, 0]), 0.0);
        let full: Vec<u8> = [i16::MAX, i16::MIN].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!((rms(&full) - 1.0).abs() < 0.001);
    }
}
