//! Twitch: login with a code (no password or stream key to copy), channel info, chat commands, and live events.
use crate::alerts;
use crate::engine::Engine;
use crate::settings::{Emote, Site, random_key, write_private};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};

const SCOPES: &str = "channel:read:stream_key channel:manage:broadcast chat:read chat:edit \
                      moderator:read:followers channel:read:subscriptions bits:read \
                      channel:read:charity user:read:chat";
const EXPIRED: &str = "Your Twitch login ended. Log in again.";

#[derive(Serialize, Deserialize, Clone)]
struct Login {
    id: String,
    name: String,
    access: String,
    refresh: String,
    expires: u64,
}

#[derive(Serialize, Clone)]
pub struct Line {
    name: String,
    text: String,
}

#[derive(Serialize, Clone)]
pub struct Code {
    code: String,
    url: String,
}

#[derive(Serialize, Clone, Default)]
pub struct Channel {
    pub title: String,
    pub category: String,
    pub category_id: String,
}

pub struct Twitch {
    file: PathBuf,
    client: String,
    http: reqwest::Client,
    login: Mutex<Option<Login>>,
    refreshing: tokio::sync::Mutex<()>,
    pub code: Mutex<Option<Code>>,
    pub problem: Mutex<String>,
    /// from before Onair asked permission for watch streaks and charity donations
    pub old_login: AtomicBool,
    pub chat: Mutex<VecDeque<Line>>,
    pub chat_on: Mutex<bool>,
    outbox: Mutex<Option<mpsc::Sender<String>>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn offline(e: reqwest::Error) -> String {
    eprintln!("twitch: {}", e.without_url());
    "Can't reach Twitch. Check your internet connection.".into()
}

impl Twitch {
    pub fn new(dir: &std::path::Path) -> Self {
        let file = dir.join("twitch.json");
        let login = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
        Self {
            file,
            // The public client ID registered for Emote Deck on dev.twitch.tv; public clients have no secret
            client: std::env::var("ONAIR_TWITCH_CLIENT_ID").unwrap_or("6setycqzeuakcl2my6pb4kvz02hxem".into()),
            http: reqwest::Client::builder().timeout(Duration::from_secs(15)).build().expect("a web client"),
            login: Mutex::new(login),
            refreshing: tokio::sync::Mutex::new(()),
            code: Mutex::new(None),
            problem: Mutex::new(String::new()),
            old_login: AtomicBool::new(false),
            chat: Mutex::new(VecDeque::new()),
            chat_on: Mutex::new(false),
            outbox: Mutex::new(None),
            tasks: Mutex::new(vec![]),
        }
    }

    pub fn name(&self) -> Option<String> {
        self.login.lock().unwrap().as_ref().map(|l| l.name.clone())
    }

