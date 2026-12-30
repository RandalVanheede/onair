//! Draws everything that lies on top of the video: emotes, the PNGtuber, stream screens and the top bar.
//! Positions are in a 1920x1080 space, or 1080x1920 for the vertical picture, and scaled to the real canvas.
use crate::alerts::Alert;
use crate::art;
use crate::settings::{Emote, Screens, Settings, Source, Store, Tuber};
use crate::sprite::{Cache, Sprite};
use resvg::tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapMut, PixmapPaint, PremultipliedColorU8, Rect,
    Stroke, Transform,
};
use resvg::usvg;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// how long an alert takes to leave
const ALERT_OUT: f32 = 0.5;
const EDGE: f32 = 16.0;
const FADE: f32 = 0.15;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Screen {
    #[default]
    None,
    Starting,
    Brb,
    Ending,
    Offline,
    /// the game in a window, with artwork around it
    Border,
}

struct Copy {
    at: (f32, f32),
    left: bool,
}

struct Spawn {
    emote: Emote,
    sprite: Arc<Sprite>,
    size: f32,
    secs: f32,
    start: f64,
    copies: Vec<Copy>,
}

/// Place and size are parts of the avatar's size, from the middle of its feet.
struct Sparkle {
    x: f32,
    y: f32,
    size: f32,
    gold: bool,
    start: f64,
}

struct Showing {
    alert: Alert,
    start: f64,
    hold: f32,
}

struct State {
    spawn: Option<Spawn>,
    hop: f64,
    amp: f32,
    phase: f32,
    last: f64,
    blink: f64,
    sparkles: Vec<Sparkle>,
    next_sparkle: f64,
    screen: Screen,
    before: Screen,
    changed: f64,
    /// when Ending came up, for its timer: it keeps running while the screen is pulled away
    ending: f64,
    svgs: HashMap<String, Arc<Pixmap>>,
    /// the full screens and the border, wide and tall, by what made them
    stills: HashMap<(Screen, bool), (String, Arc<Pixmap>, art::Spots)>,
    alert: Option<Showing>,
    /// the cards of the alert on screen, by what made them: measuring text is slow
    cards: HashMap<String, (String, f32, f32)>,
}

pub struct Overlay {
    store: Arc<Store>,
    /// the screen asked for and when; drawing one can take a while, and nobody should wait for that
    wanted: Mutex<(Screen, f64)>,
    /// goes up when an alert starts or is taken away, which ends the sound of the one before
    pub alert_turn: AtomicU32,
    /// alerts that wait for their turn
    queue: Mutex<VecDeque<Alert>>,
    pub cache: Cache,
    fonts: usvg::FontdbResolver,
    state: Mutex<State>,
}

/// Parts of the canvas that were drawn on: x0, y0, x1, y1 in canvas pixels.
pub type Dirty = Vec<(u32, u32, u32, u32)>;

/// What lies behind the canvas, in place of or around the video.
#[derive(Default, Clone)]
pub struct World {
    /// covers the whole picture; None = the video as it is
    pub back: Option<Arc<Pixmap>>,
    /// a hole in it for the video, in pixels: x, y, width, height
    pub window: Option<(usize, usize, usize, usize)>,
}

#[derive(Default)]
pub struct Behind {
    pub now: World,
    /// during a transition: what is still there from this row down
    pub leaving: Option<(World, usize)>,
}

struct Canvas<'a> {
    map: &'a mut Pixmap,
    /// only these rows of pixels are drawn on: a screen that is partly pulled down ends at the rail
    rows: (u32, u32),
    /// the space things are placed in, and its scale to pixels
    w: f32,
    h: f32,
    k: f32,
    /// things far apart stay apart, so the empty space between them costs nothing
    dirty: Vec<Rect>,
}

impl<'a> Canvas<'a> {
    fn new(map: &'a mut Pixmap) -> Self {
        let (w, h) = if map.height() > map.width() { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
        Self { k: map.width() as f32 / w, w, h, rows: (0, map.height()), map, dirty: vec![] }
    }

    fn tall(&self) -> bool {
        self.h > self.w
    }

    fn part(&mut self) -> Option<PixmapMut<'_>> {
        let ((from, to), w) = (self.rows, self.map.width());
        let row = w as usize * 4;
        PixmapMut::from_bytes(&mut self.map.data_mut()[from as usize * row..to as usize * row], w, to.checked_sub(from)?)
    }

    /// Draws a picture whose own pixels are mapped by `t` into the canvas' space.
    fn picture(&mut self, pic: &Pixmap, t: Transform, opacity: f32) {
        let t = t.post_scale(self.k, self.k);
        let paint = PixmapPaint { opacity, blend_mode: BlendMode::SourceOver, quality: FilterQuality::Bilinear };
        let up = -(self.rows.0 as f32);
        let Some(mut part) = self.part() else { return };
        part.draw_pixmap(0, 0, pic.as_ref(), &paint, t.post_translate(0.0, up), None);
        self.touch(Rect::from_xywh(0.0, 0.0, pic.width() as f32, pic.height() as f32).and_then(|r| r.transform(t)));
    }

    fn path(&mut self, path: &resvg::tiny_skia::Path, color: Color, stroke: Option<f32>, t: Transform) {
        let t = t.post_scale(self.k, self.k);
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        paint.set_color(color);
        let mut pad = 2.0;
        let moved = t.post_translate(0.0, -(self.rows.0 as f32));
        let Some(mut part) = self.part() else { return };
        match stroke {
            Some(width) => {
                pad += width;
                part.stroke_path(path, &paint, &Stroke { width, ..Stroke::default() }, moved, None)
            }
            None => part.fill_path(path, &paint, FillRule::Winding, moved, None),
        }
        self.touch(path.bounds().transform(t).and_then(|r| r.outset(pad, pad)));
    }

    fn touch(&mut self, r: Option<Rect>) {
        let (from, to) = (self.rows.0 as f32, self.rows.1 as f32);
        let Some(mut r) = r.filter(|r| r.top() < to && r.bottom() > from).and_then(|r| Rect::from_ltrb(r.left(), r.top().max(from), r.right(), r.bottom().min(to))) else { return };
        let area = |r: Rect| r.width() * r.height();
        let mut i = 0;
        while i < self.dirty.len() {
            let d = self.dirty[i];
            let both = Rect::from_ltrb(d.left().min(r.left()), d.top().min(r.top()), d.right().max(r.right()), d.bottom().max(r.bottom()));
            match both.filter(|b| area(*b) <= area(d) + area(r)) {
                Some(b) => {
                    self.dirty.swap_remove(i);
                    (r, i) = (b, 0); // the bigger box may now reach others
                }
                None => i += 1,
            }
        }
        self.dirty.push(r);
    }
}

