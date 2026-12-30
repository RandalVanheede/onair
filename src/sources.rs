//! Everything we can record from. Each source is its own small pipeline, so one failing never stops the stream.
use crate::encoder::{Tier, has};
use crate::stream::AUDIO_CAPS;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as app;
use serde::Serialize;
use std::any::Any;
use std::sync::OnceLock;

/// `Screen::restore` is only filled in on opening.
#[derive(Clone, PartialEq, Debug)]
pub enum Spec {
    Screen { pick: String, restore: String, tier: Tier },
    Phone { quiet: bool, hear: bool, tier: Tier },
    Camera { name: String, w: usize, h: usize, fps: u32 },
    Mic { name: String, clean: bool, hear: bool },
    /// the sound that belongs to a capture card
    CardSound { card: String, mic: String, hear: bool },
    Computer,
}

pub type Samples = Box<dyn Fn(gst::Buffer) + Send + Sync>;

/// A running source. Dropping it stops it.
pub struct Running {
    pub pipeline: gst::Pipeline,
    /// pictures may stop coming when nothing on screen changes
    pub may_idle: bool,
    /// held, not read: dropping it with the source stops or cleans up what belongs to it
    #[cfg_attr(windows, allow(dead_code))]
    pub keep: Vec<Box<dyn Any + Send>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

pub fn fake() -> bool {
    std::env::var_os("ONAIR_FAKE").is_some()
}

fn monitor() -> &'static gst::DeviceMonitor {
    static MONITOR: OnceLock<gst::DeviceMonitor> = OnceLock::new();
    MONITOR.get_or_init(|| {
        let m = gst::DeviceMonitor::new();
        m.add_filter(Some("Video/Source"), None);
        m.add_filter(Some("Audio/Source"), None);
        if let Err(e) = m.start() {
            eprintln!("devices: {e}");
        }
        m
    })
}

/// Cameras and capture cards ("Video") or microphones and line inputs ("Audio").
fn devices(kind: &str) -> Vec<gst::Device> {
    monitor()
        .devices()
        .into_iter()
        .filter(|d| d.device_class().starts_with(kind))
        .filter(|d| {
            // "Monitor of speakers" and screens are not microphones or cameras
            !d.device_class().contains("Monitor")
                && d.properties().is_none_or(|p| p.get::<String>("device.class").is_ok_and(|c| c != "monitor") || !p.has_field("device.class"))
        })
        .collect()
}

pub fn names(kind: &str) -> Vec<String> {
    if fake() {
        return if kind == "Video" { vec!["Test Cam".into(), "USB Capture HDMI".into()] } else { vec!["Test Mic".into(), "USB Capture HDMI Audio".into()] };
    }
    let mut n: Vec<String> = devices(kind).iter().map(|d| d.display_name().to_string()).collect();
    n.sort();
    n.dedup();
    n
}

fn device(kind: &str, name: &str) -> Option<gst::Device> {
    devices(kind).into_iter().find(|d| d.display_name() == name)
}

pub fn looks_like_card(name: &str) -> bool {
    let n = name.to_lowercase();
    ["capture", "elgato", "cam link", "hdmi", "avermedia", "live gamer", "ms210", "ms213", "usb video", "usb3 video", "game"]
        .iter()
        .any(|w| n.contains(w))
}

/// The sound input that comes with a capture card: the one sharing the most words with its name.
pub fn card_sound(card: &str, sounds: &[String], mic: &str) -> Option<String> {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(String::from).collect()
    };
    let card = words(card);
    sounds
        .iter()
        .filter(|s| *s != mic && !["mic", "headset", "webcam"].iter().any(|w| s.to_lowercase().contains(w)))
        .map(|s| (words(s).iter().filter(|w| card.contains(w)).count(), s))
        .filter(|(n, _)| *n > 0)
        .max_by_key(|(n, _)| *n)
        .map(|(_, s)| s.clone())
}

