//! Uploaded pictures: decoding (with animation), background removal, and a small cache.
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use resvg::tiny_skia::{IntSize, Pixmap};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_SIDE: u32 = 4096;
const MAX_FRAMES: usize = 300;
const TOLERANCE: i32 = 48;

pub struct Sprite {
    frames: Vec<(Pixmap, f32)>,
    total: f32,
}

impl Sprite {
    pub fn load(raw: &[u8]) -> Result<Self, String> {
        let frames = decode(raw)?;
        // Animated pictures stay in memory for every frame, so long ones are kept smaller
        let side = if frames.len() > 60 { 384 } else if frames.len() > 1 { 512 } else { 1024 };
        let frames: Vec<_> = frames.into_iter().filter_map(|(img, secs)| Some((pixmap(img, side)?, secs))).collect();
        if frames.is_empty() {
            return Err("That picture is empty".into());
        }
        Ok(Self { total: frames.iter().map(|f| f.1).sum(), frames })
    }

    pub fn at(&self, seconds: f32) -> &Pixmap {
        let mut t = if self.total > 0.0 { seconds.max(0.0) % self.total } else { 0.0 };
        for (frame, secs) in &self.frames {
            if t < *secs {
                return frame;
            }
            t -= secs;
        }
        &self.frames[self.frames.len() - 1].0
    }
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(256 << 20);
    l
}

/// All frames with their display time in seconds (a still picture is one frame).
fn decode(raw: &[u8]) -> Result<Vec<(RgbaImage, f32)>, String> {
    let bad = |e: image::ImageError| format!("That picture can't be read: {e}");
    let format = image::guess_format(raw).map_err(|_| "Use a PNG, GIF, WebP or JPG picture".to_string())?;
    let animated = match format {
        ImageFormat::Gif => {
            let mut d = image::codecs::gif::GifDecoder::new(Cursor::new(raw)).map_err(bad)?;
            d.set_limits(limits()).map_err(bad)?;
            Some(d.into_frames())
        }
        ImageFormat::WebP => {
            let mut d = image::codecs::webp::WebPDecoder::new(Cursor::new(raw)).map_err(bad)?;
            d.set_limits(limits()).map_err(bad)?;
            d.has_animation().then(|| d.into_frames())
        }
        ImageFormat::Png | ImageFormat::Jpeg => None,
        _ => return Err("Use a PNG, GIF, WebP or JPG picture".into()),
    };
    let Some(frames) = animated else {
        let mut reader = ImageReader::with_format(Cursor::new(raw), format);
        reader.limits(limits());
        return Ok(vec![(reader.decode().map_err(bad)?.into_rgba8(), 1.0)]);
    };
    let mut out = vec![];
    for frame in frames.take(MAX_FRAMES) {
        let frame = frame.map_err(bad)?;
        let (num, den) = frame.delay().numer_denom_ms();
        let secs = num as f32 / den.max(1) as f32 / 1000.0;
        // Browsers show "0 ms" GIF frames for 100 ms; people expect the same here
        let secs = if secs < 0.02 { 0.1 } else { secs };
        let img = frame.into_buffer();
        // shrink right away: 300 full-size frames would not fit in memory
        let img = if img.width().max(img.height()) > 512 { DynamicImage::from(img).thumbnail(512, 512).into_rgba8() } else { img };
        out.push((img, secs));
    }
    Ok(out)
}

fn pixmap(img: RgbaImage, side: u32) -> Option<Pixmap> {
    let mut img = if img.width().max(img.height()) > side {
        DynamicImage::from(img).thumbnail(side, side).into_rgba8()
    } else {
        img
    };
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
    let size = IntSize::from_wh(img.width(), img.height())?;
    Pixmap::from_vec(img.into_raw(), size)
}