    fn save(&self, login: Option<Login>) {
        let done = match &login {
            Some(l) => serde_json::to_vec(l).map_err(std::io::Error::other).and_then(|raw| write_private(&self.file, &raw)),
            None => std::fs::remove_file(&self.file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        if let Err(e) = done {
            eprintln!("twitch login not saved: {e}");
        }
        *self.login.lock().unwrap() = login;
    }

    pub fn log_out(&self) {
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
        *self.code.lock().unwrap() = None;
        *self.chat_on.lock().unwrap() = false;
        self.chat.lock().unwrap().clear();
        self.old_login.store(false, Relaxed);
        self.save(None);
    }

    async fn oauth(&self, path: &str, form: &[(&str, &str)]) -> Result<(StatusCode, Value), String> {
        let r = self.http.post(format!("https://id.twitch.tv/oauth2/{path}")).form(form).send().await.map_err(offline)?;
        let status = r.status();
        Ok((status, r.json().await.unwrap_or_default()))
    }

    /// Shows a code; the rest happens when the user types it on twitch.tv.
    pub async fn log_in(self: &Arc<Self>, engine: Arc<Engine>) -> Result<Code, String> {
        self.log_out();
        self.problem.lock().unwrap().clear();
        let (status, v) = self.oauth("device", &[("client_id", &self.client), ("scopes", SCOPES)]).await?;
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let (device, code) = (text("device_code"), Code { code: text("user_code"), url: text("verification_uri") });
        if !status.is_success() || device.is_empty() || !code.url.starts_with("https://www.twitch.tv/") {
            return Err(format!("Twitch refused the login: {}", text("message")));
        }
        *self.code.lock().unwrap() = Some(code.clone());
        let (me, wait, until) = (self.clone(), v["interval"].as_u64().unwrap_or(5), now() + v["expires_in"].as_u64().unwrap_or(1800));
        let task = tokio::spawn(async move {
            let result = me.wait_for_login(&device, wait, until).await;
            *me.code.lock().unwrap() = None;
            match result {
                Ok(()) => me.clone().listen(engine),
                Err(e) => *me.problem.lock().unwrap() = e,
            }
        });
        self.tasks.lock().unwrap().push(task);
        Ok(code)
    }

    async fn wait_for_login(&self, device: &str, mut wait: u64, until: u64) -> Result<(), String> {
        while now() < until {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let form = [
                ("client_id", self.client.as_str()),
                ("scopes", SCOPES),
                ("device_code", device),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ];
            let Ok((status, v)) = self.oauth("token", &form).await else { continue };
            if !status.is_success() {
                match v["message"].as_str().unwrap_or_default() {
                    "authorization_pending" => continue,
                    "slow_down" => wait += 5,
                    other => return Err(format!("Twitch refused the login: {other}")),
                }
                continue;
            }
            let token = v["access_token"].as_str().unwrap_or_default();
            let who = self.http.get("https://id.twitch.tv/oauth2/validate").header("Authorization", format!("OAuth {token}"));
            let who: Value = who.send().await.map_err(offline)?.json().await.map_err(offline)?;
            let get = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
            if get(&who, "user_id").is_empty() {
                return Err("Twitch sent an unexpected answer. Try again.".into());
            }
            self.save(Some(Login {
                id: get(&who, "user_id"),
                name: get(&who, "login"),
                access: token.into(),
                refresh: get(&v, "refresh_token"),
                expires: now() + v["expires_in"].as_u64().unwrap_or(3600),
            }));
            return Ok(());
        }
        Err("The code expired. Click log in again.".into())
    }

    /// The login with a token that works; `old` is one Twitch just refused.
    async fn fresh(&self, old: Option<&str>) -> Result<Login, String> {
        // Refresh tokens work only once, so two refreshes must never run at the same time
        let _one = self.refreshing.lock().await;
        let login = self.login.lock().unwrap().clone().ok_or("Log in to Twitch first.")?;
        if old.is_none_or(|o| o != login.access) && login.expires > now() + 300 {
            return Ok(login);
        }
        let form = [("client_id", self.client.as_str()), ("grant_type", "refresh_token"), ("refresh_token", &login.refresh)];
        let (status, v) = self.oauth("token", &form).await?;
        if matches!(status.as_u16(), 400 | 401) {
            self.save(None);
            *self.problem.lock().unwrap() = EXPIRED.into();
            return Err(EXPIRED.into());
        }
        let (Some(access), Some(refresh)) = (v["access_token"].as_str(), v["refresh_token"].as_str()) else {
            return Err("Twitch is having trouble. Try again in a moment.".into());
        };
        let next = Login {
            access: access.into(),
            refresh: refresh.into(),
            expires: now() + v["expires_in"].as_u64().unwrap_or(3600),
            ..login
        };
        self.save(Some(next.clone()));
        Ok(next)
    }

    async fn api(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value, String> {
        let mut refused: Option<String> = None;
        loop {
            let login = self.fresh(refused.as_deref()).await?;
            let mut q = query.to_vec();
            if path != "search/categories" && path != "eventsub/subscriptions" {
                q.push(("broadcaster_id", &login.id));
            }
            let mut r = self
                .http
                .request(method.clone(), format!("https://api.twitch.tv/helix/{path}"))
                .query(&q)
                .header("Client-Id", &self.client)
                .bearer_auth(&login.access);
            if let Some(b) = &body {
                r = r.json(b);
            }
            let r = r.send().await.map_err(offline)?;
            let status = r.status();
            if status == StatusCode::UNAUTHORIZED && refused.is_none() {
                refused = Some(login.access);
                continue;
            }
            let v: Value = r.json().await.unwrap_or_default();
            if status.is_success() {
                return Ok(v);
            }
            return Err(format!("Twitch says: {}", v["message"].as_str().unwrap_or("something went wrong")));
        }
    }

    /// The address to stream to, secret key included: never log or show it.
    pub async fn address(&self, test: bool) -> Result<String, String> {
        let v = self.api(Method::GET, "streams/key", &[], None).await?;
        let key = v["data"][0]["stream_key"].as_str().ok_or("Twitch gave no stream key.")?;
        // With bandwidthtest Twitch checks the stream but doesn't show it to anyone
        let test = if test { "?bandwidthtest=true" } else { "" };
        Ok(format!("rtmps://ingest.global-contribute.live-video.net:443/app/{key}{test}"))
    }

    pub async fn channel(&self) -> Result<Channel, String> {
        let v = self.api(Method::GET, "channels", &[], None).await?;
        let get = |k: &str| v["data"][0][k].as_str().unwrap_or_default().to_string();
        Ok(Channel { title: get("title"), category: get("game_name"), category_id: get("game_id") })
    }

    pub async fn set_channel(&self, title: &str, category_id: &str) -> Result<(), String> {
        let title: String = title.trim().chars().take(140).collect();
        let mut body = json!({ "game_id": category_id });
        if !title.is_empty() {
            body["title"] = title.into();
        }
        self.api(Method::PATCH, "channels", &[], Some(body)).await.map(drop)
    }

    pub async fn categories(&self, text: &str) -> Result<Value, String> {
        let v = self.api(Method::GET, "search/categories", &[("query", text), ("first", "8")], None).await?;
        let list = v["data"].as_array().cloned().unwrap_or_default();
        Ok(list.iter().map(|c| json!({"id": c["id"], "name": c["name"], "picture": c["box_art_url"]})).collect())
    }

    /// Starts following chat and events for the logged-in channel.
    pub fn listen(self: Arc<Self>, engine: Arc<Engine>) {
        if self.name().is_none() {
            return;
        }
        let (a, b, c) = (self.clone(), self.clone(), self.clone());
        let (ea, eb) = (engine.clone(), engine.clone());
        let mut tasks = self.tasks.lock().unwrap();
        tasks.push(tokio::spawn(async move { a.chat_loop(ea).await }));
        tasks.push(tokio::spawn(async move { b.events_loop(eb).await }));
        tasks.push(tokio::spawn(async move {
            let mut last = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(20)).await;
                let s = engine.store.get();
                let minutes = s.emotes.list_minutes as u64;
                if minutes > 0 && s.site == Site::Twitch && engine.wide.stream.on() && last.elapsed().as_secs() >= minutes * 60 {
                    c.post_list(&engine);
                    last = Instant::now();
                }
            }
        }));
    }

    pub fn post_list(&self, engine: &Engine) {
        let s = engine.store.get();
        let names: Vec<String> =
            s.emotes.list.iter().filter(|e| e.chat && !e.command.is_empty()).map(|e| format!("!{}", e.command)).collect();
        if names.is_empty() {
            return;
        }
        // One chat message holds at most 500 characters
        let mut text = String::from("Emotes: !random");
        for n in names {
            if text.len() + n.len() > 470 {
                text += " …";
                break;
            }
            text += " ";
            text += &n;
        }
        if let Some(out) = self.outbox.lock().unwrap().as_ref() {
            let _ = out.try_send(text);
        }
    }

    async fn chat_loop(&self, engine: Arc<Engine>) {
        let mut cool = Cooldowns::default();
        let mut listed: Option<Instant> = None;
        let mut refused = None;
        loop {
            let login = match self.fresh(refused.take().as_deref()).await {
                Ok(l) => l,
                Err(e) if e == EXPIRED => return,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    continue;
                }
            };
            if let Ok((ws, _)) = connect_async("wss://irc-ws.chat.twitch.tv:443").await {
                let (mut tx, mut rx) = ws.split();
                let (out, mut outbox) = mpsc::channel::<String>(4);
                *self.outbox.lock().unwrap() = Some(out);
                let hello = [
                    "CAP REQ :twitch.tv/tags".to_string(),
                    format!("PASS oauth:{}", login.access),
                    format!("NICK {}", login.name),
                    format!("JOIN #{}", login.name),
                ];
                for line in hello {
                    let _ = tx.send(Message::text(line)).await;
                }
                loop {
                    tokio::select! {
                        Some(text) = outbox.recv() => {
                            let _ = tx.send(Message::text(format!("PRIVMSG #{} :{text}", login.name))).await;
                        }
                        got = tokio::time::timeout(Duration::from_secs(400), rx.next()) => {
                            let Ok(Some(Ok(message))) = got else { break };
                            let Ok(text) = message.to_text() else { continue };
                            for line in text.lines() {
                                if line.starts_with("PING") {
                                    let _ = tx.send(Message::text(line.replacen("PING", "PONG", 1))).await;
                                } else if from_twitch(line).starts_with("001 ") {
                                    *self.chat_on.lock().unwrap() = true;
                                } else if from_twitch(line).starts_with("NOTICE * :Login authentication failed") {
                                    refused = Some(login.access.clone());
                                } else if let Some((name, said)) = parse_chat(line) {
                                    if said.trim() == "!emotes" && listed.is_none_or(|t| t.elapsed().as_secs() >= 60) {
                                        listed = Some(Instant::now());
                                        self.post_list(&engine);
                                    }
                                    command(&engine, &mut cool, &said);
                                    let mut chat = self.chat.lock().unwrap();
                                    chat.push_back(Line { name, text: said });
                                    if chat.len() > 50 {
                                        chat.pop_front();
                                    }
                                }
                            }
                            if refused.is_some() {
                                break;
                            }
                        }
                    }
                }
            }
            *self.chat_on.lock().unwrap() = false;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    /// Followers, subs and cheers for the top bar.
    async fn events_loop(&self, engine: Arc<Engine>) {
        const FIRST: &str = "wss://eventsub.wss.twitch.tv/ws";
        let mut url = FIRST.to_string();
        loop {
            if self.name().is_none() {
                return;
            }
            let moved = url != FIRST; // Twitch moved us: the subscriptions come along
            let mut next = FIRST.to_string();
            if let Ok((ws, _)) = connect_async(&url).await {
                let (mut tx, mut rx) = ws.split();
                while let Ok(Some(Ok(message))) = tokio::time::timeout(Duration::from_secs(60), rx.next()).await {
                    if let Message::Ping(p) = &message {
                        let _ = tx.send(Message::Pong(p.clone())).await;
                    }
                    let Ok(v) = message.to_text().map(|t| serde_json::from_str::<Value>(t).unwrap_or_default()) else { continue };
                    match v["metadata"]["message_type"].as_str() {
                        Some("session_welcome") if !moved => {
                            let session = v["payload"]["session"]["id"].as_str().unwrap_or_default();
                            self.subscribe(session).await;
                            self.newest_follower(&engine).await;
                        }
                        Some("session_reconnect") => {
                            if let Some(u) = v["payload"]["session"]["reconnect_url"].as_str() {
                                if u.starts_with("wss://eventsub.wss.twitch.tv/") {
                                    next = u.into();
                                }
                            }
                            break;
                        }
                        Some("notification") => {
                            let p = &v["payload"];
                            let kind = p["subscription"]["type"].as_str().unwrap_or_default();
                            if let Some(alert) = alerts::from_twitch(kind, &p["event"], engine.store.get().alerts.big_bits) {
                                engine.alert(alert);
                            }
                        }
                        _ => {}
                    }
                }
            }
            url = next;
            if url == FIRST {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }

    /// Twitch only tells about new followers, so the first time we ask who came last.
    async fn newest_follower(&self, engine: &Engine) {
        if !engine.store.get().screens.follow.is_empty() {
            return;
        }
        if let Ok(v) = self.api(Method::GET, "channels/followers", &[("first", "1")], None).await {
            if let Some(a) = alerts::from_twitch("channel.follow", &v["data"][0], 0).filter(|_| v["data"][0].is_object()) {
                let _ = engine.store.change(|s| s.screens.follow = a.name);
            }
        }
    }

    async fn subscribe(&self, session: &str) {
        let Some(id) = self.login.lock().unwrap().as_ref().map(|l| l.id.clone()) else { return };
        let mine = json!({"broadcaster_user_id": id});
        for (kind, version, condition) in [
            ("channel.follow", "2", json!({"broadcaster_user_id": id, "moderator_user_id": id})),
            ("channel.subscribe", "1", mine.clone()),
            ("channel.subscription.message", "1", mine.clone()),
            ("channel.subscription.gift", "1", mine.clone()),
            ("channel.bits.use", "1", mine.clone()),
            ("channel.raid", "1", json!({"to_broadcaster_user_id": id})),
            ("channel.charity_campaign.donate", "1", mine),
            ("channel.chat.notification", "1", json!({"broadcaster_user_id": id, "user_id": id})), // only for watch streaks
        ] {
            let body = json!({"type": kind, "version": version, "condition": condition,
                              "transport": {"method": "websocket", "session_id": session}});
            if let Err(e) = self.api(Method::POST, "eventsub/subscriptions", &[], Some(body)).await {
                eprintln!("{kind}: {e}"); // subs and cheers need an affiliate channel; the rest still works
                if kind == "channel.chat.notification" {
                    self.old_login.store(e.contains("authorization"), Relaxed);
                }
            }
        }
    }
}

/// "@tags :sender rest" as its three parts. What people type is only ever in the rest.
fn parts(line: &str) -> Option<(&str, &str, &str)> {
    let (tags, rest) = line.strip_prefix('@').and_then(|l| l.split_once(' ')).unwrap_or(("", line));
    let (sender, rest) = rest.strip_prefix(':')?.split_once(' ')?;
    Some((tags, sender, rest))
}

/// What Twitch itself says, not a viewer who types the same words.
fn from_twitch(line: &str) -> &str {
    parts(line).filter(|p| p.1 == "tmi.twitch.tv").map_or("", |p| p.2)
}

/// "@tags :nick!user@host PRIVMSG #channel :text" as (name, text).
fn parse_chat(line: &str) -> Option<(String, String)> {
    let (tags, sender, rest) = parts(line)?;
    let (nick, _) = sender.split_once('!')?;
    let (_, text) = rest.strip_prefix("PRIVMSG #")?.split_once(" :")?;
    let shown = tags.split(';').find_map(|t| t.strip_prefix("display-name=")).filter(|n| !n.is_empty());
    Some((shown.unwrap_or(nick).into(), text.chars().filter(|c| !c.is_control()).collect()))
}

#[derive(Default)]
pub struct Cooldowns {
    all: Option<Instant>,
    each: HashMap<String, Instant>,
}

impl Cooldowns {
    /// True, and counted, when this emote may fire now.
    pub fn ready(&mut self, file: &str, all: f32, each: f32) -> bool {
        let passed = |t: Option<&Instant>, secs: f32| t.is_none_or(|t| t.elapsed().as_secs_f32() >= secs);
        if !passed(self.all.as_ref(), all) || !passed(self.each.get(file), each) {
            return false;
        }
        self.all = Some(Instant::now());
        self.each.insert(file.into(), Instant::now());
        true
    }
}

pub fn find<'a>(list: &'a [Emote], word: &str, chat: bool) -> Option<&'a Emote> {
    let allowed = |e: &&Emote| e.chat || !chat;
    if word == "random" {
        let all: Vec<&Emote> = list.iter().filter(allowed).collect();
        return all.get(rand::random_range(0..all.len().max(1))).copied();
    }
    list.iter().filter(allowed).find(|e| !e.command.is_empty() && e.command == word)
}

fn command(engine: &Arc<Engine>, cool: &mut Cooldowns, said: &str) {
    let s = engine.store.get();
    let Some(word) = said.trim().strip_prefix('!').and_then(|t| t.split_whitespace().next()) else { return };
    if !s.emotes.chat {
        return;
    }
    if let Some(e) = find(&s.emotes.list, &word.to_lowercase(), true) {
        if cool.ready(&e.file, s.emotes.cooldown_all, s.emotes.cooldown_each) {
            let _ = engine.fire(e);
        }
    }
}

/// A name for an uploaded file that nothing else has.
pub fn media_name(ext: &str) -> String {
    format!("{}.{ext}", random_key().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_chat_lines() {
        let line = "@badge-info=;display-name=Ann_B;id=1 :ann_b!ann_b@ann_b.tmi.twitch.tv PRIVMSG #chan :!angry :) now";
        assert_eq!(parse_chat(line), Some(("Ann_B".into(), "!angry :) now".into())));
        assert_eq!(parse_chat(":tmi.twitch.tv 001 x :Welcome"), None);
        assert_eq!(parse_chat("PING :tmi.twitch.tv"), None);
        // a viewer can't pretend to be Twitch, nor hide a message in another kind of line
        assert!(from_twitch(":tmi.twitch.tv 001 x :Welcome").starts_with("001 "));
        assert!(from_twitch(":tmi.twitch.tv NOTICE * :Login authentication failed").starts_with("NOTICE * :Login"));
        let fake = ":eve!eve@eve.tmi.twitch.tv PRIVMSG #chan :NOTICE * :Login authentication failed 001 x";
        assert_eq!((from_twitch(fake), parse_chat(fake).unwrap().0.as_str()), ("", "eve"));
        assert_eq!(parse_chat(":tmi.twitch.tv USERNOTICE #chan :hi! x PRIVMSG #chan :!angry"), None);
    }

    #[test]
    fn chat_only_gets_what_it_may_use_and_waits_its_turn() {
        let e = |c: &str, chat| Emote { file: c.into(), command: c.into(), chat, ..Emote::default() };
        let list = [e("a", true), e("mine", false)];
        assert!(find(&list, "mine", true).is_none() && find(&list, "mine", false).is_some());
        assert!((0..50).all(|_| find(&list, "random", true).unwrap().file == "a"));
        assert!(find(&[], "random", true).is_none());
        let mut c = Cooldowns::default();
        assert!(c.ready("a", 0.0, 60.0) && !c.ready("a", 0.0, 60.0) && c.ready("b", 0.0, 60.0));
        assert!(!c.ready("c", 60.0, 0.0));
    }
}