impl Overlay {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            wanted: Mutex::new((Screen::None, -100.0)),
            queue: Mutex::default(),
            alert_turn: AtomicU32::new(0),
            cache: Cache::default(),
            fonts: usvg::FontdbResolver::new(load_fonts),
            state: Mutex::new(State {
                spawn: None,
                hop: -10.0,
                amp: 0.0,
                phase: 0.0,
                last: 0.0,
                blink: 3.0,
                sparkles: vec![],
                next_sparkle: 0.0,
                screen: Screen::None,
                before: Screen::None,
                changed: -100.0,
                ending: 0.0,
                svgs: HashMap::new(),
                stills: HashMap::new(),
                alert: None,
                cards: HashMap::new(),
            }),
        }
    }

    pub fn alert(&self, alert: Alert) {
        let mut q = self.queue.lock().unwrap();
        let follow = alert.kind == "follow";
        if follow && q.contains(&alert) {
            return; // someone who keeps following and unfollowing
        }
        // a flood of follows must not pile up for hours, nor push out a raid or a donation
        if q.len() >= 50 {
            match q.iter().position(|a| a.kind == "follow") {
                Some(i) if !follow => q.remove(i),
                _ => return,
            };
        }
        q.push_back(alert);
    }

    /// Forgets the alerts, waiting or on screen, for which `keep` is false.
    pub fn keep_alerts(&self, keep: impl Fn(&Alert) -> bool) {
        let mut state = self.state.lock().unwrap();
        if state.alert.as_ref().is_some_and(|a| !keep(&a.alert)) {
            state.alert = None;
            self.alert_turn.fetch_add(1, Relaxed);
        }
        self.queue.lock().unwrap().retain(keep);
    }

    /// Takes away the alert on screen; the next one follows.
    pub fn skip_alert(&self) {
        self.state.lock().unwrap().alert = None;
        self.alert_turn.fetch_add(1, Relaxed);
    }

    /// The alert that starts now, if any, and for how many seconds it shows. Ask before every drawing.
    pub fn next_alert(&self, now: f64) -> Option<(Alert, f32)> {
        let mut state = self.state.lock().unwrap();
        let busy = state.alert.as_ref().is_some_and(|a| now < a.start + (a.hold + ALERT_OUT + 0.4) as f64);
        if busy {
            return None;
        }
        state.alert = None;
        let alert = self.queue.lock().unwrap().pop_front()?;
        let hold = self.store.get().alerts.duration * if alert.big { 1.5 } else { 1.0 };
        state.alert = Some(Showing { alert: alert.clone(), start: now, hold });
        self.alert_turn.fetch_add(1, Relaxed);
        Some((alert, hold))
    }

    pub fn screen(&self) -> Screen {
        self.wanted.lock().unwrap().0
    }

    pub fn show_screen(&self, screen: Screen, now: f64) {
        let mut w = self.wanted.lock().unwrap();
        if w.0 != screen {
            *w = (screen, now);
        }
    }

    /// Puts an emote on screen, replacing the one that is there. False if its picture can't be read.
    pub fn fire(&self, emote: &Emote, now: f64) -> bool {
        let Some(sprite) = self.cache.get(&self.store.media(&emote.file)) else { return false };
        let settings = self.store.get();
        let base = &settings.emotes;
        let size = emote.size.unwrap_or(base.size);
        let position = emote.position.as_deref().unwrap_or(&base.position);
        let position = if emote.count > 1 { "random" } else { position };
        let copies = (0..emote.count)
            .map(|_| {
                let mut at = anchor(position);
                if emote.animation == "peek" {
                    at.1 = 1.0;
                }
                Copy { at, left: emote.both_ways && rand::random() }
            })
            .collect();
        let mut s = self.state.lock().unwrap();
        s.spawn = Some(Spawn {
            emote: emote.clone(),
            sprite,
            size,
            secs: emote.duration.unwrap_or(base.duration),
            start: now,
            copies,
        });
        if settings.tuber.hop {
            s.hop = now;
        }
        true
    }

    /// `voice` is the microphone level, 0 to 100. The canvas must be empty. A canvas higher than it is wide gets the
    /// vertical look; to draw both, pass the same `now` twice.
    /// Also returns what belongs behind everything, in place of the video.
    pub fn draw(&self, map: &mut Pixmap, now: f64, voice: f32) -> (Behind, Dirty) {
        let settings = self.store.get();
        let mut state = self.state.lock().unwrap();
        let (cw, ch) = (map.width(), map.height());
        let mut c = Canvas::new(map);
        let shows = |on: bool| !c.tall() || on;
        let own = &settings.vertical;
        let (avatar, pops, cards) = (shows(own.avatar), shows(own.emotes), shows(own.alerts));
        let (wanted, when) = *self.wanted.lock().unwrap();
        // one move at a time: the next one waits for the rail to be gone. But whoever hides again while the game is
        // being uncovered must not wait: that move starts over, from the screen that was still there
        let open = |s: Screen| matches!(s, Screen::None | Screen::Border);
        let hurry = open(state.screen) && !open(wanted) && now < state.changed + settings.screens.transition as f64;
        let free = if hurry { when } else { state.changed + settings.screens.transition as f64 };
        if wanted != state.screen && now >= free {
            let begun = std::time::Instant::now();
            if wanted != Screen::None {
                self.still(&mut state, &settings, wanted, &c);
            }
            if !hurry {
                state.before = state.screen;
            }
            state.screen = wanted;
            // the move starts when its picture is ready, so it never begins halfway
            state.changed = when.max(free) + took(begun);
        }
        if state.screen != Screen::None && now < state.changed + settings.screens.transition as f64 {
            // wide or tall, whichever comes second: made now, not when the rail gets there
            let coming = state.screen;
            self.still(&mut state, &settings, coming, &c);
        }
        if state.screen == Screen::Ending {
            state.ending = state.changed;
        }
        // how far the rail is, and up to which row of pixels the new screen shows
        let t = ((now - state.changed) as f32 / settings.screens.transition).max(0.0);
        let vw = c.w / 100.0;
        let rail = (t < 1.0).then(|| art::pulled(t, ch as f32 / c.k / vw, c.tall(), self.hangs(&settings.screens, c.tall())) * vw);
        let seam = rail.map_or(ch, |y| ((y * c.k).round().max(0.0) as u32).min(ch) & !1);
        let sides = [(state.screen, (0, seam)), (state.before, (seam, ch))].map(|(screen, rows)| (rows.0 < rows.1).then_some((screen, rows)));
        let mut worlds = sides.iter().flatten().map(|(screen, rows)| {
            c.rows = *rows;
            (self.one_screen(&mut c, &mut state, &settings, *screen, now), rows.0 as usize)
        }).collect::<Vec<_>>().into_iter();
        let behind = Behind { now: worlds.next().unwrap_or_default().0, leaving: worlds.next() };
        if avatar {
            // it has no place on the full screens
            let shown = sides.iter().flatten().filter(|(s, _)| open(*s)).map(|(_, rows)| *rows);
            if let Some(rows) = shown.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) {
                c.rows = rows;
                self.tuber(&mut c, &mut state, &settings.tuber, now, voice);
            }
        }
        c.rows = (0, ch);
        if let Some(y) = rail {
            let time = (now - state.changed) as f32;
            self.pull(&mut c, &mut state, &settings.screens, y, time);
        }
        if pops {
            emotes(&mut c, &mut state, now);
        }
        if cards {
            self.alerts(&mut c, &mut state, &settings.screens, now);
        }
        let dirty = c.dirty.into_iter().filter_map(|d| {
            let lo = |v: f32, max: u32| (v.floor().max(0.0) as u32).min(max) & !1;
            let hi = |v: f32, max: u32| (v.ceil().max(0.0) as u32 + 1).min(max).next_multiple_of(2).min(max);
            let r = (lo(d.left(), cw), lo(d.top(), ch), hi(d.right(), cw), hi(d.bottom(), ch));
            (r.2 > r.0 && r.3 > r.1).then_some(r)
        });
        (behind, dirty.collect())
    }

    fn svg(&self, state: &mut State, svg: String, w: f32, h: f32, k: f32) -> Option<Arc<Pixmap>> {
        // the quality can go down while the app runs, and then everything is drawn smaller
        let key = format!("{k} {svg}");
        if let Some(hit) = state.svgs.get(&key) {
            return Some(hit.clone());
        }
        let map = self.render(&svg, w, h, k)?;
        if state.svgs.len() > 48 {
            state.svgs.clear(); // old colours and names
        }
        state.svgs.insert(key, map.clone());
        Some(map)
    }

    fn render(&self, svg: &str, w: f32, h: f32, k: f32) -> Option<Arc<Pixmap>> {
        let resolvers = usvg::Resolvers { font: &self.fonts, ..usvg::Resolvers::default() };
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers).map_err(|e| eprintln!("screen: {e}")).ok()?;
        let mut map = Pixmap::new((w * k).ceil() as u32, (h * k).ceil() as u32)?;
        resvg::render(&tree, Transform::from_scale(k, k), &mut map.as_mut());
        Some(Arc::new(map))
    }

    /// A picture or text from a scene, as big as fits in the middle of its box.
    // shortcut: GIFs show their first picture only, redraw per frame when someone wants moving ones
    pub fn print(&self, source: &Source, w: u32, h: u32) -> Option<Pixmap> {
        let mut map = Pixmap::new(w, h)?;
        let fit = |b: Rect| {
            let s = (w as f32 / b.width()).min(h as f32 / b.height());
            Transform::from_translate(w as f32 / 2.0, h as f32 / 2.0).pre_scale(s, s).pre_translate(-b.x() - b.width() / 2.0, -b.y() - b.height() / 2.0)
        };
        match source {
            Source::Picture { file } => {
                let sprite = self.cache.get(&self.store.media(file))?;
                let pic = sprite.at(0.0);
                let t = fit(Rect::from_xywh(0.0, 0.0, pic.width() as f32, pic.height() as f32)?);
                map.draw_pixmap(0, 0, pic.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, t, None);
            }
            Source::Text { text, color } => {
                let lines: String = text.lines().enumerate().map(|(i, l)| format!("<text x='0' y='{}'>{}</text>", (i + 1) * 120, escape(l))).collect();
                // the dark edge keeps it readable over any game
                let svg = format!(
                    "<svg xmlns='http://www.w3.org/2000/svg' width='20000' height='40000'><g font-family='sans-serif' font-size='100' font-weight='700' \
                     fill='{color}' stroke='#000000' stroke-width='10' stroke-linejoin='round' paint-order='stroke'>{lines}</g></svg>"
                );
                let resolvers = usvg::Resolvers { font: &self.fonts, ..usvg::Resolvers::default() };
                let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).map_err(|e| eprintln!("text: {e}")).ok()?;
                let b = tree.root().abs_stroke_bounding_box()?;
                resvg::render(&tree, fit(b), &mut map.as_mut());
            }
            _ => return None,
        }
        Some(map)
    }

    /// Whether a screen is being pulled down, or is about to be.
    pub fn moving(&self, now: f64) -> bool {
        let (wanted, state) = (self.screen(), self.state.lock().unwrap());
        wanted != state.screen || now < state.changed + self.store.get().screens.transition as f64
    }

    /// The window of the border in a picture of this size.
    fn window(s: &Settings, (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
        let tall = h > w;
        let (x, y, gw, gh) = art::window(&s.screens, s.border_shape(tall), tall);
        // each side on its own: 848x480 is not quite 16:9, and the artwork is stretched to it
        let (kx, ky) = if tall { (w as f32 / 1080.0, h as f32 / 1920.0) } else { (w as f32 / 1920.0, h as f32 / 1080.0) };
        let low = |v: f32| v as usize & !1;
        let high = |v: f32, most: usize| (v.ceil() as usize).next_multiple_of(2).min(most);
        let (left, top) = (low(x * kx), low(y * ky));
        (left, top, high((x + gw) * kx, w) - left, high((y + gh) * ky, h) - top)
    }

    /// A full screen without the parts that move, and where those go. Made once, until something about it changes.
    fn still(&self, state: &mut State, settings: &Settings, screen: Screen, c: &Canvas) -> Option<(Arc<Pixmap>, art::Spots)> {
        let (look, tall) = (&settings.screens, c.tall());
        let plan: Vec<(String, String)> = match screen {
            Screen::Offline => upcoming(&look.schedule, chrono::Local::now().naive_local()).iter().take(3).map(|t| (t.format("%a").to_string(), t.format("%-d %b, %H:%M").to_string())).collect(),
            _ => vec![],
        };
        let shape = if screen == Screen::Border { settings.border_shape(tall) } else { "" };
        let mut made_of = look.clone();
        // the character hangs from the rail, not on a screen: moving a slider should not redraw them all
        (made_of.character, made_of.character_size, made_of.character_x, made_of.character_y) = Default::default();
        if screen != Screen::Border {
            // only the border shows these, and a new follower should not redraw the rest
            [&mut made_of.follow, &mut made_of.sub, &mut made_of.cheer, &mut made_of.donation].into_iter().for_each(String::clear);
        }
        let key = format!("{} {shape} {plan:?} {made_of:?}", c.k);
        if let Some((_, pic, at)) = state.stills.get(&(screen, tall)).filter(|s| s.0 == key) {
            return Some((pic.clone(), *at));
        }
        let (svg, at) = match screen {
            Screen::Border => (art::border(look, shape, tall), art::Spots::default()),
            _ => art::screen(look, screen, &plan, tall, |text, size| if text.is_empty() { 0.0 } else { self.text_width(text, size) }),
        };
        let begun = std::time::Instant::now();
        let pic = self.render(&svg, c.w, c.h, c.k)?;
        // the second picture, wide or tall, is made in the first step of the move: that should not eat the move
        state.changed += took(begun);
        let needed = [screen, state.screen, state.before];
        state.stills.retain(|k, _| needed.contains(&k.0)); // they are big
        state.stills.insert((screen, tall), (key, pic.clone(), at));
        Some((pic, at))
    }

    /// How far the character reaches above and below the edge of the rail, in hundredths of the width.
    fn hangs(&self, look: &Screens, tall: bool) -> (f32, f32) {
        let top = if tall { -4.0 } else { -2.4 };
        match self.own_character(look) {
            Some(s) => (top + look.character_y, top + look.character_y + look.character_size * s.at(0.0).height() as f32 / s.at(0.0).width() as f32),
            None => (top, 0.0), // the built-in one fits
        }
    }

    fn own_character(&self, look: &Screens) -> Option<Arc<Sprite>> {
        (!look.character.is_empty()).then(|| self.cache.get(&self.store.media(&look.character))).flatten()
    }

    /// The rail with its character, whose lower edge is at `y`. It covers the line between the two screens.
    fn pull(&self, c: &mut Canvas, state: &mut State, look: &Screens, y: f32, time: f32) {
        let (vw, tall) = (c.w / 100.0, c.tall());
        let back = Transform::from_scale(1.0 / c.k, 1.0 / c.k);
        let (svg, high, edge) = art::rail(look, tall);
        if let Some(p) = self.svg(state, svg, c.w, high, c.k) {
            c.picture(&p, back.post_translate(0.0, y - edge), 1.0);
        }
        let top = y - if tall { 4.0 } else { 2.4 } * vw;
        if let Some(sprite) = self.own_character(look) {
            let pic = sprite.at(time);
            let wide = look.character_size * vw;
            let s = wide / pic.width() as f32;
            c.picture(pic, Transform::from_scale(s, s).post_translate(look.character_x * vw - wide / 2.0, top + look.character_y * vw), 1.0);
            return;
        }
        // the built-in one, in its own 140 by 150
        let wide = if tall { 36.0 } else { 21.0 } * vw;
        let (scale, high) = (wide / 140.0, wide * 150.0 / 140.0);
        let kick = (time * TAU / 0.56).cos() * -18.0;
        let pieces = [(art::foot(look, 54.0), kick, 54.0), (art::foot(look, 86.0), (time * TAU / 0.56 + TAU / 4.0).cos() * -18.0, 86.0), (art::hanging(look), 0.0, 70.0)];
        for (body, turn, x) in pieces {
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{wide}' height='{high}'>{}<g transform='scale({scale})'>{body}</g></svg>", art::defs(look));
            if let Some(p) = self.svg(state, svg, wide, high, c.k) {
                let t = Transform::from_scale(1.0 / (c.k * scale), 1.0 / (c.k * scale)).post_concat(Transform::from_rotate_at(turn, x, 137.0)).post_scale(scale, scale);
                c.picture(&p, t.post_translate((c.w - wide) / 2.0, top), 1.0);
            }
        }
    }

    /// Draws what moves on a screen, and returns what lies behind that.
    fn one_screen(&self, c: &mut Canvas, state: &mut State, settings: &Settings, screen: Screen, now: f64) -> World {
        let look = &settings.screens;
        let back = |k: f32| Transform::from_scale(1.0 / k, 1.0 / k);
        if screen == Screen::None {
            if look.bar && (!c.tall() || settings.vertical.bar) {
                if let Some((bar, bottom)) = art::bar(look, c.tall()) {
                    let h = bottom + 30.0; // its glow
                    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{}' height='{h}' font-family='sans-serif' font-weight='700'>{}{bar}</svg>", c.w, art::defs(look));
                    if let Some(p) = self.svg(state, svg, c.w, h, c.k) {
                        c.picture(&p, back(c.k), 1.0);
                    }
                }
            }
            return World::default();
        }
        let Some((p, at)) = self.still(state, settings, screen, c) else { return World::default() };
        if screen == Screen::Border {
            return World { back: Some(p), window: Some(Self::window(settings, (c.map.width() as usize, c.map.height() as usize))) };
        }
        // twinkling stars
        let star = star_path();
        for i in 0..14 {
            let f = i as f32;
            let (x, y) = ((f * 397.0 + 130.0) % c.w, (f * 211.0 * c.h / 1080.0 + 70.0) % (c.h * 0.95));
            let (left, top, w, h) = at.sign;
            if (left - 50.0..left + w + 50.0).contains(&x) && (top.min(at.pet.1) - 50.0..top + h + 50.0).contains(&y) {
                continue; // behind the sign
            }
            let glow = ((now as f32 * (1.2 + f * 0.13) + f).sin() + 1.0) / 2.0;
            let size = 14.0 + 16.0 * glow;
            let mut color = hex(if i % 2 == 0 { &look.accent } else { &look.glow });
            color.set_alpha(0.35 + 0.65 * glow);
            c.path(&star, color, None, Transform::from_translate(x, y).pre_rotate(glow * 25.0).pre_scale(size, size));
        }
        // the mascot, in its own 140 by 130
        let (px, py, wide) = at.pet;
        let (time, scale, high) = (now as f32, wide / 140.0, wide * 130.0 / 140.0);
        let bob = ((time * TAU / if screen == Screen::Offline { 5.0 } else { 3.0 }).cos() - 1.0) * 0.0055 * c.w;
        let mut piece = |c: &mut Canvas, body: String, moved: Transform, opacity: f32| {
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{wide}' height='{high}' font-family='sans-serif' font-weight='700'>{}<g transform='scale({scale})'>{body}</g></svg>", art::defs(look));
            if let Some(p) = self.svg(state, svg, wide, high, c.k) {
                let t = Transform::from_scale(1.0 / (c.k * scale), 1.0 / (c.k * scale)).post_concat(moved).post_scale(scale, scale);
                c.picture(&p, t.post_translate(px, py + bob), opacity);
            }
        };
        if screen == Screen::Ending {
            let turn = ((time * TAU / 2.4).cos() - 1.0) * 19.0;
            piece(c, art::arm(&look.glow), Transform::from_rotate_at(turn, 110.0, 76.0), 1.0);
        }
        piece(c, art::mascot(look, screen, (0.935..0.965).contains(&(now / 4.0).fract())), Transform::identity(), 1.0);
        for (i, body) in art::rising(look, screen).into_iter().flatten().enumerate() {
            let t = (now / 3.0 + i as f64 * 0.5).fract() as f32;
            piece(c, body, Transform::from_translate(8.0 * t, -28.0 * t), (t / 0.3).min((1.0 - t) / 0.7));
        }
        if let Some((x, y, w, h)) = at.timer {
            let left = 1.0 - ((now - state.ending) as f32 / (look.ending_minutes as f32 * 60.0)).clamp(0.0, 1.0);
            if let Some(p) = self.svg(state, art::drain(look, w, h), w, h, c.k).filter(|_| left > 0.0) {
                c.picture(&p, back(c.k).post_scale(left, 1.0).post_translate(x, y), 1.0);
            }
        }
        World { back: Some(p), window: None }
    }

    fn text_width(&self, text: &str, size: f32) -> f32 {
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='9000' height='900'><text y='500' font-family='sans-serif' font-weight='700' font-size='{size}'>{}</text></svg>", escape(text));
        let resolvers = usvg::Resolvers { font: &self.fonts, ..usvg::Resolvers::default() };
        usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).ok().and_then(|t| t.root().abs_bounding_box()).map_or(0.0, |b| b.width())
    }

    /// The alert on screen: a card with the mascot that drops in at the top, with stars flying out from behind it.
    fn alerts(&self, c: &mut Canvas, state: &mut State, look: &Screens, now: f64) {
        let Some(s) = &state.alert else { return };
        let (alert, t, hold) = (s.alert.clone(), (now - s.start) as f32, s.hold);
        if t > hold + ALERT_OUT {
            return;
        }
        // everything is a part of the width, so the card fits any picture; a tall one gets a bigger card
        let (width, tall) = (c.w, c.tall());
        let vw = width / 100.0;
        let (title, name, detail, pet) = match (tall, alert.big) {
            (false, false) => (1.7, 3.4, 1.8, 10.0),
            (false, true) => (2.2, 4.6, 2.4, 13.0),
            (true, false) => (3.0, 6.0, 3.2, 17.0),
            (true, true) => (3.8, 8.0, 4.2, 22.0),
        };
        let (title, name, detail, pet) = (title * vw, name * vw, detail * vw, pet * vw);
        let pad = name * 0.4;
        let left = pad + pet + pad * 0.6;
        let most = (if tall { 94.0 } else { 70.0 }) * vw - left - pad * 1.5;
        let key = format!("{alert:?} {tall} {} {} {} {}", look.accent, look.glow, look.ground, look.night);
        let (svg, w, h) = match state.cards.get(&key) {
            Some(made) => made.clone(),
            None => {
                let fit = |text: &str, size: f32| {
                    let mut short: String = text.into();
                    while self.text_width(&short, size) > most && short.chars().count() > 2 {
                        short = short.chars().take(short.chars().count() - 2).collect::<String>() + "…";
                    }
                    let w = self.text_width(&short, size);
                    (short, w)
                };
                let texts = [(fit(&alert.title, title), title), (fit(&alert.name, name), name), (fit(&alert.detail, detail), detail)];
                let icon = title * 1.5;
                let widest = (texts[0].0.1 + icon * 1.25).max(texts[1].0.1).max(texts[2].0.1);
                let w = (left + widest + pad * 1.5).max((if tall { 80.0 } else { 38.0 }) * vw);
                let glow = if alert.big { &look.accent } else { &look.glow };
                let mut y = pad;
                let mut body = String::new();
                for (i, ((text, _), size)) in texts.iter().enumerate().filter(|(_, t)| !t.0.0.is_empty()) {
                    y += size * 1.05;
                    let (x, fill) = (if i == 0 { left + icon * 1.25 } else { left }, [glow.as_str(), "#ffffff", "#ffd9ff"][i]);
                    body += &format!("<text x='{x}' y='{y}' font-size='{size}' fill='{fill}'>{}</text>", escape(text));
                    y += size * 0.25;
                }
                let h = y + pad * 0.8;
                let border = name * 0.1;
                let svg = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-weight="700">
{defs}<defs><linearGradient id="g" x2="0" y2="1"><stop stop-color="{ground}"/><stop offset="1" stop-color="{night}"/></linearGradient></defs>
<rect x="{border}" y="{border}" width="{}" height="{}" rx="{}" fill="url(#g)" fill-opacity=".95" stroke="{glow}" stroke-width="{border}"/>
<g transform="translate({left} {}) scale({})">{}</g>{body}</svg>"##,
                    w - border * 2.0,
                    h - border * 2.0,
                    name * 0.75,
                    pad * 0.95,
                    icon / 100.0,
                    art::icon(alert.kind, look),
                    defs = art::defs(look),
                    ground = look.ground,
                    night = look.night,
                );
                if state.cards.len() > 1 {
                    state.cards.clear(); // one for the wide picture and one for the vertical one
                }
                state.cards.insert(key, (svg.clone(), w, h));
                (svg, w, h)
            }
        };
        let come = if alert.big { 0.9 } else { 0.65 };
        let (dy, scale, opacity) = if t < come {
            (keys(t / come, &[(0.0, -1.6), (0.7, 0.06), (1.0, 0.0)]), keys(t / come, &[(0.0, 0.8), (0.7, 1.04), (1.0, 1.0)]), 1.0)
        } else if t > hold {
            let out = ((t - hold) / ALERT_OUT).clamp(0.0, 1.0);
            (-1.6 * out * out, 1.0, 1.0 - out)
        } else {
            (0.0, 1.0, 1.0)
        };
        let top = (if tall { 5.0 } else { 3.0 }) * vw + pet * 0.15;
        let middle = (width / 2.0, top + h / 2.0 + dy * (h + top));
        // the stars lie under the card
        let star = star_path();
        for i in 0..if alert.big { 40 } else { 10 } {
            let r = |n: u32| ((i * 97 + n * 57 + 13) as f32 * 0.618_034).fract();
            let go = (t - come - r(1) * 0.5) / (1.4 + r(2) * 0.9);
            if !(0.0..1.0).contains(&go) {
                continue;
            }
            let (angle, far) = (r(3) * TAU, (14.0 + r(4) * 22.0) * vw * if tall { 1.7 } else { 1.0 } * (1.0 - (1.0 - go).powi(3)));
            let size = (1.0 + r(5) * 2.2) * vw * if tall { 0.85 } else { 0.5 } * (0.2 + 0.8 * go);
            let mut color = hex([look.accent.as_str(), look.glow.as_str(), "#ffffff", "#ffd84a"][i as usize % 4]);
            color.set_alpha(1.0 - ((go - 0.6) / 0.4).max(0.0));
            let at = Transform::from_translate(middle.0 + angle.cos() * far, middle.1 + angle.sin() * far * if tall { 0.7 } else { 0.45 });
            c.path(&star, color, None, at.pre_rotate(go * 270.0).pre_scale(size, size));
        }
        let Some(card) = self.svg(state, svg, w, h, c.k) else { return };
        let to = Transform::from_translate(middle.0, middle.1).pre_scale(scale, scale).pre_translate(-w / 2.0, -h / 2.0);
        c.picture(&card, to.pre_scale(1.0 / c.k, 1.0 / c.k), opacity);
        if let Some(m) = self.svg(state, mascot(look), 300.0, 300.0, c.k) {
            let up = keys((t / 0.9).fract(), &[(0.0, 0.0), (0.4, 0.12), (0.7, 0.0), (1.0, 0.0)]) * pet;
            let k = pet / 300.0;
            c.picture(&m, to.pre_translate(pad, h / 2.0 - pet * 0.52 - up).pre_scale(k / c.k, k / c.k), opacity);
        }
    }

    fn tuber(&self, c: &mut Canvas, state: &mut State, t: &Tuber, now: f64, voice: f32) {
        let dt = ((now - state.last) as f32).clamp(0.0, 0.1);
        state.last = now;
        if !t.on || t.idle.is_empty() {
            return;
        }
        let talking = voice >= t.threshold;
        // At least a third of the motion while talking, the rest follows how loud
        let loud = ((voice - t.threshold) / (100.0 - t.threshold).max(20.0) * 2.0).clamp(0.0, 1.0);
        let target = if talking { (0.35 + 0.65 * loud) * t.intensity / 100.0 } else { 0.0 };
        state.amp += (target - state.amp) * (dt * if target > state.amp { 18.0 } else { 6.0 }).min(1.0);
        let hz = motion_hz(&t.motion);
        if talking {
            state.phase += dt * hz * t.speed * TAU;
        } else if state.amp < 0.01 {
            state.phase = 0.0;
        }
        if now > state.blink + 0.14 {
            state.blink = now + 2.5 + rand::random::<f64>() * 3.5;
        }
        let blinking = now >= state.blink;

        let size = c.w.min(c.h) * t.size / 100.0;
        let x = match t.corner.as_str() {
            "bottom-left" => size / 2.0,
            "bottom" => c.w / 2.0,
            _ => c.w - size / 2.0,
        };
        let feet = Transform::from_translate(x, c.h);
        ring(c, t, x, c.h - size, size);

        let pick = |names: &[&String]| {
            names.iter().filter(|n| !n.is_empty()).find_map(|n| self.cache.get(&self.store.media(n)))
        };
        let sprite = match (talking, blinking) {
            (true, true) => pick(&[&t.talk_blink, &t.talk, &t.idle]),
            (true, false) => pick(&[&t.talk, &t.idle]),
            (false, true) => pick(&[&t.idle_blink, &t.idle]),
            (false, false) => pick(&[&t.idle]),
        };
        let hop = (now - state.hop) as f32 / 0.45;
        let hop = if (0.0..1.0).contains(&hop) { -0.08 * (hop * PI).sin() * size } else { 0.0 };
        if let Some(sprite) = sprite {
            let pic = sprite.at(now as f32);
            let s = (size / pic.width() as f32).min(size / pic.height() as f32);
            let t = feet
                .pre_translate(0.0, hop)
                .pre_concat(motion(&t.motion, state.phase, state.amp, size))
                .pre_scale(s, s)
                .pre_translate(-(pic.width() as f32) / 2.0, -(pic.height() as f32));
            c.picture(pic, t, 1.0);
        }
        if talking && t.sparkles && now > state.next_sparkle {
            state.next_sparkle = now + 0.16;
            let side = if rand::random() { 0.08 } else { 0.70 };
            state.sparkles.push(Sparkle {
                x: side + rand::random::<f32>() * 0.22 - 0.5,
                y: rand::random::<f32>() * 0.4 - 0.96,
                size: 0.03 + rand::random::<f32>() * 0.03,
                gold: rand::random::<f32>() < 0.6,
                start: now,
            });
        }
        state.sparkles.retain(|s| now - s.start < 0.8);
        let star = star_path();
        for s in &state.sparkles {
            let p = (now - s.start) as f32 / 0.8;
            let scale = (p * PI).sin() * s.size * size;
            let color = hex(if s.gold { "#ffd84a" } else { "#fffbe8" });
            c.path(&star, color, None, Transform::from_translate(x + s.x * size, c.h + s.y * size).pre_rotate(p * 90.0).pre_scale(scale, scale));
        }
    }
}

