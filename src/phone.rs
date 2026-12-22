//! Shows an Android phone through scrcpy's server, over USB. The tools are fetched once, from scrcpy's own release.
use crate::encoder::Tier;
use gstreamer as gst;
use gstreamer_app as app;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// The server only talks to a client of exactly its own version, so this stays pinned.
const VERSION: &str = "5.1";
const REMOTE: &str = "/data/local/tmp/onair-scrcpy.jar";

/// scrcpy's download for this computer and its SHA-256, from the release page.
fn download() -> Option<(&'static str, &'static str)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("scrcpy-linux-x86_64-v5.1.tar.gz", "2baf9aa7ce484f23fea9acde48dc9d339a271c04ba36df301a6741ffa96e769e"),
        ("macos", "aarch64") => ("scrcpy-macos-aarch64-v5.1.tar.gz", "7b7a3323ab4936bcfee60b4312c58406a8367339f528f5d3a0b871798a8eaa26"),
        ("macos", "x86_64") => ("scrcpy-macos-x86_64-v5.1.tar.gz", "54a6b3184c72d6fb1a0dda7cb1f38cc6c83ea76f1d8d5ff221fe1a6870a2af93"),
        ("windows", "x86_64") => ("scrcpy-win64-v5.1.zip", "c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4"),
        ("windows", "aarch64") => ("scrcpy-winarm64-v5.1.zip", "d8ef91552640f896fd79a8d09e0ed7b8dac7fc43263e26e4203b680c7a287ddc"),
        _ => return None,
    })
}

fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window
    c
}

pub struct Tools {
    adb: PathBuf,
    server: PathBuf,
}

/// Downloads and unpacks scrcpy's tools unless they are already there.
pub fn tools(dir: &Path, rt: &tokio::runtime::Handle, status: &dyn Fn(&str)) -> Result<Tools, String> {
    let home = dir.join(format!("scrcpy-{VERSION}"));
    let adb = if cfg!(windows) { "adb.exe" } else { "adb" };
    let find = || {
        let inner = std::fs::read_dir(&home).ok()?.flatten().map(|e| e.path()).find(|p| p.join("scrcpy-server").is_file())?;
        Some(Tools { adb: inner.join(adb), server: inner.join("scrcpy-server") }).filter(|t| t.adb.is_file())
    };
    if let Some(t) = find() {
        return Ok(t);
    }
    status("Getting the phone tools (one time, about 18 MB)…");
    let (file, sum) = download().ok_or("Phones are not supported on this kind of computer yet.")?;
    let url = format!("https://github.com/Genymobile/scrcpy/releases/download/v{VERSION}/{file}");
    let offline = |e: reqwest::Error| {
        eprintln!("phone tools: {e}");
        "Could not download the phone tools. Check your internet connection.".to_string()
    };
    let raw = rt.block_on(async {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(offline)?;
        client.get(&url).send().await.and_then(|r| r.error_for_status()).map_err(offline)?.bytes().await.map_err(offline)
    })?;
    let got: String = Sha256::digest(&raw).iter().map(|b| format!("{b:02x}")).collect();
    if got != sum {
        return Err("The phone tools download was damaged. Try again.".into());
    }
    let broken = |e: std::io::Error| format!("Could not save the phone tools: {e}");
    let tmp = dir.join("scrcpy-unpack");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(broken)?;
    std::fs::write(tmp.join(file), &raw).map_err(broken)?;
    // tar comes with Linux, macOS and Windows 10+, where it opens zip files too
    let ok = command(Path::new("tar")).arg("-xf").arg(file).current_dir(&tmp).status().map_err(broken)?.success();
    let _ = std::fs::remove_file(tmp.join(file));
    if !ok {
        return Err("Could not unpack the phone tools.".into());
    }
    let _ = std::fs::remove_dir_all(&home);
    std::fs::rename(&tmp, &home).map_err(broken)?;
    find().ok_or_else(|| "The phone tools are incomplete. Try again.".into())
}

struct Adb {
    path: PathBuf,
    serial: String,
    /// marker file: this phone's "do not disturb" is still ours to switch off
    silenced: PathBuf,
}

