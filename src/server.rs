//! The app's own pages and buttons, served to its window on this computer, and the optional phone remote.
use crate::engine::{Engine, Role, decode};
use crate::overlay::Screen;
use crate::settings::{Emote, Item, Mode, Settings, Site, Source, Vertical, address, command_of, default_shortcuts, is_token, random_key, safe_name};
use crate::sources;
use crate::sprite::{Sprite, remove_background};
use crate::stream::Target;
use crate::tips::Tips;
use crate::twitch::{Cooldowns, Twitch, find, media_name};
use crate::update::{self, Updates};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const REMOTE_PORT: u16 = 8791;
const MAX_UPLOAD: usize = 20 << 20;

pub struct App {
    pub engine: Arc<Engine>,
    pub twitch: Arc<Twitch>,
    /// only our own window knows it, so no website can press our buttons
    pub key: String,
    pub port: u16,
    cool: Mutex<Cooldowns>,
    /// the running stream is only a test that viewers can't see
    testing: std::sync::atomic::AtomicBool,
    pub remote: tokio::sync::Notify,
    remote_problem: Mutex<String>,
    pub tips: Tips,
    /// what to go back to after muting the game with a shortcut
    game_before: Mutex<f64>,
    /// how often the stream was ended, also while it was still starting
    ends: std::sync::atomic::AtomicU64,
    pub keys: Keys,
    look: Mutex<Look>,
    updates: Updates,
}

/// What the controls are on, so the window with the picture can show that too, like the boxes of a scene.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Look {
    /// goes up with every change, so a page can tell a new one from an answer that was late
    #[serde(default)]
    n: u64,
    tab: String,
    chosen: Option<String>,
}

/// Shortcuts, between the page where you choose them and the window that asks the system for them.
#[derive(Default)]
pub struct Keys {
    /// the actions whose keys work in every program; the others only work in our own window
    pub everywhere: Mutex<BTreeSet<String>>,
    /// since when the page waits for new keys; until then the old ones must not do anything
    pub choosing: Mutex<Option<Instant>>,
    /// what went wrong with the last one, for a while
    problem: Mutex<Option<(Instant, String)>>,
}

impl Keys {
    #[cfg(feature = "window")]
    pub fn paused(&self) -> bool {
        self.choosing.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(15))
    }
}

type Shared = State<Arc<App>>;

/// An error the user gets to read.
struct Oops(StatusCode, String);

impl IntoResponse for Oops {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<String> for Oops {
    fn from(text: String) -> Self {
        Oops(StatusCode::BAD_REQUEST, text)
    }
}

type Answer = Result<Json<Value>, Oops>;

fn missing() -> Oops {
    Oops(StatusCode::NOT_FOUND, "That is not here (anymore).".into())
}

fn ok() -> Answer {
    Ok(Json(json!({})))
}

/// Compares without giving away, through timing, how much was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn query_key(r: &Request) -> &str {
    r.uri().query().unwrap_or_default().split('&').find_map(|p| p.strip_prefix("key=")).unwrap_or_default()
}

/// The host check stops a website that points its own name at this computer.
fn allowed(app: &App, r: &Request) -> bool {
    let head = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let spawn = r.uri().path().starts_with("/spawn/"); // has its own key
    head("host") == format!("127.0.0.1:{}", app.port) && (spawn || same(head("x-key"), &app.key) || same(query_key(r), &app.key))
}

async fn guard(State(app): Shared, r: Request, next: Next) -> Response {
    if !allowed(&app, &r) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(r).await
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("../ui/index.html")) }))
        .route("/state", get(state))
        .route("/choices", get(choices))
        .route("/settings", post(settings))
        .route("/look", post(look))
        .route("/preview", get(preview))
        .route("/thumb", get(thumb))
        .route("/font", get(|| async { ([(header::CONTENT_TYPE, "font/woff2")], include_bytes!("../ui/bricolage.woff2").as_slice()) }))
        .route("/media/{file}", get(media))
        .route("/mute/{on}", post(mute))
        .route("/screen/{screen}", post(screen))
        .route("/again", post(again))
        .route("/do/{action}", post(async |State(app): Shared, Path(action): Path<String>| press(app, &action).await))
        .route("/shortcuts/choosing/{on}", post(choosing_keys))
        .route("/shortcuts/reset", post(async |State(app): Shared| { app.engine.store.change(|s| s.shortcuts = default_shortcuts())?; ok() }))
        .route("/live/{what}", post(live))
        .route("/record/{what}", post(record))
        .route("/twitch/login", post(login))
        .route("/twitch/logout", post(async |State(app): Shared| { app.twitch.log_out(); ok() }))
        .route("/twitch/channel", get(channel).post(set_channel))
        .route("/twitch/categories", get(categories))
        .route("/twitch/list", post(async |State(app): Shared| { app.twitch.post_list(&app.engine); ok() }))
        .route("/emotes", post(add_emote))
        .route("/emotes/order", post(order))
        .route("/emotes/{file}", post(change_emote).delete(delete_emote))
        .route("/emotes/{file}/fire", post(fire))
        .route("/emotes/{file}/sound", post(add_sound).delete(delete_sound))
        .route("/alerts/{kind}/test", post(test_alert))
        .route("/alerts/{kind}/sound", post(add_alert_sound).delete(delete_alert_sound))
        .route("/scenes/{scene}/picture", post(add_scene_picture))
        .route("/picture/{what}", post(add_picture).delete(delete_picture))
        .route("/remote", get(remote_info))
        .route("/remote/new", post(new_remote_key))
        .route("/update/check", post(async |State(app): Shared| -> Answer { Ok(Json(json!({ "found": app.updates.check().await? }))) }))
        .route("/update/install", post(install_update))
        .route("/open", post(open))
        .route("/spawn/{command}", get(spawn))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

