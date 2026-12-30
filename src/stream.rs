//! Encodes the mixed picture and sound and sends them to a streaming site, or to a file. Reconnects by itself.
use crate::encoder::{Encoder, Tier, aac, raw_caps};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const AUDIO_CAPS: &str = "audio/x-raw,format=F32LE,rate=48000,channels=2,layout=interleaved";

#[derive(Clone, Copy, PartialEq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Off,
    Connecting,
    Live,
    Reconnecting,
    Failed,
}

const NO_FILE: &str = "The recording stopped. Is the disk full, or its folder locked? What was recorded before that is kept.";
const BROKE: &str = "The recording stopped: the video or sound part of the app failed. What was recorded before that is kept.";

/// Why an output could not start or ended.
#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    /// by us
    Planned,
    /// the video encoder failed: another one may work
    Encoder,
    /// the connection or the disk
    Sink,
    Other,
}

#[derive(Clone)]
pub enum Target {
    /// holds the secret stream key: never log or show it
    Site(String),
    /// the folder that gets a new file at every start, what its name ends with, and the names of the sound tracks after the mix
    Folder(PathBuf, &'static str, Vec<String>),
}

/// A name nothing has yet: a file must never replace an older recording.
fn new_file(dir: &Path, ending: &str) -> PathBuf {
    let stem = chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string() + ending;
    let named = |n: u32| dir.join(if n == 1 { format!("{stem}.mkv") } else { format!("{stem} ({n}).mkv") });
    (1..).map(named).find(|p| !p.exists()).expect("some number is free")
}

struct Output {
    pipeline: gst::Pipeline,
    video: app::AppSrc,
    /// the mix, then the separate tracks
    audio: Vec<app::AppSrc>,
    sink: gst::Element,
    queue: gst::Element,
    enc: gst::Element,
    /// the encoder has delivered a picture
    encoded: Arc<AtomicBool>,
    file: Option<PathBuf>,
    start: OnceLock<gst::ClockTime>,
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl Output {
    fn open(target: &Target, encoder: Encoder, tier: Tier, kbps: u32) -> Result<Self, (String, End)> {
        let aac = aac().ok_or(("No AAC sound encoder found. Reinstall the app.".to_string(), End::Other))?;
        let end = match target {
            Target::Site(_) => "flvmux name=mux streamable=true ! rtmp2sink name=sink sync=false async-connect=true",
            // stays readable after a crash or power cut; mp4mux now and then writes pieces nothing can play until the file is finished
            Target::Folder(..) => "matroskamux name=mux ! filesink name=sink sync=false",
        };
        let titles = if let Target::Folder(_, _, t) = target { t.as_slice() } else { &[] };
        let mut text = format!(
            "{end} \
             h264parse name=parse ! video/x-h264,stream-format=avc,alignment=au ! \
             queue name=q max-size-time=8000000000 max-size-buffers=0 max-size-bytes=0 ! mux. "
        );
        for i in 0..=titles.len() {
            text += &format!(
            "appsrc name=audio{i} format=time max-time=8000000000 max-bytes=0 leaky-type=downstream caps=\"{AUDIO_CAPS}\" ! \
             audioconvert ! audioresample ! {aac} bitrate=160000 ! aacparse ! \
             queue max-size-time=8000000000 max-size-buffers=0 max-size-bytes=0 ! mux. "
            );
        }
        let oops = |e: gst::glib::Error| (format!("Streaming could not start: {e}"), End::Other);
        let pipeline = gst::parse::launch(&text).map_err(oops)?.downcast::<gst::Pipeline>().expect("a pipeline");
        let get = |n: &str| pipeline.by_name(n).expect("named above");
        let sink = get("sink");
        let file = match target {
            Target::Site(url) => {
                sink.set_property("location", url);
                None
            }
            Target::Folder(dir, ending, _) => {
                std::fs::create_dir_all(dir).map_err(|e| (format!("Can't make the folder for recordings: {e}"), End::Sink))?;
                let file = new_file(dir, ending);
                sink.set_property("location", file.to_string_lossy().as_ref());
                Some(file)
            }
        };
        // When the internet or the encoder can't keep up, old pictures are dropped here instead of piling up in memory
        let video = app::AppSrc::builder()
            .caps(&raw_caps(tier.w, tier.h, tier.fps))
            .format(gst::Format::Time)
            .max_buffers(8)
            .max_bytes(0)
            .leaky_type(app::AppLeakyType::Downstream)
            .build();
        let bad = |e: gst::glib::BoolError| (format!("The video encoder could not start: {e}"), End::Encoder);
        let convert = gst::ElementFactory::make("videoconvert").build().map_err(bad)?;
        let enc = encoder.build(tier, kbps).map_err(bad)?;
        pipeline.add_many([video.upcast_ref(), &convert, &enc]).map_err(bad)?;
        gst::Element::link_many([video.upcast_ref(), &convert, &enc, &get("parse")]).map_err(bad)?;
        let encoded = Arc::new(AtomicBool::new(false));
        let seen = encoded.clone();
        enc.static_pad("src").expect("an encoder has an output").add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            seen.store(true, Relaxed);
            gst::PadProbeReturn::Remove
        });
        let out = Self {
            video,
            audio: (0..=titles.len()).map(|i| get(&format!("audio{i}")).downcast().expect("an appsrc")).collect(),
            queue: get("q"),
            sink,
            enc,
            encoded,
            file,
            start: OnceLock::new(),
            pipeline,
        };
        if out.pipeline.set_state(gst::State::Playing).is_err() {
            let why = out.pipeline.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error])).map_or(End::Other, |m| out.blame(&m));
            let text = match why {
                End::Encoder => "The video encoder could not start.",
                End::Sink if out.file.is_some() => NO_FILE,
                _ if out.file.is_some() => BROKE,
                _ => "The stream could not start.",
            };
            let _ = out.pipeline.set_state(gst::State::Null); // closes the file, or Windows won't remove it
            if let Some(f) = out.file.as_ref().filter(|f| std::fs::metadata(f).is_ok_and(|m| m.len() == 0)) {
                let _ = std::fs::remove_file(f);
            }
            return Err((text.into(), why));
        }
        // editors show these names; anything sent before it plays is forgotten
        for (src, title) in out.audio.iter().zip(["Everything".to_string()].iter().chain(titles)).filter(|_| !titles.is_empty()) {
            let mut tags = gst::TagList::new();
            tags.make_mut().add::<gst::tags::Title>(&title.as_str(), gst::TagMergeMode::Replace);
            src.send_event(gst::event::Tag::new(tags));
        }
        Ok(out)
    }

    /// Which part an error came from. The first error on the bus is the cause, later ones only follow from it.
    fn blame(&self, m: &gst::Message) -> End {
        let from = |e: &gst::Element| m.src().is_some_and(|s| s == e || s.has_as_ancestor(e));
        if from(&self.sink) {
            End::Sink
        } else if from(&self.enc) || from(self.video.upcast_ref()) {
            // the source reports what the encoder refuses
            End::Encoder
        } else {
            End::Other
        }
    }

    fn sent(&self) -> u64 {
        match &self.file {
            Some(f) => std::fs::metadata(f).map_or(0, |m| m.len()),
            None => self.sink.property::<gst::Structure>("stats").get::<u64>("out-bytes-total").unwrap_or(0),
        }
    }
}