impl Adb {
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut c = command(&self.path);
        if !self.serial.is_empty() {
            c.args(["-s", &self.serial]);
        }
        let out = c.args(args).stdin(Stdio::null()).output().map_err(|e| format!("The phone tools don't start: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn unsilence(&self) {
        if self.silenced.is_file() && self.run(&["shell", "cmd", "notification", "set_dnd", "off"]).is_ok() {
            let _ = std::fs::remove_file(&self.silenced);
        }
    }
}

/// What `adb devices` says, as a serial number or as advice.
fn pick_phone(list: &str) -> Result<String, &'static str> {
    let phones: Vec<(&str, &str)> = list.lines().skip(1).filter_map(|l| l.split_once('\t')).collect();
    if let Some((serial, _)) = phones.iter().find(|p| p.1.trim() == "device") {
        return Ok(serial.to_string());
    }
    Err(match phones.first().map(|p| p.1.trim()) {
        Some("unauthorized") => "Look at your phone and tap \"Allow\".",
        Some(s) if s.starts_with("no permissions") => "This computer may not use the phone. Unplug it and plug it in again.",
        Some(_) => "The phone is not answering. Unplug it and plug it in again.",
        None => "Plug in your phone with a USB cable and turn on USB debugging.",
    })
}

pub struct Link {
    adb: Adb,
    server: Child,
    video: TcpStream,
    audio: Option<TcpStream>,
    port: String,
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.video.shutdown(std::net::Shutdown::Both);
        if let Some(a) = &self.audio {
            let _ = a.shutdown(std::net::Shutdown::Both);
        }
        self.adb.unsilence();
        let _ = self.adb.run(&["forward", "--remove", &format!("tcp:{}", self.port)]);
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

pub fn connect(
    dir: &Path,
    quiet: bool,
    tier: Tier,
    status: &dyn Fn(&str),
    cancelled: &dyn Fn() -> bool,
) -> Result<Link, String> {
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let tools = tools(dir, rt.handle(), status)?;
    let mut adb = Adb { path: tools.adb, serial: String::new(), silenced: PathBuf::new() };
    adb.serial = pick_phone(&adb.run(&["devices"])?).map_err(String::from)?;
    let id: String = adb.serial.chars().filter(char::is_ascii_alphanumeric).collect();
    adb.silenced = dir.join(format!("quiet-{id}"));
    adb.unsilence(); // left over from an unplugged cable or a crash
    status("Connecting to your phone…");
    let sdk: u32 = adb.run(&["shell", "getprop", "ro.build.version.sdk"])?.parse().unwrap_or(0);
    adb.run(&["push", &tools.server.to_string_lossy(), REMOTE])?;
    let scid = rand::random::<u32>() >> 1;
    let port = adb.run(&["forward", "tcp:0", &format!("localabstract:scrcpy_{scid:08x}")])?;
    let sound = sdk >= 30;
    let mut args: Vec<String> = ["shell", &format!("CLASSPATH={REMOTE}"), "app_process", "/", "com.genymobile.scrcpy.Server", VERSION]
        .map(String::from)
        .into();
    args.extend([
        format!("scid={scid:08x}"),
        "log_level=warn".into(),
        "tunnel_forward=true".into(),
        "control=false".into(),
        "raw_stream=true".into(),
        // after raw_stream, which turns it off: it tells us when the phone is really listening
        "send_dummy_byte=true".into(),
        "video_codec=h264".into(),
        format!("video_bit_rate={}", if tier.h > 720 { 8_000_000 } else { 4_000_000 }),
        format!("max_size={}", tier.w),
        format!("max_fps={}", tier.fps),
        format!("audio={sound}"),
        "audio_codec=raw".into(),
    ]);
    if sdk >= 33 {
        // keeps playing on the phone too
        args.extend(["audio_source=playback".into(), "audio_dup=true".into()]);
    }
    let server = command(&adb.path)
        .args(["-s", &adb.serial])
        .args(&args)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("The phone tools don't start: {e}"))?;
    // From here Link cleans up whatever happens next
    let deadline = Instant::now() + Duration::from_secs(12);
    let address = format!("127.0.0.1:{port}");
    let fail = |mut server: Child, text: &str| {
        let _ = server.kill();
        let _ = server.wait();
        let _ = adb.run(&["forward", "--remove", &format!("tcp:{port}")]);
        Err(text.to_string())
    };
    let video = loop {
        // adb accepts before the phone does and then hangs up, so only the first byte proves it works
        if let Ok(mut s) = TcpStream::connect(&address) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
            if s.read_exact(&mut [0u8; 1]).is_ok() {
                break s;
            }
        }
        if cancelled() || Instant::now() > deadline {
            return fail(server, "The phone did not start sharing. Unlock it and try again.");
        }
        std::thread::sleep(Duration::from_millis(150));
    };
    let _ = video.set_read_timeout(None);
    let audio = if sound { TcpStream::connect(&address).ok() } else { None };
    let quiet = quiet && sdk >= 28 && adb.run(&["shell", "settings", "get", "global", "zen_mode"]).is_ok_and(|z| z == "0");
    // marked first, so a crash in between still gets undone
    if quiet && std::fs::write(&adb.silenced, "").is_ok() && adb.run(&["shell", "cmd", "notification", "set_dnd", "priority"]).is_err() {
        let _ = std::fs::remove_file(&adb.silenced);
    }
    Ok(Link { adb, server, video, audio, port })
}