/// Makes the background see-through: whatever touches the edges and is close to the top-left colour.
/// Returns the new file as GIF (animated) or PNG.
pub fn remove_background(raw: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    let mut frames = decode(raw)?;
    for (img, _) in &mut frames {
        if img.width().max(img.height()) > 1024 {
            *img = DynamicImage::from(std::mem::take(img)).thumbnail(1024, 1024).into_rgba8();
        }
        key_out(img);
    }
    let mut out = Cursor::new(vec![]);
    if frames.len() == 1 {
        frames[0].0.write_to(&mut out, ImageFormat::Png).map_err(|e| e.to_string())?;
        return Ok((out.into_inner(), "png"));
    }
    let mut gif = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
    gif.set_repeat(image::codecs::gif::Repeat::Infinite).map_err(|e| e.to_string())?;
    for (img, secs) in frames {
        let delay = image::Delay::from_numer_denom_ms((secs * 1000.0) as u32, 1);
        gif.encode_frame(image::Frame::from_parts(img, 0, 0, delay)).map_err(|e| e.to_string())?;
    }
    drop(gif);
    Ok((out.into_inner(), "gif"))
}

fn key_out(img: &mut RgbaImage) {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let bg = *img.get_pixel(0, 0);
    let close = |p: &image::Rgba<u8>| p[3] != 0 && (0..3).all(|c| (p[c] as i32 - bg[c] as i32).abs() <= TOLERANCE);
    let mut todo: Vec<(u32, u32)> = (0..w).flat_map(|x| [(x, 0), (x, h - 1)]).collect();
    todo.extend((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
    while let Some((x, y)) = todo.pop() {
        if !close(img.get_pixel(x, y)) {
            continue;
        }
        img.get_pixel_mut(x, y).0 = [0; 4];
        if x > 0 {
            todo.push((x - 1, y));
        }
        if y > 0 {
            todo.push((x, y - 1));
        }
        if x + 1 < w {
            todo.push((x + 1, y));
        }
        if y + 1 < h {
            todo.push((x, y + 1));
        }
    }
}

/// Decoded pictures by path. Uploads always get a new file name, so entries never go stale.
#[derive(Default)]
pub struct Cache(Mutex<HashMap<PathBuf, Option<Arc<Sprite>>>>);

impl Cache {
    pub fn get(&self, path: &Path) -> Option<Arc<Sprite>> {
        if let Some(hit) = self.0.lock().unwrap().get(path) {
            return hit.clone();
        }
        let sprite = std::fs::read(path).map_err(|e| e.to_string()).and_then(|raw| Sprite::load(&raw));
        let sprite = sprite.map_err(|e| eprintln!("{}: {e}", path.display())).ok().map(Arc::new);
        self.0.lock().unwrap().insert(path.into(), sprite.clone());
        sprite
    }

    pub fn forget(&self, path: &Path) {
        self.0.lock().unwrap().remove(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn background_goes_but_the_same_colour_inside_stays() {
        let mut img = RgbaImage::from_pixel(20, 20, Rgba([255, 255, 255, 255]));
        for i in 5..15 {
            for j in 5..15 {
                img.put_pixel(i, j, Rgba([200, 0, 0, 255]));
            }
        }
        img.put_pixel(10, 10, Rgba([255, 255, 255, 255]));
        let mut png = Cursor::new(vec![]);
        img.write_to(&mut png, ImageFormat::Png).unwrap();
        let (out, ext) = remove_background(&png.into_inner()).unwrap();
        let out = image::load_from_memory(&out).unwrap().into_rgba8();
        assert_eq!(ext, "png");
        assert_eq!(out.get_pixel(0, 0)[3], 0);
        assert_eq!(out.get_pixel(10, 10)[3], 255);
        assert!(Sprite::load(b"not a picture").is_err());
    }

    #[test]
    fn animated_frames_play_and_loop() {
        let mut gif = vec![];
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            for c in [10u8, 240] {
                let img = RgbaImage::from_pixel(8, 8, Rgba([c, c, c, 255]));
                e.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        let s = Sprite::load(&gif).unwrap();
        let shade = |t: f32| s.at(t).pixels()[0].red();
        assert!(shade(0.05) < 50 && shade(0.15) > 200 && shade(0.25) < 50);
    }
}