/// The camera setting closest to what we need: enough frames first, then size, and never more than needed.
fn best_caps(caps: &gst::Caps, w: usize, h: usize, fps: u32) -> Option<gst::Caps> {
    let mut best: Option<(f64, gst::Structure)> = None;
    for (s, features) in caps.iter_with_features() {
        let raw = s.name() == "video/x-raw";
        if !(raw && features.contains("memory:SystemMemory") || s.name() == "image/jpeg") {
            continue;
        }
        let mut s = s.to_owned();
        s.fixate_field_nearest_int("width", w as i32);
        s.fixate_field_nearest_int("height", h as i32);
        s.fixate_field_nearest_fraction("framerate", gst::Fraction::new(fps as i32, 1));
        let (Ok(sw), Ok(sh)) = (s.get::<i32>("width"), s.get::<i32>("height")) else { continue };
        let rate = s.get::<gst::Fraction>("framerate").map_or(fps as f64, |f| f.numer() as f64 / f.denom().max(1) as f64);
        let size = (sw.min(w as i32) as f64 / w as f64).min(sh.min(h as i32) as f64 / h as f64);
        let score = (rate / fps as f64).min(1.0) * 2.0 + size
            - if raw { 0.0 } else { 0.1 }
            // many wide cameras squeeze their picture into the square-ish settings, and nothing tells us so
            - if (sw * 9 - sh * 16).abs() * 50 > sh * 16 { 0.4 } else { 0.0 }
            - if sw > w as i32 { 0.05 * sw as f64 / w as f64 } else { 0.0 };
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, s));
        }
    }
    let s = best?.1;
    let mut out = gst::Structure::new_empty(s.name());
    for key in ["format", "width", "height", "framerate"] {
        if let Ok(v) = s.value(key) {
            out.set_value(key, v.clone());
        }
    }
    Some(gst::Caps::from(out))
}

fn video_tail(w: usize, h: usize, fps: u32) -> String {
    // Frames we don't need are dropped before scaling, the expensive part.
    // Scaling and converting in two steps: doing both at once costs up to 15 times as much
    format!(
        "queue leaky=downstream max-size-buffers=2 max-size-bytes=0 max-size-time=0 ! videorate drop-only=true max-rate={fps} ! \
         videoscale add-borders=true n-threads=2 ! video/x-raw,width={w},height={h},pixel-aspect-ratio=1/1 ! videoconvert n-threads=2 ! \
         video/x-raw,format=I420,width={w},height={h},pixel-aspect-ratio=1/1,colorimetry=bt709 ! \
         appsink name=video sync=false max-buffers=2 drop=true"
    )
}

fn sound_tail(hear: bool) -> String {
    let split = if hear {
        "tee name=t ! queue leaky=downstream max-size-time=100000000 ! volume name=ear ! autoaudiosink sync=false t. ! queue ! "
    } else {
        ""
    };
    format!("audioconvert ! audioresample ! {AUDIO_CAPS} ! {split}appsink name=sound sync=false max-buffers=50 drop=true")
}