impl Link {
    pub fn has_sound(&self) -> bool {
        self.audio.is_some()
    }

    /// Moves the phone's picture and sound into the pipeline until either side stops.
    pub fn pump(self, h264: app::AppSrc, pcm: app::AppSrc) -> Self {
        let feed = |stream: &TcpStream, to: app::AppSrc, block: usize| {
            let Ok(mut stream) = stream.try_clone() else { return };
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                let mut have = 0;
                while let Ok(n) = stream.read(&mut buf[have..]) {
                    if n == 0 {
                        break;
                    }
                    have += n;
                    // only whole sound samples; the rest waits for the next round
                    let whole = have - have % block;
                    if whole > 0 {
                        if to.push_buffer(gst::Buffer::from_mut_slice(buf[..whole].to_vec())).is_err() {
                            break;
                        }
                        buf.copy_within(whole..have, 0);
                        have -= whole;
                    }
                }
                let _ = to.end_of_stream();
            });
        };
        feed(&self.video, h264, 1);
        match &self.audio {
            Some(a) => feed(a, pcm, 4),
            // Android 10 and older send no sound; unplugging is only noticed once every input has ended
            None => drop(pcm.end_of_stream()),
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_phone_without_sound_still_ends_when_unplugged() {
        use gst::prelude::*;
        gst::init().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let video = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let phone = listener.accept().unwrap().0;
        let pipeline: gst::Pipeline =
            gst::parse::launch("appsrc name=h264 ! fakesink appsrc name=pcm ! fakesink").unwrap().downcast().unwrap();
        let src = |n: &str| pipeline.by_name(n).and_then(|e| e.downcast::<app::AppSrc>().ok()).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let adb = Adb { path: "true".into(), serial: String::new(), silenced: PathBuf::new() };
        let link = Link { adb, server: Command::new("true").spawn().unwrap(), video, audio: None, port: "0".into() };
        let _link = link.pump(src("h264"), src("pcm"));
        drop(phone); // the cable is pulled
        let ended = pipeline.bus().unwrap().timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos]);
        let _ = pipeline.set_state(gst::State::Null);
        assert!(ended.is_some());
    }

    #[test]
    fn explains_what_to_do_with_the_phone() {
        assert!(pick_phone("List of devices attached\n").unwrap_err().starts_with("Plug in"));
        assert!(pick_phone("List of devices attached\nabc\tunauthorized\n").unwrap_err().contains("Allow"));
        assert_eq!(pick_phone("List of devices attached\nx\toffline\nabc\tdevice\n").unwrap(), "abc");
    }
}