impl App {
    pub fn new(engine: Arc<Engine>, twitch: Arc<Twitch>, key: String, port: u16) -> Arc<Self> {
        Arc::new(Self {
            engine,
            twitch,
            key,
            port,
            cool: Mutex::default(),
            testing: Default::default(),
            remote: tokio::sync::Notify::new(),
            remote_problem: Mutex::default(),
            tips: Tips::default(),
            game_before: Mutex::new(100.0),
            ends: Default::default(),
            keys: Keys::default(),
            look: Mutex::default(),
            updates: Updates::default(),
        })
    }

    fn set_screen(&self, screen: Screen) {
        self.engine.show(screen);
    }
}

async fn state(State(app): Shared) -> Json<Value> {
    let e = &app.engine;
    let tier = e.tier();
    let level = |r| e.level(r).round();
    let s = e.store.get();
    let mut shown = serde_json::to_value(&*s).unwrap_or_default();
    let mut problem = app.twitch.problem.lock().unwrap().clone();
    if problem.is_empty() && s.alerts.on && app.twitch.old_login.load(std::sync::atomic::Ordering::Relaxed) {
        problem = "Watch streaks and charity donations need a new Twitch permission: log out and log in again.".into();
    }
    for secret in ["portal_token", "portal_tokens", "remote_key", "stream_key", "tip_token"] {
        shown.as_object_mut().map(|o| o.remove(secret));
    }
    shown["vertical"].as_object_mut().map(|o| o.remove("stream_key"));
    Json(json!({
        "settings": shown,
        "stream": e.wide.stream.status(),
        "record": e.wide.record.status(),
        "tall": {"stream": e.tall.stream.status(), "record": e.tall.record.status(), "has_key": !s.vertical.stream_key.is_empty()},
        "record_dir": record_dir(&app),
        "has_key": !s.stream_key.is_empty(),
        "keys_everywhere": *app.keys.everywhere.lock().unwrap(),
        "keys_problem": app.keys.problem.lock().unwrap().as_ref().filter(|p| p.0.elapsed() < Duration::from_secs(10)).map(|p| &p.1),
        "encoder": e.encoder(),
        "look": *app.look.lock().unwrap(),
        "tips": *app.tips.status.lock().unwrap(),
        "testing": app.testing.load(std::sync::atomic::Ordering::Relaxed),
        "update": app.updates.status(),
        "built": env!("BUILT").parse::<u64>().unwrap_or(0),
        "ready": e.measured.load(std::sync::atomic::Ordering::Relaxed),
        "quality": format!("{}p{}", tier.h, tier.fps),
        "muted": e.muted.load(std::sync::atomic::Ordering::Relaxed),
        "screen": e.overlay.screen(),
        "levels": {"mic": level(Role::Mic), "sound": level(Role::Sound), "computer": level(Role::Computer),
                   "line1": level(Role::Line(0)), "line2": level(Role::Line(1)), "line3": level(Role::Line(2))},
        "health": e.health(),
        "advice": e.advice(),
        "twitch": {
            "name": app.twitch.name(), "code": *app.twitch.code.lock().unwrap(), "problem": problem,
            "chat_on": *app.twitch.chat_on.lock().unwrap(), "chat": *app.twitch.chat.lock().unwrap(),
        },
        "remote_problem": *app.remote_problem.lock().unwrap(),
        "spawn": format!("http://127.0.0.1:{}/spawn/random?key={}", app.port, s.link_key),
    }))
}

async fn choices() -> Json<Value> {
    // Asking the system for its devices can take a moment
    let v = tokio::task::spawn_blocking(|| {
        let cameras: Vec<Value> =
            sources::names("Video").into_iter().map(|n| json!({"card": sources::looks_like_card(&n), "name": n})).collect();
        json!({"screens": sources::choices(), "cameras": cameras, "mics": sources::names("Audio"),
               "animations": crate::settings::ANIMATIONS, "motions": crate::settings::MOTIONS,
               "encoders": crate::encoder::CHOICES.iter().filter(|(name, _)| crate::encoder::has(name)).collect::<Vec<_>>(), "os": std::env::consts::OS})
    });
    Json(v.await.unwrap_or_default())
}

async fn look(State(app): Shared, Json(new): Json<Look>) -> Json<u64> {
    let mut look = app.look.lock().unwrap();
    *look = Look { n: look.n + 1, ..new };
    Json(look.n)
}

