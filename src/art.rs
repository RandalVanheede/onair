//! EmoteDeck's artwork as SVG in the user's four colours: the mascot, the icons, the top bar and the border.
use crate::overlay::escape;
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
        ground = s.ground,
        night = s.night,
    )
}

/// In a space of 140 by 130; needs `defs`.
pub fn mascot(s: &Screens) -> String {
    format!(
        r##"<ellipse cx="70" cy="122" rx="36" ry="5" fill="#000" opacity=".3"/>
<ellipse cx="54" cy="112" rx="11" ry="7" fill="{glow}" stroke="#fff" stroke-width="1.5"/><ellipse cx="86" cy="112" rx="11" ry="7" fill="{glow}" stroke="#fff" stroke-width="1.5"/>
<path d="M30 76q-14 6-12 20M110 76q14 6 12 20" fill="none" stroke="{glow}" stroke-width="8" stroke-linecap="round"/>
<path d="{BODY}" fill="none" stroke="{glow}" stroke-width="14" opacity=".22"/><path d="{BODY}" fill="url(#bodyC)" stroke="{glow}" stroke-width="4"/>
<path d="M40 86Q70 108 100 86" fill="none" stroke="#000" stroke-width="6" opacity=".18" stroke-linecap="round"/>
<ellipse cx="52" cy="38" rx="13" ry="7" fill="#fff" opacity=".55" transform="rotate(-28 52 38)"/><circle cx="68" cy="30" r="3" fill="#fff" opacity=".75"/>
<circle cx="46" cy="74" r="6" fill="{accent}" opacity=".75"/><circle cx="94" cy="74" r="6" fill="{accent}" opacity=".75"/>
<ellipse cx="56" cy="62" rx="5" ry="7" fill="#fff"/><ellipse cx="84" cy="62" rx="5" ry="7" fill="#fff"/><path d="M64 76q6 6 12 0" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round"/>
<path d="M30 60C30 6 110 6 110 60" fill="none" stroke="#fff" stroke-width="5"/>
<rect x="20" y="50" width="16" height="26" rx="7" fill="{accent}" stroke="#fff" stroke-width="2"/><rect x="104" y="50" width="16" height="26" rx="7" fill="{accent}" stroke="#fff" stroke-width="2"/>
<rect x="23" y="54" width="4" height="12" rx="2" fill="#fff" opacity=".6"/><rect x="107" y="54" width="4" height="12" rx="2" fill="#fff" opacity=".6"/>"##,
        glow = s.glow,
        accent = s.accent
    )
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
        mascot(s),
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
    let scale = h / 900.0;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-weight="700">{}
<rect width="{w}" height="{h}" fill="{night}"/><rect width="{w}" height="{h}" fill="url(#skyG)"/><g transform="translate({} 0) scale({scale})">{}</g>
<rect {ring} fill="none" stroke="{glow}" stroke-width="{}" filter="url(#soft)"/><rect {ring} fill="{night}" stroke="{glow}" stroke-width="{line}"/>{}</svg>"##,
        defs(s),
        (w - 1600.0 * scale) / 2.0,
        backdrop(s),
        line * 2.0,
        bar(s, tall).map(|b| b.0).unwrap_or_default(),
        night = s.night,
        glow = s.glow,
    )
}