#[derive(Serialize, Clone)]
pub struct Status {
    pub phase: Phase,
    pub message: String,
    pub seconds: u64,
    pub kbps: u32,
}

pub struct Stream {
    output: Mutex<Option<Arc<Output>>>,
    status: Mutex<(Phase, String, Option<Instant>)>,
    kbps: AtomicU32,
    stop: Mutex<Option<Arc<AtomicBool>>>,
    /// connections still open, or files not finished yet
    pub open: AtomicUsize,
    /// set when the encoder or connection can't take pictures fast enough
    pub choking: AtomicBool,
}

impl Stream {
    pub fn new() -> Self {
        Self {
            output: Mutex::new(None),
            status: Mutex::new((Phase::Off, String::new(), None)),
            kbps: AtomicU32::new(0),
            stop: Mutex::new(None),
            open: AtomicUsize::new(0),
            choking: AtomicBool::new(false),
        }
    }

    pub fn status(&self) -> Status {
        let s = self.status.lock().unwrap();
        Status {
            phase: s.0,
            message: s.1.clone(),
            seconds: s.2.map_or(0, |t| t.elapsed().as_secs()),
            kbps: self.kbps.load(Relaxed),
        }
    }

    pub fn on(&self) -> bool {
        !matches!(self.status.lock().unwrap().0, Phase::Off | Phase::Failed)
    }