async fn settings(State(app): Shared, Json(mut patch): Json<Value>) -> Answer {
    // Keys and file names are only changed by their own buttons
    // anything but an object would replace all settings at once
    let allowed = patch.as_object().is_some_and(|o| {
        !["remote_key", "link_key", "portal_token", "portal_tokens"].iter().any(|k| o.contains_key(*k))
            && o.get("emotes").is_none_or(|e| e.is_object() && e.get("list").is_none())
            && o.get("alerts").is_none_or(|a| {
                let fine = |k: &Value| k.as_object().is_some_and(|k| k.values().all(|k| k.is_object() && k.get("sound").is_none()));
                a.is_object() && a.get("kinds").is_none_or(fine)
            })
    });
    if !allowed {
        return Err(Oops::from("That can't be changed here.".to_string()));
    }
    // a stream key belongs to one site, so it must never go to the next
    let s = app.engine.store.get();
    let moved = patch.get("site").is_some_and(|v| *v != json!(s.site))
        || (!s.server.is_empty() && patch.get("server").is_some_and(|v| v.as_str().map(str::trim) != Some(s.server.as_str())));
    if let Some(p) = patch.as_object_mut().filter(|_| moved) {
        p.entry("stream_key").or_insert("".into());
    }
    let other_encoder = patch.get("encoder").is_some_and(|v| *v != json!(s.encoder));
    let v = &s.vertical;
    let moved = patch.pointer("/vertical/site").is_some_and(|x| *x != json!(v.site))
        || (!v.server.is_empty() && patch.pointer("/vertical/server").is_some_and(|x| x.as_str().map(str::trim) != Some(v.server.as_str())));
    if let Some(p) = patch.get_mut("vertical").and_then(Value::as_object_mut).filter(|_| moved) {
        p.entry("stream_key").or_insert("".into());
    }
    if patch.get("tip_token").and_then(Value::as_str).is_some_and(|t| !is_token(t.trim())) {
        return Err(Oops::from("That is not a Socket API token. It has only letters, digits, dots and dashes.".to_string()));
    }
    let token = patch.get("tip_token").is_some(); // the same one again means: try again
    {
        // nothing may start between looking and switching: trying encoders would disturb it
        let _one = other_encoder.then(|| app.engine.starting.lock().unwrap());
        if other_encoder && app.engine.sending() {
            return Err(Oops::from("Stop your stream and recording first.".to_string()));
        }
        if other_encoder && !app.engine.measured.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Oops::from("Still checking what this computer can do. Try again in a few seconds.".to_string()));
        }
        app.engine.store.patch(patch)?;
        if other_encoder {
            app.engine.measured.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
    // pictures that left the scenes are not coming back; one that is still used somewhere stays
    let now = app.engine.store.get();
    let used = serde_json::to_string(&*now).unwrap_or_default();
    for file in scene_files(&s).filter(|f| !used.contains(f.as_str())) {
        delete_media(&app, file);
    }
    if other_encoder {
        let engine = app.engine.clone();
        std::thread::spawn(move || engine.measure());
    }
    if token {
        app.tips.changed.notify_one();
    }
    if s.alerts != now.alerts {
        app.engine.overlay.keep_alerts(|a| now.alerts.on && now.alerts.kinds[a.kind].on);
    }
    app.engine.start_extras();
    app.engine.volumes();
    vertical_changed(&app, v, &now.vertical);
    app.remote.notify_one();
    ok()
}

/// Starts and stops the vertical outputs when they are switched on or off in the middle of a stream or recording.
fn vertical_changed(app: &App, old: &Vertical, new: &Vertical) {
    let (wide, tall) = (&app.engine.wide, &app.engine.tall);
    let to = |v: &Vertical| (v.on && v.live).then(|| address(v.site, &v.server, &v.stream_key).ok()).flatten();
    if to(old) != to(new) {
        tall.stream.stop();
        if let (Some(url), true, false) = (to(new), wide.stream.on(), app.testing.load(std::sync::atomic::Ordering::Relaxed)) {
            let _ = app.engine.send(true, Target::Site(url)); // only refuses before the first stream
        }
    }
    let file = |v: &Vertical| v.on && v.record;
    if file(old) != file(new) {
        tall.record.stop();
        if file(new) && wide.record.on() {
            let _ = app.engine.send(true, vertical_file(app));
        }
    }
}

fn vertical_file(app: &App) -> Target {
    Target::Folder(record_dir(app), " vertical", vec![])
}

fn scene_files(s: &Settings) -> impl Iterator<Item = &String> {
    s.scenes.iter().flat_map(|c| &c.items).chain(&s.vertical.items).filter_map(|i| if let Source::Picture { file } = &i.source { Some(file) } else { None })
}

