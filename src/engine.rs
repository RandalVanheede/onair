//! Keeps the wanted sources running, mixes picture and sound, and feeds the stream and the preview.
use crate::alerts::Alert;
use crate::encoder::{self, Encoder, TALL, TIERS, Tier};
use crate::mix::{self, Layer};
use crate::overlay::{Overlay, Screen, World};
use crate::settings::{Emote, INPUTS, Item, LINES, Mode, Scene, Settings, Source, Store};
use crate::sound::{Shaper, Steady, loudness};
use crate::sources::{self, Context, Spec};
use crate::stream::{AUDIO_CAPS, Stream, Target};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use resvg::tiny_skia::Pixmap;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Picture,
    Camera,
    Mic,
    Sound,
    Computer,
    /// one more microphone, from the mixer page
    Line(usize),
    /// one more camera or window in a scene
    Extra(usize),
}

/// How many more of those can run at the same time: enough for the scene on air plus the next one.
const EXTRA: usize = 12;
const ROLES: [Role; 5] = [Role::Picture, Role::Camera, Role::Mic, Role::Sound, Role::Computer];

#[derive(Default)]
struct Slot {
    /// the newest picture, when it came, and from what
    frame: Mutex<Option<(gst::Buffer, Instant, Arc<Spec>)>>,
}

/// One thing to put on the frame, in pixels.
enum Part {
    Video { pic: gst::Buffer, from: (usize, usize), size: (usize, usize), at: (usize, usize), crop: Option<Crop> },
    Drawn { layer: Arc<Layer>, at: (usize, usize) },
}

/// How a video fills a box of another shape: `part` is what `mix::cover` keeps.
struct Crop {
    part: f32,
    blur: bool,
}

/// What lies over the video.
#[derive(Default)]
struct Drawn {
    /// the picture it was made for
    size: (usize, usize),
    now: Backdrop,
    /// during a transition: what is still there from this row down
    leaving: Option<(Backdrop, usize)>,
    layers: Vec<Layer>,
}

/// What lies under the overlay, in place of or around the video.
#[derive(Default)]
struct Backdrop {
    /// a whole frame
    still: Option<Arc<Vec<u8>>>,
    /// a hole in that for the video: x, y, width, height
    window: Option<(usize, usize, usize, usize)>,
}

enum Frame {
    /// the picture of a source as it is, which costs nothing
    Shared(gst::Buffer),
    Own(Vec<u8>),
}

impl Slot {
    fn fresh(&self) -> Option<gst::Buffer> {
        self.frame.lock().unwrap().as_ref().map(|f| f.0.clone())
    }

    /// With its size, for a slot that only cameras use.
    fn camera(&self) -> Option<(gst::Buffer, (usize, usize))> {
        self.frame.lock().unwrap().as_ref().map(|f| (f.0.clone(), size_of(&f.2)))
    }

    /// Only if it comes from this: a slot may still hold a picture of what it showed before.
    fn fresh_of(&self, spec: &Spec) -> Option<gst::Buffer> {
        self.frame.lock().unwrap().as_ref().filter(|f| *f.2 == *spec).map(|f| f.0.clone())
    }
}

/// Loudness 0..100 (-60 dB to full scale) and when it was last above silence.
struct Meter {
    level: AtomicU32,
    heard: Mutex<Instant>,
}

impl Meter {
    fn new() -> Self {
        Self { level: AtomicU32::new(0), heard: Mutex::new(Instant::now()) }
    }

    fn feed(&self, raw: &[u8]) {
        let (sum, n) = raw
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .fold((0f32, 0u32), |(s, n), v| (s + v * v, n + 1));
        let level = loudness((sum / n.max(1) as f32).sqrt());
        self.level.store(level.to_bits(), Relaxed);
        if level > 5.0 {
            *self.heard.lock().unwrap() = Instant::now();
        }
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.level.load(Relaxed))
    }

    fn quiet_for(&self) -> u64 {
        self.heard.lock().unwrap().elapsed().as_secs()
    }
}

/// One input on its own, in a mixer of its own that fills the gaps with silence. Dropping it stops it.
struct Track {
    input: &'static str,
    pipeline: gst::Pipeline,
    src: app::AppSrc,
}

impl Drop for Track {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn size_of(spec: &Spec) -> (usize, usize) {
    match spec {
        Spec::Camera { w, h, .. } => (*w, *h),
        Spec::Screen { tier, .. } => (tier.w, tier.h),
        _ => (0, 0),
    }
}

/// One picture with its own size, stream and recording: the wide one everybody has, or the vertical one.
pub struct View {
    tall: bool,
    tiers: &'static [Tier],
    /// index in `tiers`
    tier: AtomicUsize,
    pub stream: Arc<Stream>,
    pub record: Arc<Stream>,
    /// nothing while nobody is looking
    drawn: Mutex<Option<Arc<Drawn>>>,
    preview: tokio::sync::watch::Sender<(u64, Arc<Vec<u8>>)>,
    /// when the window last asked for a preview picture
    looked: Mutex<Option<Instant>>,
}

impl View {
    fn new(tall: bool) -> Self {
        Self {
            tall,
            tiers: if tall { &TALL } else { &TIERS },
            tier: AtomicUsize::new(if tall { 0 } else { 2 }),
            stream: Arc::new(Stream::new()),
            record: Arc::new(Stream::new()),
            drawn: Mutex::default(),
            preview: tokio::sync::watch::channel(Default::default()).0,
            looked: Mutex::default(),
        }
    }

    pub fn tier(&self) -> Tier {
        self.tiers[self.tier.load(Relaxed)]
    }

    /// Live or recording.
    pub fn sending(&self) -> bool {
        self.stream.on() || self.record.on()
    }

    fn looking(&self) -> bool {
        self.looked.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }

    /// Somebody is looking: the stream, a recording, or the preview.
    fn busy(&self) -> bool {
        self.sending() || self.looking()
    }

    /// Numbered preview pictures. They are only made while someone keeps asking.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<(u64, Arc<Vec<u8>>)> {
        *self.looked.lock().unwrap() = Some(Instant::now());
        self.preview.subscribe()
    }

    /// One step down in quality, if there is one.
    fn lower(&self) -> bool {
        let i = self.tier.load(Relaxed) + 1;
        let Some(t) = self.tiers.get(i) else { return false };
        println!("this computer can't keep up: {}x{} at {} now", t.w, t.h, t.fps);
        self.tier.store(i, Relaxed);
        self.stream.restart();
        self.record.restart();
        true
    }
}

pub struct Engine {
    pub store: Arc<Store>,
    pub overlay: Overlay,
    pub wide: View,
    /// costs nothing until `Settings::vertical` is on
    pub tall: View,
    epoch: Instant,
    audio: gst::Pipeline,
    inputs: HashMap<&'static str, app::AppSrc>,
    heard: HashMap<Role, Meter>,
    main: Slot,
    cam: Slot,
    extra: [Slot; EXTRA],
    /// what each extra slot is for
    placed: Mutex<[Option<(Source, Spec)>; EXTRA]>,
    /// one at a time, so an older look at the settings never undoes a newer one
    placing: Mutex<()>,
    extras_started: std::sync::Once,
    lines_started: std::sync::Once,
    /// the separate tracks; they belong to the recording and end with it
    tracks: Mutex<Weak<Vec<Track>>>,
    /// one start at a time, so a recording always gets its own tracks
    pub starting: Mutex<()>,
    /// the scene viewers see, and since when another one is getting ready
    on_air: Mutex<(String, Option<(String, Instant)>)>,
    /// pictures and texts of the scenes by item: what was drawn, and the result
    prints: Mutex<HashMap<String, (String, Option<Arc<Layer>>)>>,
    tall_started: std::sync::Once,
    /// when a quality last went down, of either picture
    lowered: Mutex<Instant>,
    encoder: Mutex<Option<Encoder>>,
    /// passed the test at the start, then failed on a real stream or recording
    broken: Mutex<Vec<Encoder>>,
    pub measured: AtomicBool,
    pub muted: AtomicBool,
    black_since: Mutex<Option<Instant>>,
    hears_itself: Arc<AtomicBool>,
    status: Mutex<HashMap<Role, (bool, String)>>,
    sounds: Mutex<HashMap<PathBuf, Arc<Vec<f32>>>>,
    playing: AtomicU64,
    again: AtomicU64,
    closing: AtomicBool,
    /// how many sources are running
    open: AtomicUsize,
    rt: tokio::runtime::Handle,
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Picture => "The picture",
        Role::Camera => "The camera",
        Role::Mic => "The microphone",
        Role::Sound => "The capture card's sound",
        Role::Computer => "The computer's sound",
        Role::Line(_) => "An extra microphone",
        Role::Extra(_) => "A camera or window in your scene",
    }
}