fn attach(pipeline: &gst::Pipeline, name: &str, to: Samples) {
    let Some(sink) = pipeline.by_name(name) else { return };
    let sink: app::AppSink = sink.downcast().expect("an appsink");
    sink.set_callbacks(
        app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                if let Some(b) = sample.buffer_owned() {
                    to(b);
                }
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
}

fn launch(text: &str, video: Option<Samples>, sound: Option<Samples>) -> Result<Running, String> {
    let pipeline = gst::parse::launch(text).map_err(|e| format!("Missing a part of the app: {e}"))?;
    play(pipeline.downcast().map_err(|_| "not a pipeline")?, video, sound)
}

fn play(pipeline: gst::Pipeline, video: Option<Samples>, sound: Option<Samples>) -> Result<Running, String> {
    if let Some(v) = video {
        attach(&pipeline, "video", v);
    }
    if let Some(s) = sound {
        attach(&pipeline, "sound", s);
    }
    let running = Running { pipeline, may_idle: false, keep: vec![] };
    let started = running.pipeline.set_state(gst::State::Playing).is_ok()
        && running.pipeline.state(gst::ClockTime::from_seconds(6)).0.is_ok();
    if started { Ok(running) } else { Err(String::new()) }
}

/// A device followed by the text of the rest of its pipeline.
fn from_device(d: &gst::Device, caps: Option<gst::Caps>, tail: &str, video: Option<Samples>, sound: Option<Samples>) -> Result<Running, String> {
    let oops = |e: gst::glib::BoolError| e.to_string();
    let pipeline = gst::Pipeline::new();
    let src = d.create_element(None).map_err(oops)?;
    let jpeg = caps.as_ref().and_then(|c| c.structure(0)).is_some_and(|s| s.name() == "image/jpeg");
    let tail = if jpeg { format!("jpegdec ! {tail}") } else { tail.into() };
    let rest = gst::parse::bin_from_description(&tail, true).map_err(|e| e.to_string())?;
    pipeline.add_many([&src, rest.upcast_ref()]).map_err(oops)?;
    match caps {
        Some(c) => src.link_filtered(&rest, &c).map_err(oops)?,
        None => src.link(&rest).map_err(oops)?,
    }
    play(pipeline, video, sound)
}

/// Starts a source. May block for a while (a permission question, a slow device). Errors are for the user.
pub fn start(spec: &Spec, status: &dyn Fn(&str), ctx: &Context, video: Samples, sound: Samples) -> Result<Running, String> {
    let nonempty = |e: String, text: &str| if e.is_empty() { text.to_string() } else { eprintln!("{text} ({e})"); text.to_string() };
    if fake() {
        return fake_source(spec, video, sound);
    }
    match spec {
        Spec::Screen { pick, restore, tier } => {
            screen(pick, restore, *tier, ctx, video).map_err(|e| if e.is_empty() { "Can't record the screen.".into() } else { e })
        }
        Spec::Phone { quiet, hear, tier } => {
            let link = crate::phone::connect(&ctx.dir, *quiet, *tier, status, &ctx.cancelled)?;
            // an output that never gets sound may hold up the whole pipeline
            let hear = *hear && link.has_sound();
            let text = format!(
                "appsrc name=h264 block=true max-bytes=1000000 is-live=true format=time do-timestamp=true caps=\"video/x-h264,stream-format=byte-stream\" ! \
                 h264parse ! decodebin ! {} \
                 appsrc name=pcm block=true max-bytes=48000 is-live=true format=time do-timestamp=true caps=\"audio/x-raw,format=S16LE,rate=48000,channels=2,layout=interleaved\" ! {}",
                video_tail(tier.w, tier.h, tier.fps),
                sound_tail(hear)
            );
            let pipeline: gst::Pipeline =
                gst::parse::launch(&text).map_err(|e| e.to_string())?.downcast().map_err(|_| "not a pipeline")?;
            attach(&pipeline, "video", video);
            attach(&pipeline, "sound", sound);
            let src = |n: &str| pipeline.by_name(n).and_then(|e| e.downcast::<app::AppSrc>().ok()).expect("named above");
            let (h264, pcm) = (src("h264"), src("pcm"));
            pipeline.set_state(gst::State::Playing).map_err(|_| "Can't show the phone's picture.")?;
            let guard = link.pump(h264, pcm);
            Ok(Running { pipeline, may_idle: true, keep: vec![Box::new(guard)] })
        }
        Spec::Camera { name, w, h, fps } => {
            let d = device("Video", name).ok_or_else(|| format!("{name} is not connected."))?;
            let caps = d.caps().and_then(|c| best_caps(&c, *w, *h, *fps));
            println!("{name}: {}", caps.as_ref().map_or("its own setting".into(), |c| c.to_string()));
            from_device(&d, caps, &video_tail(*w, *h, *fps), Some(video), None)
                .map_err(|e| nonempty(e, &format!("{name} is busy. Close other apps that use it.")))
        }
        Spec::Mic { name, clean, hear } => {
            let clean = if *clean && has("webrtcdsp") {
                "audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! \
                 webrtcdsp echo-cancel=false noise-suppression=true gain-control=true ! "
            } else {
                ""
            };
            let tail = format!("queue ! {clean}{}", sound_tail(*hear));
            let busy = "Can't hear the microphone. Check that it is plugged in and that this app may use it.";
            if name.is_empty() {
                let src = if cfg!(windows) { "wasapi2src low-latency=true" } else { "autoaudiosrc" };
                return launch(&format!("{src} ! {tail}"), None, Some(sound)).map_err(|e| nonempty(e, busy));
            }
            let d = device("Audio", name).ok_or_else(|| format!("{name} is not connected."))?;
            from_device(&d, None, &tail, None, Some(sound)).map_err(|e| nonempty(e, busy))
        }
        Spec::CardSound { card, mic, hear } => {
            let name = card_sound(card, &names("Audio"), mic).ok_or("No sound input found for the capture card.")?;
            let d = device("Audio", &name).ok_or("The capture card's sound is not connected.")?;
            from_device(&d, None, &format!("queue ! {}", sound_tail(*hear)), None, Some(sound))
                .map_err(|e| nonempty(e, "The capture card's sound is busy. Close other apps that use it."))
        }
        Spec::Computer => computer(ctx, sound),
    }
}

pub struct Context {
    pub dir: std::path::PathBuf,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub rt: tokio::runtime::Handle,
    /// remembers what the user shared, so Linux doesn't ask again
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub remember: Box<dyn Fn(String) + Send + Sync>,
    /// the source is no longer wanted: stop waiting
    pub cancelled: Box<dyn Fn() -> bool + Send + Sync>,
    /// whether the recorded computer sound includes what this app plays itself
    pub hears_itself: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

pub fn choices() -> Vec<Choice> {
    let mut all = screens();
    if fake() {
        all.push(Choice { id: "window:Mossy Caves: Level 2".into(), name: "Mossy Caves: Level 2".into() });
    }
    all
}

/// One small JPEG of a window that is open right now.
pub fn snapshot(id: &str) -> Option<Vec<u8>> {
    if !id.starts_with("window:") || !choices().iter().any(|c| c.id == id) {
        return None;
    }
    let tier = Tier { w: 320, h: 180, fps: 10, kbps: 0 };
    let ctx = Context {
        dir: Default::default(),
        rt: tokio::runtime::Handle::current(),
        remember: Box::new(|_| {}),
        cancelled: Box::new(|| false),
        hears_itself: Default::default(),
    };
    let (send, got) = std::sync::mpsc::channel();
    let video = Box::new(move |b: gst::Buffer| drop(send.send(b)));
    let spec = Spec::Screen { pick: id.into(), restore: String::new(), tier };
    let _running = start(&spec, &|_| {}, &ctx, video, Box::new(|_| {})).ok()?;
    let frame = got.recv_timeout(std::time::Duration::from_secs(2)).ok()?;
    let map = frame.map_readable().ok()?;
    (map.len() == crate::mix::frame_len(tier.w, tier.h)).then(|| crate::mix::preview(&map, tier.w, tier.h, tier.w))
}

// ---------- Linux ----------

#[cfg(target_os = "linux")]
fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

#[cfg(target_os = "linux")]
pub fn screens() -> Vec<Choice> {
    if wayland() {
        return vec![Choice { id: "portal".into(), name: "Choose a window or screen".into() }];
    }
    vec![Choice { id: "monitor:0".into(), name: "Whole screen".into() }]
}

#[cfg(target_os = "linux")]
fn screen(pick: &str, restore: &str, tier: Tier, ctx: &Context, video: Samples) -> Result<Running, String> {
    use std::os::fd::AsRawFd;
    let tail = video_tail(tier.w, tier.h, tier.fps);
    if !pick.starts_with("portal") {
        return launch(&format!("ximagesrc use-damage=false ! video/x-raw,framerate={}/1 ! {tail}", tier.fps), Some(video), None);
    }
    let (session, fd, node) = ctx.rt.block_on(ask_portal(restore, &ctx.remember)).map_err(|e| {
        eprintln!("screen sharing: {e}");
        "Screen sharing was not allowed. Click \"Choose again\" and pick a window or screen.".to_string()
    })?;
    let text = format!("pipewiresrc fd={} path={node} do-timestamp=true keepalive-time=1000 always-copy=true ! {tail}", fd.as_raw_fd());
    let mut running = launch(&text, Some(video), None)?;
    running.may_idle = true;
    let rt = ctx.rt.clone();
    running.keep.push(Box::new((fd, OnDrop(Some(move || {
        rt.spawn(async move { session.close().await });
    })))));
    Ok(running)
}

#[cfg(target_os = "linux")]
struct OnDrop<F: FnOnce()>(Option<F>);

#[cfg(target_os = "linux")]
impl<F: FnOnce()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f()
        }
    }
}