/// Seconds since then. The tests make up their own time, which a slow computer must not add to.
fn took(begun: std::time::Instant) -> f64 {
    if cfg!(test) { 0.0 } else { begun.elapsed().as_secs_f64() }
}

/// Runs when a screen is first shown, so starting up stays quick on old computers.
fn load_fonts() -> usvg::fontdb::Database {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts(); // for names in other scripts
    fonts.load_font_data(include_bytes!("../ui/fredoka.ttf").to_vec());
    fonts.set_sans_serif_family("Fredoka");
    fonts
}

fn ring(c: &mut Canvas, t: &Tuber, x: f32, top: f32, size: f32) {
    let r = size * t.ring_size / 200.0;
    let Some(circle) = PathBuilder::from_circle(x, top + size * t.ring_y / 100.0, r) else { return };
    let color = hex(&t.ring_color);
    let id = Transform::identity();
    let mut faded = |alpha: f32, width: f32| {
        let mut col = color;
        col.set_alpha(alpha);
        c.path(&circle, col, Some(width), id);
    };
    match t.ring.as_str() {
        "thin" => faded(1.0, size * 0.009),
        "neon" => {
            for (alpha, width) in [(0.12, 0.09), (0.2, 0.06), (0.35, 0.035), (1.0, 0.015)] {
                faded(alpha, size * width);
            }
        }
        "double" => {
            faded(1.0, size * 0.034);
            c.path(&circle, Color::WHITE, Some(size * 0.010), id);
        }
        "disc" => c.path(&circle, color, None, id),
        _ => {}
    }
}