#[derive(Serialize)]
pub struct Health {
    role: Role,
    ok: bool,
    message: String,
}

impl Engine {
    pub fn start(store: Arc<Store>, rt: tokio::runtime::Handle) -> Result<Arc<Self>, String> {
        let audio: gst::Pipeline = gst::parse::launch(&mixer_text(&INPUTS))
            .map_err(|e| format!("The sound part of the app is missing: {e}"))?
            .downcast()
            .map_err(|_| "not a pipeline")?;
        audio.use_clock(Some(&gst::SystemClock::obtain()));
        let inputs: HashMap<_, _> = INPUTS
            .into_iter()
            .map(|n| (n, audio.by_name(n).and_then(|e| e.downcast::<app::AppSrc>().ok()).expect("named above")))
            .collect();
        let engine = Arc::new(Self {
            overlay: Overlay::new(store.clone()),
            store,
            wide: View::new(false),
            tall: View::new(true),
            epoch: Instant::now(),
            inputs,
            heard: ROLES.into_iter().chain((0..LINES.len()).map(Role::Line)).map(|r| (r, Meter::new())).collect(),
            main: Slot::default(),
            cam: Slot::default(),
            extra: Default::default(),
            placed: Mutex::default(),
            placing: Mutex::default(),
            extras_started: std::sync::Once::new(),
            lines_started: std::sync::Once::new(),
            tracks: Mutex::default(),
            starting: Mutex::default(),
            on_air: Mutex::default(),
            prints: Mutex::default(),
            tall_started: std::sync::Once::new(),
            lowered: Mutex::new(Instant::now()),
            encoder: Mutex::new(None),
            broken: Mutex::default(),
            measured: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            black_since: Mutex::new(None),
            // assumed until the computer's sound proves it leaves us out, so nothing leaks while it opens
            hears_itself: Arc::new(AtomicBool::new(true)),
            status: Mutex::new(HashMap::new()),
            sounds: Mutex::new(HashMap::new()),
            playing: AtomicU64::new(0),
            again: AtomicU64::new(0),
            closing: AtomicBool::new(false),
            open: AtomicUsize::new(0),
            rt,
            audio,
        });
        let out: app::AppSink = engine.audio.by_name("out").and_then(|e| e.downcast().ok()).expect("named above");
        let outs = [&engine.wide, &engine.tall].map(|v| [v.stream.clone(), v.record.clone()]).concat();
        out.set_callbacks(
            app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    if let Some(b) = s.pull_sample().map_err(|_| gst::FlowError::Eos)?.buffer_owned() {
                        if let Some(at) = b.pts() {
                            for o in &outs {
                                o.audio(0, b.clone(), at);
                            }
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        engine.audio.set_state(gst::State::Playing).map_err(|_| "The sound mixer could not start.")?;
        engine.volumes();

        let spawn = |name: &str, f: fn(&Arc<Engine>)| {
            let e = engine.clone();
            std::thread::Builder::new().name(name.into()).spawn(move || f(&e)).map_err(|e| e.to_string())
        };
        // Measured first, so sources open once in the right size
        spawn("quality", |e| {
            e.measure();
        })?;
        spawn("video", |e| e.video_loop(&e.wide))?;
        spawn("overlay", |e| e.overlay_loop())?;
        for role in ROLES {
            let e = engine.clone();
            std::thread::spawn(move || e.keep(role));
        }
        engine.start_extras();
        Ok(engine)
    }

    pub fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// The quality of the wide picture, which is also what sources record in.
    pub fn tier(&self) -> Tier {
        self.wide.tier()
    }

    fn views(&self) -> [&View; 2] {
        [&self.wide, &self.tall]
    }

    /// Any stream or recording.
    pub fn sending(&self) -> bool {
        self.views().iter().any(|v| v.sending())
    }

    pub fn level(&self, role: Role) -> f32 {
        self.heard[&role].get()
    }

    /// How loud viewers hear you, which is what the avatar talks along with.
    fn voice(&self, s: &Settings) -> f32 {
        if self.muted.load(Relaxed) || s.mic_volume == 0.0 || s.strip("mic").is_some_and(|m| m.mute) { 0.0 } else { self.level(Role::Mic) }
    }

    /// Threads for scenes and extra microphones exist only once somebody uses those. Call after anything that could switch them on.
    pub fn start_extras(self: &Arc<Self>) {
        let s = self.store.get();
        if s.mixing {
            self.lines_started.call_once(|| {
                for i in 0..LINES.len() {
                    let e = self.clone();
                    std::thread::spawn(move || e.keep(Role::Line(i)));
                }
            });
        }
        if s.vertical.on {
            self.tall_started.call_once(|| {
                let e = self.clone();
                std::thread::spawn(move || e.video_loop(&e.tall));
            });
        }
        if s.advanced || s.vertical.on {
            self.extras_started.call_once(|| {
                for i in 0..EXTRA {
                    let e = self.clone();
                    std::thread::spawn(move || e.keep(Role::Extra(i)));
                }
            });
        }
    }

    /// The main picture, whether or not a scene shows it.
    fn main_spec(&self, s: &Settings) -> Option<Spec> {
        let tier = self.tier();
        let full = |name: &str| (!name.is_empty()).then(|| Spec::Camera { name: name.into(), w: tier.w, h: tier.h, fps: tier.fps });
        match s.mode? {
            Mode::Game if s.screen.is_empty() => None,
            Mode::Game => Some(Spec::Screen { pick: s.screen.clone(), restore: String::new(), tier }),
            Mode::Phone => Some(Spec::Phone { quiet: s.quiet_phone, hear: s.hear_game, tier }),
            Mode::Console => full(&s.card),
            Mode::Me => full(&s.camera),
        }
    }

    /// Everything visible in the vertical picture, the scene on air and the one that comes next. Other scenes cost nothing.
    fn needed(&self, s: &Settings) -> Vec<Item> {
        self.in_scenes(s).into_iter().cloned().chain(s.tall_items()).collect()
    }

    fn in_scenes<'a>(&self, s: &'a Settings) -> Vec<&'a Item> {
        if !s.advanced {
            return vec![];
        }
        let busy = self.wide.busy();
        let mut air = self.on_air.lock().unwrap();
        if !busy {
            *air = (s.scene.clone(), None); // nobody sees the switch, so there is nothing to wait for
        }
        s.scenes.iter().filter(|c| c.id == s.scene || c.id == air.0).flat_map(|c| &c.items).filter(|i| !i.hidden).collect()
    }

    /// A camera opens only once, so the same thing as the main picture is the main picture.
    fn is_main(source: &Source, main: Option<&Spec>) -> bool {
        match (source, main) {
            (Source::Main, _) => true,
            (Source::Camera { name }, Some(Spec::Camera { name: n, .. })) => name == n,
            (Source::Screen { pick }, Some(Spec::Screen { pick: p, .. })) => pick == p,
            _ => false,
        }
    }

    fn extra_spec(&self, source: &Source, s: &Settings) -> Option<Spec> {
        let tier = self.tier();
        // One size for all scenes, so switching and small changes don't open it again
        // The vertical picture usually wants all of it, and trying out layouts must not make it blink for viewers either
        let bordered = |c: &Scene| c.screen == Screen::Border && c.items.iter().find(|i| !i.hidden && i.source.is_video()).is_some_and(|i| i.source == *source);
        let least = if s.tall_items().iter().any(|i| i.source == *source) || s.scenes.iter().any(bordered) { 1.0 } else { 0.0 };
        let widest = s.scenes.iter().flat_map(|c| &c.items).filter(|i| i.source == *source).map(|i| i.w).fold(least, f32::max);
        let (w, h) = if widest > 0.5 { (tier.w, tier.h) } else { camera_size(tier, if widest > 0.25 { 50.0 } else { 25.0 }) };
        match source {
            Source::Camera { name } => Some(Spec::Camera { name: name.clone(), w, h, fps: tier.fps.min(30) }),
            Source::Screen { pick } => Some(Spec::Screen { pick: pick.clone(), restore: String::new(), tier: Tier { w, h, ..tier } }),
            _ => None,
        }
    }

    /// The camera of simple mode, which has a slot of its own.
    fn is_corner(source: &Source, s: &Settings) -> bool {
        !s.advanced && matches!(source, Source::Camera { name } if *name == s.camera)
    }

    /// Gives every extra source a slot, and keeps it there while it is needed. True when all of them fit.
    fn place(&self) -> bool {
        let _one = self.placing.lock().unwrap();
        let s = &*self.store.get();
        let mut placed = self.placed.lock().unwrap().clone();
        let mut want: Vec<(Source, Spec)> = vec![];
        if s.mode.is_some() && !self.closing.load(Relaxed) {
            let main = self.main_spec(s);
            let mut scenes = self.in_scenes(s);
            // what already runs goes first, and the vertical picture gets what the scenes leave
            scenes.sort_by_key(|i| !placed.iter().flatten().any(|p| p.0 == i.source));
            for i in scenes.into_iter().cloned().chain(s.tall_items()) {
                if !Self::is_main(&i.source, main.as_ref()) && !Self::is_corner(&i.source, s) && !want.iter().any(|w| w.0 == i.source) {
                    want.extend(self.extra_spec(&i.source, s).map(|spec| (i.source.clone(), spec)));
                }
            }
        }
        let fit = want.len() <= EXTRA;
        want.truncate(EXTRA);
        for slot in placed.iter_mut() {
            let same = slot.as_ref().and_then(|(source, _)| want.iter().position(|w| w.0 == *source));
            *slot = same.map(|i| want.swap_remove(i));
        }
        for slot in placed.iter_mut().filter(|p| p.is_none()) {
            *slot = want.pop();
        }
        *self.placed.lock().unwrap() = placed;
        fit
    }

    /// The newest picture of a source in a scene and its size, and the role that records it.
    fn picture_of(&self, source: &Source, s: &Settings, main: Option<&Spec>) -> (Option<Role>, Option<(gst::Buffer, (usize, usize))>) {
        let tier = self.tier();
        let (role, pic, size) = if Self::is_main(source, main) {
            (main.map(|_| Role::Picture), self.main.fresh(), (tier.w, tier.h))
        } else if Self::is_corner(source, s) {
            let (pic, size) = self.cam.camera().unzip();
            (Some(Role::Camera), pic, size.unwrap_or_default())
        } else {
            let placed = self.placed.lock().unwrap();
            let Some(i) = placed.iter().position(|p| p.as_ref().is_some_and(|p| p.0 == *source)) else { return (None, None) };
            let Some((_, spec)) = &placed[i] else { return (None, None) };
            (Some(Role::Extra(i)), self.extra[i].fresh_of(spec), size_of(spec))
        };
        (role, pic.filter(|b| b.size() == mix::frame_len(size.0, size.1)).map(|b| (b, size)))
    }

    /// The scene to show now. A new one waits, for at most 10 seconds, until everything in it has a picture.
    fn scene<'a>(&self, s: &'a Settings, main: Option<&Spec>) -> Option<&'a Scene> {
        let next = s.scenes.iter().find(|c| c.id == s.scene)?;
        let mut air = self.on_air.lock().unwrap();
        if air.0 != next.id {
            let since = match &air.1 {
                Some((id, since)) if *id == next.id => *since,
                _ => {
                    air.1 = Some((next.id.clone(), Instant::now()));
                    Instant::now()
                }
            };
            let waited = since.elapsed();
            let ready = |i: &Item| {
                if !i.source.is_video() {
                    return self.prints.lock().unwrap().contains_key(&i.id);
                }
                let (role, pic) = self.picture_of(&i.source, s, main);
                let broken = role.is_none_or(|r| self.status.lock().unwrap().get(&r).is_some_and(|(ok, _)| !ok));
                pic.is_some() || (broken && waited > Duration::from_secs(1)) // until then it may be about something older
            };
            let old = s.scenes.iter().find(|c| c.id == air.0);
            if old.is_some() && waited < Duration::from_secs(10) && !next.items.iter().filter(|i| !i.hidden).all(ready) {
                return old;
            }
            *air = (next.id.clone(), None);
        }
        air.1 = None; // back before the other one was ready: its wait starts over next time
        Some(next)
    }

    /// Draws the pictures and texts of the scenes, once for each change.
    fn print_items(&self, s: &Settings) {
        let (wide, tall) = (self.wide.tier(), self.tall.tier());
        let items = self.in_scenes(s).into_iter().cloned().map(|i| (i, wide)).chain(s.tall_items().into_iter().map(|i| (i, tall)));
        for (i, tier) in items.filter(|(i, _)| !i.source.is_video()) {
            let (_, (w, h)) = item_box(tier, &i);
            let what = format!("{:?} {w}x{h}", i.source);
            if self.prints.lock().unwrap().get(&i.id).is_none_or(|p| p.0 != what) {
                let layer = self.overlay.print(&i.source, w as u32, h as u32).map(|mut m| Arc::new(mix::take_layer(&mut m, (0, 0, w as u32, h as u32))));
                self.prints.lock().unwrap().insert(i.id.clone(), (what, layer));
            }
        }
        self.prints.lock().unwrap().retain(|id, _| s.scenes.iter().flat_map(|c| &c.items).chain(&s.vertical.items).any(|i| i.id == *id));
    }

    /// What lies under the overlay, bottom first.
    fn parts(&self, view: &View) -> Vec<Part> {
        let (s, tier) = (self.store.get(), view.tier());
        let main = self.main_spec(&s);
        if view.tall {
            return s.tall_items().iter().filter_map(|i| self.part(i, &s, main.as_ref(), tier)).collect();
        }
        if !s.advanced {
            let full = (tier.w, tier.h);
            let main = self.main.fresh().filter(|b| b.size() == mix::frame_len(tier.w, tier.h));
            let cam = self.cam.camera().filter(|_| s.camera_on).map(|(pic, from)| {
                let size = camera_size(tier, s.camera_size);
                let edge = (tier.w / 60) & !1;
                let x = if s.camera_corner.ends_with("left") { edge } else { (tier.w - size.0 - edge) & !1 };
                let y = if s.camera_corner.starts_with("top") { edge } else { (tier.h - size.1 - edge) & !1 };
                Part::Video { pic, from, size, at: (x, y), crop: None }
            });
            return main.map(|pic| Part::Video { pic, from: full, size: full, at: (0, 0), crop: None }).into_iter().chain(cam).collect();
        }
        self.place();
        let Some(scene) = self.scene(&s, main.as_ref()) else { return vec![] };
        scene.items.iter().filter(|i| !i.hidden).filter_map(|i| self.part(i, &s, main.as_ref(), tier)).collect()
    }

    /// What goes on the border: the lowest video in its window, the rest where it always is.
    fn border_parts(&self, view: &View, (x, y, w, h): (usize, usize, usize, usize)) -> Vec<Part> {
        let mut parts = self.parts(view);
        let sharp = |p: &Part| matches!(p, Part::Video { crop, .. } if !crop.as_ref().is_some_and(|c| c.blur));
        let s = self.store.get();
        let main = self.main_spec(&s);
        let first = |items: &[Item]| items.iter().find(|i| !i.hidden && !i.blur && i.source.is_video()).map(|i| i.source.clone());
        let game = match () {
            _ if view.tall => first(&s.tall_items()),
            _ if s.advanced => self.scene(&s, main.as_ref()).and_then(|c| first(&c.items)),
            _ => Some(Source::Main),
        };
        if game.is_none_or(|g| self.picture_of(&g, &s, main.as_ref()).1.is_none()) {
            // still starting: the window stays empty, or the camera would jump into it
            parts.retain(|p| sharp(p) && !view.tall);
            return parts;
        }
        let Some(main) = parts.iter().position(sharp) else { return vec![] };
        let into = |p: &mut Part, (x, y, w, h): (usize, usize, usize, usize)| {
            if let Part::Video { size, at, crop, .. } = p {
                (*size, *at) = ((w, h), (x, y));
                crop.get_or_insert(Crop { part: 0.5, blur: false });
            }
        };
        parts.drain(..main); // lay under the game: would cover the artwork now
        into(&mut parts[0], (x, y, w, h));
        if view.tall {
            // the layout of the vertical picture would cover the artwork: only its next video stays, under the window
            parts.retain(sharp);
            parts.truncate(2);
            let (tier, gap) = (view.tier(), 2 * x.min(y / 4));
            let high = view.tier().h.saturating_sub(y + h + gap + gap / 2).min(tier.w * 9 / 16 * 9 / 10) & !1;
            let wide = (high * 16 / 9).min(tier.w) & !1;
            match parts.get_mut(1) {
                Some(p) if high >= tier.h / 10 => into(p, ((tier.w - wide) / 2 & !1, (y + h + gap) & !1, wide, high)),
                _ => parts.truncate(1),
            }
        }
        parts
    }

    /// One item as it is now, or nothing while it has no picture.
    fn part(&self, i: &Item, s: &Settings, main: Option<&Spec>, tier: Tier) -> Option<Part> {
        let (at, size) = item_box(tier, i);
        if i.source.is_video() {
            let (pic, from) = self.picture_of(&i.source, s, main).1?;
            let crop = is_tall(tier).then_some(Crop { part: i.part, blur: i.blur });
            return Some(Part::Video { pic, from, size, at, crop });
        }
        let layer = self.prints.lock().unwrap().get(&i.id)?.1.clone()?;
        Some(Part::Drawn { layer, at })
    }

    /// What each role should be recording right now.
    fn wanted(&self, role: Role, s: &Settings) -> Option<Spec> {
        let mode = s.mode.filter(|_| !self.closing.load(Relaxed))?;
        let tier = self.tier();
        match role {
            Role::Picture => {
                let main = self.main_spec(s);
                // a phone's picture brings its sound, which goes on in every scene
                main.filter(|m| !s.advanced || mode == Mode::Phone || self.needed(s).iter().any(|i| Self::is_main(&i.source, Some(m))))
            }
            Role::Extra(i) => {
                self.place();
                self.placed.lock().unwrap()[i].as_ref().map(|p| p.1.clone())
            }
            Role::Camera => {
                if s.advanced || !s.camera_on || s.camera.is_empty() || mode == Mode::Me || (mode == Mode::Console && s.camera == s.card) {
                    return None;
                }
                let (w, h) = if s.vertical.on { (tier.w, tier.h) } else { camera_size(tier, s.camera_size) };
                Some(Spec::Camera { name: s.camera.clone(), w, h, fps: tier.fps.min(30) })
            }
            Role::Mic => Some(Spec::Mic { name: s.mic.clone(), clean: s.clean_mic, hear: s.hear_mic && !self.monitor_leaks(s) }),
            Role::Line(i) => s
                .strip(LINES[i])
                .filter(|l| !l.name.is_empty())
                .map(|l| Spec::Mic { name: l.name.clone(), clean: l.clean, hear: false }),
            Role::Sound => (mode == Mode::Console && !s.card.is_empty())
                .then(|| Spec::CardSound { card: s.card.clone(), mic: s.mic.clone(), hear: s.hear_game }),
            Role::Computer => (mode == Mode::Game || s.computer_on).then_some(Spec::Computer),
        }
    }

    /// Whatever we play out loud would be recorded again as computer sound, past the mute button.
    fn monitor_leaks(&self, s: &Settings) -> bool {
        self.wanted(Role::Computer, s).is_some() && self.hears_itself.load(Relaxed)
    }

    /// Ends the stream and lets go of every source, so e.g. the phone's "do not disturb" is switched back.
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub fn shut_down(&self) {
        for v in self.views() {
            v.stream.stop();
            v.record.stop();
        }
        self.closing.store(true, Relaxed);
        let begun = Instant::now();
        // a recording gets more time, to finish its file on a slow disk
        while (self.open.load(Relaxed) > 0 && begun.elapsed().as_secs() < 3)
            || (self.views().iter().any(|v| v.record.open.load(Relaxed) > 0) && begun.elapsed().as_secs() < 10)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Opens the source again, e.g. to pick another window.
    pub fn retry(&self) {
        self.again.fetch_add(1, Relaxed);
    }

    fn again_for(&self, role: Role) -> u64 {
        if role == Role::Picture { self.again.load(Relaxed) } else { 0 }
    }

    /// One thread per role: starts what is wanted, and starts it again whenever it breaks.
    fn keep(self: &Arc<Self>, role: Role) {
        while !self.measured.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let mut current: Option<(Spec, u64)> = None;
        let mut running: Option<sources::Running> = None;
        let mut next_try = Instant::now();
        let mut since = Instant::now();
        let mut counted = false;
        loop {
            let again = self.again_for(role);
            let want = self.wanted(role, &self.store.get()).map(|s| (s, again));
            if want != current {
                running = None;
                self.clear(role);
                current = want.clone();
                next_try = Instant::now();
                self.say(role, true, "");
            }
            if let Some(r) = &running {
                // what plays out loud here reaches viewers through the computer's sound, past the mixer
                if let Some(ear) = r.pipeline.by_name("ear").filter(|_| role != Role::Mic) {
                    let s = self.store.get();
                    let muted = s.game_volume == 0.0 || s.strip("sound").is_some_and(|m| m.mute);
                    ear.set_property("mute", muted && self.monitor_leaks(&s));
                }
                let ended = r.pipeline.bus().and_then(|b| b.pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos]));
                let mut why = ended.map(|m| match m.view() {
                    gst::MessageView::Error(e) => e.error().to_string(),
                    _ => "it ended".into(),
                });
                // a still picture may send nothing for a while, but it has to send a first one
                let silent = since.elapsed().as_secs() > 8 && self.stale(role) && (!r.may_idle || self.blank(role));
                if why.is_none() && silent {
                    why = Some("no picture arrived".into());
                }
                if let Some(why) = why {
                    eprintln!("{role:?}: {why}");
                    running = None;
                    self.clear(role);
                    self.say(role, false, &format!("{} stopped, trying again… ({why})", role_name(role)));
                    next_try = Instant::now() + Duration::from_secs(1);
                }
            } else if let Some((spec, _)) = &want {
                if Instant::now() >= next_try {
                    match self.open_source(role, spec, want.clone()) {
                        Ok(r) => {
                            running = Some(r);
                            since = Instant::now();
                            self.say(role, true, "");
                            self.volumes();
                        }
                        Err(e) => {
                            self.say(role, false, &e);
                            // A refused screen-sharing question must not pop up again by itself
                            let wait = if matches!(spec, Spec::Screen { pick, .. } if pick.starts_with("portal")) { 86_400 } else { 3 };
                            next_try = Instant::now() + Duration::from_secs(wait);
                        }
                    }
                }
            }
            if running.is_some() != counted {
                counted = running.is_some();
                if counted { self.open.fetch_add(1, Relaxed) } else { self.open.fetch_sub(1, Relaxed) };
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn open_source(self: &Arc<Self>, role: Role, spec: &Spec, want: Option<(Spec, u64)>) -> Result<sources::Running, String> {
        let from = Arc::new(spec.clone());
        // windows in a scene each have their own permission
        let mut extra = None;
        let spec = match spec {
            // Not part of the comparison above: remembering the choice must not restart the capture
            Spec::Screen { pick, tier, .. } => {
                let s = self.store.get();
                extra = pick.starts_with("portal:").then(|| pick.clone());
                let restore = extra.as_ref().map_or(Some(&s.portal_token), |p| s.portal_tokens.get(p)).cloned().unwrap_or_default();
                Spec::Screen { pick: pick.clone(), restore, tier: *tier }
            }
            other => other.clone(),
        };
        let (e, store) = (self.clone(), self.store.clone());
        let ctx = Context {
            dir: self.store.dir.clone(),
            rt: self.rt.clone(),
            remember: Box::new(move |token| {
                let _ = store.change(|s| match &extra {
                    Some(pick) => drop(s.portal_tokens.insert(pick.clone(), token)),
                    None => s.portal_token = token,
                });
            }),
            cancelled: Box::new(move || e.wanted(role, &e.store.get()).map(|s| (s, e.again_for(role))) != want),
            hears_itself: self.hears_itself.clone(),
        };
        let video = {
            let e = self.clone();
            Box::new(move |b: gst::Buffer| {
                if let Some(slot) = e.slot(role) {
                    *slot.frame.lock().unwrap() = Some((b, Instant::now(), from.clone()));
                }
            })
        };
        // A phone brings its own sound, which belongs to the "sound" input
        let (input, meter) = match role {
            Role::Mic => ("mic", Role::Mic),
            Role::Computer => ("computer", Role::Computer),
            Role::Line(i) => (LINES[i], role),
            _ => ("sound", Role::Sound),
        };
        let sound = {
            let (e, shaper) = (self.clone(), Mutex::new((Shaper::default(), Steady::default())));
            Box::new(move |b: gst::Buffer| {
                if let Ok(map) = b.map_readable() {
                    e.heard[&meter].feed(&map);
                }
                let mut b = b;
                let m = b.make_mut();
                m.set_dts(None);
                let (shaper, steady) = &mut *shaper.lock().unwrap();
                let len = m.size() as u64 / 8 * 1_000_000_000 / 48_000;
                let Some(now) = e.audio.current_running_time() else { return };
                let (at, jump) = steady.stamp(now.nseconds(), len);
                m.set_pts(gst::ClockTime::from_nseconds(at));
                // without this mark a mixer keeps to its own idea of the time for a second
                if jump { m.set_flags(gst::BufferFlags::DISCONT) } else { m.unset_flags(gst::BufferFlags::DISCONT) }
                let s = e.store.get();
                let (gate, even) = s.strip(input).map_or((0.0, false), |s| (s.gate, s.even));
                shape(shaper, m, gate, even);
                e.hear(input, b);
            })
        };
        sources::start(&spec, &|text| self.say(role, true, text), &ctx, video, sound)
    }

    /// Sound for the mixer, and for its own track if there is one.
    fn hear(&self, input: &'static str, b: gst::Buffer) {
        let tracks = self.tracks.lock().unwrap().upgrade();
        for t in tracks.iter().flat_map(|t| t.iter()).filter(|t| t.input == input) {
            let mut b = b.copy();
            // a time in the big mixer, which started earlier. Until this one runs its own start is zero: too early to use
            let (Some(at), Some(zero), Some(ours)) = (b.pts(), self.audio.base_time(), t.pipeline.base_time().filter(|t| !t.is_zero())) else { continue };
            let Some(at) = (at + zero).checked_sub(ours) else { continue };
            b.make_mut().set_pts(at);
            let _ = t.src.push_buffer(b);
        }
        let _ = self.inputs[input].push_buffer(b);
    }

    /// Starts one track for each input in use, and tells their names.
    fn split(&self, s: &Settings) -> Result<(Arc<Vec<Track>>, Vec<String>), String> {
        let used = |i: &&str| match *i {
            "sound" => s.mode == Some(Mode::Phone) || self.wanted(Role::Sound, s).is_some(),
            "computer" => self.wanted(Role::Computer, s).is_some(),
            "alerts" => s.alerts.on,
            line => LINES.iter().position(|l| *l == line).is_none_or(|n| self.wanted(Role::Line(n), s).is_some()),
        };
        // a recording that is still finishing its file keeps its tracks alive; they must not play into this one
        let old = self.tracks.lock().unwrap().upgrade();
        for t in old.iter().flat_map(|t| t.iter()) {
            let _ = t.pipeline.set_state(gst::State::Null);
        }
        let (mut tracks, mut titles) = (vec![], vec![]);
        for input in INPUTS.into_iter().filter(used) {
            let bad = |e: String| format!("The separate tracks could not start: {e}");
            let pipeline: gst::Pipeline = gst::parse::launch(&mixer_text(&[input])).map_err(|e| bad(e.to_string()))?.downcast().expect("a pipeline");
            pipeline.use_clock(Some(&gst::SystemClock::obtain()));
            let src: app::AppSrc = pipeline.by_name(input).and_then(|e| e.downcast().ok()).expect("named above");
            let out: app::AppSink = pipeline.by_name("out").and_then(|e| e.downcast().ok()).expect("named above");
            let (record, zero, n) = (self.wide.record.clone(), self.audio.base_time().unwrap_or_default(), tracks.len() + 1);
            out.set_callbacks(
                app::AppSinkCallbacks::builder()
                    .new_sample(move |s| {
                        let b = s.pull_sample().map_err(|_| gst::FlowError::Eos)?.buffer_owned();
                        if let Some((b, at)) = b.and_then(|b| b.pts().map(|at| (b, at))) {
                            // the recording counts from when the big mixer started
                            if let Some(at) = (at + s.base_time().unwrap_or_default()).checked_sub(zero) {
                                record.audio(n, b, at);
                            }
                        }
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
            titles.push(match input {
                "mic" => "Microphone".into(),
                "sound" => "Game".into(),
                "computer" => "Computer".into(),
                "effects" => "Emotes".into(),
                "alerts" => "Alerts".into(),
                // no spaces: the muxer writes those with quotes and backslashes
                line => line.replace("line3", "Microphone4").replace("line2", "Microphone3").replace("line1", "Microphone2"),
            });
            tracks.push(Track { input, pipeline, src });
        }
        let tracks = Arc::new(tracks);
        *self.tracks.lock().unwrap() = Arc::downgrade(&tracks);
        self.volumes(); // before the first sound, so nothing muted gets in
        for t in tracks.iter() {
            t.pipeline.set_state(gst::State::Playing).map_err(|_| "The separate tracks could not start.")?;
        }
        Ok((tracks, titles))
    }

    fn slot(&self, role: Role) -> Option<&Slot> {
        match role {
            Role::Picture => Some(&self.main),
            Role::Camera => Some(&self.cam),
            Role::Extra(i) => Some(&self.extra[i]),
            _ => None,
        }
    }

    fn stale(&self, role: Role) -> bool {
        self.slot(role).is_some_and(|s| s.frame.lock().unwrap().as_ref().is_none_or(|f| f.1.elapsed().as_secs() > 5))
    }

    /// Not one picture has arrived since the source opened.
    fn blank(&self, role: Role) -> bool {
        self.slot(role).is_none_or(|s| s.frame.lock().unwrap().is_none())
    }

    fn clear(&self, role: Role) {
        if let Some(slot) = self.slot(role) {
            *slot.frame.lock().unwrap() = None;
        }
        // a phone's picture brings the sound with it
        let sound = if role == Role::Picture { Role::Sound } else { role };
        if let Some(m) = self.heard.get(&sound) {
            m.level.store(0, Relaxed);
        }
        if let Some(m) = self.heard.get(&role) {
            *m.heard.lock().unwrap() = Instant::now();
        }
    }

    fn say(&self, role: Role, ok: bool, text: &str) {
        self.status.lock().unwrap().insert(role, (ok, text.into()));
    }

    /// Applies volumes and mutes. Call after anything that could change them.
    pub fn volumes(&self) {
        let s = self.store.get();
        let screen = self.overlay.screen();
        let hidden = matches!(screen, Screen::Starting | Screen::Brb | Screen::Offline);
        // Sound we play out loud also comes back through the computer's sound; it must not be heard twice
        let echo = self.monitor_leaks(&s);
        let tracks = self.tracks.lock().unwrap().upgrade();
        let set = |name: &str, volume: f64, mute: bool| {
            let mute = mute || s.strip(name).is_some_and(|m| m.mute);
            let own = tracks.iter().flat_map(|t| t.iter()).filter(|t| t.input == name).map(|t| &t.pipeline);
            for pad in own.chain([&self.audio]).filter_map(|p| mixer_pad(p, name)) {
                pad.set_property("volume", volume / 100.0);
                pad.set_property("mute", mute);
            }
        };
        set("mic", s.mic_volume, hidden || self.muted.load(Relaxed));
        set("sound", s.game_volume, hidden || (echo && s.hear_game));
        set("computer", if s.mode == Some(Mode::Game) { s.game_volume } else { s.computer_volume }, hidden);
        for ours in ["effects", "alerts"] {
            set(ours, s.strip(ours).map_or(100.0, |m| m.volume), echo && s.emotes.hear);
        }
        for line in LINES {
            set(line, s.strip(line).map_or(0.0, |m| m.volume), hidden);
        }
    }

    pub fn show(&self, screen: Screen) {
        self.overlay.show_screen(screen, self.now());
        self.volumes();
    }

    fn overlay_loop(self: &Arc<Self>) {
        struct Desk {
            map: Option<Pixmap>,
            /// the last backdrops as video frames, made once
            kept: Vec<(Arc<Pixmap>, usize, Arc<Vec<u8>>)>,
        }
        let mut desks = [const { Desk { map: None, kept: vec![] } }; 2];
        loop {
            let tier = self.tier();
            // Overlays at half the rate look fine and cost half; 15 a second on slow computers
            // but a screen that is pulled down would stutter
            let fps = if tier.h >= 1080 || self.overlay.moving(self.now()) { 30 } else { 15 };
            let start = Instant::now();
            if self.views().iter().any(|v| v.busy()) {
                let s = self.store.get();
                if let Some((alert, hold)) = self.overlay.next_alert(self.now()) {
                    let k = s.alerts.kinds[alert.kind].clone();
                    if !k.sound.is_empty() {
                        let (e, turn) = (self.clone(), self.overlay.alert_turn.load(Relaxed));
                        std::thread::spawn(move || {
                            e.play("alerts", &k.sound, k.volume, hold, || e.overlay.alert_turn.load(Relaxed) == turn)
                        });
                    }
                }
                if s.advanced || s.vertical.on {
                    self.print_items(&s);
                }
            }
            // one moment for both, so everything moves at the same speed
            let now = self.now();
            for (view, desk) in self.views().into_iter().zip(&mut desks) {
                if !view.busy() {
                    *view.drawn.lock().unwrap() = None;
                    continue;
                }
                let (s, tier) = (self.store.get(), view.tier());
                if desk.map.as_ref().is_none_or(|m| m.width() as usize != tier.w) {
                    desk.map = Pixmap::new(tier.w as u32, tier.h as u32);
                }
                let Some(m) = &mut desk.map else { continue };
                let (behind, areas) = self.overlay.draw(m, now, self.voice(&s));
                let old = std::mem::take(&mut desk.kept);
                let mut backdrop = |world: World| Backdrop {
                    still: world.back.map(|p| {
                        let made = old.iter().find(|k| Arc::ptr_eq(&k.0, &p) && k.1 == tier.w).map(|k| k.2.clone());
                        let still = made.unwrap_or_else(|| Arc::new(mix::still(&p, tier.w, tier.h)));
                        desk.kept.push((p, tier.w, still.clone()));
                        still
                    }),
                    window: world.window,
                };
                let (now_, leaving) = (backdrop(behind.now), behind.leaving.map(|(w, row)| (backdrop(w), row)));
                let layers = areas.into_iter().map(|a| mix::take_layer(m, a)).collect();
                *view.drawn.lock().unwrap() = Some(Arc::new(Drawn { size: (tier.w, tier.h), now: now_, leaving, layers }));
            }
            std::thread::sleep(Duration::from_millis(1000 / fps).saturating_sub(start.elapsed()).max(Duration::from_millis(5)));
        }
    }

    fn video_loop(&self, view: &View) {
        let clock = gst::SystemClock::obtain();
        let mut next = Instant::now();
        let mut previewed = Instant::now();
        let mut shrinker: Option<mix::Shrinker> = None;
        let mut last = None;
        let (mut frames, mut late, mut counted) = (0u32, 0u32, Instant::now());
        loop {
            if !view.busy() {
                std::thread::sleep(Duration::from_millis(100));
                next = Instant::now();
                continue;
            }
            let tier = view.tier();
            let on = view.sending();
            let slow = view.tall || tier.h < 1080;
            let step = Duration::from_nanos(1_000_000_000 / if on { tier.fps as u64 } else if slow { 10 } else { 30 });
            next += step;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else if now - next > step {
                late += 1;
                if now - next > Duration::from_secs(1) {
                    eprintln!("the picture stood still for {:.1} s", (now - next).as_secs_f32());
                }
                next = now;
            }
            let at = clock.time().checked_sub(self.audio.base_time().unwrap_or_default());
            let frame = self.mix(view, tier);
            let want = view.looking()
                && previewed.elapsed() >= Duration::from_millis(if slow && on { 250 } else if slow { 90 } else if on { 60 } else { 30 });
            if want {
                previewed = Instant::now();
                // sharper on computers that have time to spare
                let size = (tier.w, tier.h, if view.tall { 360 } else if slow { 640.min(tier.w) } else { 960 });
                if shrinker.as_ref().is_none_or(|s| s.size != size) {
                    let out = view.preview.clone();
                    shrinker = mix::Shrinker::new(size, move |jpeg| out.send_modify(|p| *p = (p.0 + 1, Arc::new(jpeg))));
                    last = None;
                }
                // the very same picture again (a window where nothing moves) costs nothing
                let this = frame.pts().map(|t| (t, frame.peek_memory(0).as_ptr() as usize));
                if this.is_none() || this != last {
                    if let Some(s) = &shrinker {
                        s.push(&frame);
                    }
                }
                last = this;
            }
            if let (true, Some(at)) = (on, at) {
                view.stream.video(frame.clone(), at, tier);
                view.record.video(frame, at, tier);
            }
            frames += 1;
            if counted.elapsed() > Duration::from_secs(5) {
                // Too slow for this quality: go one step down, so it stays smooth
                let choking = view.stream.choking.swap(false, Relaxed) | view.record.choking.swap(false, Relaxed);
                let overloaded = on && (late * 5 > frames || choking);
                let mut lowered = self.lowered.lock().unwrap();
                if overloaded && lowered.elapsed() > Duration::from_secs(20) {
                    // the vertical picture gives way first
                    let _ = (self.tall.sending() && self.tall.lower()) || view.lower();
                    *lowered = Instant::now();
                }
                (frames, late, counted) = (0, 0, Instant::now());
            }
        }
    }

    fn mix(&self, view: &View, tier: Tier) -> gst::Buffer {
        let (w, h) = (tier.w, tier.h);
        let drawn = view.drawn.lock().unwrap().clone();
        if drawn.is_none() && (view.tall || self.overlay.screen() != Screen::None || self.store.get().advanced) {
            // just went live and "Starting soon", or a picture that covers something, is not drawn yet: no glimpse of the game
            return gst::Buffer::from_mut_slice(mix::black(w, h));
        }
        let drawn = drawn.unwrap_or_default();
        if drawn.leaving.is_some() && drawn.size != (w, h) {
            // the quality just changed, and the rail is at a row of the old picture
            return gst::Buffer::from_mut_slice(mix::black(w, h));
        }
        let frame = match (self.scenery(view, tier, &drawn.now), &drawn.leaving) {
            (Frame::Shared(pic), None) if drawn.layers.is_empty() => return pic,
            (frame, leaving) => {
                let own = |f: Frame| match f {
                    Frame::Own(v) => v,
                    Frame::Shared(pic) => pic.map_readable().map_or_else(|_| mix::black(w, h), |m| m.to_vec()),
                };
                let mut frame = own(frame);
                if let Some((old, row)) = leaving {
                    mix::take_below(&mut frame, &own(self.scenery(view, tier, old)), w, h, *row);
                }
                for l in &drawn.layers {
                    l.blend(&mut frame, w, h);
                }
                frame
            }
        };
        gst::Buffer::from_mut_slice(frame)
    }

    /// The whole picture without the overlay.
    fn scenery(&self, view: &View, tier: Tier, behind: &Backdrop) -> Frame {
        let (w, h) = (tier.w, tier.h);
        // made for another size, a moment before the quality changed? then black is better than a glimpse of the game
        let back = behind.still.as_ref().map(|b| if b.len() == mix::frame_len(w, h) { b.to_vec() } else { mix::black(w, h) });
        let covered = back.is_some();
        let mut parts = match behind.window {
            Some(hole) if covered && hole.0 + hole.2 <= w && hole.1 + hole.3 <= h => self.border_parts(view, hole),
            _ if covered => vec![],
            _ => self.parts(view),
        };
        // whatever lies under a picture that fills the frame is never seen
        if let Some(i) = parts.iter().rposition(|p| matches!(p, Part::Video { size, .. } if *size == (w, h))) {
            parts.drain(..i);
        }
        let ground = match parts.first() {
            Some(Part::Video { pic, from, size, crop: None, .. }) if !covered && *size == (w, h) && from == size => Some(pic.clone()),
            _ => None,
        };
        if let (Some(pic), 1) = (&ground, parts.len()) {
            return Frame::Shared(pic.copy()); // copies nothing
        }
        let mut frame = back.unwrap_or_else(|| match ground.as_ref().and_then(|m| m.map_readable().ok()) {
            Some(map) => map.to_vec(),
            None => mix::black(w, h),
        });
        for part in &parts[usize::from(ground.is_some())..] {
            match part {
                Part::Video { pic, from, size, at, crop } => {
                    let Ok(map) = pic.map_readable() else { continue };
                    if let Some(Crop { part, blur }) = crop {
                        let place = mix::cover(*from, *size, *part);
                        let (piece, from) = (mix::cut(&map, *from, place), (place.2, place.3));
                        let fit = if *blur { mix::blur } else { mix::shrink };
                        mix::paste(&mut frame, w, h, &fit(&piece, from, *size), size.0, size.1, at.0, at.1);
                    } else if from == size {
                        mix::paste(&mut frame, w, h, &map, size.0, size.1, at.0, at.1);
                    } else {
                        mix::paste(&mut frame, w, h, &mix::shrink(&map, *from, *size), size.0, size.1, at.0, at.1);
                    }
                }
                Part::Drawn { layer, at } => layer.blend_at(&mut frame, w, h, at.0, at.1),
            }
        }
        Frame::Own(frame)
    }

    /// Starts streaming the wide or the vertical picture to a site, or recording it to a folder.
    pub fn send(self: &Arc<Self>, tall: bool, mut target: Target) -> Result<(), String> {
        let _one = self.starting.lock().unwrap();
        if !self.measured.load(Relaxed) {
            return Err("Still checking what this computer can do. Try again in a few seconds.".into());
        }
        let (e, me, s) = (self.clone(), self.clone(), self.store.get());
        if !self.sending() {
            self.overlay.keep_alerts(|_| false); // viewers must not see left-over tests or yesterday's follows
        }
        let mut tracks = None;
        if let Target::Folder(_, _, titles) = &mut target {
            if !tall && s.mixing && s.split_tracks {
                let (own, names) = self.split(&s)?;
                (tracks, *titles) = (Some(own), names);
            }
        }
        let view = self.views()[usize::from(tall)];
        let to = if matches!(target, Target::Site(_)) { &view.stream } else { &view.record };
        to.start(target, move || {
            let _until_the_end = &tracks;
            e.encoder.lock().unwrap().map(|enc| (enc, e.views()[usize::from(tall)].tier()))
        }, move |failed| me.next_encoder(failed));
        Ok(())
    }

    /// Tries the encoders, the chosen one first. Takes up to a few seconds; nothing can be sent until then.
    pub fn measure(&self) {
        let mut now = self.encoder.lock().unwrap(); // the last to get in has the newest choice
        self.measured.store(false, Relaxed);
        self.broken.lock().unwrap().clear();
        if let Some((encoder, tier)) = encoder::choose(&[], &self.store.get().encoder) {
            *now = Some(encoder);
            self.wide.tier.store(tier, Relaxed);
            self.tall.tier.store(tier.saturating_sub(2).min(TALL.len() - 1), Relaxed);
        }
        self.measured.store(true, Relaxed);
    }

    /// The encoder in use. Nothing while they are being tried.
    pub fn encoder(&self) -> Option<&'static str> {
        self.encoder.try_lock().ok().and_then(|e| e.map(|e| e.name))
    }

    /// Moves on from an encoder that failed on a real picture. False when no other one works.
    fn next_encoder(&self, failed: Encoder) -> bool {
        let mut now = self.encoder.lock().unwrap();
        if *now != Some(failed) {
            return true; // the other output already did
        }
        let mut broken = self.broken.lock().unwrap();
        broken.push(failed);
        let Some((next, tier)) = encoder::choose(&broken, &self.store.get().encoder) else {
            broken.clear(); // maybe just a bad moment: the next start may try them all again
            return false;
        };
        *now = Some(next);
        drop(now);
        for (view, tier) in [(&self.wide, tier), (&self.tall, tier.saturating_sub(2).min(TALL.len() - 1))] {
            // never up: it may have been lowered because the computer can't keep up
            if view.tier.fetch_max(tier, Relaxed) < tier {
                view.stream.restart();
                view.record.restart();
            }
        }
        true
    }

    pub fn fire(self: &Arc<Self>, emote: &Emote) -> Result<(), String> {
        if !self.overlay.fire(emote, self.now()) {
            return Err(format!("The picture of {} can't be read.", emote.name));
        }
        let turn = self.playing.fetch_add(1, Relaxed) + 1; // stops the sound before it
        if !emote.sound.is_empty() {
            let (e, emote) = (self.clone(), emote.clone());
            std::thread::spawn(move || {
                let hold = emote.duration.unwrap_or(e.store.get().emotes.duration);
                e.play("effects", &emote.sound, emote.volume, hold, || e.playing.load(Relaxed) == turn)
            });
        }
        Ok(())
    }

    /// Something to celebrate: on the top bar for later, and as an alert when somebody can see it.
    pub fn alert(&self, alert: Alert) {
        let text = if alert.detail.is_empty() { alert.name.clone() } else { format!("{} ({})", alert.name, alert.detail) };
        if ["follow", "sub", "bits", "donation"].contains(&alert.kind) {
            let _ = self.store.change(|s| match alert.kind {
                "follow" => s.screens.follow = text,
                "sub" => s.screens.sub = text,
                "bits" => s.screens.cheer = text,
                _ => s.screens.donation = text,
            });
        }
        let a = &self.store.get().alerts;
        if a.on && a.kinds.get(alert.kind).is_some_and(|k| k.on) && self.views().iter().any(|v| v.busy()) {
            self.overlay.alert(alert);
        }
    }

    /// Shows an alert with its settings, also while alerts are off: for the Test buttons.
    pub fn test_alert(&self, alert: Alert) {
        self.overlay.alert(alert);
    }

    /// Plays a sound for at most `hold` seconds, then fades it out.
    fn play(&self, input: &'static str, sound: &str, volume: f32, hold: f32, go_on: impl Fn() -> bool) {
        const FADE: f32 = 0.6;
        const CHUNK: usize = 960; // 20 ms
        let path = self.store.media(sound);
        let cached = self.sounds.lock().unwrap().get(&path).cloned();
        let pcm = match cached {
            Some(p) => p,
            None => match decode(&path) {
                Ok(p) => {
                    let p = Arc::new(p);
                    self.sounds.lock().unwrap().insert(path, p.clone());
                    p
                }
                Err(e) => return eprintln!("{sound}: {e}"),
            },
        };
        let s = self.store.get();
        // what we play here reaches viewers through the computer's sound, so the mixer has to work on it too
        let own = s.strip(input).filter(|_| self.monitor_leaks(&s)).map_or(1.0, |m| if m.mute { 0.0 } else { m.volume as f32 / 100.0 });
        let local = if s.emotes.hear && own > 0.0 { speaker() } else { None };
        let start = self.audio.current_running_time().unwrap_or_default();
        let begun = Instant::now();
        for (i, chunk) in pcm.chunks(CHUNK * 2).enumerate() {
            let t = i as f32 * 0.02;
            if t > hold + FADE || !go_on() {
                break;
            }
            let raw: Vec<u8> = chunk
                .iter()
                .enumerate()
                .flat_map(|(n, v)| {
                    let at = t + n as f32 / 96_000.0;
                    let gain = volume / 100.0 * (1.0 - (at - hold) / FADE).clamp(0.0, 1.0);
                    (v * gain).to_le_bytes()
                })
                .collect();
            if let Some((_, src)) = &local {
                let ours: Vec<u8> = raw.chunks_exact(4).flat_map(|v| (f32::from_le_bytes([v[0], v[1], v[2], v[3]]) * own).to_le_bytes()).collect();
                let _ = src.push_buffer(gst::Buffer::from_mut_slice(ours));
            }
            let mut b = gst::Buffer::from_mut_slice(raw);
            b.make_mut().set_pts(start + gst::ClockTime::from_mseconds(i as u64 * 20));
            self.hear(input, b);
            let due = Duration::from_millis(i as u64 * 20);
            std::thread::sleep(due.saturating_sub(begun.elapsed()));
        }
        if let Some((pipeline, src)) = local {
            let _ = src.end_of_stream();
            if let Some(bus) = pipeline.bus() {
                bus.timed_pop_filtered(gst::ClockTime::from_seconds(1), &[gst::MessageType::Eos, gst::MessageType::Error]);
            }
            let _ = pipeline.set_state(gst::State::Null);
        }
    }

    pub fn forget_media(&self, file: &str) {
        let path = self.store.media(file);
        self.overlay.cache.forget(&path);
        self.sounds.lock().unwrap().remove(&path);
    }

    pub fn health(&self) -> Vec<Health> {
        let status = self.status.lock().unwrap();
        ROLES
            .into_iter()
            .chain((0..LINES.len()).map(Role::Line))
            .chain((0..EXTRA).map(Role::Extra))
            .filter_map(|r| {
                let (ok, message) = status.get(&r)?;
                (!message.is_empty()).then(|| Health { role: r, ok: *ok, message: message.clone() })
            })
            .collect()
    }

    /// Things that look wrong to a helpful friend.
    pub fn advice(&self) -> Vec<String> {
        let s = self.store.get();
        let Some(mode) = s.mode else { return vec![] };
        let mut out = vec![];
        let screen = self.overlay.screen();
        let ready = |r: Role| self.status.lock().unwrap().get(&r).is_some_and(|(ok, m)| *ok && m.is_empty());
        if !self.place() {
            out.push(format!("Too many cameras and windows at once: {EXTRA} besides the main picture is the most."));
        }
        if s.hear_mic && self.monitor_leaks(&s) {
            out.push("\"Let me hear myself\" is off: viewers would hear you twice, even when muted, because this computer's sound is streamed. Use your headset's own mic monitoring instead.".into());
        }
        if self.muted.load(Relaxed) {
            if self.heard[&Role::Mic].quiet_for() < 2 && self.level(Role::Mic) > 45.0 {
                out.push("You are talking, but your microphone is muted.".into());
            }
        } else if ready(Role::Mic) && self.heard[&Role::Mic].quiet_for() > 15 {
            out.push("Your microphone is silent. Is it plugged in, and not muted on the headset?".into());
        }
        if matches!(screen, Screen::None | Screen::Border) && mode == Mode::Console && !s.card.is_empty() && ready(Role::Picture) {
            let black = {
                let main = self.main.fresh();
                let map = main.as_ref().and_then(|b| b.map_readable().ok());
                let t = self.tier();
                map.is_some_and(|m| m.len() == mix::frame_len(t.w, t.h) && mix::is_black(&m, t.w, t.h))
            };
            let mut since = self.black_since.lock().unwrap();
            *since = if black { since.or(Some(Instant::now())) } else { None };
            if since.is_some_and(|t| t.elapsed().as_secs() > 8) {
                out.push("The console's picture is black. On a PlayStation, turn off HDCP: Settings, System, HDMI.".into());
            }
            if ready(Role::Sound) && self.heard[&Role::Sound].quiet_for() > 20 {
                out.push("No sound from the console. A headset plugged into the controller can take the sound away from the TV cable.".into());
            }
        }
        out
    }
}

/// Runs the filters over a buffer of F32LE samples.
fn shape(shaper: &mut Shaper, b: &mut gst::BufferRef, gate: f32, even: bool) {
    if shaper.idle(gate, even) {
        return;
    }
    let Ok(mut map) = b.map_writable() else { return };
    let mut pcm: Vec<f32> = map.chunks_exact(4).map(|v| f32::from_le_bytes([v[0], v[1], v[2], v[3]])).collect();
    shaper.run(&mut pcm, gate, even);
    for (to, v) in map.chunks_exact_mut(4).zip(pcm) {
        to.copy_from_slice(&v.to_le_bytes());
    }
}

/// Every input into one mixer, which always runs: silence keeps it going when nothing else does.
fn mixer_text(inputs: &[&str]) -> String {
    let limit = if encoder::has("rglimiter") { "rglimiter ! " } else { "" };
    // The queues give each input room to be late; without them the mixer gets stuck and nothing is sent at all
    let mut text = format!(
        "audiomixer name=mix latency=80000000 output-buffer-duration=20000000 ! {AUDIO_CAPS} ! {limit}appsink name=out sync=false \
         audiotestsrc is-live=true wave=silence samplesperbuffer=960 ! {AUDIO_CAPS} ! queue ! mix. "
    );
    for n in inputs {
        text += &format!("appsrc name={n} is-live=true format=time max-time=1000000000 max-bytes=0 leaky-type=downstream caps=\"{AUDIO_CAPS}\" ! queue name={n}_q ! mix. ");
    }
    text
}

/// Where an input enters the mixer: that pad holds its volume.
fn mixer_pad(pipeline: &gst::Pipeline, input: &str) -> Option<gst::Pad> {
    pipeline.by_name(&format!("{input}_q"))?.static_pad("src")?.peer()
}

pub fn camera_size(tier: Tier, percent: f32) -> (usize, usize) {
    // Multiples of 8 keep the rows of every plane tightly packed
    let w = ((tier.w as f32 * percent / 100.0) as usize).next_multiple_of(8).min(tier.w);
    (w, (w * 9 / 16) & !1)
}

fn is_tall(tier: Tier) -> bool {
    tier.h > tier.w
}

/// Where an item goes in pixels, as (place, size), always inside the frame.
fn item_box(tier: Tier, i: &Item) -> ((usize, usize), (usize, usize)) {
    let even = |part: f32, of: usize| ((part * of as f32) as usize & !1).clamp(2, of);
    let (w, h) = match (i.source.is_video() && !is_tall(tier), i.w >= 0.99) {
        (true, true) => (tier.w, tier.h),
        (true, false) => camera_size(tier, i.w * 100.0),
        _ => (even(i.w, tier.w), even(i.h, tier.h)),
    };
    let place = |part: f32, of: usize, size: usize| ((part * of as f32).round() as usize).min(of - size) & !1;
    ((place(i.x, tier.w, w), place(i.y, tier.h, h)), (w, h))
}

fn speaker() -> Option<(gst::Pipeline, app::AppSrc)> {
    let text = format!("appsrc name=in is-live=true format=time do-timestamp=true caps=\"{AUDIO_CAPS}\" ! queue ! audioconvert ! audioresample ! autoaudiosink sync=false");
    let p: gst::Pipeline = gst::parse::launch(&text).ok()?.downcast().ok()?;
    let src = p.by_name("in")?.downcast().ok()?;
    p.set_state(gst::State::Playing).ok()?;
    Some((p, src))
}

/// A sound file as 48 kHz stereo samples, at most 16 seconds (the longest an emote can show).
pub fn decode(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let bad = || "That sound can't be played. Use an MP3, WAV or OGG file.".to_string();
    let p: gst::Pipeline = gst::parse::launch(&format!(
        "filesrc name=file ! decodebin ! audioconvert ! audioresample ! {AUDIO_CAPS} ! appsink name=out sync=false"
    ))
    .map_err(|e| e.to_string())?
    .downcast()
    .map_err(|_| bad())?;
    p.by_name("file").ok_or_else(bad)?.set_property("location", path.to_string_lossy().as_ref());
    let out: app::AppSink = p.by_name("out").and_then(|e| e.downcast().ok()).ok_or_else(bad)?;
    let mut pcm = vec![];
    if p.set_state(gst::State::Playing).is_ok() {
        while let Some(s) = out.try_pull_sample(gst::ClockTime::from_seconds(5)) {
            if let Some(map) = s.buffer().and_then(|b| b.map_readable().ok()) {
                pcm.extend(map.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            }
            if pcm.len() >= 48_000 * 2 * 16 {
                break;
            }
        }
    }
    let _ = p.set_state(gst::State::Null);
    if pcm.is_empty() { Err(bad()) } else { Ok(pcm) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_runs_from_silence_to_full() {
        assert_eq!(loudness(0.0), 0.0);
        assert_eq!(loudness(1.0), 100.0);
        assert!((loudness(0.0316) - 50.0).abs() < 0.2);
        let m = Meter::new();
        m.feed(&[0.5f32, -0.5].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
        assert!((m.get() - 90.0).abs() < 0.2);
    }

    #[test]
    fn mixer_delivers_sound_with_nothing_plugged_in() {
        gst::init().unwrap();
        let p: gst::Pipeline = gst::parse::launch(&mixer_text(&["mic", "effects"])).unwrap().downcast().unwrap();
        let out: app::AppSink = p.by_name("out").unwrap().downcast().unwrap();
        p.set_state(gst::State::Playing).unwrap();
        for input in ["mic", "effects"] {
            assert!(mixer_pad(&p, input).unwrap().find_property("volume").is_some());
        }
        let mut last = None;
        for _ in 0..20 {
            let at = out.try_pull_sample(gst::ClockTime::from_seconds(2)).expect("sound").buffer().unwrap().pts();
            assert!(at > last);
            last = at;
        }
        p.set_state(gst::State::Null).unwrap();
    }

    #[test]
    fn scene_items_never_leave_the_frame() {
        for t in TIERS.into_iter().chain(TALL) {
            for source in [Source::Main, Source::Text { text: "x".into(), color: "#ffffff".into() }] {
                for (x, w) in [(0.0, 1.0), (0.95, 0.05), (0.333, 0.667), (0.02, 0.98), (0.5, 0.5)] {
                    let i = Item { source: source.clone(), x, y: x, w, h: w, ..Item::default() };
                    let ((x, y), (w, h)) = item_box(t, &i);
                    assert!([x, y, w, h].iter().all(|v| v % 2 == 0) && x + w <= t.w && y + h <= t.h && w > 0 && h > 0, "{t:?} {i:?}");
                }
            }
        }
    }

    #[test]
    fn camera_always_fits_every_quality() {
        for t in TIERS {
            for p in [10.0, 25.0, 33.3, 50.0] {
                let (w, h) = camera_size(t, p);
                assert!(w % 8 == 0 && h % 2 == 0 && h + (t.w / 60) <= t.h, "{t:?} {p}");
            }
        }
    }
}