/// Puts an uploaded picture in a scene, or in the "vertical" picture. `ratio` is its width divided by its height.
async fn add_scene_picture(State(app): Shared, Path(scene): Path<String>, Query(shape): Query<Shape>, raw: Bytes) -> Answer {
    let file = store_picture(&app, raw, false).await?;
    let ratio = if shape.ratio.is_finite() && shape.ratio > 0.0 { shape.ratio } else { 1.0 };
    let tall = scene == "vertical";
    // as parts of the whole picture, at most a third of it
    let (w, h) = (ratio * if tall { 16.0 / 9.0 } else { 9.0 / 16.0 }, 1.0);
    let k = 0.33 / f32::max(w, h);
    let item = Item { source: Source::Picture { file: file.clone() }, x: 0.33, y: 0.33, w: w * k, h: h * k, ..Item::default() };
    let mut found = false;
    let done = app.engine.store.change(|s| {
        let items = if tall { Some(&mut s.vertical.items) } else { s.scenes.iter_mut().find(|c| c.id == scene).map(|c| &mut c.items) };
        if let Some(items) = items.filter(|i| i.len() < 20) {
            items.push(item);
            found = true;
        }
    });
    if done.is_err() || !found {
        delete_media(&app, &file);
    }
    done?;
    if found { ok() } else { Err(Oops::from("A scene holds at most 20 things.".to_string())) }
}

#[derive(Deserialize)]
struct Shape {
    #[serde(default)]
    ratio: f32,
}

#[derive(Deserialize)]
struct Seen {
    #[serde(default)]
    n: u64,
    /// the vertical picture
    #[serde(default)]
    tall: bool,
}

/// The next small JPEG after number `n`, or nothing when the picture stays the same.
/// One whole picture per request: an endless stream of them got stuck halfway a picture on a Mac.
async fn preview(State(app): Shared, Query(seen): Query<Seen>) -> Response {
    let mut watch = if seen.tall { &app.engine.tall } else { &app.engine.wide }.watch();
    let next = watch.wait_for(|p| p.0 != 0 && p.0 != seen.n);
    let Ok(Ok((n, jpeg))) = tokio::time::timeout(std::time::Duration::from_secs(1), next).await.map(|r| r.map(|p| p.clone())) else {
        return StatusCode::NO_CONTENT.into_response();
    };
    ([(header::CONTENT_TYPE, "image/jpeg".to_string()), (header::CACHE_CONTROL, "no-store".into()), (header::HeaderName::from_static("x-n"), n.to_string())],
     Bytes::from(jpeg.to_vec())).into_response()
}

/// A small picture of a window, to recognise it by.
async fn thumb(Query(ask): Query<Window>) -> Result<Response, Oops> {
    // one at a time, because each is a short recording
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let jpeg = tokio::task::spawn_blocking(move || sources::snapshot(&ask.id)).await.ok().flatten().ok_or_else(missing)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store")], jpeg).into_response())
}

#[derive(Deserialize)]
struct Window {
    id: String,
}

async fn media(State(app): Shared, Path(file): Path<String>) -> Result<Response, Oops> {
    serve_media(&app, &file).await
}

async fn serve_media(app: &App, file: &str) -> Result<Response, Oops> {
    let kind = match file.rsplit('.').next() {
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("jpg") => "image/jpeg",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        _ => return Err(missing()),
    };
    if !safe_name(file) {
        return Err(missing());
    }
    let raw = tokio::fs::read(app.engine.store.media(file)).await.map_err(|_| missing())?;
    // File names are never reused, so they can be kept forever
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=31536000")], raw).into_response())
}

async fn mute(State(app): Shared, Path(on): Path<bool>) -> Answer {
    app.engine.muted.store(on, std::sync::atomic::Ordering::Relaxed);
    app.engine.volumes();
    ok()
}

async fn screen(State(app): Shared, Path(screen): Path<Screen>) -> Answer {
    app.set_screen(screen);
    ok()
}

async fn again(State(app): Shared) -> Answer {
    app.engine.store.change(|s| s.portal_token.clear())?;
    app.engine.retry();
    ok()
}

/// The user's own videos folder where there is one.
fn record_dir(app: &App) -> std::path::PathBuf {
    use gstreamer::glib::{UserDirectory, user_special_dir};
    user_special_dir(UserDirectory::Videos).map_or(app.engine.store.dir.join("recordings"), |d| d.join(crate::APP_NAME))
}

async fn record(State(app): Shared, Path(what): Path<String>) -> Answer {
    match what.as_str() {
        "stop" => {
            app.engine.wide.record.stop();
            app.engine.tall.record.stop();
        }
        "start" if app.engine.wide.record.on() => {}
        "start" if app.engine.store.get().mode.is_none() => {
            return Err(Oops::from("First choose what you want to show.".to_string()));
        }
        "start" => {
            app.engine.send(false, Target::Folder(record_dir(&app), "", vec![]))?;
            let v = &app.engine.store.get().vertical;
            if v.on && v.record && !app.engine.tall.record.on() {
                app.engine.send(true, vertical_file(&app))?;
            }
        }
        _ => return Err(missing()),
    }
    ok()
}

async fn choosing_keys(State(app): Shared, Path(on): Path<bool>) -> Answer {
    *app.keys.choosing.lock().unwrap() = on.then(Instant::now);
    ok()
}