#[cfg(target_os = "linux")]
type PortalSession = ashpd::desktop::Session<ashpd::desktop::screencast::Screencast>;

#[cfg(target_os = "linux")]
async fn ask_portal(restore: &str, remember: &(dyn Fn(String) + Send + Sync)) -> ashpd::Result<(PortalSession, std::os::fd::OwnedFd, u32)> {
    use ashpd::desktop::{PersistMode, screencast::*};
    let proxy = Screencast::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    let options = SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_sources(SourceType::MONITOR | SourceType::WINDOW)
        .set_multiple(false)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token((!restore.is_empty()).then_some(restore));
    proxy.select_sources(&session, options).await?;
    let picked = proxy.start(&session, None, Default::default()).await?.response()?;
    let node = picked.streams().first().ok_or(ashpd::Error::NoResponse)?.pipe_wire_node_id();
    let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await?;
    remember(picked.restore_token().unwrap_or_default().to_string());
    Ok((session, fd, node))
}

#[cfg(target_os = "linux")]
fn computer(ctx: &Context, sound: Samples) -> Result<Running, String> {
    ctx.hears_itself.store(true, std::sync::atomic::Ordering::Relaxed);
    launch(&format!("pulsesrc device=@DEFAULT_MONITOR@ ! queue ! {}", sound_tail(false)), None, Some(sound))
        .map_err(|_| "Can't record this computer's sound.".into())
}

