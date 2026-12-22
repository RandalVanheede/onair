//! Video mixing on plain I420 frames (Y plane, then U and V at half size), kept cheap for slow computers.
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as app;
use resvg::tiny_skia::{Pixmap, Transform};

/// A drawn overlay, converted once to YUV so blending it onto many frames costs little.
pub struct Layer {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    /// per pixel: premultiplied luma, and how much of the video shows through (255 - alpha)
    luma: Vec<(u8, u8)>,
    /// per 2x2 block: premultiplied u, v, see-through
    chroma: Vec<(u8, u8, u8)>,
}

pub fn frame_len(w: usize, h: usize) -> usize {
    w * h * 3 / 2
}

pub fn black(w: usize, h: usize) -> Vec<u8> {
    let mut f = vec![16; w * h];
    f.resize(frame_len(w, h), 128);
    f
}

/// Takes everything from this (even) row down from another frame.
pub fn take_below(frame: &mut [u8], other: &[u8], w: usize, h: usize, row: usize) {
    if other.len() != frame.len() || row > h {
        return;
    }
    let y = w * h;
    for (from, to) in [(w * row, y), (y + w * row / 4, y * 5 / 4), (y * 5 / 4 + w * row / 4, y * 3 / 2)] {
        frame[from..to].copy_from_slice(&other[from..to]);
    }
}