#[cfg(feature = "window")]
/// A shortcut pressed while another program has the keyboard: there is no button to show an error on.
pub async fn press_from_afar(app: Arc<App>, action: String) {
    let problem = press(app.clone(), &action).await.err().map(|e| (Instant::now(), e.1));
    *app.keys.problem.lock().unwrap() = problem;
}

/// Does what a shortcut stands for; `is_action` in the settings lists them.
async fn press(app: Arc<App>, action: &str) -> Answer {
    let s = app.engine.store.get();
    let me = || State(app.clone());
    let flip = |patch: Value| settings(me(), Json(patch));
    match action.split_once(':') {
        Some(("screen", name)) => return screen(me(), Path(serde_json::from_value(json!(name)).map_err(|_| missing())?)).await,
        Some(("scene", id)) => {
            if !s.advanced || !s.scenes.iter().any(|c| c.id == id) {
                return Err(missing());
            }
            let _ = flip(json!({"scene": id})).await?;
            let over = s.scenes.iter().find(|c| c.id == id).map_or(Screen::None, |c| c.screen);
            return screen(me(), Path(over)).await;
        }
        Some(("emote", "random")) => {
            if let Some(e) = find(&s.emotes.list, "random", false) {
                app.engine.fire(e)?;
            }
            return ok();
        }
        Some(("emote", n)) => {
            // a key without an emote does nothing
            if let Some(e) = n.parse().ok().and_then(|n: usize| s.emotes.list.get(n)) {
                app.engine.fire(e)?;
            }
            return ok();
        }
        _ => {}
    }
    match action {
        "go_live" => live(me(), Path("start".into())).await,
        "end_stream" => live(me(), Path("stop".into())).await,
        "record" => record(me(), Path(if app.engine.wide.record.on() || app.engine.tall.record.on() { "stop" } else { "start" }.into())).await,
        "mute" => mute(me(), Path(!app.engine.muted.load(std::sync::atomic::Ordering::Relaxed))).await,
        "mute_game" => {
            let input = if s.mode == Some(Mode::Game) { "computer" } else { "sound" };
            let quiet = s.game_volume == 0.0 || s.strip(input).is_some_and(|m| m.mute);
            let before = if s.game_volume > 0.0 { s.game_volume } else { *app.game_before.lock().unwrap() };
            *app.game_before.lock().unwrap() = before;
            flip(if s.mixing {
                json!({"game_volume": before, "mixer": {input: {"mute": !quiet}}})
            } else {
                json!({"game_volume": if quiet { before } else { 0.0 }})
            })
            .await
        }
        "camera" if s.advanced => Err(Oops::from("Your scenes decide where the camera is.".to_string())),
        "camera" => flip(json!({"camera_on": !s.camera_on})).await,
        "avatar" => flip(json!({"tuber": {"on": !s.tuber.on}})).await,
        "bar" => flip(json!({"screens": {"bar": !s.screens.bar}})).await,
        "alerts" => flip(json!({"alerts": {"on": !s.alerts.on}})).await,
        "skip_alert" => {
            app.engine.overlay.skip_alert();
            ok()
        }
        _ => Err(missing()),
    }
}

async fn live(State(app): Shared, Path(what): Path<String>) -> Answer {
    match what.as_str() {
        "stop" => {
            app.ends.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            app.engine.wide.stream.stop();
            app.engine.tall.stream.stop();
        }
        "start" | "test" => {
            let ends = app.ends.load(std::sync::atomic::Ordering::Relaxed);
            // a second click must not relabel the stream that is running
            if app.engine.wide.stream.on() {
                return ok();
            }
            let s = app.engine.store.get();
            if s.mode.is_none() {
                return Err(Oops::from("First choose what you want to show.".to_string()));
            }
            if s.site != Site::Twitch && what == "test" {
                return Err(Oops::from("Only Twitch can test without viewers. Record instead.".to_string()));
            }
            // a test is for nobody's eyes, and the other site has viewers. Asked first, so it never goes missing unnoticed
            let tall = |v: &Vertical| -> Result<Option<String>, String> {
                let wanted = what == "start" && v.on && v.live;
                wanted.then(|| address(v.site, &v.server, &v.stream_key).map_err(|e| format!("The vertical stream: {e}"))).transpose()
            };
            tall(&s.vertical)?;
            // ONAIR_RTMP is for trying the app against a local server
            let url = match std::env::var("ONAIR_RTMP") {
                Ok(url) => url,
                Err(_) if s.site != Site::Twitch => s.address()?,
                Err(_) => app.twitch.address(what == "test").await?,
            };
            // ended while Twitch was still answering
            if app.ends.load(std::sync::atomic::Ordering::Relaxed) != ends {
                return ok();
            }
            let tall = tall(&app.engine.store.get().vertical)?; // may have changed while Twitch was answering
            // before it starts: a setting saved right now must not take a test for the real thing
            app.testing.store(what == "test", std::sync::atomic::Ordering::Relaxed);
            app.engine.send(false, Target::Site(url))?;
            if let Some(url) = tall.filter(|_| !app.engine.tall.stream.on()) {
                app.engine.send(true, Target::Site(url))?;
            }
        }
        _ => return Err(missing()),
    }
    ok()
}