// ---------- Windows ----------

#[cfg(windows)]
fn windows_list() -> Vec<(isize, String)> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::BOOL;
    unsafe extern "system" fn each(w: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<(isize, String)>);
            let tool = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if IsWindowVisible(w).as_bool() && !tool {
                let mut text = [0u16; 256];
                let n = GetWindowTextW(w, &mut text) as usize;
                if n > 0 {
                    list.push((w.0 as isize, String::from_utf16_lossy(&text[..n])));
                }
            }
        }
        true.into()
    }
    let mut list: Vec<(isize, String)> = vec![];
    // the callback only runs during this call, so the pointer stays valid
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut list as *mut _ as isize)) };
    list.retain(|(_, n)| n != "Program Manager" && n != crate::APP_NAME);
    list
}

#[cfg(windows)]
pub fn screens() -> Vec<Choice> {
    let mut all: Vec<Choice> = windows_list().into_iter().map(|(_, n)| Choice { id: format!("window:{n}"), name: n }).collect();
    let monitors = gst::DeviceMonitor::new();
    monitors.add_filter(Some("Source/Monitor"), None);
    let count = if monitors.start().is_ok() { monitors.devices().len().clamp(1, 8) } else { 1 };
    monitors.stop();
    all.extend((0..count).map(|i| Choice { id: format!("monitor:{i}"), name: format!("Whole screen {}", i + 1) }));
    all
}

#[cfg(windows)]
fn screen(pick: &str, _: &str, tier: Tier, _: &Context, video: Samples) -> Result<Running, String> {
    let what = if let Some(title) = pick.strip_prefix("window:") {
        let list = windows_list();
        // Titles change while playing ("Game - level 2"), so a shared beginning is good enough
        let start: String = title.chars().take(12).collect();
        let w = list.iter().find(|(_, n)| n == title).or_else(|| list.iter().find(|(_, n)| n.starts_with(&start)));
        let (handle, _) = w.ok_or_else(|| format!("{title} is not open."))?;
        format!("capture-api=wgc window-handle={} window-capture-mode=client", *handle as u64)
    } else {
        format!("monitor-index={}", pick.strip_prefix("monitor:").and_then(|n| n.parse::<i32>().ok()).unwrap_or(0))
    };
    // Scaling happens on the graphics chip, which old computers have to spare
    let (w, h, fps) = (tier.w, tier.h, tier.fps);
    let text = format!(
        "d3d11screencapturesrc {what} show-cursor=true ! video/x-raw(memory:D3D11Memory),framerate={fps}/1 ! d3d11convert add-borders=true ! \
         video/x-raw(memory:D3D11Memory),format=NV12,width={w},height={h},pixel-aspect-ratio=1/1 ! d3d11download ! {}",
        video_tail(w, h, fps)
    );
    let mut running = launch(&text, Some(video), None)?;
    running.may_idle = true;
    Ok(running)
}