fn motion_hz(name: &str) -> f32 {
    match name {
        "bounce" => 3.2,
        "hop" => 2.2,
        "jelly" => 4.0,
        "squash" | "pop" => 3.0,
        "bob" => 1.6,
        "tilt" => 1.2,
        "nod" => 2.6,
        "shake" => 9.0,
        "dance" => 1.7,
        _ => 1.0,
    }
}

/// Talking motion around the feet. s: sine of the beat, u: its size, a: how strong.
fn motion(name: &str, phase: f32, a: f32, size: f32) -> Transform {
    if a < 0.005 {
        return Transform::identity();
    }
    let s = phase.sin();
    let u = s.abs();
    let pc = size / 100.0;
    let mv = |x: f32, y: f32| Transform::from_translate(x * pc, y * pc);
    match name {
        "bounce" => mv(0.0, -4.0 * a * u),
        "hop" => {
            let q = 0.04 * a * (1.0 - u);
            mv(0.0, -8.0 * a * u.powf(0.6)).pre_scale(1.0 + q, 1.0 - q)
        }
        "jelly" => Transform::from_scale(1.0 + 0.05 * a * s, 1.0 - 0.05 * a * s),
        "squash" => Transform::from_scale(1.0 + 0.06 * a * u, 1.0 - 0.07 * a * u),
        "bob" => mv(0.0, 2.5 * a * s),
        "tilt" => Transform::from_rotate(4.0 * a * s),
        "nod" => mv(0.0, 1.5 * a * u).pre_scale(1.0, 1.0 - 0.025 * a * u).pre_rotate(1.2 * a * s),
        "pop" => Transform::from_scale(1.0 + 0.07 * a * u, 1.0 + 0.07 * a * u),
        "shake" => mv(1.6 * a * s, 0.0),
        "float" => mv(0.0, -6.0 * a + 1.2 * a * s),
        "dance" => mv(3.0 * a * s, -2.5 * a * (2.0 * phase).sin().abs()).pre_rotate(5.0 * a * s),
        _ => Transform::identity(),
    }
}