async fn login(State(app): Shared) -> Answer {
    Ok(Json(json!(app.twitch.log_in(app.engine.clone()).await?)))
}

async fn channel(State(app): Shared) -> Answer {
    Ok(Json(json!(app.twitch.channel().await?)))
}

#[derive(Deserialize)]
struct NewChannel {
    title: String,
    category_id: String,
}

async fn set_channel(State(app): Shared, Json(c): Json<NewChannel>) -> Answer {
    app.twitch.set_channel(&c.title, &c.category_id).await?;
    ok()
}

#[derive(Deserialize)]
struct Ask {
    #[serde(default)]
    q: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cut: bool,
}

async fn categories(State(app): Shared, Query(ask): Query<Ask>) -> Answer {
    Ok(Json(app.twitch.categories(&ask.q).await?))
}

/// Checks an uploaded picture, cuts out the background if asked, and stores it under a new name.
async fn store_picture(app: &Arc<App>, raw: Bytes, cut: bool) -> Result<String, Oops> {
    let app = app.clone();
    let work = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let (raw, ext) = if cut {
            remove_background(&raw)?
        } else {
            let ext = match raw.get(..4) {
                Some([0x89, b'P', b'N', b'G']) => "png",
                Some([b'G', b'I', b'F', _]) => "gif",
                Some([b'R', b'I', b'F', b'F']) => "webp",
                _ => "jpg",
            };
            (raw.to_vec(), ext)
        };
        Sprite::load(&raw)?;
        let name = media_name(ext);
        std::fs::write(app.engine.store.media(&name), raw).map_err(|e| format!("Could not save the picture: {e}"))?;
        Ok(name)
    });
    Ok(work.await.map_err(|_| "That picture can't be read.".to_string())??)
}

fn delete_media(app: &App, file: &str) {
    if safe_name(file) {
        app.engine.forget_media(file);
        let _ = std::fs::remove_file(app.engine.store.media(file));
    }
}

async fn add_emote(State(app): Shared, Query(ask): Query<Ask>, raw: Bytes) -> Answer {
    let file = store_picture(&app, raw, ask.cut).await?;
    let stem = ask.name.rsplit_once('.').map_or(ask.name.as_str(), |n| n.0).trim().to_string();
    let stem = if stem.is_empty() { "emote".to_string() } else { stem };
    app.engine.store.change(|s| {
        let base = command_of(&stem);
        // two emotes with the same command would make the second unreachable
        let taken = |c: &str| s.emotes.list.iter().any(|e| e.command == c);
        let command = if base.is_empty() || !taken(&base) {
            base
        } else {
            (2..).map(|n| format!("{}{n}", base.chars().take(22).collect::<String>())).find(|c| !taken(c)).unwrap_or_default()
        };
        s.emotes.list.push(Emote { file: file.clone(), name: stem.clone(), command, ..Emote::default() });
    })?;
    Ok(Json(json!({ "file": file })))
}

/// Changes one emote through `f`; not found when it's gone.
fn with_emote(app: &App, file: &str, f: impl FnOnce(&mut Emote)) -> Result<(), Oops> {
    let mut found = false;
    app.engine.store.change(|s| {
        if let Some(e) = s.emotes.list.iter_mut().find(|e| e.file == file) {
            found = true;
            f(e);
        }
    })?;
    if found { Ok(()) } else { Err(missing()) }
}

async fn change_emote(State(app): Shared, Path(file): Path<String>, Json(patch): Json<Value>) -> Answer {
    let s = app.engine.store.get();
    let e = s.emotes.list.iter().find(|e| e.file == file).ok_or_else(missing)?;
    let mut v = serde_json::to_value(e).map_err(|e| e.to_string())?;
    for (k, new) in patch.as_object().into_iter().flatten() {
        if k != "file" && k != "sound" {
            v[k] = new.clone();
        }
    }
    let next: Emote = serde_json::from_value(v).map_err(|e| format!("That setting is not valid: {e}"))?;
    let command = command_of(&next.command);
    if !command.is_empty() && s.emotes.list.iter().any(|o| o.file != file && o.command == command) {
        return Err(Oops::from(format!("Another emote already uses !{command}.")));
    }
    with_emote(&app, &file, |e| *e = next)?;
    ok()
}

async fn order(State(app): Shared, Json(files): Json<Vec<String>>) -> Answer {
    app.engine.store.change(|s| {
        s.emotes.list.sort_by_key(|e| files.iter().position(|f| *f == e.file).unwrap_or(usize::MAX));
    })?;
    ok()
}

async fn delete_emote(State(app): Shared, Path(file): Path<String>) -> Answer {
    let mut gone = None;
    app.engine.store.change(|s| {
        if let Some(i) = s.emotes.list.iter().position(|e| e.file == file) {
            gone = Some(s.emotes.list.remove(i));
        }
    })?;
    let e = gone.ok_or_else(missing)?;
    delete_media(&app, &e.file);
    delete_media(&app, &e.sound);
    ok()
}

