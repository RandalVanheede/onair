//! Alerts for followers, subs, cheers, tips and the like: what Twitch and Streamlabs tell us, made ready to show.
use serde::Serialize;
use serde_json::Value;

pub const KINDS: [&str; 7] = ["follow", "sub", "bits", "power_up", "raid", "streak", "donation"];

#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct Alert {
    /// one of `KINDS`
    pub kind: &'static str,
    pub title: String,
    pub name: String,
    pub detail: String,
    /// a big cheer: larger and longer
    pub big: bool,
}

/// Viewers choose these texts, so they are cut to something that fits.
fn short(v: &Value, max: usize) -> String {
    v.as_str().unwrap_or_default().trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

fn count(n: u64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn or(text: String, other: &str) -> String {
    if text.is_empty() { other.into() } else { text }
}

fn joined(parts: [String; 2]) -> String {
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", ")
}

/// A Twitch EventSub event as an alert, or nothing for events that make none.
pub fn from_twitch(event: &str, e: &Value, big_bits: u64) -> Option<Alert> {
    let name = or(short(&e["user_name"], 40), "Anonymous");
    let tier = match e["tier"].as_str() {
        Some("1000") => "tier 1",
        Some("2000") => "tier 2",
        Some("3000") => "tier 3",
        _ => "",
    }
    .to_string();
    let bits = e["bits"].as_u64().unwrap_or(0);
    let mut big = false;
    let (kind, title, name, detail) = match event {
        "channel.follow" => ("follow", "New follower", name, String::new()),
        // the gift event already says who gave it
        "channel.subscribe" if e["is_gift"] != true => ("sub", "New subscriber", name, tier),
        "channel.subscription.message" => {
            ("sub", "Resub", name, joined([e["cumulative_months"].as_u64().map(|m| count(m, "month")).unwrap_or_default(), tier]))
        }
        "channel.subscription.gift" => {
            let who = if e["is_anonymous"] == true { "Anonymous".into() } else { name };
            ("sub", "Gifted subs", who, joined([count(e["total"].as_u64().unwrap_or(1), "gift sub"), tier]))
        }
        "channel.bits.use" => match e["type"].as_str()? {
            "cheer" => {
                big = bits >= big_bits;
                ("bits", "Cheer", name, count(bits, "bit"))
            }
            "power_up" | "custom_power_up" => {
                let what = match e["power_up"]["type"].as_str() {
                    Some("message_effect") => "Message effect",
                    Some("celebration") => "On-screen celebration",
                    Some("gigantify_an_emote") => "Gigantify",
                    _ => "Power-up",
                };
                let what = or(short(&e["custom_power_up"]["title"], 40), what);
                let emote = short(&e["power_up"]["emote"]["name"], 25);
                ("power_up", "Power-up", name, joined([format!("{what} {emote}").trim().into(), count(bits, "bit")]))
            }
            _ => return None,
        },
        "channel.raid" => {
            ("raid", "Raid", or(short(&e["from_broadcaster_user_name"], 40), "Someone"), count(e["viewers"].as_u64().unwrap_or(0), "viewer"))
        }
        "channel.charity_campaign.donate" => {
            let a = &e["amount"];
            let places = a["decimal_places"].as_u64().unwrap_or(2).min(6) as usize;
            let value = a["value"].as_f64().map(|v| format!("{:.places$} {}", v / 10f64.powi(places as i32), short(&a["currency"], 3)));
            let charity = short(&e["charity_name"], 40);
            let whole = if charity.is_empty() { value.unwrap_or_default() } else { format!("{} for {charity}", value.unwrap_or_default()) };
            ("donation", "Charity donation", name, whole.trim().chars().take(40).collect())
        }
        "channel.chat.notification" => {
            // in a shared chat these may also come from the other channels
            if e["notice_type"] != "watch_streak" || e["source_broadcaster_user_id"].as_str().is_some_and(|id| e["broadcaster_user_id"] != id) {
                return None;
            }
            let n = e["watch_streak"]["streak_count"].as_u64().unwrap_or(0);
            ("streak", "Watch streak", or(short(&e["chatter_user_name"], 40), "Someone"), format!("{} in a row", count(n, "stream")))
        }
        _ => return None,
    };
    Some(Alert { kind, title: title.into(), name, detail, big })
}

/// The tips in a Streamlabs event, and whether it held a test or a replay, which must not become the latest donation.
/// Follows, subs and cheers come from Twitch itself, so they are not taken from here too.
pub fn from_streamlabs(e: &Value) -> (Vec<Alert>, bool) {
    let ours = e["type"] == "donation" && (e["for"].is_null() || e["for"] == "streamlabs");
    let (mut tips, mut test) = (vec![], false);
    for m in e["message"].as_array().into_iter().flatten().filter(|_| ours).take(50) {
        let set = |k: &str| !matches!(&m[k], Value::Null | Value::Bool(false)) && m[k] != 0;
        if set("isTest") || set("repeat") {
            test = true;
            continue;
        }
        let ready = or(short(&m["formatted_amount"], 40), &short(&m["formattedAmount"], 40));
        let plain = m["amount"].as_f64().map(|a| format!("{a:.2}")).unwrap_or_else(|| short(&m["amount"], 20));
        let detail = or(ready, format!("{plain} {}", short(&m["currency"], 3)).trim()).chars().take(40).collect();
        let name = or(or(short(&m["name"], 40), &short(&m["from"], 40)), "Anonymous");
        tips.push(Alert { kind: "donation", title: "Donation".into(), name, detail, big: false });
    }
    (tips, test)
}

/// For the Test buttons.
pub fn sample(kind: &str) -> Option<Alert> {
    let (title, detail) = match kind {
        "follow" => ("New follower", ""),
        "sub" => ("Resub", "12 months, tier 1"),
        "bits" => ("Cheer", "1000 bits"),
        "power_up" => ("Power-up", "Gigantify, 100 bits"),
        "raid" => ("Raid", "42 viewers"),
        "streak" => ("Watch streak", "5 streams in a row"),
        _ => ("Donation", "5.00 EUR"),
    };
    let kind = KINDS.into_iter().find(|k| *k == kind)?;
    Some(Alert { kind, title: title.into(), name: "Test viewer".into(), detail: detail.into(), big: kind == "bits" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streamlabs_tips_become_alerts() {
        let of = |e: Value| {
            let (tips, test) = from_streamlabs(&e);
            (tips.into_iter().map(|a| (a.name, a.detail)).collect::<Vec<_>>(), test)
        };
        let is = |n: &str, d: &str| (vec![(n.to_string(), d.to_string())], false);
        assert_eq!(of(json!({"type": "donation", "message": [{"name": "Ann", "amount": "5", "formatted_amount": "€5.00"}]})), is("Ann", "€5.00"));
        assert_eq!(of(json!({"type": "donation", "for": "streamlabs", "message": [{"from": "Bo", "amount": 5, "currency": "EUR"}]})), is("Bo", "5.00 EUR"));
        assert_eq!(of(json!({"type": "donation", "message": [{"amount": "3.10", "isTest": false}]})), is("Anonymous", "3.10"));
        assert_eq!(of(json!({"type": "donation", "message": [{"name": "Ann", "isTest": true}, {"name": "Bo", "repeat": 1}]})), (vec![], true));
        assert_eq!(from_streamlabs(&json!({"type": "donation", "message": [{"amount": 1e300}]})).0[0].detail.len(), 40);
        for other in [json!({"type": "follow", "for": "twitch_account", "message": [{"name": "Ann"}]}), json!({"type": "donation", "message": "x"}), json!(null), json!([1])] {
            assert_eq!(of(other), (vec![], false));
        }
    }

    #[test]
    fn twitch_events_become_alerts() {
        let of = |t: &str, e: Value| from_twitch(t, &e, 1000).map(|a| (a.kind, a.name, a.detail, a.big));
        let is = |k: &'static str, n: &str, d: &str, big| Some((k, n.to_string(), d.to_string(), big));
        assert_eq!(of("channel.follow", json!({"user_name": " Ann\n"})), is("follow", "Ann", "", false));
        assert_eq!(of("channel.subscribe", json!({"user_name": "Bo", "tier": "1000", "is_gift": true})), None);
        assert_eq!(of("channel.subscription.message", json!({"user_name": "Bo", "tier": "2000", "cumulative_months": 1})), is("sub", "Bo", "1 month, tier 2", false));
        assert_eq!(of("channel.subscription.gift", json!({"user_name": "Bo", "is_anonymous": true, "total": 5, "tier": "1000"})), is("sub", "Anonymous", "5 gift subs, tier 1", false));
        assert_eq!(of("channel.bits.use", json!({"user_name": "Cy", "type": "cheer", "bits": 1000})), is("bits", "Cy", "1000 bits", true));
        assert_eq!(of("channel.bits.use", json!({"user_name": "Cy", "type": "power_up", "bits": 1, "power_up": {"type": "gigantify_an_emote", "emote": {"name": "Hi"}}})), is("power_up", "Cy", "Gigantify Hi, 1 bit", false));
        assert_eq!(of("channel.bits.use", json!({"type": "something new"})), None);
        assert_eq!(of("channel.raid", json!({"from_broadcaster_user_name": "Di", "viewers": 7})), is("raid", "Di", "7 viewers", false));
        assert_eq!(of("channel.charity_campaign.donate", json!({"user_name": "Ed", "charity_name": "Cats", "amount": {"value": 1050, "decimal_places": 2, "currency": "EUR"}})), is("donation", "Ed", "10.50 EUR for Cats", false));
        assert_eq!(of("channel.chat.notification", json!({"notice_type": "watch_streak", "chatter_user_name": "Flo", "watch_streak": {"streak_count": 5}})), is("streak", "Flo", "5 streams in a row", false));
        assert_eq!(of("channel.chat.notification", json!({"notice_type": "watch_streak", "watch_streak": {}, "broadcaster_user_id": "1", "source_broadcaster_user_id": "2"})), None);
        assert_eq!(of("channel.chat.notification", json!({"notice_type": "resub"})), None);
        // nonsense never panics
        for t in ["channel.follow", "channel.subscription.gift", "channel.charity_campaign.donate", "channel.raid"] {
            assert!(from_twitch(t, &json!([1, null]), 0).is_some());
        }
        assert!(KINDS.iter().all(|k| sample(k).is_some_and(|a| a.kind == *k)) && sample("x").is_none());
    }
}
