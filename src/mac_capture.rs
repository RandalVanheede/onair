//! Records one window or a whole screen with macOS's ScreenCaptureKit (macOS 12.3 and newer).
//! It scales on the graphics chip, so a Retina screen costs the processor next to nothing.
use block2::RcBlock;
use gstreamer as gst;
use gstreamer_app as app;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput,
    SCStreamOutputType, SCWindow,
};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc;
use std::time::Duration;

const NV12: u32 = u32::from_be_bytes(*b"420v");

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(max: u32, list: *mut u32, count: *mut u32) -> i32;
}

/// Without permission a capture starts fine and then never sends a picture, so this is checked first.
pub fn allowed(ask: bool) -> bool {
    // macOS keeps answering "no" until the app restarts, even after a yes, so asking at every retry never ends
    static ASKED: AtomicBool = AtomicBool::new(false);
    // no arguments and no pointers; asking shows macOS's own question
    unsafe { CGPreflightScreenCaptureAccess() || (ask && !ASKED.swap(true, Relaxed) && CGRequestScreenCaptureAccess()) }
}

pub fn displays() -> Vec<u32> {
    let (mut list, mut count) = ([0u32; 8], 0);
    // writes at most 8 ids into a list that holds 8
    let found = unsafe { CGGetActiveDisplayList(8, list.as_mut_ptr(), &mut count) } == 0;
    list[..if found { count.min(8) as usize } else { 0 }].to_vec()
}

/// A snapshot that nothing changes afterwards, so it may move between threads.
struct Content(Retained<SCShareableContent>);
unsafe impl Send for Content {}

fn content() -> Option<Content> {
    let (send, got) = mpsc::channel();
    let done = RcBlock::new(move |found: *mut SCShareableContent, _: *mut NSError| {
        // macOS hands us a valid object or nothing
        let _ = send.send(unsafe { Retained::retain(found) }.map(Content));
    });
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &done) };
    got.recv_timeout(Duration::from_secs(5)).ok().flatten()
}

pub struct Window {
    /// "App: title"
    pub name: String,
    window: Retained<SCWindow>,
}

