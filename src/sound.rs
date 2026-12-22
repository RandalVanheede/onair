//! Filters for one input of the mixer. They cost nothing while they are off.

/// Loudness 0..100: -60 dB to full scale.
pub fn loudness(rms: f32) -> f32 {
    if rms <= 0.0 { 0.0 } else { ((20.0 * rms.log10() + 60.0) / 60.0 * 100.0).clamp(0.0, 100.0) }
}

/// Times for pieces of sound that arrive a little early or late. Every mixer gets the same ones, so a separate
/// track never shifts against the mix.
#[derive(Default)]
pub struct Steady {
    next: Option<u64>,
    /// since when the pieces come at other times than expected
    off: Option<u64>,
}

impl Steady {
    /// When this piece starts, and whether that breaks with the one before. All in nanoseconds.
    pub fn stamp(&mut self, now: u64, len: u64) -> (u64, bool) {
        const MS: u64 = 1_000_000;
        let next = self.next.unwrap_or(0);
        let gap = now.abs_diff(next);
        let since = if gap > 40 * MS { *self.off.get_or_insert(now) } else { now };
        // a short hiccup catches up by itself; a pause or a clock that runs differently does not
        let jump = self.next.is_none() || gap > 200 * MS || now.saturating_sub(since) > 1000 * MS;
        if jump || gap <= 40 * MS {
            self.off = None;
        }
        let at = if jump { now } else { next };
        self.next = Some(at + len);
        (at, jump)
    }
}

/// Silences what is quieter than a limit, and brings loud and quiet closer together.
pub struct Shaper {
    /// average of the squared samples, over the last moments
    power: f32,
    gate: f32,
    even: f32,
    /// how many steps the gate stays open, so it doesn't close between words
    open: u32,
    /// what the last sample was multiplied by
    last: f32,
}

impl Default for Shaper {
    fn default() -> Self {
        Self { power: 0.0, gate: 1.0, even: 1.0, open: 0, last: 1.0 }
    }
}

impl Shaper {
    /// Everything off, and faded back to how it came in.
    pub fn idle(&self, gate: f32, even: bool) -> bool {
        gate <= 0.0 && !even && (self.last - 1.0).abs() < 0.001
    }

    /// `pcm` is 48 kHz stereo; `gate` is a loudness, 0 for no gate.
    pub fn run(&mut self, pcm: &mut [f32], gate: f32, even: bool) {
        if self.idle(gate, even) {
            return;
        }
        for step in pcm.chunks_mut(96) {
            // one millisecond
            let now = step.iter().map(|v| v * v).sum::<f32>() / step.len() as f32;
            let now = if now.is_finite() { now } else { 0.0 };
            self.power += (now - self.power) * if now > self.power { 0.3 } else { 0.02 };
            let rms = self.power.sqrt();
            self.open = if loudness(rms) >= gate { 150 } else { self.open.saturating_sub(1) };
            let want = if self.open > 0 { 1.0 } else { 0.0 };
            self.gate += (want - self.gate) * if want > self.gate { 0.5 } else { 0.03 };
            let want = if even {
                // 4 to 1 above -24 dB, then everything 9 dB louder; the mixer's limiter catches the peaks
                let over = (20.0 * rms.max(1e-6).log10() + 24.0).max(0.0);
                10f32.powf((9.0 - over * 0.75) / 20.0)
            } else {
                1.0
            };
            self.even += (want - self.even) * if want < self.even { 0.3 } else { 0.02 };
            // glides from one step to the next: jumps would crackle
            let (from, to, n) = (self.last, self.gate * self.even, step.len() as f32);
            for (i, v) in step.iter_mut().enumerate() {
                *v *= from + (to - from) * (i + 1) as f32 / n;
            }
            self.last = to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a tone, and how loud its last half is after the filters.
    fn after(s: &mut Shaper, amp: f32, gate: f32, even: bool) -> f32 {
        let mut pcm: Vec<f32> = (0..96_000).map(|i| amp * ((i / 2) as f32 * 0.05).sin()).collect();
        s.run(&mut pcm, gate, even);
        (pcm[48_000..].iter().map(|v| v * v).sum::<f32>() / 48_000.0).sqrt() * 2f32.sqrt()
    }

    #[test]
    fn filters_do_what_they_say() {
        let mut s = Shaper::default();
        assert_eq!(after(&mut s, 0.3, 0.0, false), after(&mut Shaper::default(), 0.3, 0.0, false));
        // 0.005 is about 18 on the meter, 0.3 about 78
        assert!(after(&mut s, 0.005, 40.0, false) < 0.0001, "the gate closes");
        assert!((after(&mut s, 0.3, 40.0, false) - 0.3).abs() < 0.01, "and opens again");
        let (quiet, loud) = (after(&mut s, 0.03, 0.0, true), after(&mut s, 0.9, 0.0, true));
        assert!(quiet > 0.07 && loud < 0.6 && loud / quiet < 8.0, "30 times becomes less than 8: {quiet} {loud}");
        // switched off: untouched after a moment
        after(&mut s, 0.3, 0.0, false);
        let mut pcm = vec![0.25f32; 96];
        s.run(&mut pcm, 0.0, false);
        assert_eq!(pcm, vec![0.25f32; 96]);
    }

    #[test]
    fn times_are_steady_and_follow_a_pause() {
        const MS: u64 = 1_000_000;
        let mut s = Steady::default();
        assert_eq!(s.stamp(500 * MS, 10 * MS), (500 * MS, true));
        // jitter and one hiccup of 80 ms change nothing
        for (i, late) in [0, 5, 3, 80, 70, 60, 2].into_iter().enumerate() {
            let at = (510 + 10 * i as u64) * MS;
            assert_eq!(s.stamp(at + late * MS, 10 * MS), (at, false));
        }
        assert_eq!(s.stamp(2000 * MS, 10 * MS), (2000 * MS, true), "a pause");
        // a clock that stays 50 ms off is followed after a second, once
        let jumps = (0..300).filter(|i| s.stamp((2060 + 10 * i) * MS, 10 * MS).1).count();
        assert_eq!(jumps, 1);
    }

    #[test]
    fn a_broken_sample_does_not_silence_the_rest() {
        let mut s = Shaper::default();
        s.run(&mut [f32::NAN; 96], 30.0, true);
        assert!(after(&mut s, 0.3, 30.0, true) > 0.1);
    }
}