fn anchor(position: &str) -> (f32, f32) {
    match position {
        "random" => (rand::random(), rand::random()),
        "top" => (0.5, 0.0),
        "bottom" => (0.5, 1.0),
        "left" => (0.0, 0.5),
        "right" => (1.0, 0.5),
        "top-left" => (0.0, 0.0),
        "top-right" => (1.0, 0.0),
        "bottom-left" => (0.0, 1.0),
        "bottom-right" => (1.0, 1.0),
        _ => (0.5, 0.5),
    }
}

/// Keeps the whole emote on screen; one bigger than the screen is centred.
fn place(f: f32, room: f32, extent: f32) -> f32 {
    if extent + 2.0 * EDGE >= room { room / 2.0 } else { extent / 2.0 + EDGE + f * (room - extent - 2.0 * EDGE) }
}

fn emotes(c: &mut Canvas, state: &mut State, now: f64) {
    let Some(s) = &state.spawn else { return };
    let t = (now - s.start) as f32;
    let total = s.secs + FADE;
    if t >= total {
        state.spawn = None;
        return;
    }
    let opacity = (t / FADE).min((total - t) / FADE).clamp(0.0, 1.0);
    let frame = s.sprite.at(t);
    let tinted = match s.emote.color.as_str() {
        "flash" if (t * s.emote.speed / 0.2) as u32 % 2 == 1 => Some(recolor(frame, |_, r, g, b| {
            let l = (luma(r, g, b) * 2.5).min(1.0);
            (l, l, l)
        })),
        "rainbow" => {
            let shift = t * s.emote.speed / 1.5;
            Some(recolor(frame, move |x, r, g, b| {
                let (hr, hg, hb) = hue((x * 2.0 - shift).rem_euclid(1.0));
                let d = luma(r, g, b) - luma(hr, hg, hb);
                ((hr + d).clamp(0.0, 1.0), (hg + d).clamp(0.0, 1.0), (hb + d).clamp(0.0, 1.0))
            }))
        }
        _ => None,
    };
    let pic = tinted.as_ref().unwrap_or(frame);
    let k = s.size / pic.width() as f32;
    let h = pic.height() as f32 * k;
    for copy in &s.copies {
        let (x, y) = (place(copy.at.0, c.w, s.size), place(copy.at.1, c.h, h));
        let p = t / total;
        let dir = if copy.left { -1.0 } else { 1.0 };
        let across = |dy: f32| {
            let off = s.size / 2.0 + EDGE;
            let from = if copy.left { c.w + off } else { -off };
            let to = if copy.left { -off } else { c.w + off };
            Transform::from_translate(from + (to - from) * p, y + dy).pre_scale(dir, 1.0)
        };
        let spot = match s.emote.animation.as_str() {
            "walk" | "run" => across(0.0),
            "fly-by" => across((p * 4.0 * PI).sin() * c.h * 0.1),
            "throw" => across((c.h - y + s.size) * (2.0 * p - 1.0).powi(2)),
            _ => Transform::from_translate(x, y),
        };
        let mirror = if s.emote.mirror { -1.0 } else { 1.0 };
        let at = spot
            .pre_concat(animation(&s.emote.animation, t * s.emote.speed, s.secs, h, c.h))
            .pre_scale(mirror, 1.0)
            .pre_rotate(s.emote.rotate)
            .pre_scale(k, k)
            .pre_translate(-(pic.width() as f32) / 2.0, -(pic.height() as f32) / 2.0);
        c.picture(pic, at, opacity);
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Value at `t` (0..1) between keyframes, easing within each step like CSS does.
fn keys(t: f32, frames: &[(f32, f32)]) -> f32 {
    let t = t.clamp(0.0, 1.0);
    for pair in frames.windows(2) {
        let ((a, va), (b, vb)) = (pair[0], pair[1]);
        if t <= b {
            return va + (vb - va) * ease((t - a) / (b - a).max(1e-6));
        }
    }
    frames[frames.len() - 1].1
}

/// The emote's own movement around its centre, `t` in (sped up) seconds, `h` its height, `room` that of the picture.
fn animation(name: &str, t: f32, secs: f32, h: f32, room: f32) -> Transform {
    let id = Transform::identity;
    let cycle = |len: f32| (t / len).fract();
    let once = (t / secs).min(1.0);
    let scale = |s: f32| Transform::from_scale(s, s);
    let around = |oy: f32, m: Transform| Transform::from_translate(0.0, oy).pre_concat(m).pre_translate(0.0, -oy);
    let top = -h / 2.0;
    let bottom = h / 2.0;
    match name {
        "shake" => {
            let p = cycle(0.09);
            let x = keys(p, &[(0.0, 0.0), (0.25, -12.0), (0.5, 10.0), (0.75, -8.0), (1.0, 0.0)]);
            let y = keys(p, &[(0.0, 0.0), (0.25, 6.0), (0.5, -8.0), (0.75, -6.0), (1.0, 0.0)]);
            let r = keys(p, &[(0.0, 0.0), (0.25, -6.0), (0.5, 5.0), (0.75, -4.0), (1.0, 0.0)]);
            Transform::from_translate(x, y).pre_rotate(r)
        }
        "bounce" => Transform::from_translate(0.0, keys(cycle(0.5), &[(0.0, 0.0), (0.5, -60.0), (1.0, 0.0)])),
        "spin" => Transform::from_rotate(360.0 * cycle(1.0)),
        "spin-slow" => Transform::from_rotate(360.0 * cycle(4.0)),
        "throw" => Transform::from_rotate(360.0 * cycle(0.6)),
        "pulse" => scale(keys(cycle(0.6), &[(0.0, 1.0), (0.5, 1.18), (1.0, 1.0)])),
        "heartbeat" => scale(keys(cycle(1.0), &[(0.0, 1.0), (0.15, 1.25), (0.3, 1.1), (0.4, 1.0), (1.0, 1.0)])),
        "wobble" => {
            let p = cycle(0.8);
            let r = keys(p, &[(0.0, 0.0), (0.25, -12.0), (0.75, 12.0), (1.0, 0.0)]);
            let skew = keys(p, &[(0.0, 0.0), (0.25, 8.0), (0.75, -8.0), (1.0, 0.0)]);
            Transform::from_rotate(r).pre_concat(Transform::from_skew(skew.to_radians().tan(), 0.0))
        }
        "jelly" => {
            let x = keys(cycle(0.9), &[(0.0, 1.0), (0.3, 1.25), (0.5, 0.8), (0.7, 1.1), (1.0, 1.0)]);
            Transform::from_scale(x, 2.0 - x)
        }
        "swing" => around(top, Transform::from_rotate(keys(cycle(1.0), &[(0.0, 18.0), (0.5, -18.0), (1.0, 18.0)]))),
        "grow" => scale(1.0 + 1.2 * once * once),
        "shrink" => scale(1.0 - 0.7 * once * once),
        "zoom" => scale(1.0 + 5.0 * once.powi(3)),
        "float" => Transform::from_translate(0.0, -0.35 * room * ease(once)),
        "walk" => {
            let p = cycle(0.5);
            let y = keys(p, &[(0.0, 0.0), (0.25, -14.0), (0.5, 0.0), (0.75, -14.0), (1.0, 0.0)]);
            let r = keys(p, &[(0.0, -6.0), (0.5, 6.0), (1.0, -6.0)]);
            around(bottom, Transform::from_translate(0.0, y).pre_rotate(r))
        }
        "run" => {
            let p = cycle(0.26);
            let y = keys(p, &[(0.0, 0.0), (0.5, -24.0), (1.0, 0.0)]);
            let r = keys(p, &[(0.0, 12.0), (0.5, 16.0), (1.0, 12.0)]);
            around(bottom, Transform::from_translate(0.0, y).pre_rotate(r))
        }
        "fly-by" => {
            let p = keys(cycle(0.35), &[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
            Transform::from_scale(1.0, 1.0 - 0.2 * p).pre_rotate(-6.0 * p)
        }
        "drop" => {
            let p = (t / 1.2).min(1.0);
            let y = if p < 0.45 {
                -(room + h) * (1.0 - (p / 0.45).powi(2))
            } else {
                h * keys(p, &[(0.45, 0.0), (0.6, -0.15), (0.72, 0.0), (0.82, -0.04), (0.92, 0.0), (1.0, 0.0)])
            };
            let sx = keys(p, &[(0.0, 1.0), (0.4, 1.0), (0.45, 1.2), (0.6, 1.0), (0.72, 1.08), (0.82, 1.0), (1.0, 1.0)]);
            around(bottom, Transform::from_translate(0.0, y).pre_scale(sx, 2.0 - sx))
        }
        "peek" => {
            let y = keys(once, &[(0.0, 1.0), (0.2, 0.25), (0.8, 0.25), (1.0, 1.0)]);
            let r = keys(once, &[(0.0, 0.0), (0.2, 0.0), (0.4, -8.0), (0.6, 8.0), (0.8, 0.0), (1.0, 0.0)]);
            around(bottom, Transform::from_translate(0.0, y * h + EDGE).pre_rotate(r))
        }
        "spiral-out" => {
            let s = keys(once, &[(0.0, 0.0), (0.1, 1.15), (0.15, 1.0), (0.6, 1.0), (1.0, 0.0)]);
            Transform::from_rotate(keys(once, &[(0.0, 0.0), (0.6, 0.0), (1.0, 900.0)])).pre_scale(s, s)
        }
        "none" => scale(keys(t / 0.9, &[(0.0, 0.0), (0.35, 1.25), (0.6, 0.9), (0.8, 1.0), (1.0, 1.0)])),
        _ => id(),
    }
}

fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn hue(h: f32) -> (f32, f32, f32) {
    let f = |n: f32| (((h * 6.0 + n) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    (f(0.0), f(4.0), f(2.0))
}

/// A recoloured copy; `f` gets x (0..1) and the straight colour.
fn recolor(src: &Pixmap, f: impl Fn(f32, f32, f32, f32) -> (f32, f32, f32)) -> Pixmap {
    let mut out = src.clone();
    let w = src.width() as usize;
    for (i, p) in out.pixels_mut().iter_mut().enumerate() {
        let a = p.alpha();
        if a == 0 {
            continue;
        }
        let af = a as f32;
        let (r, g, b) = f((i % w) as f32 / w as f32, p.red() as f32 / af, p.green() as f32 / af, p.blue() as f32 / af);
        let q = |v: f32| ((v * af) as u8).min(a);
        if let Some(n) = PremultipliedColorU8::from_rgba(q(r), q(g), q(b), a) {
            *p = n;
        }
    }
    out
}

fn star_path() -> resvg::tiny_skia::Path {
    let mut b = PathBuilder::new();
    for (i, (x, y)) in
        [(0.0, -1.0), (0.16, -0.16), (1.0, 0.0), (0.16, 0.16), (0.0, 1.0), (-0.16, 0.16), (-1.0, 0.0), (-0.16, -0.16)]
            .into_iter()
            .enumerate()
    {
        if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
    }
    b.close();
    b.finish().expect("a star is a valid path")
}

fn hex(v: &str) -> Color {
    let n = u32::from_str_radix(v.trim_start_matches('#'), 16).unwrap_or(0xffffff);
    Color::from_rgba8((n >> 16) as u8, (n >> 8) as u8, n as u8, 255)
}

pub fn escape(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}')) // not allowed in XML
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        })
        .collect()
}

fn mascot(s: &Screens) -> String {
    format!("<svg xmlns='http://www.w3.org/2000/svg' width='300' height='300'>{}<g transform='translate(0 10) scale(2.142)'>{}</g></svg>", art::defs(s), art::mascot(s, Screen::Starting, false))
}

/// Planned streams after `now`, soonest first.
fn upcoming(plan: &[crate::settings::Planned], now: chrono::NaiveDateTime) -> Vec<chrono::NaiveDateTime> {
    use chrono::{Datelike, Days, NaiveTime};
    let mut found: Vec<_> = (0..29)
        .filter_map(|d| now.date().checked_add_days(Days::new(d)))
        .flat_map(|day| {
            plan.iter().filter_map(move |p| {
                let even = day.iso_week().week() % 2 == 0;
                let week = p.weeks == "every" || even == (p.weeks == "even");
                let time = NaiveTime::parse_from_str(&p.time, "%H:%M").ok()?;
                (week && day.weekday().num_days_from_monday() == p.day).then(|| day.and_time(time))
            })
        })
        .filter(|t| *t > now)
        .collect();
    found.sort();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ANIMATIONS, Planned};

    fn overlay() -> (Overlay, Emote) {
        let dir = std::env::temp_dir().join(format!("onair-{}", crate::settings::random_key()));
        let store = Arc::new(Store::open(dir).unwrap());
        image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 0, 0, 255])).save(store.media("a.png")).unwrap();
        (Overlay::new(store), Emote { file: "a.png".into(), ..Emote::default() })
    }

    #[test]
    fn every_animation_shows_and_then_leaves() {
        let (o, base) = overlay();
        for name in ANIMATIONS {
            o.fire(&Emote { animation: name.to_string(), color: "rainbow".into(), ..base.clone() }, 10.0);
            let seen = (1..30).any(|i| {
                let mut map = Pixmap::new(960, 540).unwrap();
                let (_, dirty) = o.draw(&mut map, 10.0 + i as f64 * 0.1, 0.0);
                // whatever is painted must lie inside the reported area
                for (n, p) in map.pixels().iter().enumerate() {
                    if p.alpha() > 0 {
                        let (x, y) = (n as u32 % 960, n as u32 / 960);
                        let inside = |d: &(u32, u32, u32, u32)| x >= d.0 && x < d.2 && y >= d.1 && y < d.3;
                        assert!(dirty.iter().any(inside), "{name}: {x},{y} outside {dirty:?}");
                    }
                }
                map.pixels().iter().any(|p| p.alpha() > 0)
            });
            assert!(seen, "{name} never showed");
            assert!(o.draw(&mut Pixmap::new(960, 540).unwrap(), 14.0, 0.0).1.is_empty(), "{name} stayed");
        }
    }

    #[test]
    fn a_screen_covers_everything_after_its_transition() {
        let (o, _) = overlay();
        for (s, (w, h)) in [Screen::Starting, Screen::Brb, Screen::Ending, Screen::Offline].into_iter().flat_map(|s| [(s, (960, 540)), (s, (540, 960))]) {
            o.show_screen(s, 50.0);
            let mut map = Pixmap::new(w, h).unwrap();
            let (still, moving) = o.draw(&mut map, 60.0, 0.0);
            assert!(still.leaving.is_none());
            let still = still.now.back.expect("a backdrop");
            assert!((still.width(), still.height()) == (w, h) && still.pixels().iter().all(|p| p.alpha() == 255), "{s:?} leaks the game");
            // only the stars and the character are drawn again and again
            let area: u32 = moving.iter().map(|d| (d.2 - d.0) * (d.3 - d.1)).sum();
            assert!(area > 0 && area < 960 * 540 / 5, "{s:?} redraws {area}");
            o.show_screen(Screen::None, 70.0);
            let (still, moving) = o.draw(&mut Pixmap::new(w, h).unwrap(), 80.0, 0.0);
            assert!(still.now.back.is_none() && still.leaving.is_none() && moving.is_empty());
        }
    }

    #[test]
    fn the_vertical_picture_moves_along_but_shows_only_what_it_should() {
        let (o, emote) = overlay();
        o.store.change(|s| (s.tuber.on, s.tuber.idle, s.screens.bar) = (true, "a.png".into(), true)).unwrap();
        o.fire(&Emote { animation: "float".into(), ..emote }, 0.0);
        let draw = |now| [(1280, 720), (720, 1280)].map(|(w, h)| o.draw(&mut Pixmap::new(w, h).unwrap(), now, 80.0).1.len());
        draw(0.02);
        let amp = o.state.lock().unwrap().amp;
        assert_eq!(draw(0.04), [3, 3], "avatar, emote and bar");
        let twice = o.state.lock().unwrap().amp;
        o.draw(&mut Pixmap::new(720, 1280).unwrap(), 0.04, 80.0);
        assert!(twice > amp && o.state.lock().unwrap().amp == twice, "a second picture does not speed the avatar up");
        o.store.change(|s| (s.vertical.avatar, s.vertical.emotes, s.vertical.bar) = (false, false, false)).unwrap();
        assert_eq!(draw(1.1), [3, 0]);
    }

    #[test]
    fn the_screen_that_leaves_is_kept_until_it_is_gone() {
        let (o, _) = overlay();
        let draw = |now| [(960, 540), (540, 960)].map(|(w, h)| o.draw(&mut Pixmap::new(w, h).unwrap(), now, 0.0));
        let all = [Screen::Starting, Screen::Brb, Screen::Ending, Screen::Offline, Screen::Border];
        for (i, s) in all.into_iter().enumerate() {
            o.show_screen(s, 100.0 * i as f64);
            draw(100.0 * i as f64);
            let kept: Vec<_> = o.state.lock().unwrap().stills.keys().copied().collect();
            assert!([false, true].iter().all(|t| kept.contains(&(s, *t)) && (i == 0 || kept.contains(&(all[i - 1], *t)))) && kept.len() <= 6, "{s:?}: {kept:?}");
            draw(100.0 * i as f64 + 50.0);
        }
    }

    #[test]
    fn going_from_screen_to_screen_never_shows_the_game() {
        for (w, h) in [(848, 480), (720, 1280), (432, 768)] {
            let (o, _) = overlay();
            let draw = |now| o.draw(&mut Pixmap::new(w, h).unwrap(), now, 0.0).0;
            o.show_screen(Screen::Starting, 10.0);
            assert!(draw(60.0).now.back.is_some());
            o.show_screen(Screen::Brb, 100.0);
            let mut seams = vec![];
            for i in 0..100 {
                let b = draw(100.0 + i as f64 * 0.05);
                assert!(b.now.back.is_some(), "step {i}");
                if let Some((old, seam)) = b.leaving {
                    assert!(old.back.is_some() && seam % 2 == 0 && seam > 0 && seam < h as usize, "step {i}");
                    seams.push(seam);
                }
            }
            assert!(seams.len() > 20 && seams.windows(2).any(|s| s[1] < s[0]), "it slips back once: {seams:?}");
        }
    }

    #[test]
    fn a_second_press_waits_for_the_first_move() {
        let (o, _) = overlay();
        let draw = |now| o.draw(&mut Pixmap::new(640, 360).unwrap(), now, 0.0);
        o.show_screen(Screen::Starting, 10.0);
        draw(10.0);
        o.show_screen(Screen::None, 11.0);
        draw(11.0);
        assert!(o.state.lock().unwrap().screen == Screen::Starting && o.moving(11.0));
        draw(15.0);
        assert!(o.state.lock().unwrap().screen == Screen::None);
        draw(30.0);
        assert!(!o.moving(30.0) && draw(30.0).1.is_empty());
    }

    #[test]
    fn hiding_again_does_not_wait_for_the_game_to_be_uncovered() {
        for (w, h) in [(640, 360), (360, 640)] {
            let (o, _) = overlay();
            let draw = |now| o.draw(&mut Pixmap::new(w, h).unwrap(), now, 0.0).0;
            for (back, to) in [(Screen::Brb, Screen::None), (Screen::Starting, Screen::Border)] {
                let from = o.state.lock().unwrap().changed + 200.0;
                o.show_screen(back, from);
                draw(from);
                draw(from + 50.0);
                o.store.change(|s| s.screens.transition = 4.0).unwrap();
                o.show_screen(to, from + 60.0);
                draw(from + 60.0);
                let b = draw(from + 62.5);
                assert!(b.leaving.is_some() && (b.now.back.is_none() || b.now.window.is_some()), "the game is coming");
                o.show_screen(back, from + 62.5);
                for i in 0..200 {
                    let b = draw(from + 62.5 + i as f64 * 0.05);
                    let covers = |w: &World| w.back.is_some() && w.window.is_none();
                    assert!(covers(&b.now) && b.leaving.is_none_or(|l| covers(&l.0)), "{to:?} step {i}");
                }
            }
        }
    }

    #[test]
    fn the_avatar_stays_where_the_game_is() {
        for (w, h) in [(640, 360), (360, 640)] {
            let (o, _) = overlay();
            // a colour nothing else has, still, and high enough to meet the rail
            o.store.change(|s| (s.tuber.on, s.tuber.idle, s.tuber.size, s.tuber.motion, s.tuber.ring) = (true, "a.png".into(), 60.0, "none".into(), "none".into())).unwrap();
            let red = |now: f64| {
                let mut map = Pixmap::new(w, h).unwrap();
                let b = o.draw(&mut map, now, 0.0).0;
                let rows: Vec<usize> = map.pixels().iter().enumerate().filter(|(_, p)| (p.red(), p.green(), p.blue(), p.alpha()) == (255, 0, 0, 255)).map(|(n, _)| n / w as usize).collect();
                (rows.len(), rows.first().copied(), b.leaving.map(|l| l.1))
            };
            let go = |s, at| {
                o.show_screen(s, at);
                (0..100).map(|i| red(at + i as f64 * 0.05)).collect::<Vec<_>>()
            };
            let all = red(1.0).0;
            assert!(all > 1000);
            let cover = go(Screen::Starting, 100.0);
            assert!(cover.iter().all(|(n, top, seam)| *n == 0 || seam.is_none() || *top >= *seam), "only below the rail");
            assert!(cover[0].0 > 0 && cover.last().unwrap().0 == 0);
            assert!(go(Screen::Brb, 200.0).iter().all(|r| r.0 == 0), "never between two full screens");
            let open = go(Screen::None, 300.0);
            assert!(open[0].0 == 0 && open.last().unwrap().0 == all);
            assert!(go(Screen::Border, 400.0).iter().filter(|r| r.0 == 0).count() < 40, "stays, but for the rail in front of it");
            assert!(red(450.0).0 == all);
        }
    }

    #[test]
    fn a_big_character_comes_from_and_leaves_out_of_sight() {
        let (o, _) = overlay();
        for (size, y) in [(60.0, 40.0), (60.0, -40.0), (5.0, -40.0), (21.0, 0.0)] {
            o.store.change(|s| (s.screens.character, s.screens.character_size, s.screens.character_y) = ("a.png".into(), size, y)).unwrap();
            for (high, tall) in [(56.25, false), (177.8, true)] {
                let (up, down) = o.hangs(&o.store.get().screens, tall);
                let at = |t| art::pulled(t, high, tall, (up, down));
                assert!(at(0.0) + down <= 0.0 && at(1.0) + up >= high, "{size} {y} {tall}");
            }
        }
    }

    #[test]
    fn things_in_opposite_corners_do_not_drag_the_middle_along() {
        let mut map = Pixmap::new(1920, 1080).unwrap();
        let mut c = Canvas::new(&mut map);
        c.touch(Rect::from_xywh(0.0, 0.0, 400.0, 130.0));
        c.touch(Rect::from_xywh(1600.0, 800.0, 300.0, 280.0));
        assert_eq!(c.dirty.len(), 2);
        c.touch(Rect::from_xywh(0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(c.dirty.len(), 1);
    }

    #[test]
    fn alerts_take_turns_and_fit_wide_and_tall() {
        let (o, _) = overlay();
        let mut long = crate::alerts::sample("bits").unwrap();
        long.name = "<b>&W\u{FFFF}".repeat(8);
        o.alert(long);
        o.alert(crate::alerts::sample("follow").unwrap());
        let (first, hold) = o.next_alert(0.0).unwrap();
        assert!(first.big && hold == 9.0 && o.next_alert(5.0).is_none());
        for (w, h) in [(1280, 720), (848, 480), (720, 1280)] {
            let mut map = Pixmap::new(w, h).unwrap();
            let (_, dirty) = o.draw(&mut map, 6.0, 0.0);
            assert!(!dirty.is_empty() && dirty.iter().all(|d| d.0 > 0 && d.1 > 0 && d.2 < w && d.3 < h / 2), "{w}x{h} {dirty:?}");
        }
        assert_eq!(o.next_alert(10.0).unwrap().0.kind, "follow");
        let mut map = Pixmap::new(640, 360).unwrap();
        assert!(o.next_alert(20.0).is_none() && o.draw(&mut map, 20.0, 0.0).1.is_empty());
    }

    #[test]
    fn the_bar_shows_before_anyone_followed() {
        let mut s = Screens { bar_sub: false, ..Screens::default() };
        let (svg, _) = art::bar(&s, false).unwrap();
        assert_eq!((svg.matches("no one yet").count(), svg.contains("Subscriber")), (3, false));
        s.follow = "<Ann>".into();
        assert!(art::bar(&s, true).unwrap().0.contains("&lt;Ann&gt;"));
        s.follow = "é".repeat(200);
        assert!(art::bar(&s, false).unwrap().0.contains("éé…"));
        (s.bar_follow, s.bar_cheer, s.bar_donation) = (false, false, false);
        assert!(art::bar(&s, false).is_none());
    }

    #[test]
    fn the_window_of_the_border_fits_every_picture() {
        let (o, _) = overlay();
        o.show_screen(Screen::Border, 10.0);
        for (w, h) in [(1280, 720), (848, 480), (720, 1280), (360, 640)] {
            let world = o.draw(&mut Pixmap::new(w, h).unwrap(), 60.0, 0.0).0.now;
            assert!(world.back.unwrap().pixels().iter().all(|p| p.alpha() == 255));
            let (x, y, gw, gh) = world.window.unwrap();
            let art = art::window(&Screens::default(), "16:9", h > w).1 * h as f32 / if h > w { 1920.0 } else { 1080.0 };
            assert!((y as f32 - art).abs() <= 2.0, "{w}x{h}: {y} beside {art}");
            assert!([x, y, gw, gh].iter().all(|v| v % 2 == 0) && x + gw <= w as usize && y + gh <= h as usize && gw > 200);
        }
    }

    #[test]
    fn a_flood_of_follows_leaves_room_for_a_raid() {
        let (o, _) = overlay();
        let from = |kind, n: usize| Alert { name: n.to_string(), ..crate::alerts::sample(kind).unwrap() };
        o.alert(from("follow", 0));
        o.alert(from("follow", 0)); // the same viewer again
        assert_eq!(o.queue.lock().unwrap().len(), 1);
        (1..80).for_each(|n| o.alert(from("follow", n)));
        o.alert(from("raid", 0));
        let kinds: Vec<_> = o.queue.lock().unwrap().iter().map(|a| a.kind).collect();
        assert_eq!((kinds.len(), kinds[49]), (50, "raid"));
        o.keep_alerts(|a| a.kind != "follow");
        assert_eq!(o.queue.lock().unwrap().len(), 1);
        o.next_alert(0.0).unwrap();
        let turn = o.alert_turn.load(Relaxed);
        o.keep_alerts(|_| false); // switched off while it shows
        assert!(o.alert_turn.load(Relaxed) > turn);
        assert!(o.draw(&mut Pixmap::new(640, 360).unwrap(), 1.0, 0.0).1.is_empty());
    }

    #[test]
    fn schedule_respects_even_and_odd_weeks() {
        let at = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        let plan = |weeks: &str| vec![Planned { day: 5, time: "15:00".into(), weeks: weeks.into() }];
        let now = at("2026-12-18 12:00"); // Friday, ISO week 51
        assert_eq!(upcoming(&plan("every"), now)[0], at("2026-12-19 15:00"));
        assert_eq!(upcoming(&plan("even"), now)[0], at("2026-12-26 15:00"));
        assert_eq!(upcoming(&plan("every"), at("2026-12-19 15:00"))[0], at("2026-12-26 15:00"));
    }
}