async fn fire(State(app): Shared, Path(file): Path<String>) -> Answer {
    let s = app.engine.store.get();
    app.engine.fire(s.emotes.list.iter().find(|e| e.file == file).ok_or_else(missing)?)?;
    ok()
}

async fn test_alert(State(app): Shared, Path(kind): Path<String>) -> Answer {
    app.engine.test_alert(crate::alerts::sample(&kind).ok_or_else(missing)?);
    ok()
}

/// Gives a kind of alert another sound, "" for none, and removes the old one.
fn alert_sound(app: &App, kind: &str, name: String) -> Result<(), Oops> {
    let mut old = None;
    app.engine.store.change(|s| old = s.alerts.kinds.get_mut(kind).map(|k| std::mem::replace(&mut k.sound, name)))?;
    delete_media(app, &old.ok_or_else(missing)?);
    Ok(())
}

async fn add_alert_sound(State(app): Shared, Path(kind): Path<String>, Query(ask): Query<Ask>, raw: Bytes) -> Answer {
    let name = store_sound(&app, &ask.name, raw).await?;
    alert_sound(&app, &kind, name.clone()).inspect_err(|_| delete_media(&app, &name))?;
    ok()
}

async fn delete_alert_sound(State(app): Shared, Path(kind): Path<String>) -> Answer {
    alert_sound(&app, &kind, String::new())?;
    ok()
}

/// Checks an uploaded sound and stores it under a new name.
async fn store_sound(app: &App, name: &str, raw: Bytes) -> Result<String, Oops> {
    let ext = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    if !["mp3", "wav", "ogg"].contains(&ext.as_str()) {
        return Err(Oops::from("Use an MP3, WAV or OGG file.".to_string()));
    }
    let name = media_name(&ext);
    let checked = app.engine.store.media(&name);
    tokio::task::spawn_blocking(move || {
        std::fs::write(&checked, raw).map_err(|e| format!("Could not save the sound: {e}"))?;
        decode(&checked).map(drop).inspect_err(|_| drop(std::fs::remove_file(&checked)))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(name)
}

async fn add_sound(State(app): Shared, Path(file): Path<String>, Query(ask): Query<Ask>, raw: Bytes) -> Answer {
    let name = store_sound(&app, &ask.name, raw).await?;
    let mut old = String::new();
    with_emote(&app, &file, |e| old = std::mem::replace(&mut e.sound, name.clone())).inspect_err(|_| delete_media(&app, &name))?;
    delete_media(&app, &old);
    ok()
}

async fn delete_sound(State(app): Shared, Path(file): Path<String>) -> Answer {
    let mut old = String::new();
    with_emote(&app, &file, |e| old = std::mem::take(&mut e.sound))?;
    delete_media(&app, &old);
    ok()
}

/// The PNGtuber's pictures and the transition character.
fn set_picture(app: &App, what: &str, name: String) -> Result<(), Oops> {
    let mut old = None;
    app.engine.store.change(|s| {
        let field = match what {
            "idle" => &mut s.tuber.idle,
            "talk" => &mut s.tuber.talk,
            "idle_blink" => &mut s.tuber.idle_blink,
            "talk_blink" => &mut s.tuber.talk_blink,
            "character" => &mut s.screens.character,
            _ => return,
        };
        old = Some(std::mem::replace(field, name));
    })?;
    delete_media(app, &old.ok_or_else(missing)?);
    Ok(())
}

async fn add_picture(State(app): Shared, Path(what): Path<String>, Query(ask): Query<Ask>, raw: Bytes) -> Answer {
    let name = store_picture(&app, raw, ask.cut).await?;
    set_picture(&app, &what, name.clone()).inspect_err(|_| delete_media(&app, &name))?;
    ok()
}

async fn delete_picture(State(app): Shared, Path(what): Path<String>) -> Answer {
    set_picture(&app, &what, String::new())?;
    ok()
}

#[derive(Deserialize)]
struct Link {
    url: String,
}

/// Gets the update and starts it. The page closes the app after this.
async fn install_update(State(app): Shared) -> Answer {
    let busy = || Oops::from("Stop your stream and recording first. Updating closes the app.".to_string());
    if app.engine.sending() {
        return Err(busy());
    }
    let setup = app.updates.download(&app.engine.store.dir).await?;
    // nothing may start between looking and closing
    let _one = app.engine.starting.lock().unwrap();
    if app.engine.sending() {
        return Err(busy());
    }
    update::install(&setup)?;
    ok()
}

/// Opens a Twitch page, or where new versions are, in the normal browser.
async fn open(Json(link): Json<Link>) -> Answer {
    if !link.url.starts_with("https://www.twitch.tv/") && !link.url.starts_with("https://dashboard.twitch.tv/") && link.url != update::PAGE {
        return Err(missing());
    }
    #[cfg(windows)]
    let (program, first) = ("rundll32", Some("url.dll,FileProtocolHandler"));
    #[cfg(target_os = "macos")]
    let (program, first) = ("open", None::<&str>);
    #[cfg(target_os = "linux")]
    let (program, first) = ("xdg-open", None::<&str>);
    std::process::Command::new(program).args(first).arg(&link.url).spawn().map_err(|e| e.to_string())?;
    ok()
}

/// For chat bots and stream decks: GET /spawn/<command or random>?key=…
async fn spawn(State(app): Shared, Path(command): Path<String>, Query(ask): Query<Ask>) -> Answer {
    let s = app.engine.store.get();
    if !same(&ask.key, &s.link_key) {
        return Err(Oops(StatusCode::FORBIDDEN, "Wrong key. Copy the link from the app again.".into()));
    }
    let e = find(&s.emotes.list, &command.to_lowercase(), false).ok_or_else(missing)?;
    if !app.cool.lock().unwrap().ready(&e.file, s.emotes.cooldown_all, s.emotes.cooldown_each) {
        return Err(Oops(StatusCode::TOO_MANY_REQUESTS, "Too soon after the last one.".into()));
    }
    app.engine.fire(e)?;
    ok()
}

// ---------- phone remote ----------

/// This computer's address on the home network. Nothing is sent; connecting a UDP socket only picks the route.
fn home_address() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback())
}