    /// News from a running output. Once it was stopped nobody wants to hear that it just went live.
    fn tell(&self, stop: &AtomicBool, phase: Phase, message: &str) {
        let s = self.status.lock().unwrap();
        if !stop.load(Relaxed) {
            Self::put(s, phase, message);
        }
    }

    fn set(&self, phase: Phase, message: &str) {
        Self::put(self.status.lock().unwrap(), phase, message);
    }

    fn put(mut s: std::sync::MutexGuard<(Phase, String, Option<Instant>)>, phase: Phase, message: &str) {
        s.0 = phase;
        s.1 = message.into();
        if phase == Phase::Live && s.2.is_none() {
            s.2 = Some(Instant::now());
        }
        if matches!(phase, Phase::Off | Phase::Failed) {
            s.2 = None;
        }
    }

    /// `quality` is asked again at every (re)connect, so a lower one takes effect then.
    /// `failed` is told when that encoder doesn't work, so `quality` can come with another one. It says false when there is none.
    pub fn start(
        self: &Arc<Self>,
        target: Target,
        quality: impl Fn() -> Option<(Encoder, Tier)> + Send + 'static,
        failed: impl Fn(Encoder) -> bool + Send + 'static,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.stop.lock().unwrap().replace(stop.clone()) {
            old.store(true, Relaxed);
        }
        self.set(Phase::Connecting, "");
        let me = self.clone();
        me.open.fetch_add(1, Relaxed);
        std::thread::spawn(move || {
            me.run(target, quality, failed, stop);
            me.open.fetch_sub(1, Relaxed);
        });
    }

    pub fn stop(&self) {
        if let Some(stop) = self.stop.lock().unwrap().take() {
            stop.store(true, Relaxed);
        }
        self.set(Phase::Off, "");
    }

    /// Reconnects with the current quality.
    pub fn restart(&self) {
        if let Some(o) = self.output.lock().unwrap().as_ref() {
            let _ = o.pipeline.post_message(gst::message::Application::new(gst::Structure::new_empty("again")));
        }
    }

    fn run(&self, target: Target, quality: impl Fn() -> Option<(Encoder, Tier)>, failed: impl Fn(Encoder) -> bool, stop: Arc<AtomicBool>) {
        let (mut was_live, mut failures) = (false, 0u32);
        let file = matches!(target, Target::Folder(..));
        while !stop.load(Relaxed) {
            let Some((encoder, tier)) = quality() else {
                return self.tell(&stop, Phase::Failed, "This computer has no working video encoder.");
            };
            let end;
            // a file has no internet to squeeze through, and people edit and upload it again
            let kbps = if file { tier.kbps * 2 } else { tier.kbps };
            match Output::open(&target, encoder, tier, kbps) {
                Err((e, why)) => {
                    eprintln!("{e}");
                    end = why;
                    if file && end != End::Encoder {
                        return self.tell(&stop, Phase::Failed, &e);
                    }
                    failures += 1;
                }
                Ok(out) => {
                    let out = Arc::new(out);
                    *self.output.lock().unwrap() = Some(out.clone());
                    // lowered while this was opening, when restart() had nothing to restart yet
                    if quality().is_some_and(|(_, now)| now != tier) {
                        self.restart();
                    }
                    let live;
                    (live, end) = self.watch(&out, encoder, kbps, &stop);
                    let ours = self.output.lock().unwrap().take_if(|o| Arc::ptr_eq(o, &out)).is_some();
                    if (file && (end == End::Planned || stop.load(Relaxed))) || (ours && stop.load(Relaxed) && live) {
                        // say goodbye properly, so the site ends the stream at once and a file gets its index
                        let _ = out.video.end_of_stream();
                        for a in &out.audio {
                            let _ = a.end_of_stream();
                        }
                        if let Some(bus) = out.pipeline.bus() {
                            bus.timed_pop_filtered(gst::ClockTime::from_seconds(if file { 10 } else { 2 }), &[gst::MessageType::Eos, gst::MessageType::Error]);
                        }
                    }
                    // stopped before the first picture or sound: nothing worth keeping
                    let empty = |f: &&PathBuf| out.start.get().is_none() || !out.encoded.load(Relaxed) || std::fs::metadata(f).is_ok_and(|m| m.len() == 0);
                    if let Some(f) = out.file.as_ref().filter(empty) {
                        let _ = std::fs::remove_file(f);
                    }
                    failures = if live { 0 } else { failures + 1 };
                    was_live |= live;
                }
            }
            if stop.load(Relaxed) {
                break;
            }
            if end == End::Encoder {
                eprintln!("{encoder:?} failed, trying another");
                self.tell(&stop, if was_live { Phase::Reconnecting } else { Phase::Connecting }, "");
                if !failed(encoder) {
                    return self.tell(&stop, Phase::Failed, "This computer has no working video encoder.");
                }
                failures = 0;
                continue;
            }
            // trying again would only leave a trail of broken files
            if file && end != End::Planned {
                return self.tell(&stop, Phase::Failed, if end == End::Sink { NO_FILE } else { BROKE });
            }
            if !was_live && failures >= 4 {
                return self.tell(&stop, Phase::Failed, "Could not start the stream. Check your internet connection, and the stream key if you typed one.");
            }
            self.tell(&stop, if was_live { Phase::Reconnecting } else { Phase::Connecting }, "");
            if end != End::Planned {
                let until = Instant::now() + Duration::from_secs(failures.clamp(1, 10) as u64);
                while Instant::now() < until && !stop.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    /// Until this connection ends: (was it ever live, why it ended).
    fn watch(&self, out: &Output, encoder: Encoder, full_kbps: u32, stop: &AtomicBool) -> (bool, End) {
        let bus = out.pipeline.bus().expect("a pipeline has a bus");
        let (mut kbps, mut live, mut sent, mut moved) = (full_kbps, false, 0, Instant::now());
        let (mut calm, mut tick, mut choked) = (Instant::now(), Instant::now(), 0);
        while !stop.load(Relaxed) {
            let message = bus.timed_pop_filtered(
                gst::ClockTime::from_mseconds(200),
                &[gst::MessageType::Error, gst::MessageType::Eos, gst::MessageType::Application],
            );
            if let Some(m) = message {
                if let gst::MessageView::Error(e) = m.view() {
                    // The details can hold the address with the secret stream key, so only the summary is printed
                    eprintln!("stream: {}", e.error());
                }
                return (live, if m.type_() == gst::MessageType::Application { End::Planned } else { out.blame(&m) });
            }
            if tick.elapsed() < Duration::from_secs(1) {
                continue;
            }
            let secs = tick.elapsed().as_secs_f64();
            tick = Instant::now();
            let total = out.sent();
            self.kbps.store(((total - sent.min(total)) as f64 * 8.0 / 1000.0 / secs) as u32, Relaxed);
            if total > sent {
                moved = Instant::now();
            }
            sent = total;
            if !live && total > 20_000 {
                live = true;
                self.tell(stop, Phase::Live, "");
            }
            if moved.elapsed() > Duration::from_secs(15) {
                eprintln!("stream: nothing sent for 15 seconds");
                // pictures went in and none came out
                let stuck = out.start.get().is_some() && !out.encoded.load(Relaxed);
                return (live, if stuck { End::Encoder } else { End::Other });
            }
            let waiting = out.queue.property::<u64>("current-level-time") as f64 / 1e9;
            let full = out.video.current_level_buffers() >= 6;
            // pictures pile up before the encoder while nothing waits behind it: the computer is too slow
            choked = if full && waiting < 1.0 { choked + 1 } else { 0 };
            if choked >= 4 {
                self.choking.store(true, Relaxed);
                choked = 0;
            }
            if live && waiting > 1.5 && calm.elapsed() > Duration::from_secs(3) {
                kbps = (kbps * 3 / 4).max(400);
                encoder.set_bitrate(&out.enc, kbps);
                calm = Instant::now();
                println!("slow internet: sending {kbps} kbit/s");
            } else if waiting < 0.3 && kbps < full_kbps && calm.elapsed() > Duration::from_secs(30) {
                kbps = (kbps * 11 / 10).min(full_kbps);
                encoder.set_bitrate(&out.enc, kbps);
                calm = Instant::now();
            }
        }
        (live, End::Planned)
    }

    /// Times are on the shared clock; each connection starts at its first picture.
    pub fn video(&self, mut buffer: gst::Buffer, at: gst::ClockTime, tier: Tier) {
        let Some(out) = self.output.lock().unwrap().clone() else { return };
        if out.video.caps().is_none_or(|c| c != raw_caps(tier.w, tier.h, tier.fps)) {
            return; // quality just changed; the new connection follows
        }
        let start = *out.start.get_or_init(|| at);
        let b = buffer.make_mut();
        b.set_pts(at.checked_sub(start));
        b.set_dts(None);
        b.set_duration(gst::ClockTime::from_nseconds(1_000_000_000 / tier.fps as u64));
        let _ = out.video.push_buffer(buffer);
    }

    /// Track 0 is the mix.
    pub fn audio(&self, track: usize, mut buffer: gst::Buffer, at: gst::ClockTime) {
        let Some(out) = self.output.lock().unwrap().clone() else { return };
        let Some(pts) = out.start.get().and_then(|s| at.checked_sub(*s)) else { return };
        let Some(src) = out.audio.get(track) else { return };
        buffer.make_mut().set_pts(pts);
        let _ = src.push_buffer(buffer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::{TIERS, choose};

    #[test]
    fn a_stopped_stream_never_says_it_is_live() {
        let (s, stop) = (Stream::new(), AtomicBool::new(false));
        s.tell(&stop, Phase::Live, "");
        assert!(s.on());
        stop.store(true, Relaxed);
        s.set(Phase::Off, "");
        s.tell(&stop, Phase::Live, "");
        assert!(!s.on());
    }

    #[test]
    fn a_recording_is_playable_and_a_new_quality_gets_its_own_file() {
        gst::init().unwrap();
        let dir = std::env::temp_dir().join(format!("onair-{}", crate::settings::random_key()));
        let (encoder, _) = choose(&[], "").expect("an encoder");
        let s = Arc::new(Stream::new());
        let turn = Arc::new(AtomicUsize::new(3));
        let asked = turn.clone();
        s.start(Target::Folder(dir.clone(), " vertical", vec!["Voice".into(), "Game".into()]), move || Some((encoder, TIERS[asked.load(Relaxed)])), |_| false);
        let feed = |tier: Tier, from: u64| {
            let until = Instant::now() + Duration::from_secs(10);
            // the output opens on its own thread
            while !s.output.lock().unwrap().as_ref().is_some_and(|o| o.video.caps() == Some(raw_caps(tier.w, tier.h, tier.fps))) {
                assert!(Instant::now() < until, "never opened");
                std::thread::sleep(Duration::from_millis(10));
            }
            for i in 0..30 {
                let at = gst::ClockTime::from_mseconds(from + i * 33);
                s.video(gst::Buffer::from_mut_slice(crate::mix::black(tier.w, tier.h)), at, tier);
                for track in 0..3 {
                    s.audio(track, gst::Buffer::from_mut_slice(vec![0u8; 1584 * 8]), at);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        feed(TIERS[3], 0);
        turn.store(4, Relaxed);
        s.restart();
        feed(TIERS[4], 5000);
        s.stop();
        let until = Instant::now() + Duration::from_secs(10);
        while s.open.load(Relaxed) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        for f in &files {
            assert!(f.to_string_lossy().contains(" vertical"));
            assert!(crate::engine::decode(f).unwrap().len() > 48_000, "{f:?} has sound");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_encoder_makes_way_for_another() {
        gst::init().unwrap();
        let dir = std::env::temp_dir().join(format!("onair-{}", crate::settings::random_key()));
        let (encoder, _) = choose(&[], "").expect("an encoder");
        let s = Arc::new(Stream::new());
        let told = Arc::new(AtomicUsize::new(0));
        let count = told.clone();
        s.start(Target::Folder(dir.clone(), "", vec![]), move || Some((encoder, TIERS[4])), move |e| {
            assert_eq!(e, encoder);
            count.fetch_add(1, Relaxed);
            true
        });
        let until = Instant::now() + Duration::from_secs(10);
        let opened = |old: Option<&Arc<Output>>| loop {
            let now = s.output.lock().unwrap().clone();
            if let Some(o) = now.filter(|o| old.is_none_or(|old| !Arc::ptr_eq(old, o))) {
                return o;
            }
            assert!(Instant::now() < until, "never opened: {:?}", s.status().message);
            std::thread::sleep(Duration::from_millis(10));
        };
        let first = opened(None);
        let error = gst::message::Error::builder(gst::LibraryError::Failed, "broken").src(&first.enc).build();
        first.pipeline.post_message(error).unwrap();
        let second = opened(Some(&first));
        assert_eq!(told.load(Relaxed), 1);
        // a full disk is not the encoder's fault
        let error = gst::message::Error::builder(gst::ResourceError::NoSpaceLeft, "full").src(&second.sink).build();
        second.pipeline.post_message(error).unwrap();
        while s.on() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!((s.status().message.as_str(), told.load(Relaxed)), (NO_FILE, 1));
        drop((first, second));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
