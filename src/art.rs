//! EmoteDeck's artwork as SVG in the user's four colours: the mascot, the icons, the top bar, the border and the full screens.
use crate::overlay::{Screen, escape};
use crate::settings::Screens;
use std::fmt::Write;

/// Shapes of the game window in the border, width:height.
pub const SHAPES: [&str; 14] = ["16:9", "4:5", "3:4", "1:1", "5:4", "4:3", "3:2", "16:10", "18:9", "19:9", "19.5:9", "20:9", "21:9", "32:9"];
const HEART: &str = "M50 88C20 66 6 50 6 32C6 18 17 8 30 8C39 8 46 13 50 21C54 13 61 8 70 8C83 8 94 18 94 32C94 50 80 66 50 88Z";
const BODY: &str = "M70 18C96 18 112 40 112 66C112 92 94 104 70 104C46 104 28 92 28 66C28 40 44 18 70 18Z";

/// `t` = 0 gives a, 1 gives b.
fn mix(a: &str, b: &str, t: f32) -> String {
    let part = |c: &str, i: usize| c.get(i..i + 2).and_then(|v| u8::from_str_radix(v, 16).ok()).unwrap_or(0) as f32;
    [1, 3, 5].iter().fold("#".into(), |s, &i| format!("{s}{:02x}", (part(a, i) + (part(b, i) - part(a, i)) * t).round() as u8))
}