#[cfg(windows)]
fn computer(ctx: &Context, sound: Samples) -> Result<Running, String> {
    use std::sync::atomic::Ordering::Relaxed;
    let sound = std::sync::Arc::new(sound);
    let open = |extra: &str| {
        let s = sound.clone();
        launch(&format!("wasapi2src loopback=true {extra} ! queue ! {}", sound_tail(false)), None, Some(Box::new(move |b| s(b))))
    };
    // Newer Windows can leave out what this app plays itself; older versions record everything
    let without_us = format!("loopback-mode=exclude-process-tree loopback-target-pid={}", std::process::id());
    if let Ok(r) = open(&without_us) {
        ctx.hears_itself.store(false, Relaxed);
        return Ok(r);
    }
    ctx.hears_itself.store(true, Relaxed);
    open("").map_err(|_| "Can't record this computer's sound.".into())
}

// ---------- macOS ----------

#[cfg(target_os = "macos")]
pub fn screens() -> Vec<Choice> {
    // whole screens first, so a new setup doesn't start on some random window
    let count = crate::mac_capture::displays().len().max(1);
    let mut all: Vec<Choice> =
        (0..count).map(|i| Choice { id: format!("monitor:{i}"), name: format!("Whole screen {}", i + 1) }).collect();
    all.extend(crate::mac_capture::window_names().into_iter().map(|n| Choice { id: format!("window:{n}"), name: n }));
    all
}

#[cfg(target_os = "macos")]
fn screen(pick: &str, _: &str, tier: Tier, _: &Context, video: Samples) -> Result<Running, String> {
    if !crate::mac_capture::allowed(true) {
        return Err("Allow Onair in System Settings, Privacy & Security, Screen Recording, then restart it. Already on? Switch it off and on again.".into());
    }
    let target = crate::mac_capture::target(pick, tier.w, tier.h)?;
    let text = format!(
        "appsrc name=screen is-live=true format=time do-timestamp=true max-buffers=2 leaky-type=downstream \
         caps=\"video/x-raw,format=NV12,width={},height={},framerate={}/1,pixel-aspect-ratio=1/1\" ! {}",
        target.w, target.h, tier.fps, video_tail(tier.w, tier.h, tier.fps)
    );
    let pipeline: gst::Pipeline = gst::parse::launch(&text).map_err(|e| e.to_string())?.downcast().map_err(|_| "not a pipeline")?;
    let src: app::AppSrc = pipeline.by_name("screen").and_then(|e| e.downcast().ok()).expect("named above");
    attach(&pipeline, "video", video);
    pipeline.set_state(gst::State::Playing).map_err(|_| "Can't show the screen.")?;
    let capture = target.start(src, tier.fps)?;
    // a still screen sends no new pictures; that is not a lost connection
    Ok(Running { pipeline, may_idle: true, keep: vec![Box::new(capture)] })
}

/// GStreamer can't record the Mac's own sound; cpal can, from macOS 14.6.
#[cfg(target_os = "macos")]
fn computer(ctx: &Context, sound: Samples) -> Result<Running, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    ctx.hears_itself.store(true, std::sync::atomic::Ordering::Relaxed);
    let no = || "Recording this Mac's sound needs macOS 14.6 or newer, and permission in System Settings.".to_string();
    let speaker = cpal::default_host().default_output_device().ok_or_else(no)?;
    let config = speaker.default_output_config().map_err(|_| no())?.config();
    let pipeline: gst::Pipeline = gst::parse::launch(&format!(
        "appsrc name=in is-live=true format=time do-timestamp=true caps=\"audio/x-raw,format=F32LE,rate={},channels={},layout=interleaved\" ! queue ! {}",
        config.sample_rate, config.channels, sound_tail(false)
    ))
    .map_err(|e| e.to_string())?
    .downcast()
    .map_err(|_| "not a pipeline")?;
    let src: app::AppSrc = pipeline.by_name("in").and_then(|e| e.downcast().ok()).expect("named above");
    let stream = speaker
        .build_input_stream(
            config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let raw: Vec<u8> = data.iter().flat_map(|s| s.to_le_bytes()).collect();
                let _ = src.push_buffer(gst::Buffer::from_mut_slice(raw));
            },
            |e| eprintln!("computer sound: {e}"),
            None,
        )
        .map_err(|_| no())?;
    stream.play().map_err(|_| no())?;
    let mut running = play(pipeline, None, Some(sound))?;
    running.keep.push(Box::new(stream));
    Ok(running)
}

// ---------- for trying the app without devices ----------

