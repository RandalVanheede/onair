//! Picks the video encoder and picture quality by trying them out on this computer.
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tier {
    pub w: usize,
    pub h: usize,
    pub fps: u32,
    pub kbps: u32,
}

impl Tier {
    fn load(&self) -> f64 {
        (self.w * self.h) as f64 * self.fps as f64
    }
}

/// Best first. 6000 kbit/s is the most Twitch advises.
pub const TIERS: [Tier; 5] = [
    Tier { w: 1920, h: 1080, fps: 60, kbps: 6000 },
    Tier { w: 1920, h: 1080, fps: 30, kbps: 4500 },
    Tier { w: 1280, h: 720, fps: 30, kbps: 3000 },
    Tier { w: 848, h: 480, fps: 30, kbps: 1500 },
    Tier { w: 640, h: 360, fps: 24, kbps: 800 },
];

/// The same for the vertical picture, which comes on top of the wide one and so starts lower.
/// Exactly 9:16, or full screens leave a row of the game uncovered.
// shortcut: never 1080x1920, add it when someone with a fast computer wants sharper vertical recordings
pub const TALL: [Tier; 3] = [
    Tier { w: 720, h: 1280, fps: 30, kbps: 3000 },
    Tier { w: 432, h: 768, fps: 30, kbps: 1300 },
    Tier { w: 360, h: 640, fps: 24, kbps: 800 },
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Encoder {
    pub name: &'static str,
    preset: &'static str,
    pub hardware: bool,
    /// where this encoder sets the keyframe distance
    gop: &'static str,
}

const fn hw(name: &'static str, gop: &'static str) -> Encoder {
    Encoder { name, preset: "", hardware: true, gop }
}

const ENCODERS: &[Encoder] = &[
    hw("nvh264enc", "gop-size"),
    hw("amfh264enc", "gop-size"),
    hw("qsvh264enc", "gop-size"),
    hw("vah264enc", "key-int-max"),
    hw("vah264lpenc", "key-int-max"),
    hw("vtenc_h264_hw", "max-keyframe-interval"),
    Encoder { name: "x264enc", preset: "veryfast", hardware: false, gop: "key-int-max" },
    Encoder { name: "x264enc", preset: "ultrafast", hardware: false, gop: "key-int-max" },
    Encoder { name: "openh264enc", preset: "", hardware: false, gop: "gop-size" },
    Encoder { name: "mfh264enc", preset: "", hardware: false, gop: "gop-size" },
    Encoder { name: "vtenc_h264", preset: "", hardware: false, gop: "max-keyframe-interval" },
];

/// What the user can choose between, with a name they know.
pub const CHOICES: [(&str, &str); 6] = [
    ("nvh264enc", "NVIDIA"),
    ("amfh264enc", "AMD"),
    ("qsvh264enc", "Intel"),
    ("vah264enc", "Graphics chip (VA)"),
    ("vtenc_h264_hw", "Apple"),
    ("x264enc", "Processor"),
];

pub fn has(element: &str) -> bool {
    gst::ElementFactory::find(element).is_some()
}

impl Encoder {
    /// Ready-to-use element: constant bitrate, a keyframe every 2 seconds, no B-frames.
    pub fn build(&self, tier: Tier, kbps: u32) -> Result<gst::Element, gst::glib::BoolError> {
        let e = gst::ElementFactory::make(self.name).name("enc").build()?;
        let set = |key: &str, value: &str| {
            // drivers offer different choices, and setting a missing one panics
            let offered = e.find_property(key).is_some_and(|p| {
                gst::glib::EnumClass::with_type(p.value_type()).is_none_or(|c| c.value_by_nick(value).is_some())
            });
            if offered {
                e.set_property_from_str(key, value);
            }
        };
        set(self.gop, &(tier.fps * 2).to_string());
        match self.name {
            "x264enc" => {
                set("speed-preset", self.preset);
                set("pass", "cbr");
                set("bframes", "0");
                set("vbv-buf-capacity", "1000");
                set("rc-lookahead", "0");
            }
            "openh264enc" => {
                set("rate-control", "bitrate");
                set("complexity", "low");
            }
            "nvh264enc" => {
                set("rc-mode", "cbr");
                set("zerolatency", "true");
            }
            "amfh264enc" | "qsvh264enc" | "vah264enc" | "vah264lpenc" => {
                set("rate-control", "cbr");
                set("b-frames", "0");
            }
            "mfh264enc" => set("rc-mode", "cbr"),
            _ => {
                set("realtime", "true");
                set("allow-frame-reordering", "false");
            }
        }
        self.set_bitrate(&e, kbps);
        Ok(e)
    }

    pub fn set_bitrate(&self, e: &gst::Element, kbps: u32) {
        let value = if self.name == "openh264enc" { kbps * 1000 } else { kbps };
        e.set_property_from_str("bitrate", &value.to_string());
    }

    /// Pixels per second this encoder manages, or None when it doesn't work here.
    fn speed(&self, tier: Tier, frames: usize) -> Option<f64> {
        if !has(self.name) {
            return None;
        }
        let caps = raw_caps(tier.w, tier.h, tier.fps);
        let src = app::AppSrc::builder().caps(&caps).format(gst::Format::Time).build();
        let convert = gst::ElementFactory::make("videoconvert").build().ok()?;
        let enc = self.build(tier, tier.kbps).ok()?;
        let sink = gst::ElementFactory::make("fakesink").property("sync", false).build().ok()?;
        let pipeline = gst::Pipeline::new();
        pipeline.add_many([src.upcast_ref(), &convert, &enc, &sink]).ok()?;
        gst::Element::link_many([src.upcast_ref(), &convert, &enc, &sink]).ok()?;
        // Game-like: detailed and moving, so the test isn't flattering
        let pictures: Vec<gst::Buffer> = (0..4).map(|n| gst::Buffer::from_mut_slice(busy_picture(tier.w, tier.h, n))).collect();
        let result = (|| {
            pipeline.set_state(gst::State::Playing).ok()?;
            let start = Instant::now();
            for i in 0..frames {
                let mut b = pictures[i % pictures.len()].copy();
                b.make_mut().set_pts(gst::ClockTime::from_nseconds(i as u64 * 1_000_000_000 / tier.fps as u64));
                src.push_buffer(b).ok()?;
            }
            src.end_of_stream().ok()?;
            let done = pipeline.bus()?.timed_pop_filtered(
                gst::ClockTime::from_seconds(8),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )?;
            matches!(done.view(), gst::MessageView::Eos(_))
                .then(|| (tier.w * tier.h * frames) as f64 / start.elapsed().as_secs_f64())
        })();
        let _ = pipeline.set_state(gst::State::Null);
        result
    }
}

pub fn raw_caps(w: usize, h: usize, fps: u32) -> gst::Caps {
    gst::Caps::builder("video/x-raw")
        .field("format", "I420")
        .field("width", w as i32)
        .field("height", h as i32)
        .field("framerate", gst::Fraction::new(fps as i32, 1))
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .field("colorimetry", "bt709")
        .build()
}

fn busy_picture(w: usize, h: usize, n: usize) -> Vec<u8> {
    let mut seed = 7u32;
    let mut f: Vec<u8> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w + n * 6, i / w);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (40 + (x ^ y) % 160 + (seed >> 28) as usize) as u8
        })
        .collect();
    f.resize(w * h * 3 / 2, 128);
    f
}