async fn remote_info(State(app): Shared) -> Answer {
    let ip = home_address().ok_or("This computer is not on a network.".to_string())?;
    let url = format!("http://{ip}:{REMOTE_PORT}/?key={}", app.engine.store.get().remote_key);
    let qr = qrcode::QrCode::new(&url).map_err(|e| e.to_string())?;
    Ok(Json(json!({"url": url, "qr": qr.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).build()})))
}

async fn new_remote_key(State(app): Shared) -> Answer {
    app.engine.store.change(|s| s.remote_key = random_key())?;
    ok()
}

fn remote_allowed(app: &App, r: &Request) -> bool {
    let head = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let s = app.engine.store.get();
    let key = &s.remote_key;
    // A name instead of an address means a website is trying to pose as us
    // a kept-open connection outlives the listener, so "off" is checked here too
    s.remote_on && head("host").parse::<SocketAddr>().is_ok() && (same(head("x-key"), key) || same(query_key(r), key))
}

async fn remote_guard(State(app): Shared, r: Request, next: Next) -> Response {
    if !remote_allowed(&app, &r) {
        return (StatusCode::FORBIDDEN, "Scan the code in the app again.").into_response();
    }
    next.run(r).await
}

async fn remote_state(State(app): Shared) -> Json<Value> {
    let s = app.engine.store.get();
    let (wide, tall) = (&app.engine.wide.stream, &app.engine.tall.stream);
    // never "off" while viewers still see the vertical picture
    let stream = if wide.on() || !tall.on() { wide } else { tall }.status();
    let emotes: Vec<Value> = s.emotes.list.iter().map(|e| json!({"file": e.file, "name": e.name})).collect();
    let scenes: Vec<Value> = s.scenes.iter().filter(|_| s.advanced).map(|c| json!({"id": c.id, "name": c.name, "screen": c.screen})).collect();
    Json(json!({"emotes": emotes, "scenes": scenes, "scene": s.scene, "screen": app.engine.overlay.screen(), "stream": stream,
                "muted": app.engine.muted.load(std::sync::atomic::Ordering::Relaxed)}))
}

fn remote_router(app: Arc<App>) -> Router {
    // Only what a remote needs: no settings, no login, no going live
    Router::new()
        .route("/", get(|| async { Html(include_str!("../ui/remote.html")) }))
        .route("/state", get(remote_state))
        .route("/media/{file}", get(async |State(app): Shared, Path(file): Path<String>| {
            let s = app.engine.store.get();
            if s.emotes.list.iter().any(|e| e.file == file) { serve_media(&app, &file).await } else { Err(missing()) }
        }))
        .route("/emotes/{file}/fire", post(fire))
        .route("/mute/{on}", post(mute))
        .route("/screen/{screen}", post(screen))
        .route("/scene/{id}", post(async |State(app): Shared, Path(id): Path<String>| press(app, &format!("scene:{id}")).await))
        .layer(middleware::from_fn_with_state(app.clone(), remote_guard))
        .with_state(app)
}

/// Listens on the home network only while the remote is switched on.
pub async fn run_remote(app: Arc<App>) {
    loop {
        while !app.engine.store.get().remote_on {
            app.remote.notified().await;
        }
        match tokio::net::TcpListener::bind(("0.0.0.0", REMOTE_PORT)).await {
            Ok(listener) => {
                app.remote_problem.lock().unwrap().clear();
                let off = async {
                    while app.engine.store.get().remote_on {
                        app.remote.notified().await;
                    }
                };
                tokio::select! {
                    _ = async { axum::serve(listener, remote_router(app.clone())).await } => {}
                    _ = off => {}
                }
            }
            Err(e) => {
                *app.remote_problem.lock().unwrap() = format!("The phone remote can't start: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}