fn fake_source(spec: &Spec, video: Samples, sound: Samples) -> Result<Running, String> {
    let picture = |pattern: &str, w, h, fps| format!("videotestsrc is-live=true pattern={pattern} ! video/x-raw,framerate={fps}/1 ! {}", video_tail(w, h, fps));
    match spec {
        Spec::Screen { tier, .. } => launch(&picture("smpte", tier.w, tier.h, tier.fps), Some(video), None),
        Spec::Phone { tier, hear, .. } => launch(
            &format!("{} audiotestsrc is-live=true freq=330 volume=0.1 ! {}", picture("ball", tier.w, tier.h, tier.fps), sound_tail(*hear)),
            Some(video),
            Some(sound),
        ),
        Spec::Camera { w, h, fps, .. } => launch(&picture("circular", *w, *h, *fps), Some(video), None),
        Spec::Mic { .. } => launch(&format!("audiotestsrc is-live=true wave=ticks volume=0.8 ! {}", sound_tail(false)), None, Some(sound)),
        _ => launch(&format!("audiotestsrc is-live=true freq=220 volume=0.1 ! {}", sound_tail(false)), None, Some(sound)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn finds_the_sound_of_a_capture_card() {
        let sounds: Vec<String> = ["USB Microphone", "USB Digital Audio", "Cam Link 4K", "Webcam C920"].map(String::from).into();
        assert_eq!(card_sound("Cam Link 4K", &sounds, "").as_deref(), Some("Cam Link 4K"));
        assert_eq!(card_sound("USB Video", &sounds, "").as_deref(), Some("USB Digital Audio"));
        assert_eq!(card_sound("Cam Link 4K", &sounds, "Cam Link 4K"), None);
        assert!(looks_like_card("USB Video") && !looks_like_card("Integrated Webcam"));
    }

    #[test]
    fn picks_a_smooth_camera_setting_over_a_big_one() {
        gst::init().unwrap();
        let caps = gst::Caps::from_str(
            "video/x-raw,format=YUY2,width=1920,height=1080,framerate=5/1; \
             video/x-raw,format=YUY2,width=640,height=480,framerate=30/1; \
             image/jpeg,width=1920,height=1080,framerate=[1/1,60/1]",
        )
        .unwrap();
        let best = best_caps(&caps, 1280, 720, 30).unwrap();
        let s = best.structure(0).unwrap();
        assert_eq!((s.name().as_str(), s.get::<gst::Fraction>("framerate").unwrap()), ("image/jpeg", gst::Fraction::new(30, 1)));
        // no decoding when a small wide setting exists
        let mut caps = caps;
        caps.merge(gst::Caps::from_str("video/x-raw,format=YUY2,width=640,height=360,framerate=30/1").unwrap());
        let best = best_caps(&caps, 640, 360, 30).unwrap();
        assert_eq!(best.structure(0).unwrap().name(), "video/x-raw");
    }

    #[test]
    fn what_plays_out_loud_can_be_muted() {
        gst::init().unwrap();
        let bin = gst::parse::bin_from_description(&sound_tail(true), true).unwrap();
        bin.by_name("ear").unwrap().set_property("mute", true);
    }

    #[test]
    fn a_small_camera_picture_keeps_its_wide_shape() {
        gst::init().unwrap();
        let size = |caps: &str| {
            let best = best_caps(&gst::Caps::from_str(caps).unwrap(), 320, 180, 30).unwrap();
            let s = best.structure(0).unwrap();
            (s.get::<i32>("width").unwrap(), s.get::<i32>("height").unwrap())
        };
        // what a MacBook offers
        let mac = "video/x-raw,format=NV12,width=640,height=480,framerate=30/1; video/x-raw,format=NV12,width=1552,height=1552,framerate=30/1; \
                   video/x-raw,format=NV12,width=1280,height=720,framerate=30/1; video/x-raw,format=NV12,width=1920,height=1080,framerate=30/1";
        assert_eq!(size(mac), (1280, 720));
        // smoothness still comes first, and a camera without a wide setting still works
        assert_eq!(size("video/x-raw,width=640,height=480,framerate=30/1; video/x-raw,width=1280,height=720,framerate=10/1"), (640, 480));
        assert_eq!(size("video/x-raw,width=640,height=480,framerate=30/1"), (640, 480));
    }
}