/// The best encoder that works and is not in `broken`, starting with `wanted` ("" = no preference), and the index in TIERS it can keep up with. Takes up to a few seconds.
pub fn choose(broken: &[Encoder], wanted: &str) -> Option<(Encoder, usize)> {
    choose_by(broken, wanted, |e| e.speed(TIERS[2], 45))
}

/// `speed` as in [`Encoder::speed`]; apart, because a real measurement differs from one moment to the next.
fn choose_by(broken: &[Encoder], wanted: &str, speed: impl Fn(&Encoder) -> Option<f64>) -> Option<(Encoder, usize)> {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let mut fallback = None;
    let mut order: Vec<&Encoder> = ENCODERS.iter().filter(|e| !broken.contains(e)).collect();
    order.sort_by_key(|e| e.name != wanted); // stable: the others keep their order
    for e in order {
        let Some(speed) = speed(e) else { continue };
        // The game, the capture and the mixing need the computer too
        let spare = if e.hardware { 1.5 } else { 3.0 };
        let fits = TIERS.iter().position(|t| t.load() * spare <= speed);
        let tier = fits.unwrap_or(TIERS.len() - 1).max(match cores {
            0..=2 => 2,
            3..=4 => 1,
            _ => 0,
        });
        println!("encoder {} {}: {:.0} Mpx/s, {}p{}", e.name, e.preset, speed / 1e6, TIERS[tier].h, TIERS[tier].fps);
        if tier <= 2 {
            return Some((*e, tier));
        }
        // too slow for 720p: a faster preset or another encoder may still do it
        if fallback.is_none_or(|(_, best)| tier < best) {
            fallback = Some((*e, tier));
        }
    }
    fallback
}

/// A working AAC encoder, as pipeline text. Not fdkaacenc: its licence does not go together with the GPL.
pub fn aac() -> Option<&'static str> {
    ["avenc_aac", "mfaacenc", "voaacenc", "faac"].into_iter().find(|e| has(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_encoder_works_here() {
        gst::init().unwrap();
        assert!(choose(&[], "").is_some());
    }

    #[test]
    fn the_wanted_encoder_goes_first_and_a_missing_one_changes_nothing() {
        let fast = TIERS[2].load() * 6.0;
        let all = |_: &Encoder| Some(fast);
        let usual = choose_by(&[], "", all).unwrap().0;
        assert_eq!(usual, ENCODERS[0]);
        assert_eq!(choose_by(&[], "not-here", all).unwrap().0, usual);
        for (name, _) in CHOICES {
            assert_eq!(choose_by(&[], name, all).unwrap().0.name, name);
            // wanted, but it doesn't work on this computer
            let others = choose_by(&[], name, |e| (e.name != name).then_some(fast)).unwrap().0;
            assert_ne!(others.name, name);
        }
        assert_ne!(choose_by(&[usual], usual.name, all).unwrap().0, usual, "a broken one is passed over");
    }

    #[test]
    fn a_slow_encoder_makes_way_for_a_faster_one() {
        // the processor manages 720p with a lighter preset only
        let speed = |light: f64| move |e: &Encoder| match (e.name, e.preset) {
            ("x264enc", "veryfast") => Some(TIERS[2].load() * 2.0),
            ("x264enc", "ultrafast") => Some(TIERS[2].load() * light),
            _ => None,
        };
        let (e, tier) = choose_by(&[], "", speed(4.0)).unwrap();
        assert_eq!((e.preset, tier), ("ultrafast", 2));
        // neither does: the first of the equally good ones, at a lower quality
        let (e, tier) = choose_by(&[], "", speed(2.0)).unwrap();
        assert_eq!((e.preset, tier), ("veryfast", 3));
        assert!(choose_by(&[], "", |_| None).is_none());
    }
}