/// The gradients the other pieces use.
pub fn defs(s: &Screens) -> String {
    let fade = |id: &str, c: &str, a: f32| format!(r##"<radialGradient id="{id}"><stop stop-color="{c}" stop-opacity="{a}"/><stop offset="1" stop-color="{c}" stop-opacity="0"/></radialGradient>"##);
    format!(
        r##"<defs>{}{}{}{}<radialGradient id="bodyC" cx=".38" cy=".3" r=".8"><stop stop-color="{}"/><stop offset=".45" stop-color="{}"/><stop offset="1" stop-color="{night}"/></radialGradient>
<linearGradient id="barG" x2="0" y2="1"><stop stop-color="{}"/><stop offset=".45" stop-color="{ground}"/><stop offset="1" stop-color="{night}"/></linearGradient>
<linearGradient id="skyG" x2="0" y2="1"><stop stop-color="{}"/><stop offset=".55" stop-color="{ground}"/><stop offset="1" stop-color="{}"/></linearGradient>
<linearGradient id="nightG" x2="0" y2="1"><stop stop-color="{}"/><stop offset=".55" stop-color="{night}"/><stop offset="1" stop-color="{}"/></linearGradient>
<radialGradient id="bodyP" cx=".38" cy=".3" r=".8"><stop stop-color="{}"/><stop offset=".45" stop-color="{}"/><stop offset="1" stop-color="{night}"/></radialGradient>
<radialGradient id="moonG" cx=".35" cy=".35"><stop stop-color="#fff"/><stop offset=".6" stop-color="{}"/><stop offset="1" stop-color="{}"/></radialGradient>
<linearGradient id="mugG"><stop stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient>{}
<filter id="soft" x="-10%" y="-50%" width="120%" height="200%"><feGaussianBlur stdDeviation="10"/></filter></defs>"##,
        fade("haloP", &s.accent, 0.7),
        fade("haloC", &s.glow, 0.7),
        fade("orbP", &s.accent, 0.35),
        fade("orbC", &s.glow, 0.3),
        mix(&s.glow, "#ffffff", 0.5),
        mix(&s.glow, &s.ground, 0.6),
        mix(&s.ground, "#ffffff", 0.12),
        mix(&s.ground, "#000000", 0.35),
        mix(&s.ground, "#ffffff", 0.12),
        mix(&s.night, "#000000", 0.6),
        mix(&s.night, "#ffffff", 0.1),
        mix(&s.accent, "#ffffff", 0.55),
        mix(&s.accent, &s.night, 0.4),
        mix(&s.accent, "#ffffff", 0.82),
        mix(&s.accent, "#ffffff", 0.45),
        mix(&s.glow, "#ffffff", 0.5),
        mix(&s.glow, "#000000", 0.25),
        fade("haloW", "#ffffff", 0.55),
        ground = s.ground,
        night = s.night,
    )
}

/// How the mascot looks on this screen, in a space of 140 by 130; needs `defs`. On "Ending soon" its right arm is a piece of its own.
pub fn mascot(s: &Screens, screen: Screen, blink: bool) -> String {
    let (off, wave) = (screen == Screen::Offline, screen == Screen::Ending);
    let (glow, accent) = (&s.glow, &s.accent);
    let (color, body) = if off { (accent, "bodyP") } else { (glow, "bodyC") };
    let line = r##"fill="none" stroke="#fff" stroke-linecap="round""##;
    let (face, extra) = match screen {
        Screen::Brb | Screen::Offline => (
            format!(r##"<path d="M50 64q6 5 12 0M78 64q6 5 12 0" {line} stroke-width="3.5"/><circle cx="70" cy="78" r="3" fill="#fff"/>"##),
            if off {
                // between the two colours of the picture, so the nightcap stands out from the body
                let cap = mix(accent, &s.ground, 0.5);
                format!(
                    r##"<radialGradient id="capG" cx=".38" cy=".3" r=".8"><stop stop-color="{light}"/><stop offset=".45" stop-color="{cap}"/><stop offset="1" stop-color="{dark}"/></radialGradient>
<path d="M108 44C108 16 90 4 66 4C36 4 11 18 11 52L18 53C19 42 25 36 34 42Q70 24 108 44Z" fill="url(#capG)" stroke="{edge}" stroke-width="3" stroke-linejoin="round"/>
<path d="M36 34Q36 22 46 14" {line} stroke-width="3" opacity=".3"/><ellipse cx="76" cy="14" rx="13" ry="4" fill="#fff" opacity=".4" transform="rotate(10 76 14)"/>
<path d="M31 52C37 40 52 35 70 35C88 35 103 40 109 52" fill="none" stroke="#000" stroke-width="11" stroke-linecap="round" opacity=".2"/><path d="M30 48C36 36 52 31 70 31C88 31 104 36 110 48" {line} stroke-width="11"/>
<circle cx="14" cy="57" r="9" fill="#fff"/><path d="M7 60Q12 66 20 61" fill="none" stroke="{cap}" stroke-width="2.5" stroke-linecap="round" opacity=".45"/>"##,
                    light = mix(&cap, "#ffffff", 0.5),
                    dark = mix(&cap, &s.night, 0.65),
                    edge = mix(&cap, "#ffffff", 0.35),
                )
            } else {
                format!(
                    r##"<path d="M120 92q8 0 8 8t-8 8" fill="none" stroke="{glow}" stroke-width="4"/><rect x="100" y="88" width="22" height="24" rx="5" fill="url(#mugG)" stroke="#fff" stroke-width="2"/>
<rect x="104" y="92" width="4" height="14" rx="2" fill="#fff" opacity=".6"/>"##
                )
            },
        ),
        Screen::Ending => (format!(r##"<path d="M50 66q6-9 12 0M78 66q6-9 12 0" {line} stroke-width="3.5"/><path d="M62 76q8 10 16 0z" fill="#fff"/>"##), String::new()),
        _ => (
            format!(
                r##"<ellipse cx="56" cy="62" rx="5" ry="{ry}" fill="#fff"/><ellipse cx="84" cy="62" rx="5" ry="{ry}" fill="#fff"/><path d="M64 76q6 6 12 0" {line} stroke-width="3"/>"##,
                ry = if blink { 0.7 } else { 7.0 }
            ),
            format!(
                r##"<path d="M30 60C30 6 110 6 110 60" fill="none" stroke="#fff" stroke-width="5"/>
<rect x="20" y="50" width="16" height="26" rx="7" fill="{accent}" stroke="#fff" stroke-width="2"/><rect x="104" y="50" width="16" height="26" rx="7" fill="{accent}" stroke="#fff" stroke-width="2"/>
<rect x="23" y="54" width="4" height="12" rx="2" fill="#fff" opacity=".6"/><rect x="107" y="54" width="4" height="12" rx="2" fill="#fff" opacity=".6"/>"##
            ),
        ),
    };
    format!(
        r##"<ellipse cx="70" cy="122" rx="36" ry="5" fill="#000" opacity=".3"/>
<ellipse cx="54" cy="112" rx="11" ry="7" fill="{color}" stroke="#fff" stroke-width="1.5"/><ellipse cx="86" cy="112" rx="11" ry="7" fill="{color}" stroke="#fff" stroke-width="1.5"/>
<path d="M30 76q-14 6-12 20" fill="none" stroke="{color}" stroke-width="8" stroke-linecap="round"/>{arm}
<path d="{BODY}" fill="none" stroke="{color}" stroke-width="14" opacity=".22"/><path d="{BODY}" fill="url(#{body})" stroke="{color}" stroke-width="4"/>
<path d="M40 86Q70 108 100 86" fill="none" stroke="#000" stroke-width="6" opacity=".18" stroke-linecap="round"/>
{shine}<circle cx="46" cy="74" r="6" fill="{accent}" opacity=".75"/><circle cx="94" cy="74" r="6" fill="{accent}" opacity=".75"/>{face}{extra}"##,
        arm = if wave { String::new() } else { arm(color) },
        // under the nightcap there is none
        shine = if off { "" } else { r##"<ellipse cx="52" cy="38" rx="13" ry="7" fill="#fff" opacity=".55" transform="rotate(-28 52 38)"/><circle cx="68" cy="30" r="3" fill="#fff" opacity=".75"/>"## },
    )
}

/// The right arm, which turns around (110, 76).
pub fn arm(color: &str) -> String {
    format!(r##"<path d="M110 76q14 6 12 20" fill="none" stroke="{color}" stroke-width="8" stroke-linecap="round"/>"##)
}

/// The rail that pulls the next screen down: across the picture, with room for its glow above and its shadow below.
/// Also where its lower edge is.
pub fn rail(s: &Screens, tall: bool) -> (String, f32, f32) {
    let (w, high, line, round) = if tall { (1080.0, 6.0, 0.5, 3.0) } else { (1920.0, 3.4, 0.3, 1.7) };
    let u = w / 100.0;
    let (top, total) = (3.0 * u, (high + 8.0) * u);
    let bar = format!(r##"x="{}" width="{}" height="{}" rx="{}""##, -0.02 * w, 1.04 * w, high * u, round * u);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{total}"><defs><linearGradient id="r" x2="0" y2="1"><stop stop-color="{}"/><stop offset=".4" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient>
<filter id="a" y="-100%" height="300%"><feGaussianBlur stdDeviation="{}"/></filter><filter id="b" y="-100%" height="300%"><feGaussianBlur stdDeviation="{}"/></filter></defs>
<rect y="{}" {bar} fill="#000028" fill-opacity=".55" filter="url(#b)"/><rect y="{top}" {bar} fill="{glow}" fill-opacity=".45" filter="url(#a)"/><rect y="{top}" {bar} fill="{glow}"/><rect y="{}" {bar} fill="url(#r)"/></svg>"##,
        mix(&s.ground, "#ffffff", 0.35),
        s.ground,
        mix(&s.ground, "#000000", 0.4),
        0.5 * u,
        1.2 * u,
        top + 1.4 * u,
        top + line * u,
        glow = s.glow,
    );
    (svg, total, top + high * u)
}

/// The mascot that hangs from the rail by its hands, in a space of 140 by 150; needs `defs`. Its feet are pieces of their own.
pub fn hanging(s: &Screens) -> String {
    let (glow, accent) = (&s.glow, &s.accent);
    format!(
        r##"<path d="M34 100Q20 54 50 10M106 100Q120 54 90 10" fill="none" stroke="{glow}" stroke-width="8" stroke-linecap="round"/>
<circle cx="50" cy="9" r="8" fill="{glow}" stroke="#fff" stroke-width="2"/><circle cx="90" cy="9" r="8" fill="{glow}" stroke="#fff" stroke-width="2"/>
<g transform="translate(0 34)"><path d="{BODY}" fill="none" stroke="{glow}" stroke-width="14" opacity=".22"/><path d="{BODY}" fill="url(#bodyC)" stroke="{glow}" stroke-width="4"/>
<path d="M40 86Q70 108 100 86" fill="none" stroke="#000" stroke-width="6" opacity=".18" stroke-linecap="round"/><ellipse cx="52" cy="38" rx="13" ry="7" fill="#fff" opacity=".55" transform="rotate(-28 52 38)"/>
<circle cx="46" cy="74" r="6" fill="{accent}" opacity=".75"/><circle cx="94" cy="74" r="6" fill="{accent}" opacity=".75"/>
<path d="M50 58l11 6-11 6M90 58l-11 6 11 6" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/>
<ellipse cx="70" cy="81" rx="6" ry="7" fill="#fff"/><path d="M116 30q-5 8 0 11q5-3 0-11z" fill="{}"/></g>"##,
        mix(glow, "#ffffff", 0.7)
    )
}

/// One of its feet, which kicks around (`x`, 137).
pub fn foot(s: &Screens, x: f32) -> String {
    format!(r##"<ellipse cx="{x}" cy="144" rx="10" ry="7" fill="{}" stroke="#fff" stroke-width="1.5"/>"##, s.glow)
}

/// How far down the rail is, in hundredths of the width; `t` from 0 to 1. It drops in, is tugged twice, and is dragged down.
/// What hangs from it reaches from `up` to `down`, and begins and ends out of sight.
pub fn pulled(t: f32, high: f32, tall: bool, (up, down): (f32, f32)) -> f32 {
    let k: f32 = if tall { 1.7 } else { 1.0 };
    const IN: (f32, f32) = (0.42, 1.0);
    const OUT: (f32, f32) = (0.0, 0.58);
    const BOTH: (f32, f32) = (0.42, 0.58);
    let steps = [(0.0, (-26.0 * k).min(-down), IN), (0.12, 0.0, OUT), (0.2, 9.0 * k, BOTH), (0.3, 4.0 * k, BOTH), (0.44, 21.0 * k, BOTH), (0.56, 17.0 * k, IN), (0.86, high, OUT), (1.0, high + (28.0 * k).max(-up), BOTH)];
    let t = t.clamp(0.0, 1.0);
    let i = steps.windows(2).position(|p| t <= p[1].0).unwrap_or(steps.len() - 2);
    let ((t0, a, (x1, x2)), (t1, b, _)) = (steps[i], steps[i + 1]);
    // CSS easing: a curve whose time runs along x
    let x = (t - t0) / (t1 - t0);
    let (mut low, mut top) = (0.0f32, 1.0f32);
    for _ in 0..16 {
        let v = (low + top) / 2.0;
        let at = 3.0 * (1.0 - v) * (1.0 - v) * v * x1 + 3.0 * (1.0 - v) * v * v * x2 + v * v * v;
        if at < x { low = v } else { top = v }
    }
    let v = (low + top) / 2.0;
    a + (b - a) * (3.0 * (1.0 - v) * v * v + v * v * v)
}

/// What floats up from the mascot, two in turns: steam from the mug, or snores.
pub fn rising(s: &Screens, screen: Screen) -> Option<[String; 2]> {
    let steam = |x: i32| format!(r##"<path d="M{x} 82q-4-6 0-12t0-12" fill="none" stroke="#fff" stroke-width="2.5" stroke-linecap="round" opacity=".8"/>"##);
    let snore = |x: i32, y: i32| format!(r##"<text x="{x}" y="{y}" font-size="14" fill="{}">z</text>"##, s.glow);
    match screen {
        Screen::Brb => Some([steam(106) + &snore(100, 22), steam(114) + &snore(108, 14)]),
        Screen::Offline => Some([snore(114, 22), snore(122, 14)]),
        _ => None,
    }
}

/// A small picture in 100 by 100 for each kind of alert, with a halo that sticks out; needs `defs`.
pub fn icon(kind: &str, s: &Screens) -> String {
    let (p, y) = (&s.accent, &s.glow);
    let (halo, body) = match kind {
        "follow" => ("P", format!(r##"<path d="{HEART}" fill="{p}" stroke="#fff" stroke-width="4"/><ellipse cx="28" cy="28" rx="8" ry="5" fill="#fff" opacity=".6" transform="rotate(-30 28 28)"/>"##)),
        "sub" => ("C", format!(r##"<path d="M50 6l13 27 30 4-22 21 5 30-26-14-26 14 5-30L7 37l30-4z" fill="{y}" stroke="#fff" stroke-width="4" stroke-linejoin="round"/><ellipse cx="40" cy="36" rx="6" ry="4" fill="#fff" opacity=".6"/>"##)),
        "bits" => ("P", format!(r##"<path d="M50 6L88 40L50 94L12 40Z" fill="{p}" stroke="#fff" stroke-width="4" stroke-linejoin="round"/><path d="M12 40H88M50 6L34 40L50 94L66 40Z" fill="none" stroke="#fff" stroke-width="3" opacity=".55"/>"##)),
        "power_up" => ("C", format!(r##"<path d="M58 4L18 56H46L38 96L82 40H54Z" fill="{y}" stroke="#fff" stroke-width="4" stroke-linejoin="round"/><path d="M52 16L34 46" stroke="#fff" stroke-width="4" stroke-linecap="round" opacity=".6"/>"##)),
        "raid" => ("P", format!(r##"<path d="M50 4C70 18 76 44 68 70H32C24 44 30 18 50 4Z" fill="{p}" stroke="#fff" stroke-width="4" stroke-linejoin="round"/><circle cx="50" cy="38" r="9" fill="#fff" opacity=".85"/><path d="M32 62L16 80L34 76M68 62L84 80L66 76" fill="{y}" stroke="#fff" stroke-width="3" stroke-linejoin="round"/><path d="M42 76Q50 98 58 76" fill="{y}" stroke="#fff" stroke-width="3"/>"##)),
        "streak" => ("P", format!(r##"<path d="M50 4C56 24 78 34 78 62A28 28 0 0 1 22 62C22 46 32 38 36 26C40 38 46 40 48 40C46 28 46 16 50 4Z" fill="{p}" stroke="#fff" stroke-width="4" stroke-linejoin="round"/><path d="M50 50C54 60 64 64 64 74A14 14 0 0 1 36 74C36 66 42 62 44 56C46 62 48 62 50 50Z" fill="{y}"/>"##)),
        _ => ("C", format!(r##"<circle cx="50" cy="50" r="42" fill="{y}" stroke="#fff" stroke-width="4"/><circle cx="50" cy="50" r="31" fill="none" stroke="#fff" stroke-width="3" opacity=".55"/><path d="M58 36a14 14 0 1 0 0 28M36 46h18M36 54h18" fill="none" stroke="#fff" stroke-width="5" stroke-linecap="round"/>"##)),
    };
    format!(r##"<circle cx="50" cy="50" r="62" fill="url(#halo{halo})"/>{body}"##)
}

/// The bar with the newest follower and so on, across the whole width, and where it ends. Needs `defs`. None when it shows nothing.
pub fn bar(s: &Screens, tall: bool) -> Option<(String, f32)> {
    let items: Vec<(&str, &str, &str)> = [
        (s.bar_follow, "follow", "Follower", s.follow.as_str()),
        (s.bar_sub, "sub", "Subscriber", s.sub.as_str()),
        (s.bar_cheer, "bits", "Cheer", s.cheer.as_str()),
        (s.bar_donation, "donation", "Donation", s.donation.as_str()),
    ]
    .into_iter()
    .filter_map(|(on, kind, label, text)| on.then_some((kind, label, if text.is_empty() { "no one yet" } else { text })))
    .collect();
    let n = items.len();
    if n == 0 {
        return None;
    }
    // EmoteDeck's sizes, in hundredths of the width
    let vw = if tall { 10.8 } else { 19.2 };
    let (cols, rows) = if tall { (n.div_ceil(2), n.min(2)) } else { (n, 1) };
    let (side, top, height, line, round) = if tall { (3.0, 3.0, if rows == 2 { 20.6 } else { 13.2 }, 0.5, 4.0) } else { (1.6, 1.4, 6.4, 0.3, 2.2) };
    let (pet, from, gap, size, small, big) = if tall { (13.0, 5.5, 2.4, 6.0, 2.2, 3.4) } else { (6.6, 2.9, 1.4, 3.4, 1.1, 1.7) };
    let first = from + pet + gap;
    let cell = (100.0 - side - if tall { 3.5 } else { 2.1 } - first + gap) / cols as f32;
    let indent = if tall { 2.4 } else { 1.4 };
    let text = indent + size + if tall { 1.8 } else { 1.0 };
    // about as many letters as fit; the clip catches the odd wide name
    let most = ((cell - gap - text) / (big * 0.56)).max(3.0) as usize;
    let u = |v: f32| v * vw;
    let edge = format!(r##"x="{}" y="{}" width="{}" height="{}" rx="{}""##, u(side + line / 2.0), u(top + line / 2.0), u(100.0 - 2.0 * side - line), u(height - line), u(round - line / 2.0));
    let mut out = format!(
        r##"<rect {edge} fill="none" stroke="{glow}" stroke-width="{}" filter="url(#soft)"/><rect {edge} fill="url(#barG)" stroke="{glow}" stroke-width="{}"/>
<g transform="translate({} {}) scale({})">{}</g>"##,
        u(line * 2.5),
        u(line),
        u(from),
        u(top + height / 2.0 - pet * if tall { 0.47 } else { 0.55 }),
        u(pet) / 140.0,
        mascot(s, Screen::Border, false),
        glow = s.glow,
    );
    for (i, (kind, label, name)) in items.iter().enumerate() {
        let (x, middle) = (first + (i % cols) as f32 * cell, top + height * ((i / cols) as f32 * 2.0 + 1.0) / (rows as f32 * 2.0));
        let short: String = if name.chars().count() > most { name.chars().take(most - 1).chain(['…']).collect() } else { (*name).into() };
        let _ = write!(
            out,
            r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#fff" opacity=".18"/><g transform="translate({} {}) scale({})">{}</g>
<clipPath id="n{i}"><rect x="{x0}" y="0" width="{}" height="{}"/></clipPath><g clip-path="url(#n{i})"><text x="{x0}" y="{}" font-size="{}" fill="{}">{label}</text><text x="{x0}" y="{}" font-size="{}" fill="#fff">{}</text></g>"##,
            u(x),
            u(middle - size * 0.5),
            u(0.15),
            u(size),
            u(x + indent),
            u(middle - size / 2.0),
            u(size) / 100.0,
            icon(kind, s),
            u(cell - gap - text),
            u(top + height),
            u(middle - big * 0.3),
            u(small),
            s.glow,
            u(middle + big * 0.72),
            u(big),
            escape(&short),
            x0 = u(x + text),
        );
    }
    Some((out, u(top + height)))
}

/// Where the game goes in the border, as (x, y, width, height). A shape too tall for the space under the bar gets narrower.
pub fn window(s: &Screens, shape: &str, tall: bool) -> (f32, f32, f32, f32) {
    let flat = shape.split_once(':').and_then(|(w, h)| Some(h.parse::<f32>().ok()? / w.parse::<f32>().ok()?)).unwrap_or(0.5625);
    let (w, h): (f32, f32) = if tall { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
    let vw = w / 100.0;
    if tall {
        let (m, y) = (3.0 * vw, 30.0 * vw);
        let gw = (w - 2.0 * m).min((h - y - 2.0 * m) / flat);
        ((w - gw) / 2.0, y, gw, gw * flat)
    } else {
        let m = 1.6 * vw;
        let gw = (s.border_size * vw).min((h - m - 10.5 * vw) / flat);
        (w - m - gw, h - m - gw * flat, gw, gw * flat)
    }
}

/// The whole border, with the window still closed.
pub fn border(s: &Screens, shape: &str, tall: bool) -> String {
    let (w, h): (f32, f32) = if tall { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
    let (x, y, gw, gh) = window(s, shape, tall);
    let (line, round) = if tall { (8.64, 25.9) } else { (8.64, 26.9) };
    let ring = format!(r##"x="{}" y="{}" width="{}" height="{}" rx="{}""##, x - line / 2.0, y - line / 2.0, gw + line, gh + line, round - line / 2.0);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-weight="700">{}
<rect width="{w}" height="{h}" fill="{night}"/><rect width="{w}" height="{h}" fill="url(#skyG)"/>{}
<rect {ring} fill="none" stroke="{glow}" stroke-width="{}" filter="url(#soft)"/><rect {ring} fill="{night}" stroke="{glow}" stroke-width="{line}"/>{}</svg>"##,
        defs(s),
        backdrop(s, false, w, h),
        line * 2.0,
        bar(s, tall).map(|b| b.0).unwrap_or_default(),
        night = s.night,
        glow = s.glow,
    )
}

/// Dust, clouds and fairy lights, with small shapes around the middle. By night the lights are out and the moon is up.
fn backdrop(s: &Screens, off: bool, w: f32, h: f32) -> String {
    let mut seed = 11u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let (white, black) = ("#ffffff", "#000000");
    let base = if off { &s.night } else { &s.ground };
    // the scenery is 1600 by 900, and loses its sides in a tall picture
    let scale = h / 900.0;
    let mut out = format!(
        r##"<g transform="translate({} 0) scale({scale})"><circle cx="160" cy="260" r="420" fill="url(#orbP)"/><circle cx="1480" cy="640" r="460" fill="url(#orbC)"/>"##,
        (w - 1600.0 * scale) / 2.0
    );
    for _ in 0..70 {
        let _ = write!(out, r##"<circle cx="{}" cy="{}" r="{}" fill="#fff" opacity="{}"/>"##, rnd() * 1600.0, rnd() * 620.0, 0.8 + rnd() * 2.0, 0.15 + rnd() * 0.5);
    }
    if off {
        let _ = write!(
            out,
            r##"<circle cx="1360" cy="190" r="170" fill="url(#haloW)"/><circle cx="1360" cy="190" r="78" fill="url(#moonG)"/><circle cx="1338" cy="172" r="12" fill="{c}" opacity=".45"/><circle cx="1384" cy="214" r="17" fill="{c}" opacity=".35"/>"##,
            c = mix(&s.accent, white, 0.45)
        );
    }
    let (fills, rims) = if off { ([0.12, 0.06, 0.0], [0.2, 0.16, 0.24]) } else { ([0.25, 0.12, 0.0], [0.5, 0.4, 0.32]) };
    let rows = [(700.0, 80.0, 120.0, 130), (770.0, 65.0, 100.0, 110), (840.0, 55.0, 85.0, 95)];
    for (i, (y, least, most, step)) in rows.into_iter().enumerate() {
        let fill = if i == 2 && !off { mix(base, black, 0.15) } else { mix(base, white, fills[i]) };
        let rim = mix(base, white, rims[i]);
        let (mut edge, mut body) = (String::new(), String::new());
        for x in (-80..1700).step_by(step) {
            let (r, cy) = (least + rnd() * (most - least), y + rnd() * 24.0);
            let _ = write!(edge, r##"<circle cx="{x}" cy="{}" r="{r}" fill="{rim}"/>"##, cy - 7.0);
            let _ = write!(body, r##"<circle cx="{x}" cy="{cy}" r="{r}" fill="{fill}"/>"##);
        }
        let _ = write!(out, r##"{edge}{body}<rect x="-120" y="{}" width="1840" height="{}" fill="{fill}"/>"##, y + 10.0, 900.0 - y);
    }
    out += r##"<path d="M-20 30Q400 150 800 40Q1200 150 1620 30" fill="none" stroke="#0a0a2a" stroke-width="3"/>"##;
    let dark = mix(&s.night, white, 0.2);
    for (half, [a, c, b]) in [[(-20.0, 30.0), (400.0, 150.0), (800.0, 40.0)], [(800.0, 40.0), (1200.0, 150.0), (1620.0, 30.0f32)]].iter().enumerate() {
        for k in 1..10 {
            let t = k as f32 / 10.0;
            let at = |a: f32, c: f32, b: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * (1.0 - t) * t * c + t * t * b;
            let (halo, color) = if (k + half * 2) % 2 == 1 { ("P", &s.accent) } else { ("C", &s.glow) };
            let (halo, color, shine) = if off { (String::new(), &dark, 0.25) } else { (format!(r##"<circle r="30" fill="url(#halo{halo})"/>"##), color, 0.8) };
            let _ = write!(
                out,
                r##"<g transform="translate({} {})">{halo}<rect x="-4" y="-14" width="8" height="7" rx="2" fill="#0a0a2a"/><ellipse rx="7" ry="10" fill="{color}"/><ellipse cx="-2.5" cy="-3" rx="2" ry="3.5" fill="#fff" opacity="{shine}"/></g>"##,
                at(a.0, c.0, b.0),
                at(a.1, c.1, b.1) + 12.0
            );
        }
    }
    out += "</g>";
    let colors = [s.accent.clone(), s.glow.clone(), white.into(), mix(&s.ground, white, 0.55)];
    let mut n = 0;
    while n < 30 {
        let (x, y) = (2.0 + rnd() * 94.0, 10.0 + rnd() * 66.0);
        if x > 18.0 && x < 80.0 && y > 16.0 && y < 80.0 {
            continue; // keeps the sign clear
        }
        let c = &colors[n % if off { 4 } else { 3 }];
        let line = format!(r##"stroke="{c}" stroke-linecap="round" stroke-linejoin="round""##);
        let body = match (rnd() * 6.0) as u32 {
            0 => format!(r##"<path d="{HEART}" fill="{c}" fill-opacity=".25" {line} stroke-width="9"/>"##),
            1 => format!(r##"<circle cx="50" cy="50" r="36" fill="none" {line} stroke-width="10"/><circle cx="38" cy="36" r="6" fill="#fff" opacity=".6"/>"##),
            2 => format!(r##"<circle cx="50" cy="50" r="24" fill="{c}"/><circle cx="43" cy="42" r="7" fill="#fff" opacity=".6"/>"##),
            3 => format!(r##"<path d="M50 10v80M10 50h80" {line} stroke-width="12"/>"##),
            4 => format!(r##"<path d="M64 8A42 42 0 1 0 92 62A34 34 0 1 1 64 8Z" fill="{c}"/>"##),
            _ => format!(r##"<path d="M24 70a16 16 0 0 1 2-32a22 22 0 0 1 42-6a18 18 0 0 1 8 38z" fill="{c}" fill-opacity=".2" {line} stroke-width="7"/>"##),
        };
        let size = (1.0 + rnd() * 2.4) * w / 10_000.0;
        let _ = write!(out, r##"<g transform="translate({} {}) rotate({}) scale({size})" opacity="{}">{body}</g>"##, x * w / 100.0, y * h / 100.0, rnd() * 40.0 - 20.0, 0.45 + rnd() * 0.55);
        n += 1;
    }
    out
}

/// Where the parts that move are on a full screen.
#[derive(Clone, Copy, Default, Debug)]
pub struct Spots {
    /// x, y, width, height
    pub sign: (f32, f32, f32, f32),
    /// left, top and width of the mascot
    pub pet: (f32, f32, f32),
    /// what still has to run off
    pub timer: Option<(f32, f32, f32, f32)>,
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> String {
    format!("M{} {y}h{}a{r} {r} 0 0 1 {r} {r}v{}a{r} {r} 0 0 1 -{r} {r}h{}a{r} {r} 0 0 1 -{r} -{r}v{}a{r} {r} 0 0 1 {r} -{r}z", x + r, w - 2.0 * r, h - 2.0 * r, 2.0 * r - w, 2.0 * r - h)
}

/// A full screen without what moves: a glass sign on two wires. `plan` has the next streams, as day and the rest.
/// `measure` tells how wide a text of some size is.
pub fn screen(s: &Screens, screen: Screen, plan: &[(String, String)], tall: bool, measure: impl Fn(&str, f32) -> f32) -> (String, Spots) {
    let (w, h): (f32, f32) = if tall { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
    let u = w / 100.0;
    let off = screen == Screen::Offline;
    let (title, sub): (&[&str], &str) = match screen {
        Screen::Starting => (&["Starting", "soon"], "get comfy, we're almost live"),
        Screen::Brb => (&["Be right", "back"], "grabbing a drink, stay cosy"),
        Screen::Ending => (&["Ending", "soon"], "thanks for hanging out!"),
        _ => (&["Offline"], if plan.is_empty() { "see you next time" } else { "" }),
    };
    // EmoteDeck's sizes, which are hundredths of the width
    let z = |wide: f32, high: f32| u * if tall { high } else { wide };
    let (big, small, gap) = (z(6.6, 13.0), z(2.0, 4.0), z(1.4, 2.8));
    let (line, round, side) = (z(0.45, 0.8), z(4.0, 7.0), z(4.4, 7.0));
    let pet = (z(21.0, 42.0), z(19.5, 39.0));
    let track = (screen == Screen::Ending && s.ending_minutes > 0).then_some((z(22.0, 52.0), z(2.0, 3.8), z(0.3, 0.55)));

    // the planned streams, in as many rows as they need
    let (chip, chip_gap, chip_side, chip_line) = (z(1.7, 3.4), z(1.1, 2.0), z(1.5, 2.8), z(0.25, 0.45));
    let chip_high = chip + 2.0 * (z(0.9, 1.6) + chip_line);
    let most = w - 2.0 * (side + line) - if tall { z(0.0, 8.0) } else { pet.0 + z(3.0, 0.0) };
    let mut rows: Vec<(f32, Vec<(f32, f32, f32)>)> = vec![];
    for (day, rest) in plan {
        let day = measure(day, chip) + 0.6 * u;
        let wide = day + measure(rest, chip) + 2.0 * (chip_side + chip_line);
        match rows.last_mut() {
            Some((used, row)) if *used + chip_gap + wide <= most => {
                row.push((*used + chip_gap, wide, day));
                *used += chip_gap + wide;
            }
            _ => rows.push((wide, vec![(0.0, wide, day)])),
        }
    }

    let sizes = [
        big * 0.98 * title.len() as f32,
        track.map_or(0.0, |t| t.1),
        (rows.len() as f32 * (chip_high + chip_gap) - chip_gap).max(0.0),
        if sub.is_empty() { 0.0 } else { small * 1.2 },
    ];
    let words_high = sizes.iter().sum::<f32>() + gap * (sizes.iter().filter(|v| **v > 0.0).count() - 1) as f32;
    let words = title.iter().map(|t| measure(t, big)).chain([measure(sub, small), track.map_or(0.0, |t| t.0)]).chain(rows.iter().map(|r| r.0)).fold(0.0, f32::max);
    let (sign, pet_at, words_at) = if tall {
        // the mascot looks over the edge
        let (sw, sh) = (2.0 * (side + line) + words.max(pet.0), 2.0 * line + z(0.0, 6.0 + 25.0 + 4.0 + 8.0) + words_high);
        let (x, y) = ((w - sw) / 2.0, (h - 12.0 * u - sh) / 2.0);
        let top = y + line + 6.0 * u;
        ((x, y, sw, sh), ((w - pet.0) / 2.0, top - 14.0 * u), (w / 2.0, top + 29.0 * u))
    } else {
        let (sw, sh) = (2.0 * (side + line) + words + 3.0 * u + pet.0, 2.0 * (line + 3.0 * u) + words_high.max(pet.1));
        let (x, middle) = ((w - sw) / 2.0, (h - 5.0 * u) / 2.0);
        ((x, middle - sh / 2.0, sw, sh), (x + sw - side - line - pet.0, middle - pet.1 / 2.0), (x + side + line, middle - words_high / 2.0))
    };

    let (edge, neon) = if off { (&s.accent, &s.glow) } else { (&s.glow, &s.accent) };
    let (x, y, sw, sh) = sign;
    let ring = |grow: f32| format!(r##"d="{}""##, rounded(x - grow, y - grow, sw + 2.0 * grow, sh + 2.0 * grow, round + grow));
    let (out, inner) = (z(1.3, 2.3), z(0.45, 0.8) + z(0.9, 1.6));
    // the shine is the first 16 % along a line of 115 degrees
    let (iw, ih) = (sw - 2.0 * inner, sh - 2.0 * inner);
    let shine = 0.16 * (iw * 0.906 + ih * 0.423);
    let mut body = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-weight="700">{}
<defs><linearGradient id="glass" x1=".4" y1="0" x2=".6" y2="1"><stop stop-color="#fff" stop-opacity=".16"/><stop offset=".42" stop-color="#fff" stop-opacity=".03"/><stop offset="1" stop-color="{night}" stop-opacity=".5"/></linearGradient>
<linearGradient id="wire" x2="0" y2="1"><stop stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#fff" stop-opacity=".45"/></linearGradient>
<filter id="near" x="-20%" y="-50%" width="140%" height="200%"><feGaussianBlur stdDeviation="{}"/></filter><filter id="far" x="-20%" y="-50%" width="140%" height="200%"><feGaussianBlur stdDeviation="{}"/></filter>
<filter id="drop" x="-20%" y="-20%" width="140%" height="150%"><feGaussianBlur stdDeviation="{}"/></filter>
<clipPath id="around"><path clip-rule="evenodd" d="M0 0H{w}V{h}H0Z{}"/></clipPath><clipPath id="pane"><path d="{}"/></clipPath></defs>
<rect width="{w}" height="{h}" fill="{night}"/><rect width="{w}" height="{h}" fill="url(#{sky})"/>{}
<g clip-path="url(#around)"><path d="{}" fill="#00001e" fill-opacity=".6" filter="url(#drop)"/></g>"##,
        defs(s),
        0.55 * u,
        1.2 * u,
        z(1.7, 3.0),
        rounded(x, y, sw, sh, round),
        rounded(x + inner, y + inner, iw, ih, round - inner),
        backdrop(s, off, w, h),
        rounded(x + 0.6 * u, y + z(3.2, 5.0), sw - 1.2 * u, sh - 1.2 * u, round),
        night = s.night,
        sky = if off { "nightG" } else { "skyG" },
    );
    let (wire, long) = (z(0.25, 0.45), z(30.0, 80.0));
    for wx in [x + sw * 0.14, x + sw * 0.86 - wire] {
        let _ = write!(body, r##"<rect x="{wx}" y="{}" width="{wire}" height="{long}" fill="url(#wire)"/>"##, y - out - long);
    }
    let _ = write!(
        body,
        r##"<path {} fill="none" stroke="#fff" stroke-opacity=".28" stroke-width="{}"/><path {mid} fill="url(#glass)"/>
<path clip-path="url(#pane)" d="M{px} {py}h{}L{px} {}z" fill="#fff" fill-opacity=".16"/>
<path {mid} fill="none" stroke="{edge}" stroke-width="{}" filter="url(#near)"/><path {mid} fill="none" stroke="{edge}" stroke-width="{line}"/>"##,
        ring(out),
        z(0.16, 0.3),
        shine / 0.906,
        y + inner + shine / 0.423,
        line * 1.6,
        mid = ring(-line / 2.0),
        px = x + inner,
        py = y + inner,
    );

    let (wx, mut top) = words_at;
    let anchor = if tall { "middle" } else { "start" };
    let from = |wide: f32| if tall { wx - wide / 2.0 } else { wx };
    let mut heading = String::new();
    for t in title {
        let _ = write!(heading, r##"<text x="{wx}" y="{}" font-size="{big}" text-anchor="{anchor}">{t}</text>"##, top + big * 0.859);
        top += big * 0.98;
    }
    let _ = write!(
        body,
        r##"<g transform="translate(0 {})" fill="#000028" fill-opacity=".55" filter="url(#near)">{heading}</g><g fill="{neon}"><g filter="url(#far)">{heading}</g><g stroke="{neon}" stroke-width="{}" filter="url(#near)">{heading}</g></g><g fill="#fff">{heading}</g>"##,
        0.9 * u,
        0.3 * u,
    );
    top += gap;
    let mut timer = None;
    if let Some((tw, th, tl)) = track {
        let left = from(tw);
        let rect = format!(r##"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="none" stroke="{}" stroke-width="{tl}""##, left + tl / 2.0, top + tl / 2.0, tw - tl, th - tl, (th - tl) / 2.0, s.accent);
        let _ = write!(body, r##"{rect} filter="url(#near)"/>{rect}/>"##);
        timer = Some((left + 2.0 * tl, top + 2.0 * tl, tw - 4.0 * tl, th - 4.0 * tl));
        top += th + gap;
    }
    let mut plan = plan.iter();
    for (used, row) in &rows {
        for ((dx, wide, day), (name, rest)) in row.iter().zip(plan.by_ref()) {
            let left = from(*used) + dx;
            let rect = format!(r##"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" stroke="{}" stroke-width="{chip_line}""##, left + chip_line / 2.0, top + chip_line / 2.0, wide - chip_line, chip_high - chip_line, (chip_high - chip_line) / 2.0, s.glow);
            let (tx, ty) = (left + chip_line + chip_side, top + chip_high / 2.0 + chip * 0.369);
            let _ = write!(
                body,
                r##"{rect} fill="none" filter="url(#near)"/>{rect} fill="#fff" fill-opacity=".06"/><text x="{tx}" y="{ty}" font-size="{chip}" fill="{}">{name}</text><text x="{}" y="{ty}" font-size="{chip}" fill="#fff">{rest}</text>"##,
                s.accent,
                tx + day,
            );
        }
        top += chip_high + chip_gap;
    }
    if !sub.is_empty() {
        let _ = write!(body, r##"<text x="{wx}" y="{}" font-size="{small}" text-anchor="{anchor}" fill="{}">{sub}</text>"##, top + small * 0.969, s.glow);
    }
    (body + "</svg>", Spots { sign, pet: (pet_at.0, pet_at.1, pet.0), timer })
}

/// What is left of the wait, as wide as the whole of it.
pub fn drain(s: &Screens, w: f32, h: f32) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><linearGradient id="g" x2="0" y2="1"><stop stop-color="{}"/><stop offset=".55" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient><rect width="{w}" height="{h}" rx="{}" fill="url(#g)"/></svg>"##,
        mix(&s.accent, "#ffffff", 0.6),
        s.accent,
        mix(&s.accent, "#000000", 0.3),
        h / 2.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rail_is_tugged_twice_and_then_goes_all_the_way() {
        let at = |t| pulled(t, 56.25, false, (0.0, 0.0));
        for (t, y) in [(0.0, -26.0), (0.12, 0.0), (0.2, 9.0), (0.3, 4.0), (0.44, 21.0), (0.56, 17.0), (0.86, 56.25), (1.0, 84.25)] {
            assert!((at(t) - y).abs() < 0.05, "{t}: {} instead of {y}", at(t));
        }
        assert!((at(0.25) - 6.5).abs() < 0.05 && at(0.06) < -13.0, "eases in as CSS does");
    }

    #[test]
    fn the_sign_holds_its_words_in_every_picture() {
        let s = Screens::default();
        let plan: Vec<(String, String)> = (0..3).map(|_| ("Wed".into(), "24 Dec, 20:00".into())).collect();
        for screen_ in [Screen::Starting, Screen::Brb, Screen::Ending, Screen::Offline] {
            for (tall, plan) in [(false, &plan[..]), (true, &plan[..]), (false, &[]), (true, &[])] {
                let (svg, at) = screen(&s, screen_, plan, tall, |t, size| t.chars().count() as f32 * size * 0.55);
                let (x, y, w, h) = at.sign;
                let (pw, ph) = if tall { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
                assert!(x > 0.0 && y > 0.0 && x + w < pw && y + h < ph, "{screen_:?} {tall} {at:?}");
                assert!(at.pet.0 > x && at.pet.0 + at.pet.2 < x + w && at.timer.is_some() == (screen_ == Screen::Ending));
                assert_eq!(svg.matches("24 Dec").count(), plan.len());
            }
        }
    }

    #[test]
    fn the_game_window_stays_under_the_bar_in_every_shape() {
        let mut s = Screens::default();
        assert_eq!(mix("#002ec1", "#ffffff", 0.5), "#8097e0");
        let bottom = [false, true].map(|t| bar(&s, t).unwrap().1);
        for (size, shape) in [40.0, 70.0, 78.0].into_iter().flat_map(|z| SHAPES.map(|x| (z, x))) {
            s.border_size = size;
            for (tall, w, h) in [(false, 1920.0, 1080.0), (true, 1080.0, 1920.0)] {
                let (x, y, gw, gh) = window(&s, shape, tall);
                assert!(x > 20.0 && y > bottom[usize::from(tall)] && x + gw < w && y + gh < h && gw > 100.0 && gh > 100.0, "{shape} {size} {tall}");
            }
        }
        (s.bar_follow, s.bar_sub, s.bar_cheer, s.bar_donation) = (false, false, false, false);
        assert!(bar(&s, false).is_none() && !border(&s, "16:9", false).contains("Follower"));
    }
}
