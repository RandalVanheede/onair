# Onair

Go live on Twitch, YouTube or any RTMP site, or record, without learning streaming software. Choose **PC game**, **Android phone**, **Console** or **Just me**,
then **Go live**. Quality, encoder, sound mixing and reconnecting are automatic.

Includes the Emote Deck features, drawn straight into the picture (no browser sources): emotes with sound and chat
commands, a PNGtuber avatar, stream screens, a top bar with newest follower / sub / cheer, and a phone remote.

## Status

| | Linux | Windows | macOS |
|---|---|---|---|
| Compiles | yes | type-checked only | type-checked only |
| Unit tests | pass | not run | not run |
| Streaming, recording | tested with test sources, to a local server and to a file | not tested | not tested |

Not tested anywhere yet: real Twitch login, streaming to Twitch, YouTube or another real site, a real capture card, camera, microphone or Android phone,
game capture, computer sound, hotkeys.

## Run from source (Ubuntu)

    sudo apt install libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libwebkit2gtk-4.1-dev libxdo-dev libssl-dev \
      gstreamer1.0-plugins-{base,good,bad,ugly} gstreamer1.0-libav gstreamer1.0-pipewire gstreamer1.0-pulseaudio
    cargo run --release

`cargo test` runs the self-checks. Packages for all three systems are built by `.github/workflows/build.yml`
(not run yet).

## Build on a Mac

Needs `xcode-select --install` and Rust. Installs GStreamer (asks for your password), makes `Onair.app`:

    bash scripts/build-mac.sh

macOS asks for the microphone, camera and screen once. Restart the app after allowing the screen. A new build keeps
the permissions, unless its signature changes (for example your first Apple certificate).

## Build on Windows

