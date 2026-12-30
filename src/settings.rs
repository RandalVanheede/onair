//! Everything the user can set, saved as one settings.json. Values are clamped on load and on every change.
use crate::art::SHAPES;
use crate::overlay::Screen;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub const ANIMATIONS: &[&str] = &[
    "none", "shake", "bounce", "spin", "spin-slow", "pulse", "heartbeat", "wobble", "jelly", "swing", "grow", "shrink",
    "zoom", "float", "walk", "run", "fly-by", "throw", "drop", "peek", "spiral-out",
];
pub const MOTIONS: &[&str] =
    &["bounce", "hop", "jelly", "squash", "bob", "tilt", "nod", "pop", "shake", "float", "dance", "none"];
const POSITIONS: &[&str] = &[
    "center", "random", "top", "bottom", "left", "right", "top-left", "top-right", "bottom-left", "bottom-right",
];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Game,
    Phone,
    Console,
    Me,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    Twitch,
    Youtube,
    Other,
}

/// Every input of the sound mixer. The lines are extra microphones, only used with the mixer page.
pub const LINES: [&str; 3] = ["line1", "line2", "line3"];
pub const INPUTS: [&str; 8] = ["mic", "sound", "computer", "effects", "alerts", LINES[0], LINES[1], LINES[2]];

/// What the mixer page adds to one input.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Strip {
    /// only for lines: the device, "" = not used
    pub name: String,
    /// only for lines: remove noise
    pub clean: bool,
    /// only for effects, alerts and lines; the others have a volume without this page too
    pub volume: f64,
    pub mute: bool,
    /// silence everything quieter than this loudness, 0 = off
    pub gate: f32,
    /// bring loud and quiet closer together
    pub even: bool,
}