/// Other apps' real windows, including full-screen ones on their own desktop.
fn real_windows(content: &SCShareableContent) -> Vec<Window> {
    let mut found: Vec<(bool, Window)> = unsafe { content.windows() }
        .iter()
        .filter_map(|window| unsafe {
            let title = window.title()?.to_string();
            let owner = window.owningApplication()?;
            let app = owner.applicationName().to_string();
            let size = window.frame().size;
            let real = window.windowLayer() == 0
                && !title.is_empty()
                && !app.is_empty()
                && owner.processID() != std::process::id() as i32
                && size.width >= 200.0
                && size.height >= 150.0;
            real.then(|| (!window.isOnScreen(), Window { name: format!("{app}: {title}"), window: window.clone() }))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    found.into_iter().map(|w| w.1).collect()
}

pub fn window_names() -> Vec<String> {
    if !allowed(false) {
        return vec![];
    }
    content().map(|c| real_windows(&c.0).into_iter().map(|w| w.name).collect()).unwrap_or_default()
}

/// The largest picture of this shape that fits. GStreamer pads NV12 rows to 4 bytes and shows
/// leftover memory when a frame is too short for that, so the width divides by 4.
fn fit(w: f64, h: f64, max_w: usize, max_h: usize) -> (usize, usize) {
    let scale = (max_w as f64 / w.max(1.0)).min(max_h as f64 / h.max(1.0));
    let step = |v: f64, max: usize, by: usize| (v.round() as usize).clamp(by, max) / by * by;
    (step(w * scale, max_w, 4), step(h * scale, max_h, 2))
}

struct Out {
    src: app::AppSrc,
    w: usize,
    h: usize,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "OnairScreenSink"]
    #[ivars = Out]
    struct Sink;

    unsafe impl NSObjectProtocol for Sink {}

    unsafe impl SCStreamOutput for Sink {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn frame(&self, _: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen {
                self.push(sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for Sink {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, error: &NSError) {
            eprintln!("screen capture stopped: {}", error.localizedDescription());
            // ends the pipeline, which makes the app open it again
            let _ = self.ivars().src.end_of_stream();
        }
    }
);

impl Sink {
    fn new(out: Out) -> Retained<Self> {
        let this = Self::alloc().set_ivars(out);
        unsafe { msg_send![super(this), init] }
    }

    fn push(&self, sample: &CMSampleBuffer) {
        let Out { src, w, h } = self.ivars();
        // "nothing changed" messages carry no picture
        let Some(image) = (unsafe { sample.image_buffer() }) else { return };
        if unsafe { CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) } != 0 {
            return;
        }
        let mut data = vec![0u8; w * h * 3 / 2];
        let mut at = 0;
        // NV12: brightness, then the two colours side by side at half the height
        for (plane, rows) in [(0, *h), (1, h / 2)] {
            let base = CVPixelBufferGetBaseAddressOfPlane(&image, plane) as *const u8;
            let stride = CVPixelBufferGetBytesPerRowOfPlane(&image, plane);
            let bytes = CVPixelBufferGetWidthOfPlane(&image, plane) * (plane + 1);
            if base.is_null() || bytes < *w || stride < *w || CVPixelBufferGetHeightOfPlane(&image, plane) < rows {
                break;
            }
            for row in 0..rows {
                // inside the locked plane: row and width were checked against its size just above
                let line = unsafe { std::slice::from_raw_parts(base.add(row * stride), *w) };
                data[at..at + w].copy_from_slice(line);
                at += w;
            }
        }
        unsafe { CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) };
        if at == data.len() {
            let _ = src.push_buffer(gst::Buffer::from_mut_slice(data));
        }
    }
}

/// A running capture; stops when dropped.
pub struct Capture {
    stream: Retained<SCStream>,
    _sink: Retained<Sink>,
}

// SCStream may be stopped from any thread
unsafe impl Send for Capture {}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub struct Target {
    filter: Retained<SCContentFilter>,
    /// size of the pictures it will send
    pub w: usize,
    pub h: usize,
}

/// `pick` is "monitor:N" or "window:App: title".
pub fn target(pick: &str, max_w: usize, max_h: usize) -> Result<Target, String> {
    let content = content().ok_or("macOS did not say which windows are open. Restart the app.")?;
    let (filter, (w, h)) = if let Some(name) = pick.strip_prefix("window:") {
        let mut all = real_windows(&content.0);
        // titles change while playing, so another window of the same app is good enough
        let app = name.split_once(": ").map_or(name, |n| n.0);
        let i = all
            .iter()
            .position(|w| w.name == name)
            .or_else(|| all.iter().position(|w| w.name.split_once(": ").is_some_and(|n| n.0 == app)))
            .ok_or_else(|| format!("{name} is not open."))?;
        let window = all.swap_remove(i).window;
        let size = unsafe { window.frame() }.size;
        let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
        (filter, fit(size.width, size.height, max_w, max_h))
    } else {
        let ids = displays();
        let n: usize = pick.strip_prefix("monitor:").and_then(|n| n.parse().ok()).unwrap_or(0);
        let id = *ids.get(n).ok_or("That screen is not connected.")?;
        let all = unsafe { content.0.displays() };
        let display = all.iter().find(|d| unsafe { d.displayID() } == id).ok_or("That screen is not connected.")?;
        let none = NSArray::new();
        let filter = unsafe { SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &none) };
        let size = unsafe { (display.width() as f64, display.height() as f64) };
        (filter, fit(size.0, size.1, max_w, max_h))
    };
    Ok(Target { filter, w, h })
}

impl Target {
    pub fn start(self, src: app::AppSrc, fps: u32) -> Result<Capture, String> {
        let no = |e: &NSError| format!("Can't record that: {}", e.localizedDescription());
        let sink = Sink::new(Out { src, w: self.w, h: self.h });
        let stream = unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(self.w);
            config.setHeight(self.h);
            config.setPixelFormat(NV12);
            config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            config.setShowsCursor(true);
            config.setQueueDepth(3);
            config.setScalesToFit(true);
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &self.filter,
                &config,
                Some(ProtocolObject::from_ref(&*sink)),
            )
        };
        let queue = dispatch2::DispatchQueue::new("onair.screen", None);
        unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*sink),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
        }
        .map_err(|e| no(&e))?;
        let (send, got) = mpsc::channel();
        let done = RcBlock::new(move |error: *mut NSError| {
            // a valid error object, or nothing when it worked
            let _ = send.send(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        let capture = Capture { stream, _sink: sink };
        match got.recv_timeout(Duration::from_secs(6)) {
            Ok(None) => Ok(capture),
            Ok(Some(e)) => Err(format!("Can't record that: {e}")),
            Err(_) => Err("macOS did not start the recording. Restart the app.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_shape_of_a_window() {
        assert_eq!(fit(1440.0, 900.0, 1920, 1080), (1728, 1080));
        assert_eq!(fit(3000.0, 1000.0, 1280, 720), (1280, 426));
        // an empty size must never become 0, which no encoder accepts
        assert_eq!(fit(0.0, 0.0, 1280, 720), (4, 2));
        for w in 200..3000 {
            let (w, h) = fit(w as f64, 900.0, 1920, 1080);
            assert!(w % 4 == 0 && h % 2 == 0 && w <= 1920 && h <= 1080, "{w}x{h}");
        }
    }
}
