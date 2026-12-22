//! Tips from Streamlabs. Its Socket API is Socket.IO v2, of which only a ping and "42" packets matter here.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::alerts::{Alert, from_streamlabs};
use crate::engine::Engine;

const SERVER: &str = "wss://sockets.streamlabs.com/socket.io/";
const REFUSED: &str = "Streamlabs refused the token. Copy it again.";

#[derive(Default)]
pub struct Tips {
    /// how it goes, for the page; empty while there is no token
    pub status: Mutex<String>,
    /// the token was changed
    pub changed: Notify,
}

impl Tips {
    fn say(&self, text: &str) {
        *self.status.lock().unwrap() = text.into();
    }

    /// Does nothing at all until there is a token.
    pub async fn run(&self, engine: Arc<Engine>) {
        loop {
            let token = engine.store.get().tip_token.clone();
            if token.is_empty() {
                self.say("");
                self.changed.notified().await;
                continue;
            }
            tokio::select! {
                _ = self.follow(SERVER, &token, |a| engine.alert(a)) => {}
                _ = self.changed.notified() => {}
            }
        }
    }

    /// Stays connected, for as long as it is asked to.
    async fn follow(&self, server: &str, token: &str, tip: impl Fn(Alert)) {
        let mut wait = 2;
        loop {
            self.say("Connecting to Streamlabs…");
            // errors are not printed: they can hold the address, and so the token
            if self.session(server, token, &tip, &mut wait).await == Some(REFUSED) {
                self.say(REFUSED);
                sleep(Duration::from_secs(300)).await; // in case the fault was theirs
                continue;
            }
            self.say("No connection with Streamlabs. Trying again. If this stays, copy the token again.");
            sleep(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(60);
        }
    }

    async fn session(&self, server: &str, token: &str, tip: &impl Fn(Alert), wait: &mut u64) -> Option<&'static str> {
        let address = format!("{server}?token={token}&EIO=3&transport=websocket");
        let (mut ws, _) = timeout(Duration::from_secs(15), connect_async(address)).await.ok()?.ok()?;
        let mut every = Duration::from_secs(25);
        let mut ping = Instant::now() + every;
        let mut heard = Instant::now();
        loop {
            let message = tokio::select! {
                m = ws.next() => m?.ok()?,
                _ = sleep_until(ping) => {
                    if heard.elapsed() > every * 2 {
                        return None; // the other side is gone
                    }
                    ws.send(Message::text("2")).await.ok()?;
                    ping = Instant::now() + every;
                    continue;
                }
            };
            heard = Instant::now();
            let Message::Text(text) = message else { continue };
            let text = text.as_str();
            if text == "2" {
                ws.send(Message::text("3")).await.ok()?;
            } else if text.starts_with("40") {
                self.say("Connected to Streamlabs.");
                *wait = 2;
            } else if text.starts_with("44") {
                return Some(REFUSED);
            } else if text.starts_with("41") || text == "1" {
                return None; // they hung up, but left the line open
            } else if let Some(event) = text.strip_prefix("42") {
                let v: Value = serde_json::from_str(event).unwrap_or_default();
                if v[0] == "event" {
                    let (tips, test) = from_streamlabs(&v[1]);
                    tips.into_iter().for_each(tip);
                    if test {
                        self.say("Connected to Streamlabs. A test arrived; tests are not shown.");
                    }
                }
            } else if let Some(hello) = text.strip_prefix('0') {
                let v: Value = serde_json::from_str(hello).unwrap_or_default();
                every = Duration::from_millis(v["pingInterval"].as_u64().unwrap_or(25_000).clamp(1_000, 60_000));
                ping = Instant::now() + every;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn follows_tips_and_tells_when_the_token_is_refused() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("ws://{}/", listener.local_addr().unwrap());
        let streamlabs = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for line in [
                r#"0{"sid":"x","pingInterval":1000}"#,
                "40",
                "42nonsense",
                r#"42["event",{"type":"donation","message":[{"name":"Ann","formatted_amount":"€5.00"}]}]"#,
            ] {
                ws.send(Message::text(line)).await.unwrap();
            }
            assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("2")); // keeps the line open
            ws.send(Message::text("44\"no\"")).await.unwrap();
        });
        let (tips, seen) = (Tips::default(), Mutex::new(vec![]));
        let refused = async {
            streamlabs.await.unwrap();
            while *tips.status.lock().unwrap() != REFUSED {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(10), async {
            tokio::select! { _ = tips.follow(&server, "abc", |a| seen.lock().unwrap().push(a.name)) => {}, _ = refused => {} }
        })
        .await
        .unwrap();
        assert_eq!((*seen.lock().unwrap()).clone(), ["Ann"]);
    }
}