impl Default for Strip {
    fn default() -> Self {
        Self { name: String::new(), clean: true, volume: 100.0, mute: false, gate: 0.0, even: false }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub mode: Option<Mode>,
    /// "" = not chosen yet, "portal" (Linux asks), "monitor:<n>" or "window:<title>"
    pub screen: String,
    pub portal_token: String,
    pub card: String,
    pub camera: String,
    pub camera_on: bool,
    pub camera_corner: String,
    pub camera_size: f32,
    /// "" = the system's default microphone
    pub mic: String,
    pub clean_mic: bool,
    pub mic_volume: f64,
    pub game_volume: f64,
    pub computer_on: bool,
    pub computer_volume: f64,
    pub hear_game: bool,
    pub hear_mic: bool,
    /// who the streamer talks to on a console: "viewers", "discord" or "party"
    pub talk_to: String,
    pub quiet_phone: bool,
    /// scenes replace the fixed picture-plus-camera layout
    pub advanced: bool,
    pub scenes: Vec<Scene>,
    /// the id of the chosen one
    pub scene: String,
    /// use the mixer page
    pub mixing: bool,
    /// one strip for each of `INPUTS`
    pub mixer: BTreeMap<String, Strip>,
    /// also record every input apart
    pub split_tracks: bool,
    /// what Linux lets us record again without asking, per extra window
    pub portal_tokens: BTreeMap<String, String>,
    pub emotes: EmoteSettings,
    pub alerts: Alerts,
    pub tuber: Tuber,
    pub screens: Screens,
    pub site: Site,
    /// the address of a site we don't know, like rtmps://example.com/app
    pub server: String,
    /// for every site but Twitch, which gives us the key itself
    pub stream_key: String,
    /// Streamlabs' "Socket API Token"; with it, tips become alerts
    pub tip_token: String,
    /// a second picture, higher than it is wide
    pub vertical: Vertical,
    /// the video encoder to try first, from `encoder::CHOICES`; "" = the app chooses
    pub encoder: String,
    /// the controls get a window of their own, instead of a panel beside the picture
    pub controls_apart: bool,
    pub controls_open: bool,
    /// seen or skipped, so it does not start by itself again
    pub tour_done: bool,
    pub remote_on: bool,
    pub remote_key: String,
    pub link_key: String,
    /// what a key does, by action (see `is_action`)
    pub shortcuts: BTreeMap<String, Shortcut>,
}

/// Keys like "Control+Shift+KeyM": modifiers in the order of `MODIFIERS`, then the place of the key on the keyboard.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Shortcut {
    /// "" = none
    pub keys: String,
    /// what is printed on the key, where that differs per country
    pub label: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: None,
            screen: String::new(),
            portal_token: String::new(),
            card: String::new(),
            camera: String::new(),
            camera_on: false,
            camera_corner: "bottom-left".into(),
            camera_size: 25.0,
            mic: String::new(),
            clean_mic: true,
            mic_volume: 100.0,
            game_volume: 70.0,
            computer_on: false,
            computer_volume: 80.0,
            hear_game: false,
            hear_mic: false,
            talk_to: "viewers".into(),
            quiet_phone: true,
            advanced: false,
            scenes: vec![],
            scene: String::new(),
            mixing: false,
            mixer: BTreeMap::new(),
            split_tracks: false,
            portal_tokens: BTreeMap::new(),
            emotes: EmoteSettings::default(),
            alerts: Alerts::default(),
            tuber: Tuber::default(),
            screens: Screens::default(),
            site: Site::Twitch,
            server: String::new(),
            stream_key: String::new(),
            tip_token: String::new(),
            vertical: Vertical::default(),
            encoder: String::new(),
            controls_apart: true,
            controls_open: true,
            tour_done: false,
            remote_on: false,
            remote_key: random_key(),
            link_key: random_key(),
            shortcuts: default_shortcuts(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Scene {
    pub id: String,
    pub name: String,
    /// the first lies at the bottom
    pub items: Vec<Item>,
    /// what lies over it when it is chosen
    pub screen: Screen,
    /// its own window shapes for the border, "" = the usual one
    pub shape: String,
    pub tall_shape: String,
}

/// The vertical picture: what is in it, and where it goes. Its avatar, emotes and so on are those of the wide one.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Vertical {
    pub on: bool,
    /// the first lies at the bottom. Here a video fills its box and loses what sticks out, and a camera without
    /// a name is the one from the simple settings
    // shortcut: one layout for all scenes, give each scene its own when someone switches scenes a lot
    pub items: Vec<Item>,
    pub avatar: bool,
    pub emotes: bool,
    pub alerts: bool,
    pub bar: bool,
    /// recordings get a vertical file too
    pub record: bool,
    /// streams go to this site too
    pub live: bool,
    pub site: Site,
    pub server: String,
    pub stream_key: String,
}

impl Default for Vertical {
    fn default() -> Self {
        // the whole game in the middle over a blurred one, and the camera just above it
        let part = 0.3125; // about as high as 16:9 is at full width, and whole pixels
        let y = (1.0 - part) / 2.0;
        Self {
            on: false,
            items: vec![
                Item { blur: true, ..Item::default() },
                Item { y, h: part, ..Item::default() },
                Item { source: Source::Camera { name: String::new() }, y: y - part, h: part, ..Item::default() },
            ],
            avatar: true,
            emotes: true,
            alerts: true,
            bar: true,
            record: true,
            live: false,
            site: Site::Youtube,
            server: String::new(),
            stream_key: String::new(),
        }
    }
}

/// Something in a scene. Place and size are parts of the picture, 0 to 1.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub source: Source,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub hidden: bool,
    /// only in the vertical picture: which part to keep when the sides don't fit, 0 = left or top, 1 = right or bottom
    pub part: f32,
    /// only in the vertical picture: a blurred video, to lie behind another
    pub blur: bool,
}

impl Default for Item {
    fn default() -> Self {
        Self { id: String::new(), source: Source::Main, x: 0.0, y: 0.0, w: 1.0, h: 1.0, hidden: false, part: 0.5, blur: false }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// whatever simple mode shows: the game, phone, console or camera
    Main,
    Camera { name: String },
    /// like `Settings::screen`, but "portal:<something unique>" where Linux asks
    Screen { pick: String },
    Picture { file: String },
    Text { text: String, color: String },
}

impl Source {
    pub fn is_video(&self) -> bool {
        matches!(self, Self::Main | Self::Camera { .. } | Self::Screen { .. })
    }