Not tried on a real PC yet. Needs Rust (https://rustup.rs; say yes when it offers the Visual Studio C++ build tools).
Installs GStreamer (asks for permission) and Inno Setup, makes a folder `Onair` and an installer, `Onair-setup.exe`:

    powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1

`Onair-setup.exe` is the one file to give to other people (64-bit Windows 10 or 11). It installs for one user, without an
administrator, puts Onair in the Start menu, and adds Microsoft WebView2 when the PC lacks it. A newer one installs over the
old one. Uninstalling keeps the settings in `%APPDATA%\Onair`. It is not signed, so Windows can warn about an unknown
publisher: **More info, Run anyway**.

## Tour

After the first choice of what to show, a tour walks past everything the app can do. It can be skipped, and taken again with
**More, Take the tour**. The stops are the list `TOUR` in `ui/index.html`: a new feature needs a stop there.

## Updates

**More, Check for updates** asks GitHub for the newest release, only when you press it. A copy made by the Windows installer then
downloads the new `Onair-setup.exe`, checks it against the checksum GitHub gives, closes, updates and opens again; not while
streaming or recording. Other copies open the download page. To release a version: change `version` in `Cargo.toml`, build
once so `Cargo.lock` follows, commit, and push a tag with the same number, like `v0.2.0`.

## Trying it without devices or Twitch

`ONAIR_FAKE=1` replaces every source with test pictures and tones. `ONAIR_RTMP=rtmp://...` streams somewhere else.
`ONAIR_DATA` moves the settings folder. `cargo run --no-default-features` runs without a window and prints a link.

## Where things are

| File | Does |
|---|---|
| `src/engine.rs` | keeps sources running, mixes, feeds stream and preview |
| `src/sources.rs`, `src/phone.rs` | capture per system, Android phone |
| `src/stream.rs`, `src/encoder.rs` | sending to a streaming site or a file, choosing quality |
| `src/sound.rs` | sound filters |
| `src/overlay.rs`, `src/alerts.rs` | emotes, avatar, screens, alerts |
| `src/art.rs` | the drawings: mascot, icons, top bar, border |
| `src/twitch.rs`, `src/tips.rs` | Twitch, tips from Streamlabs |
| `src/server.rs` | the app's page and phone remote |
| `src/update.rs` | finding and installing a newer version |
| `ui/` | what the user sees |
| `assets/` | the app icon; Windows uses `onair.ico`, made from the two drawings |

## Windows

The picture always stays in sight. The controls have a window of their own, or sit beside the picture: **More, Controls in a
window of their own**. With a vertical picture, both pictures show side by side. The title bar is drawn by the page
(`ui/index.html`, `src/window.rs`); a Mac keeps its own three buttons.

## Video encoder

Chosen by trying them at the start: NVIDIA, AMD, Intel, then the processor. **More, Quality, Video made by** puts another one
first; when that one doesn't work or is too slow, the app takes the next. Not while streaming or recording. Choosing between
real graphics cards is not tried yet.

## Recording

**Record** works with or without going live, and keeps going when the internet drops. Files are MKV, in `Onair` in your
videos folder, at twice the stream's bitrate. A crash loses about the last second. QuickTime and iPhones don't open MKV; to
make an MP4 without losing quality: `ffmpeg -i in.mkv -c copy out.mp4`. When the quality goes down by itself,
recording continues in a new file.

## Scenes

Off by default: **More, Build my own scenes**. Then the Scenes page places the main picture, more cameras and windows,
pictures and text. Only the scene on air and the one coming next use the computer. A new scene shows once everything in it
has a picture, after 10 seconds at most, so viewers see no black gap.

## Alerts

Off by default: **Alerts, Show alerts**. Followers, subs, cheers, power-ups, raids, watch streaks and charity donations from
Twitch each get a card at the top of the picture, one at a time, with your own sound if you add one. A login from an older
version has to log out and in once for watch streaks and charity donations. Tips come from Streamlabs once you paste your Socket API token on the
same page. Not tried with real Twitch or Streamlabs events yet.

## Vertical picture

Off by default: **More, Make a vertical picture too**. The Vertical page then has a second picture, 720x1280, with its own
layout: start from one of three, drag and stretch things, choose what part of the game stays. It is recorded to a file of
its own ("... vertical.mkv"), and can go live on YouTube or another site together with your normal stream. A Twitch test
never starts it, because the other site has viewers. It takes a second encoder; when the computer can't keep up, the
vertical picture loses quality first. Not possible yet: both on the same Twitch channel, and a layout per scene.

## Border

Pick **Border** under "Viewers see": the game plays in a smaller window, with the top bar and artwork around it. Size and shape
are on the Screens page. A scene can bring the border (or another screen) with it, with its own window shape. In the vertical
picture the game goes under the bar, with the next video of that layout, usually the camera, below it.

## Phone remote

**More, Phone as remote** shows a code to scan. The phone then switches scenes and screens, mutes the microphone and fires emotes; it
cannot go live or change settings. The gear sets how many emote buttons fit, apart for upright and sideways. It is plain HTTP on
your own network, so only turn it on where you trust the network. "Disconnect all phones" makes the old code useless.

## Shortcuts

**More, See and change shortcuts** lists a key for everything: going live, recording, muting, screens, scenes, emotes and what is
shown. Only muting (Ctrl+Shift+M) and the first ten emotes (Ctrl+Shift+1 to 0) have one from the start. They work during a game
too, except on Wayland.

## Mixer

Off by default: **More, Mix the sound myself**. Then the Sound page has a volume and mute for every sound, up to three extra
microphones, and two filters: silence what is too quiet, and even out loud and quiet. Recordings can keep every sound on its
own track, after the whole mix on track 1. What is muted, or silent during a stream screen, is silent there too.

## Known limits

- While you hear the console or phone on this computer *and* its sound is streamed, viewers get that copy. Mute works then,
  but the game's volume, filters and own track don't.
- Separate tracks are chosen when a recording starts; something added later is only in the mix.
- Recording while live encodes twice: light with a graphics chip that encodes, about double the processor work without one.
  If that is too much, the quality goes down for both, and viewers see a short reconnect. It stays down until you restart the app.
- No browser sources, plugins, virtual camera or replay buffer like OBS.
- Scenes: every camera and window is 16:9, others get black bars; there is no cropping. GIFs stand still. Sound does not
  change with the scene. Making a camera or window wider than a quarter or half of the picture opens it again, so it is gone for a moment.
- Chat, title and the test stream are Twitch only.
- On Wayland the system asks which window to record, and global hotkeys only work while the app has focus.
- Console party chat needs a cable; software can't take it from the controller.
- "Let me hear myself" is off whenever the computer's sound is streamed and can't leave this app out (always in PC game mode on Linux and macOS): viewers would hear you twice, even when muted.
- Recording a screen or window on macOS needs 12.3 or newer.
- Computer sound on macOS needs 14.6 or newer.
- The app records everything the computer plays, including Discord.

## Licence

GPL-3.0, see `LICENSE`. The Windows installer also holds GStreamer 1.28.9 with its plugins, among them x264 and FFmpeg, each under
its own licence; their source is at https://gstreamer.freedesktop.org/src/ and https://gitlab.freedesktop.org/gstreamer/cerbero.
The Fraunhofer AAC encoder is left out, because its licence does not go together with the GPL. The fonts have the Open Font
License, see `ui/`.