/// Dust, small shapes, clouds and fairy lights in 1600 by 900.
fn backdrop(s: &Screens) -> String {
    let mut seed = 11u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let mut out = r##"<circle cx="160" cy="260" r="420" fill="url(#orbP)"/><circle cx="1480" cy="640" r="460" fill="url(#orbC)"/>"##.to_string();
    for _ in 0..70 {
        let _ = write!(out, r##"<circle cx="{}" cy="{}" r="{}" fill="#fff" opacity="{}"/>"##, rnd() * 1600.0, rnd() * 620.0, 0.8 + rnd() * 2.0, 0.15 + rnd() * 0.5);
    }
    let white = "#ffffff".to_string();
    for i in 0..30 {
        let c = [&s.accent, &s.glow, &white][i % 3];
        let line = format!(r##"stroke="{c}" stroke-linecap="round" stroke-linejoin="round""##);
        let body = match (rnd() * 6.0) as u32 {
            0 => format!(r##"<path d="{HEART}" fill="{c}" fill-opacity=".25" {line} stroke-width="9"/>"##),
            1 => format!(r##"<circle cx="50" cy="50" r="36" fill="none" {line} stroke-width="10"/>"##),
            2 => format!(r##"<circle cx="50" cy="50" r="24" fill="{c}"/><circle cx="43" cy="42" r="7" fill="#fff" opacity=".6"/>"##),
            3 => format!(r##"<path d="M50 10v80M10 50h80" {line} stroke-width="12"/>"##),
            4 => format!(r##"<path d="M64 8A42 42 0 1 0 92 62A34 34 0 1 1 64 8Z" fill="{c}"/>"##),
            _ => format!(r##"<path d="M24 70a16 16 0 0 1 2-32a22 22 0 0 1 42-6a18 18 0 0 1 8 38z" fill="{c}" fill-opacity=".2" {line} stroke-width="7"/>"##),
        };
        let (x, y, size) = (32.0 + rnd() * 1500.0, 90.0 + rnd() * 594.0, 0.16 + rnd() * 0.38);
        let _ = write!(out, r##"<g transform="translate({x} {y}) rotate({}) scale({size})" opacity="{}">{body}</g>"##, rnd() * 40.0 - 20.0, 0.5 + rnd() * 0.5);
    }
    let g = &s.ground;
    let rows = [(700.0, 80.0, 120.0, 130, mix(g, &white, 0.25), mix(g, &white, 0.5)), (770.0, 65.0, 100.0, 110, mix(g, &white, 0.12), mix(g, &white, 0.4)), (840.0, 55.0, 85.0, 95, mix(g, "#000000", 0.15), mix(g, &white, 0.32))];
    for (y, least, most, step, fill, rim) in rows {
        let (mut rims, mut body) = (String::new(), String::new());
        for x in (-80..1700).step_by(step) {
            let (r, cy) = (least + rnd() * (most - least), y + rnd() * 24.0);
            let _ = write!(rims, r##"<circle cx="{x}" cy="{}" r="{r}" fill="{rim}"/>"##, cy - 7.0);
            let _ = write!(body, r##"<circle cx="{x}" cy="{cy}" r="{r}" fill="{fill}"/>"##);
        }
        let _ = write!(out, r##"{rims}{body}<rect x="-120" y="{}" width="1840" height="{}" fill="{fill}"/>"##, y + 10.0, 900.0 - y);
    }
    out += r##"<path d="M-20 30Q400 150 800 40Q1200 150 1620 30" fill="none" stroke="#0a0a2a" stroke-width="3"/>"##;
    for (s0, [a, c, b]) in [[(-20.0, 30.0), (400.0, 150.0), (800.0, 40.0)], [(800.0, 40.0), (1200.0, 150.0), (1620.0, 30.0f32)]].iter().enumerate() {
        for k in 1..10 {
            let t = k as f32 / 10.0;
            let at = |a: f32, c: f32, b: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * (1.0 - t) * t * c + t * t * b;
            let (halo, color) = if (k + s0 * 2) % 2 == 1 { ("P", &s.accent) } else { ("C", &s.glow) };
            let _ = write!(
                out,
                r##"<g transform="translate({} {})"><circle r="30" fill="url(#halo{halo})"/><rect x="-4" y="-14" width="8" height="7" rx="2" fill="#0a0a2a"/><ellipse rx="7" ry="10" fill="{color}"/><ellipse cx="-2.5" cy="-3" rx="2" ry="3.5" fill="#fff" opacity=".8"/></g>"##,
                at(a.0, c.0, b.0),
                at(a.1, c.1, b.1) + 12.0
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