    fn clean(&mut self) -> bool {
        match self {
            Self::Main => true,
            Self::Camera { name } => !name.is_empty(),
            Self::Screen { pick } => !pick.is_empty(),
            Self::Picture { file } => safe_name(file),
            Self::Text { text, color: c } => {
                *text = text.chars().filter(|c| *c == '\n' || !c.is_control()).take(300).collect();
                color(c, "#ffffff");
                true
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct EmoteSettings {
    pub chat: bool,
    pub size: f32,
    pub position: String,
    pub duration: f32,
    pub cooldown_all: f32,
    pub cooldown_each: f32,
    /// post the command list in chat every this many minutes, 0 = never
    pub list_minutes: u32,
    /// play emote sounds on this computer too
    pub hear: bool,
    pub list: Vec<Emote>,
}

impl Default for EmoteSettings {
    fn default() -> Self {
        Self {
            chat: true,
            size: 256.0,
            position: "center".into(),
            duration: 3.0,
            cooldown_all: 2.0,
            cooldown_each: 5.0,
            list_minutes: 0,
            hear: true,
            list: vec![],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Emote {
    pub file: String,
    pub name: String,
    pub command: String,
    pub sound: String,
    pub volume: f32,
    pub animation: String,
    pub color: String,
    pub speed: f32,
    pub count: u32,
    pub mirror: bool,
    pub both_ways: bool,
    pub chat: bool,
    pub rotate: f32,
    pub size: Option<f32>,
    pub position: Option<String>,
    pub duration: Option<f32>,
}

impl Default for Emote {
    fn default() -> Self {
        Self {
            file: String::new(),
            name: String::new(),
            command: String::new(),
            sound: String::new(),
            volume: 100.0,
            animation: "none".into(),
            color: "none".into(),
            speed: 1.0,
            count: 1,
            mirror: false,
            both_ways: true,
            chat: true,
            rotate: 0.0,
            size: None,
            position: None,
            duration: None,
        }
    }
}

/// Follows, subs, cheers and so on, shown one at a time.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Alerts {
    pub on: bool,
    /// seconds on screen
    pub duration: f32,
    /// a cheer of this many bits gets a bigger alert
    pub big_bits: u64,
    /// one for each of `alerts::KINDS`
    pub kinds: BTreeMap<String, AlertKind>,
}

impl Default for Alerts {
    fn default() -> Self {
        Self { on: false, duration: 6.0, big_bits: 1000, kinds: BTreeMap::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct AlertKind {
    pub on: bool,
    /// file in the media folder, "" = none
    pub sound: String,
    pub volume: f32,
}

impl Default for AlertKind {
    fn default() -> Self {
        Self { on: true, sound: String::new(), volume: 80.0 }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Tuber {
    pub on: bool,
    pub idle: String,
    pub talk: String,
    pub idle_blink: String,
    pub talk_blink: String,
    pub threshold: f32,
    pub motion: String,
    pub intensity: f32,
    pub speed: f32,
    pub sparkles: bool,
    pub hop: bool,
    pub corner: String,
    pub size: f32,
    pub ring: String,
    pub ring_color: String,
    pub ring_size: f32,
    pub ring_y: f32,
}

impl Default for Tuber {
    fn default() -> Self {
        Self {
            on: false,
            idle: String::new(),
            talk: String::new(),
            idle_blink: String::new(),
            talk_blink: String::new(),
            threshold: 45.0,
            motion: "bounce".into(),
            intensity: 100.0,
            speed: 1.0,
            sparkles: false,
            hop: true,
            corner: "bottom-right".into(),
            size: 40.0,
            ring: "none".into(),
            ring_color: "#01c9fd".into(),
            ring_size: 80.0,
            ring_y: 50.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Screens {
    pub ground: String,
    pub night: String,
    pub accent: String,
    pub glow: String,
    pub transition: f32,
    pub ending_minutes: u32,
    pub bar: bool,
    pub bar_follow: bool,
    pub bar_sub: bool,
    pub bar_cheer: bool,
    pub bar_donation: bool,
    /// the game window in the border: its width in the wide picture in percent, and its shapes
    pub border_size: f32,
    pub border_shape: String,
    pub border_tall: String,
    pub schedule: Vec<Planned>,
    /// uploaded character that pulls the next screen down, "" = the built-in one
    pub character: String,
    /// its width, the middle of it, and how far below the rail, in hundredths of the picture's width
    pub character_size: f32,
    pub character_x: f32,
    pub character_y: f32,
    pub follow: String,
    pub sub: String,
    pub cheer: String,
    pub donation: String,
}

impl Default for Screens {
    fn default() -> Self {
        Self {
            ground: "#002ec1".into(),
            night: "#170736".into(),
            accent: "#f80af8".into(),
            glow: "#01c9fd".into(),
            transition: 2.0,
            ending_minutes: 5,
            bar: false,
            bar_follow: true,
            bar_sub: true,
            bar_cheer: true,
            bar_donation: true,
            border_size: 70.0,
            border_shape: SHAPES[0].into(),
            border_tall: SHAPES[0].into(),
            schedule: vec![],
            character: String::new(),
            character_size: 21.0,
            character_x: 50.0,
            character_y: 0.0,
            follow: String::new(),
            sub: String::new(),
            cheer: String::new(),
            donation: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Planned {
    /// 0 = Monday
    pub day: u32,
    pub time: String,
    /// "every", "even" or "odd" ISO week
    pub weeks: String,
}

pub fn random_key() -> String {
    use rand::distr::{Alphanumeric, SampleString};
    Alphanumeric.sample_string(&mut rand::rng(), 24)
}

/// `tall`: in the vertical picture a video may have any shape, and the camera needs no name.
fn clean_items(items: &mut Vec<Item>, unique: &mut impl FnMut(&mut String), tall: bool) {
    items.retain_mut(|i| i.source.clean() || (tall && matches!(i.source, Source::Camera { .. })));
    items.truncate(20);
    for i in items {
        unique(&mut i.id);
        clamp(&mut i.w, 0.05, 1.0);
        clamp(&mut i.h, 0.02, 1.0);
        clamp(&mut i.part, 0.0, 1.0);
        if i.source.is_video() && !tall {
            i.h = i.w; // every video is 16:9, like the picture itself
        }
        clamp(&mut i.x, 0.0, 1.0 - i.w);
        clamp(&mut i.y, 0.0, 1.0 - i.h);
    }
}

fn one_of(v: &mut String, allowed: &[&str]) {
    if !allowed.contains(&v.as_str()) {
        *v = allowed[0].into();
    }
}

fn clamp(v: &mut f32, lo: f32, hi: f32) {
    *v = if v.is_finite() { v.clamp(lo, hi) } else { lo };
}

fn color(v: &mut String, fallback: &str) {
    if v.len() != 7 || !v.starts_with('#') || !v[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        *v = fallback.into();
    }
}

/// A bare file name: nothing that could leave the media folder.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.starts_with('.') && !name.contains(['/', '\\', ':', '\0'])
}

pub fn command_of(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(25).collect()
}

/// Where to stream, secret key included: never log or show it.
pub fn address(site: Site, server: &str, key: &str) -> Result<String, String> {
    let server = if site == Site::Youtube { "rtmps://a.rtmps.youtube.com:443/live2" } else { server.trim_end_matches('/') };
    let host = server.strip_prefix("rtmps://").or(server.strip_prefix("rtmp://")).unwrap_or_default();
    if !host.split_once('/').is_some_and(|(h, app)| !h.is_empty() && !app.is_empty()) || host.contains(char::is_whitespace) {
        return Err("The server address has to look like rtmps://example.com/app. Copy it from your streaming site.".into());
    }
    if key.is_empty() || key.contains(char::is_whitespace) {
        return Err("Copy the stream key from your streaming site first.".into());
    }
    Ok(format!("{server}/{key}"))
}

impl Settings {
    /// Nothing while the mixer page is off, so simple mode never has a mute or filter nobody can see.
    pub fn strip(&self, input: &str) -> Option<&Strip> {
        self.mixer.get(input).filter(|_| self.mixing)
    }

    /// Where to stream when that isn't Twitch, secret key included: never log or show it.
    pub fn address(&self) -> Result<String, String> {
        address(self.site, &self.server, &self.stream_key)
    }

    /// The shape of the border's window, which a scene can have its own of.
    pub fn border_shape(&self, tall: bool) -> &str {
        let own = self.scenes.iter().find(|c| self.advanced && c.id == self.scene).map_or("", |c| if tall { &c.tall_shape } else { &c.shape });
        if !own.is_empty() { own } else if tall { &self.screens.border_tall } else { &self.screens.border_shape }
    }

    /// What is in the vertical picture now, with the camera's name filled in.
    pub fn tall_items(&self) -> Vec<Item> {
        if !self.vertical.on {
            return vec![];
        }
        let mut items = self.vertical.items.clone();
        items.retain_mut(|i| {
            if let Source::Camera { name } = &mut i.source {
                if name.is_empty() {
                    *name = self.camera.clone();
                }
                // "Hide my camera" hides it everywhere
                let off = !self.advanced && !self.camera_on && self.mode != Some(Mode::Me) && *name == self.camera;
                return !i.hidden && !name.is_empty() && !off;
            }
            !i.hidden
        });
        items
    }

    fn clean_scenes(&mut self) {
        if self.advanced && self.scenes.is_empty() {
            // starts as what simple mode shows
            let mut items = vec![Item::default()];
            let same = self.mode == Some(Mode::Me) || (self.mode == Some(Mode::Console) && self.camera == self.card);
            if self.camera_on && !self.camera.is_empty() && !same {
                let (w, edge) = (self.camera_size / 100.0, 1.0 / 60.0);
                let x = if self.camera_corner.ends_with("left") { edge } else { 1.0 - w - edge };
                let y = if self.camera_corner.starts_with("top") { edge } else { 1.0 - w - edge };
                items.push(Item { source: Source::Camera { name: self.camera.clone() }, x, y, w, ..Item::default() });
            }
            self.scenes.push(Scene { name: "Main".into(), items, ..Scene::default() });
        }
        self.scenes.truncate(20);
        let mut seen = HashSet::new();
        let mut unique = |id: &mut String| {
            if id.is_empty() || id.len() > 60 || !seen.insert(id.clone()) {
                *id = random_key();
            }
        };
        for scene in &mut self.scenes {
            unique(&mut scene.id);
            scene.name = scene.name.trim().chars().take(40).collect();
            if scene.name.is_empty() {
                scene.name = "Scene".into();
            }
            clean_items(&mut scene.items, &mut unique, false);
            for v in [&mut scene.shape, &mut scene.tall_shape] {
                if !SHAPES.contains(&v.as_str()) {
                    v.clear();
                }
            }
        }
        clean_items(&mut self.vertical.items, &mut unique, true);
        if !self.scenes.iter().any(|c| c.id == self.scene) {
            self.scene = self.scenes.first().map(|c| c.id.clone()).unwrap_or_default();
        }
        let used = |pick: &String| self.scenes.iter().flat_map(|c| &c.items).chain(&self.vertical.items).any(|i| matches!(&i.source, Source::Screen { pick: p } if p == pick));
        self.portal_tokens.retain(|pick, _| used(pick));
    }

    fn clean_shortcuts(&mut self) {
        let scenes = &self.scenes;
        self.shortcuts.retain(|k, _| is_action(k) || k.strip_prefix("scene:").is_some_and(|id| scenes.iter().any(|c| c.id == id)));
        let mut used = std::collections::HashSet::new();
        for s in self.shortcuts.values_mut() {
            if !keys_work(&s.keys) || !used.insert(s.keys.clone()) {
                s.keys.clear();
            }
            if s.keys.is_empty() || s.label.chars().count() > 1 || s.label.chars().any(|c| !c.is_alphanumeric()) {
                s.label.clear();
            }
        }
    }

    fn clean(&mut self) {
        if self.vertical.site == Site::Twitch {
            self.vertical.site = Site::Other;
        }
        for v in [&mut self.server, &mut self.stream_key, &mut self.vertical.server, &mut self.vertical.stream_key] {
            *v = v.trim().chars().take(500).collect();
        }
        self.tip_token = self.tip_token.trim().into();
        if !is_token(&self.tip_token) {
            self.tip_token.clear();
        }
        let corners = ["bottom-left", "bottom-right", "top-left", "top-right"];
        one_of(&mut self.camera_corner, &corners);
        if !crate::encoder::CHOICES.iter().any(|(name, _)| *name == self.encoder) {
            self.encoder.clear();
        }
        clamp(&mut self.camera_size, 10.0, 50.0);
        self.mixer.retain(|k, _| INPUTS.contains(&k.as_str()));
        for k in INPUTS {
            clamp(&mut self.mixer.entry(k.into()).or_default().gate, 0.0, 80.0);
        }
        let volumes = self.mixer.values_mut().map(|m| &mut m.volume);
        for v in [&mut self.mic_volume, &mut self.game_volume, &mut self.computer_volume].into_iter().chain(volumes) {
            *v = if v.is_finite() { v.clamp(0.0, 150.0) } else { 100.0 };
        }
        self.clean_scenes();
        self.clean_shortcuts();
        one_of(&mut self.talk_to, &["viewers", "discord", "party"]);
        for key in [&mut self.remote_key, &mut self.link_key] {
            if key.len() < 16 {
                *key = random_key();
            }
        }
        let e = &mut self.emotes;
        clamp(&mut e.size, 64.0, 1024.0);
        one_of(&mut e.position, POSITIONS);
        clamp(&mut e.duration, 1.0, 15.0);
        clamp(&mut e.cooldown_all, 0.0, 600.0);
        clamp(&mut e.cooldown_each, 0.0, 600.0);
        e.list_minutes = e.list_minutes.min(60);
        e.list.retain(|x| safe_name(&x.file));
        for x in &mut e.list {
            x.name = x.name.chars().take(60).collect();
            x.command = command_of(&x.command);
            if !x.sound.is_empty() && !safe_name(&x.sound) {
                x.sound.clear();
            }
            one_of(&mut x.animation, ANIMATIONS);
            one_of(&mut x.color, &["none", "rainbow", "flash"]);
            clamp(&mut x.volume, 0.0, 100.0);
            clamp(&mut x.speed, 0.25, 4.0);
            clamp(&mut x.rotate, -180.0, 180.0);
            x.count = x.count.clamp(1, 10);
            if let Some(v) = &mut x.size {
                clamp(v, 64.0, 1024.0);
            }
            if let Some(v) = &mut x.duration {
                clamp(v, 1.0, 15.0);
            }
            if let Some(v) = &mut x.position {
                one_of(v, POSITIONS);
            }
        }
        let a = &mut self.alerts;
        clamp(&mut a.duration, 2.0, 15.0);
        a.big_bits = a.big_bits.clamp(1, 1_000_000);
        a.kinds.retain(|k, _| crate::alerts::KINDS.contains(&k.as_str()));
        for k in crate::alerts::KINDS {
            let k = a.kinds.entry(k.into()).or_default();
            clamp(&mut k.volume, 0.0, 100.0);
            if !safe_name(&k.sound) {
                k.sound.clear();
            }
        }
        let t = &mut self.tuber;
        for f in [&mut t.idle, &mut t.talk, &mut t.idle_blink, &mut t.talk_blink, &mut self.screens.character] {
            if !safe_name(f) {
                f.clear();
            }
        }
        clamp(&mut t.threshold, 1.0, 100.0);
        one_of(&mut t.motion, MOTIONS);
        clamp(&mut t.intensity, 10.0, 200.0);
        clamp(&mut t.speed, 0.5, 2.0);
        one_of(&mut t.corner, &["bottom-right", "bottom-left", "bottom"]);
        clamp(&mut t.size, 10.0, 100.0);
        one_of(&mut t.ring, &["none", "thin", "neon", "double", "disc"]);
        color(&mut t.ring_color, "#01c9fd");
        clamp(&mut t.ring_size, 10.0, 150.0);
        clamp(&mut t.ring_y, 0.0, 100.0);
        let s = &mut self.screens;
        color(&mut s.ground, "#002ec1");
        color(&mut s.night, "#170736");
        color(&mut s.accent, "#f80af8");
        color(&mut s.glow, "#01c9fd");
        clamp(&mut s.transition, 0.5, 6.0);
        clamp(&mut s.character_size, 5.0, 60.0);
        clamp(&mut s.character_x, 0.0, 100.0);
        clamp(&mut s.character_y, -40.0, 40.0);
        clamp(&mut s.border_size, 40.0, 78.0);
        one_of(&mut s.border_shape, &SHAPES);
        one_of(&mut s.border_tall, &SHAPES);
        s.ending_minutes = s.ending_minutes.min(120);
        s.schedule.retain(|p| p.day < 7 && chrono::NaiveTime::parse_from_str(&p.time, "%H:%M").is_ok());
        s.schedule.truncate(21);
        for p in &mut s.schedule {
            one_of(&mut p.weeks, &["every", "even", "odd"]);
        }
    }
}

/// Objects merge, everything else replaces.
fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k).or_insert(Value::Null), v);
            }
        }
        (a, b) => *a = b,
    }
}

pub struct Store {
    pub dir: PathBuf,
    current: RwLock<Arc<Settings>>,
}

impl Store {
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir.join("media"))?;
        let path = dir.join("settings.json");
        let mut settings = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                eprintln!("settings.json is unreadable ({e}); kept as settings.broken.json");
                let _ = std::fs::rename(&path, dir.join("settings.broken.json"));
                Settings::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e),
        };
        settings.clean();
        write_private(&path, &serde_json::to_vec_pretty(&settings)?)?;
        Ok(Self { dir, current: RwLock::new(Arc::new(settings)) })
    }

    pub fn get(&self) -> Arc<Settings> {
        self.current.read().unwrap().clone()
    }

    pub fn media(&self, name: &str) -> PathBuf {
        self.dir.join("media").join(name)
    }

    pub fn change(&self, f: impl FnOnce(&mut Settings)) -> Result<Arc<Settings>, String> {
        self.update(|s| {
            f(s);
            Ok(())
        })
    }

    fn update(&self, f: impl FnOnce(&mut Settings) -> Result<(), String>) -> Result<Arc<Settings>, String> {
        let mut lock = self.current.write().unwrap();
        let mut next = (**lock).clone();
        f(&mut next)?;
        next.clean();
        let raw = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        write_private(&self.dir.join("settings.json"), &raw).map_err(|e| format!("Could not save your settings: {e}"))?;
        *lock = Arc::new(next);
        Ok(lock.clone())
    }

    pub fn patch(&self, patch: Value) -> Result<Arc<Settings>, String> {
        self.update(|s| {
            let mut value = serde_json::to_value(&*s).map_err(|e| e.to_string())?;
            merge(&mut value, patch);
            *s = serde_json::from_value(value).map_err(|e| format!("That setting is not valid: {e}"))?;
            Ok(())
        })
    }
}

pub const MODIFIERS: [&str; 4] = ["Control", "Alt", "Shift", "Super"];

pub fn default_shortcuts() -> BTreeMap<String, Shortcut> {
    let of = |action: String, key: &str| (action, Shortcut { keys: format!("Control+Shift+{key}"), label: String::new() });
    (0..10).map(|n| of(format!("emote:{n}"), &format!("Digit{}", (n + 1) % 10))).chain([of("mute".into(), "KeyM")]).collect()
}

/// Everything a key can do, except "scene:" with the id of a scene. "emote:0" is the first emote in the list.
pub fn is_action(name: &str) -> bool {
    const PLAIN: [&str; 17] = [
        "go_live", "end_stream", "record", "mute", "mute_game", "screen:none", "screen:starting", "screen:brb", "screen:ending", "screen:offline", "screen:border",
        "camera", "avatar", "bar", "alerts", "skip_alert", "emote:random",
    ];
    PLAIN.contains(&name) || name.strip_prefix("emote:").and_then(|n| n.parse().ok().filter(|i: &usize| i.to_string() == n)).is_some_and(|n| n < 100)
}

/// These keys are taken from every other program, so they must be ones nobody needs for typing.
fn keys_work(keys: &str) -> bool {
    let mut parts: Vec<&str> = keys.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let mut order = MODIFIERS.iter();
    if !parts.iter().all(|p| order.any(|m| m == p)) {
        return false;
    }
    if keys == "Alt+F4" {
        return false; // closes programs
    }
    if key.strip_prefix('F').is_some_and(|n| (1..=24).any(|i: u8| i.to_string() == n)) {
        return true;
    }
    let one = |start: &str, ok: fn(&u8) -> bool| key.strip_prefix(start).is_some_and(|k| k.len() == 1 && k.bytes().all(|b| ok(&b)));
    let known = one("Key", u8::is_ascii_uppercase) || one("Digit", u8::is_ascii_digit) || one("Numpad", u8::is_ascii_digit)
        || ["Semicolon", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].contains(&key);
    // Semicolon is the M of French and Belgian Macs. Windows reads Shift with a numpad digit as another key
    if cfg!(windows) && parts.contains(&"Shift") && key.starts_with("Numpad") {
        return false;
    }
    // Control with Alt types @ and # on many keyboards
    known && parts.len() >= 2 && (cfg!(target_os = "macos") || key.starts_with("Numpad") || parts != ["Control", "Alt"])
}

/// Something that can go in a web address as it is, or nothing.
pub fn is_token(s: &str) -> bool {
    s.len() <= 2000 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Through a temp file, so a crash can't truncate it, and readable by this user only (it holds keys and logins).
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn other_sites_need_a_real_address_and_a_key() {
        let mut s = Settings { site: Site::Youtube, ..Settings::default() };
        assert!(s.address().unwrap_err().contains("stream key"));
        for (given, kept) in [(" ab.C-d_1 ", "ab.C-d_1"), ("a&b", ""), ("https://x", ""), ("é", "")] {
            s.tip_token = given.into();
            s.clean();
            assert_eq!(s.tip_token, kept);
        }
        s.stream_key = " ab-cd ".into();
        s.clean();
        assert_eq!(s.address().unwrap(), "rtmps://a.rtmps.youtube.com:443/live2/ab-cd");
        s.site = Site::Other;
        for bad in ["", "rtmps://", "rtmp://host", "rtmp:///app", "https://host/app", "rtmp://ho st/app"] {
            s.server = bad.into();
            assert!(s.address().is_err(), "{bad}");
        }
        s.server = "rtmps://x.live-video.net:443/app/".into();
        assert_eq!(s.address().unwrap(), "rtmps://x.live-video.net:443/app/ab-cd");
    }

    #[test]
    fn scenes_start_as_the_simple_layout_and_stay_valid() {
        let mut s = Settings { camera: "Cam".into(), camera_on: true, ..Settings::default() };
        s.clean();
        assert!(s.scenes.is_empty(), "simple mode has none");
        s.advanced = true;
        s.clean();
        assert_eq!((s.scenes.len(), s.scenes[0].items.len(), s.scene == s.scenes[0].id), (1, 2, true));
        assert!(s.scenes[0].items[1].y > 0.7);
        let bad: Vec<Scene> = serde_json::from_value(json!([
            {"id": "a", "items": [{"id": "a", "x": 9, "w": 0.5, "h": 0.1}, {"source": {"kind": "picture", "file": "../x"}}, {"source": {"kind": "camera", "name": ""}}]},
            {"id": "a", "name": "  "},
        ]))
        .unwrap();
        (s.scenes, s.scene) = (bad, "gone".into());
        s.portal_tokens.insert("portal:old".into(), "secret".into());
        s.clean();
        let i = &s.scenes[0].items;
        assert_eq!((i.len(), i[0].x, i[0].h), (1, 0.5, 0.5));
        assert!(s.scenes[0].id != s.scenes[1].id && i[0].id != "a" && s.scene == "a");
        assert_eq!((s.scenes[1].name.as_str(), s.portal_tokens.len()), ("Scene", 0));
    }

    #[test]
    fn the_vertical_picture_starts_whole_and_hides_the_camera_with_the_other_one() {
        let mut s = Settings { camera: "Cam".into(), camera_on: true, ..Settings::default() };
        s.clean();
        assert!(s.tall_items().is_empty());
        s.vertical = Vertical { on: true, site: Site::Twitch, ..Vertical::default() };
        s.clean();
        assert_eq!((s.vertical.items.len(), s.vertical.site), (3, Site::Other));
        assert_eq!(s.tall_items()[2].source, Source::Camera { name: "Cam".into() });
        s.camera_on = false;
        assert_eq!(s.tall_items().len(), 2);
        s.advanced = true; // there the scenes and this layout decide
        assert_eq!(s.tall_items().len(), 3);
        s.camera.clear();
        assert_eq!(s.tall_items().len(), 2);
        s.vertical.items = vec![Item { w: 0.5, h: 9.0, y: 0.5, part: f32::NAN, ..Item::default() }];
        s.clean();
        let i = s.vertical.items.remove(0);
        s.clean();
        assert!(s.vertical.items.is_empty(), "what was taken out stays out");
        assert_eq!((i.w, i.h, i.y, i.part), (0.5, 1.0, 0.0, 0.0), "keeps its own shape, inside the picture");
    }

    #[test]
    fn shortcuts_never_take_a_key_someone_types_with() {
        for good in ["F5", "Shift+F24", "Control+Shift+KeyM", "Alt+Shift+Digit0", "Control+Super+Numpad3", "Shift+Super+ArrowUp"] {
            assert!(keys_work(good), "{good}");
        }
        for bad in ["", "Alt+F4", "KeyA", "F0", "F25", "F05", "Shift+KeyA", "Control+KeyC", "Shift+Control+KeyA", "Control+Control+KeyA", "Control+Shift", "Control+Shift+Keya", "Control+Shift+Key", "Control+Shift+Escape"] {
            assert!(!keys_work(bad), "{bad}");
        }
        let mut s = Settings::default();
        let key = |keys: &str, label: &str| Shortcut { keys: keys.into(), label: label.into() };
        s.shortcuts.insert("record".into(), key("F9", "<b>"));
        s.shortcuts.insert("skip_alert".into(), key("F9", "")); // the same key twice
        s.shortcuts.insert("scene:gone".into(), key("F8", ""));
        s.shortcuts.insert("nonsense".into(), key("F7", ""));
        s.shortcuts.insert("emote:007".into(), key("F6", ""));
        s.clean();
        assert_eq!((&s.shortcuts["record"], &s.shortcuts["skip_alert"]), (&key("F9", ""), &key("", "")));
        assert_eq!(s.shortcuts.len(), 13);
        assert_eq!(s.shortcuts["emote:9"].keys, "Control+Shift+Digit0");
    }

    #[test]
    fn patches_merge_clamp_and_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("onair-{}", random_key()));
        let store = Store::open(dir.clone()).unwrap();
        let key = store.get().remote_key.clone();
        store.patch(json!({"mode": "console", "tuber": {"size": 9999, "motion": "nope"}, "camera_size": 1})).unwrap();
        store.patch(json!({"emotes": {"list": [{"file": "../../etc/passwd"}, {"file": "a.png", "count": 99}]}})).unwrap();
        assert!(store.patch(json!({"mode": "nonsense"})).is_err());
        let s = Store::open(dir.clone()).unwrap().get();
        assert_eq!(s.mode, Some(Mode::Console));
        assert_eq!((s.tuber.size, s.tuber.motion.as_str(), s.camera_size), (100.0, "bounce", 10.0));
        assert_eq!(s.emotes.list.len(), 1);
        assert_eq!(s.emotes.list[0].count, 10);
        assert_eq!(s.remote_key, key);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