/// Converts the drawn area (even coordinates) and wipes it from the canvas for the next round.
pub fn take_layer(map: &mut Pixmap, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> Layer {
    let stride = map.width() as usize * 4;
    let (x, y, w, h) = (x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize);
    let data = map.data_mut();
    let mut luma = Vec::with_capacity(w * h);
    let mut chroma = Vec::with_capacity(w * h / 4);
    for row in 0..h {
        let at = (y + row) * stride + x * 4;
        for p in data[at..at + w * 4].chunks_exact(4) {
            let (r, g, b, a) = (p[0] as u32, p[1] as u32, p[2] as u32, p[3]);
            // BT.709, video range; the offset of 16 is premultiplied like the colour is
            let v = (47 * r + 157 * g + 16 * b + 128) / 256 + (16 * a as u32 + 127) / 255;
            luma.push((v as u8, 255 - a));
        }
    }
    for row in (0..h).step_by(2) {
        let at = (y + row) * stride + x * 4;
        for col in 0..w / 2 {
            let i = at + col * 8;
            let mut s = [0i32; 4];
            for q in [i, i + 4, i + stride, i + stride + 4] {
                for c in 0..4 {
                    s[c] += data[q + c] as i32;
                }
            }
            let [r, g, b, a] = s;
            let base = (128 * a / 255) * 256;
            let u = (-26 * r - 86 * g + 112 * b + base) / 1024;
            let v = (112 * r - 102 * g - 10 * b + base) / 1024;
            chroma.push((u.clamp(0, 255) as u8, v.clamp(0, 255) as u8, (255 - a / 4) as u8));
        }
    }
    for row in 0..h {
        let at = (y + row) * stride + x * 4;
        data[at..at + w * 4].fill(0);
    }
    Layer { x, y, w, h, luma, chroma }
}

fn over(dst: &mut u8, src: u8, through: u8) {
    if through == 0 {
        *dst = src;
    } else if through != 255 || src != 0 {
        *dst = (src as u32 + (*dst as u32 * through as u32 + 127) / 255).min(255) as u8;
    }
}

impl Layer {
    pub fn blend(&self, frame: &mut [u8], w: usize, h: usize) {
        self.blend_at(frame, w, h, self.x, self.y);
    }

    /// At another place than it was drawn, in even coordinates.
    pub fn blend_at(&self, frame: &mut [u8], w: usize, h: usize, x: usize, y: usize) {
        if x + self.w > w || y + self.h > h {
            return; // made for another size, a moment before the quality changed
        }
        let (yp, uv) = frame.split_at_mut(w * h);
        let (up, vp) = uv.split_at_mut(w * h / 4);
        for (row, line) in self.luma.chunks_exact(self.w).enumerate() {
            let at = (y + row) * w + x;
            for (d, (s, t)) in yp[at..at + self.w].iter_mut().zip(line) {
                over(d, *s, *t);
            }
        }
        let cw = self.w / 2;
        for (row, line) in self.chroma.chunks_exact(cw).enumerate() {
            let at = (y / 2 + row) * (w / 2) + x / 2;
            for (i, (u, v, t)) in line.iter().enumerate() {
                over(&mut up[at + i], *u, *t);
                over(&mut vp[at + i], *v, *t);
            }
        }
    }
}

/// Copies a small I420 picture into a frame at even coordinates.
pub fn paste(frame: &mut [u8], w: usize, h: usize, small: &[u8], sw: usize, sh: usize, x: usize, y: usize) {
    if small.len() < frame_len(sw, sh) || x + sw > w || y + sh > h {
        return;
    }
    let mut plane = |dst: usize, dw: usize, src: usize, pw: usize, ph: usize, x: usize, y: usize| {
        for row in 0..ph {
            let d = dst + (y + row) * dw + x;
            let s = src + row * pw;
            frame[d..d + pw].copy_from_slice(&small[s..s + pw]);
        }
    };
    plane(0, w, 0, sw, sh, x, y);
    plane(w * h, w / 2, sw * sh, sw / 2, sh / 2, x / 2, y / 2);
    plane(w * h * 5 / 4, w / 2, sw * sh * 5 / 4, sw / 2, sh / 2, x / 2, y / 2);
}

/// The part of a picture that fills a box without stretching: (x, y, width, height). `part` is which side stays, 0 to 1.
pub fn cover((w, h): (usize, usize), (bw, bh): (usize, usize), part: f32) -> (usize, usize, usize, usize) {
    let keep = |of: usize, n: usize| (n & !1).clamp(2, of);
    let from = |of: usize, n: usize| ((of - n) as f32 * part) as usize & !1;
    if w * bh > h * bw {
        let cut = keep(w, h * bw / bh);
        (from(w, cut), 0, cut, h)
    } else {
        let cut = keep(h, w * bh / bw);
        (0, from(h, cut), w, cut)
    }
}

/// A piece of an I420 picture, at even coordinates.
pub fn cut(src: &[u8], (w, h): (usize, usize), (x, y, cw, ch): (usize, usize, usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame_len(cw, ch));
    for (start, w, x, y, cw, ch) in [(0, w, x, y, cw, ch), (w * h, w / 2, x / 2, y / 2, cw / 2, ch / 2), (w * h * 5 / 4, w / 2, x / 2, y / 2, cw / 2, ch / 2)] {
        for row in y..y + ch {
            out.extend_from_slice(&src[start + row * w + x..][..cw]);
        }
    }
    out
}

/// So blurred that only the colours are left: made tiny, then big again.
pub fn blur(src: &[u8], from: (usize, usize), (w, h): (usize, usize)) -> Vec<u8> {
    let tiny = ((w / 40).max(4) & !1, (h / 40).max(4) & !1);
    shrink(&shrink(src, from, tiny), tiny, (w, h))
}

/// A smaller copy of an I420 picture.
pub fn shrink(src: &[u8], (w, h): (usize, usize), (tw, th): (usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame_len(tw, th));
    let (luma, chroma) = src.split_at(w * h);
    let (u, v) = chroma.split_at(w * h / 4);
    shrink_plane(luma, w, h, tw, th, &mut out);
    shrink_plane(u, w / 2, h / 2, tw / 2, th / 2, &mut out);
    shrink_plane(v, w / 2, h / 2, tw / 2, th / 2, &mut out);
    out
}

fn shrink_plane(src: &[u8], mut w: usize, mut h: usize, tw: usize, th: usize, out: &mut Vec<u8>) {
    let mut src = std::borrow::Cow::Borrowed(src);
    // halving first, so no pixel is skipped and thin lines and text stay readable
    while w >= tw * 2 && h >= th * 2 {
        let (hw, hh) = (w / 2, h / 2);
        let mut half = Vec::with_capacity(hw * hh);
        for rows in src.chunks_exact(w * 2).take(hh) {
            let (a, b) = rows.split_at(w);
            half.extend(a.chunks_exact(2).zip(b.chunks_exact(2)).map(|(a, b)| ((a[0] as u16 + a[1] as u16 + b[0] as u16 + b[1] as u16 + 2) / 4) as u8));
        }
        (src, w, h) = (half.into(), hw, hh);
    }
    // where target pixel n falls: the source pixel, and how far to the next in 1/256
    let spot = |n: usize, from: usize, to: usize| {
        let at = ((2 * n + 1) * from * 128 / to).saturating_sub(128);
        (at / 256, (at % 256) as u32)
    };
    let across: Vec<_> = (0..tw).map(|x| spot(x, w, tw)).collect();
    for y in 0..th {
        let (row, down) = spot(y, h, th);
        let a = &src[row * w..][..w];
        let b = &src[(row + 1).min(h - 1) * w..][..w];
        out.extend(across.iter().map(|&(x, right)| {
            let next = (x + 1).min(w - 1);
            let mix = |r: &[u8]| r[x] as u32 * (256 - right) + r[next] as u32 * right;
            ((mix(a) * (256 - down) + mix(b) * down + (1 << 15)) >> 16) as u8
        }));
    }
}

/// A picture as a whole video frame, stretched the last few rows where needed.
pub fn still(pic: &Pixmap, w: usize, h: usize) -> Vec<u8> {
    let mut frame = black(w, h);
    let Some(mut map) = Pixmap::new(w as u32, h as u32) else { return frame };
    let fill = Transform::from_scale(w as f32 / pic.width() as f32, h as f32 / pic.height() as f32);
    map.draw_pixmap(0, 0, pic.as_ref(), &Default::default(), fill, None);
    take_layer(&mut map, (0, 0, w as u32, h as u32)).blend(&mut frame, w, h);
    frame
}

/// Makes the preview's JPEGs on its own threads, with GStreamer's fast scaler and encoder.
pub struct Shrinker {
    pipeline: gst::Pipeline,
    src: app::AppSrc,
    pub size: (usize, usize, usize),
}

impl Shrinker {
    pub fn new(size: (usize, usize, usize), done: impl Fn(Vec<u8>) + Send + 'static) -> Option<Self> {
        let (w, h, pw) = size;
        // scaling before converting the colours costs a fifth of doing both at once
        let text = format!(
            "appsrc name=in format=time max-buffers=1 leaky-type=downstream \
             caps=\"video/x-raw,format=I420,width={w},height={h},framerate=30/1,pixel-aspect-ratio=1/1,colorimetry=bt709\" ! \
             videoscale ! video/x-raw,width={pw},height={} ! videoconvert ! video/x-raw,format=I420,colorimetry=1:4:0:0 ! \
             jpegenc quality=75 ! appsink name=out sync=false max-buffers=1 drop=true",
            (pw * h / w) & !1
        );
        let pipeline: gst::Pipeline = gst::parse::launch(&text).map_err(|e| eprintln!("preview: {e}")).ok()?.downcast().ok()?;
        let src: app::AppSrc = pipeline.by_name("in")?.downcast().ok()?;
        let out: app::AppSink = pipeline.by_name("out")?.downcast().ok()?;
        out.set_callbacks(
            app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                        done(map.to_vec());
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let this = Self { pipeline, src, size };
        this.pipeline.set_state(gst::State::Playing).ok()?;
        Some(this)
    }

    pub fn push(&self, frame: &gst::Buffer) {
        let _ = self.src.push_buffer(frame.clone());
    }
}

impl Drop for Shrinker {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// A small JPEG of one frame, for the window picker.
pub fn preview(frame: &[u8], w: usize, h: usize, pw: usize) -> Vec<u8> {
    let ph = pw * h / w;
    let mut rgb = Vec::with_capacity(pw * ph * 3);
    for y in 0..ph {
        let sy = y * h / ph;
        let below = (sy + 1).min(h - 1);
        for x in 0..pw {
            let sx = x * w / pw;
            let c = (sy / 2) * (w / 2) + sx / 2;
            // four dots averaged: skipping pixels makes small text unreadable
            let right = (sx + 1).min(w - 1);
            let sum: u32 = [sy * w + sx, sy * w + right, below * w + sx, below * w + right].iter().map(|&i| frame[i] as u32).sum();
            let l = 298 * ((sum / 4) as i32 - 16);
            let u = frame[w * h + c] as i32 - 128;
            let v = frame[w * h * 5 / 4 + c] as i32 - 128;
            rgb.push(((l + 459 * v) >> 8).clamp(0, 255) as u8);
            rgb.push(((l - 55 * u - 136 * v) >> 8).clamp(0, 255) as u8);
            rgb.push(((l + 541 * u) >> 8).clamp(0, 255) as u8);
        }
    }
    let mut out = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70).encode(
        &rgb,
        pw as u32,
        ph as u32,
        image::ExtendedColorType::Rgb8,
    );
    out
}

/// Is the picture black? Looks at a few hundred dots.
pub fn is_black(frame: &[u8], w: usize, h: usize) -> bool {
    frame[..w * h].iter().step_by((w * h / 500).max(1) | 1).all(|y| *y < 24)
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::{Color, PremultipliedColorU8};

    #[test]
    fn colours_and_transparency_survive_blending() {
        let mut map = Pixmap::new(64, 64).unwrap();
        map.fill(Color::from_rgba8(255, 0, 0, 255));
        let layer = take_layer(&mut map, (0, 0, 64, 64));
        assert!(map.pixels().iter().all(|p| *p == PremultipliedColorU8::TRANSPARENT));
        let mut f = black(64, 64);
        layer.blend(&mut f, 64, 64);
        let near = |a: u8, b: i32| (a as i32 - b).abs() <= 2;
        assert!(near(f[0], 63) && near(f[64 * 64], 102) && near(f[64 * 80], 240), "{} {} {}", f[0], f[4096], f[5120]);

        // half-transparent white over black is mid grey, and only inside the drawn area
        for (i, p) in map.pixels_mut().iter_mut().enumerate() {
            if i % 64 < 32 && i / 64 < 32 {
                *p = PremultipliedColorU8::from_rgba(128, 128, 128, 128).unwrap();
            }
        }
        let layer = take_layer(&mut map, (0, 0, 32, 32));
        let mut f = black(64, 64);
        layer.blend(&mut f, 64, 64);
        assert!(near(f[0], 126) && near(f[4096], 128), "{} {}", f[0], f[4096]);
        assert_eq!((f[40], f[40 * 64]), (16, 16));
    }

    #[test]
    fn preview_pictures_come_out_whole_and_in_colour() {
        gst::init().unwrap();
        let (send, got) = std::sync::mpsc::channel();
        let s = Shrinker::new((848, 480, 640), move |j| drop(send.send(j))).unwrap();
        let mut red = Pixmap::new(848, 477).unwrap(); // a little short, like a screen at 848x480
        red.fill(Color::from_rgba8(255, 0, 0, 255));
        s.push(&gst::Buffer::from_mut_slice(still(&red, 848, 480)));
        let jpeg = got.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let pic = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(pic.width(), 640);
        let [r, g, b] = pic.get_pixel(320, 180).0;
        assert!(r > 235 && g < 25 && b < 25, "{r} {g} {b}");
    }

    #[test]
    fn shrinking_keeps_colours_and_places() {
        for (tw, th) in [(64, 36), (48, 26), (16, 8), (104, 58)] {
            // left half dark, right half bright, with different chroma planes
            let mut f: Vec<u8> = (0..128 * 72).map(|i| if i % 128 < 64 { 40 } else { 200 }).collect();
            f.extend(vec![90; 64 * 36]);
            f.extend(vec![160; 64 * 36]);
            let s = shrink(&f, (128, 72), (tw, th));
            assert_eq!(s.len(), frame_len(tw, th));
            assert_eq!((s[0], s[tw - 1], s[tw * (th - 1)], s[tw * th - 1]), (40, 200, 40, 200));
            assert!(s[tw * th..tw * th * 5 / 4].iter().all(|v| *v == 90) && s[tw * th * 5 / 4..].iter().all(|v| *v == 160));
        }
    }

    #[test]
    fn a_wide_picture_fills_a_tall_box_without_stretching() {
        assert_eq!(cover((1280, 720), (720, 1280), 0.5), (438, 0, 404, 720));
        assert_eq!(cover((1280, 720), (720, 1280), 0.0).0, 0);
        assert_eq!(cover((1280, 720), (720, 1280), 1.0).0, 876);
        assert_eq!(cover((1280, 720), (720, 200), 1.0), (0, 366, 1280, 354));
        assert_eq!(cover((640, 360), (640, 360), 0.3), (0, 0, 640, 360));
        for (from, to) in [((640, 360), (2, 640)), ((640, 360), (360, 2)), ((8, 4), (360, 640))] {
            let (x, y, w, h) = cover(from, to, 1.0);
            assert!(w >= 2 && h >= 2 && x + w <= from.0 && y + h <= from.1 && [x, y, w, h].iter().all(|v| v % 2 == 0));
        }
        // the right half is bright, and only that is cut out
        let mut f: Vec<u8> = (0..64 * 32).map(|i| if i % 64 < 32 { 40 } else { 200 }).collect();
        f.extend((0..32 * 16).map(|i| if i % 32 < 16 { 90 } else { 160 }));
        f.extend((0..32 * 16).map(|i| if i % 32 < 16 { 90 } else { 160 }));
        let c = cut(&f, (64, 32), (32, 4, 32, 20));
        assert_eq!(c.len(), frame_len(32, 20));
        assert!(c[..640].iter().all(|v| *v == 200) && c[640..].iter().all(|v| *v == 160));
        assert_eq!(blur(&c, (32, 20), (360, 640)), [vec![200; 360 * 640], vec![160; 360 * 320]].concat());
    }

    #[test]
    fn pasted_camera_lands_in_place() {
        let mut f = black(64, 64);
        let cam = vec![200; frame_len(16, 8)];
        paste(&mut f, 64, 64, &cam, 16, 8, 48, 56);
        assert_eq!((f[56 * 64 + 48], f[56 * 64 + 47], f[55 * 64 + 48]), (200, 16, 16));
        assert_eq!(f[4096 + 28 * 32 + 24], 200);
        assert!(!is_black(&f, 64, 64) && is_black(&black(64, 64), 64, 64));
        paste(&mut f, 64, 64, &cam, 16, 8, 60, 60); // would stick out: ignored, no panic
        assert!(preview(&f, 64, 64, 32).starts_with(&[0xff, 0xd8]));
    }
}
