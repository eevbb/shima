//! Avatars made smaller, for where they're shown small (see
//! `shima_protocol::pictures` for the sizes).
//!
//! They're made when first asked for and kept in memory: browsers keep them
//! too, so each is rarely asked for twice, and making one again after a
//! restart takes a moment.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use axum::body::Bytes;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use fast_image_resize as fir;
use image::codecs::png::PngDecoder;
use image::codecs::webp::{WebPDecoder, WebPEncoder};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use shima_protocol::pictures::PictureBox;
use tokio::sync::Semaphore;

use crate::characters::image_type;

/// How much is kept in memory; the ones not asked for the longest go first.
const KEPT_BYTES: usize = 64 * 1024 * 1024;

/// How many are made at once: a list of characters asks for all of theirs
/// together, and a big picture takes tens of MB while it's read.
const AT_ONCE: usize = 4;

/// A picture's file as it was when read, and the size it was made to fill.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    size: (u32, u32),
}

struct Kept {
    bytes: Bytes,
    used: Instant,
}

pub struct Pictures {
    kept: Mutex<HashMap<Key, Kept>>,
    turns: Semaphore,
}

impl Default for Pictures {
    fn default() -> Self {
        Self { kept: Mutex::default(), turns: Semaphore::new(AT_ONCE) }
    }
}

impl Pictures {
    /// The picture at `path`, just big enough to fill `shown`: smaller if it
    /// can be, else the file as it is. `None` if there's no such file.
    pub async fn get(&self, path: &Path, shown: PictureBox) -> Option<Bytes> {
        let Some(size) = shown.size() else { return read(path).await };
        let meta = tokio::fs::metadata(path).await.ok()?;
        let key = Key { path: path.to_owned(), modified: meta.modified().ok(), len: meta.len(), size };
        if let Some(bytes) = self.find(&key) {
            return Some(bytes);
        }
        let _turn = self.turns.acquire().await.ok()?;
        // Another tab may have asked for it meanwhile.
        if let Some(bytes) = self.find(&key) {
            return Some(bytes);
        }
        let original = read(path).await?;
        let source = original.clone();
        let made = tokio::task::spawn_blocking(move || shrink(&source, size)).await;
        match made {
            Ok(Ok(Some(small))) => {
                let small = Bytes::from(small);
                self.keep(key, small.clone());
                Some(small)
            }
            Ok(Ok(None)) => Some(original),
            Ok(Err(e)) => {
                tracing::warn!("couldn't make {} smaller: {e:#}", path.display());
                Some(original)
            }
            Err(e) => {
                tracing::warn!("couldn't make {} smaller: {e}", path.display());
                Some(original)
            }
        }
    }

    fn find(&self, key: &Key) -> Option<Bytes> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let found = kept.get_mut(key)?;
        found.used = Instant::now();
        Some(found.bytes.clone())
    }

    fn keep(&self, key: Key, bytes: Bytes) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.insert(key, Kept { bytes, used: Instant::now() });
        let mut total: usize = kept.values().map(|k| k.bytes.len()).sum();
        while total > KEPT_BYTES {
            let Some(oldest) = kept.iter().min_by_key(|(_, k)| k.used).map(|(key, _)| key.clone()) else {
                break;
            };
            total -= kept.remove(&oldest).map_or(0, |k| k.bytes.len());
        }
    }
}

async fn read(path: &Path) -> Option<Bytes> {
    tokio::fs::read(path).await.ok().map(Bytes::from)
}

/// A picture to show, with `cache` as its `Cache-Control`.
pub fn response(bytes: Bytes, cache: &'static str) -> Response {
    let mime = image_type(&bytes).map_or("application/octet-stream", |(mime, _)| mime);
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response()
}

/// The picture as a WebP (lossless) just big enough to fill `size`. `None`
/// if it's best left as it is: small already, moving, or of a kind that
/// isn't read here (GIF, AVIF).
fn shrink(bytes: &[u8], (w, h): (u32, u32)) -> anyhow::Result<Option<Vec<u8>>> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let moves = match reader.format() {
        Some(ImageFormat::Png) => PngDecoder::new(Cursor::new(bytes))?.is_apng()?,
        Some(ImageFormat::WebP) => WebPDecoder::new(Cursor::new(bytes))?.has_animation(),
        Some(ImageFormat::Jpeg) => false,
        _ => return Ok(None),
    };
    if moves {
        return Ok(None);
    }
    let mut decoder = reader.into_decoder()?;
    // A photo's rotation and colors, which the browser would have applied.
    let orientation = decoder.orientation()?;
    let profile = decoder.icc_profile()?.filter(|p| p.get(16..20) == Some(b"RGB "));
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);

    let (from_w, from_h) = (picture.width(), picture.height());
    let scale = (f64::from(w) / f64::from(from_w)).max(f64::from(h) / f64::from(from_h));
    if scale >= 1.0 {
        return Ok(None);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // smaller than it was
    let scaled = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
    let (to_w, to_h) = (scaled(from_w), scaled(from_h));

    let from = fir::images::Image::from_vec_u8(
        from_w,
        from_h,
        picture.into_rgba8().into_raw(),
        fir::PixelType::U8x4,
    )?;
    let mut to = fir::images::Image::new(to_w, to_h, fir::PixelType::U8x4);
    // Lanczos over every pixel of the original, see-through ones weighing
    // nothing (the resizer's default for pictures with alpha).
    let options =
        fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3));
    fir::Resizer::new().resize(&from, &mut to, &options)?;

    let mut out = Vec::new();
    let mut encoder = WebPEncoder::new_lossless(&mut out);
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile)?;
    }
    encoder.write_image(to.buffer(), to_w, to_h, ExtendedColorType::Rgba8)?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        picture.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// Black and white, pixel by pixel: what a browser's quick scaling
    /// turns into noise.
    fn checkers(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn fills_the_box_whatever_its_shape() {
        let size = |w, h| {
            let small = shrink(&png(&checkers(w, h)), (80, 120)).unwrap().unwrap();
            let small = image::load_from_memory(&small).unwrap();
            (small.width(), small.height())
        };
        assert_eq!(size(400, 600), (80, 120));
        assert_eq!(size(600, 600), (120, 120));
        assert_eq!(size(200, 1000), (80, 400));
    }

    #[test]
    fn blends_every_pixel() {
        let small = shrink(&png(&checkers(800, 1200)), (80, 120)).unwrap().unwrap();
        let small = image::load_from_memory(&small).unwrap().into_rgba8();
        assert!(small.pixels().all(|p| (120..=135).contains(&p[0]) && p[3] == 255));
    }

    #[test]
    fn see_through_pixels_dont_color_edges() {
        let half =
            RgbaImage::from_fn(
                300,
                300,
                |x, _| {
                    if x < 151 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 255, 0, 0]) }
                },
            );
        let small = shrink(&png(&half), (30, 30)).unwrap().unwrap();
        let small = image::load_from_memory(&small).unwrap().into_rgba8();
        assert!(small.pixels().all(|p| p[3] == 0 || p[1] == 0));
    }

    #[test]
    fn leaves_small_and_unread_pictures_alone() {
        assert!(shrink(&png(&checkers(80, 120)), (80, 120)).unwrap().is_none());
        assert!(shrink(b"GIF89a", (80, 120)).unwrap().is_none());
        assert!(shrink(b"not a picture", (80, 120)).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_changed_file_is_made_again() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("avatar");
        let shown = PictureBox { w: Some(24), square: true };
        let pictures = Pictures::default();
        assert!(pictures.get(&path, shown).await.is_none(), "no such file");

        std::fs::write(&path, png(&checkers(100, 100))).unwrap();
        let first = pictures.get(&path, shown).await.unwrap();
        assert_eq!(pictures.get(&path, shown).await.unwrap().as_ptr(), first.as_ptr(), "kept");
        let red = png(&RgbaImage::from_pixel(100, 100, Rgba([255, 0, 0, 255])));
        std::fs::write(&path, &red).unwrap();
        assert_ne!(pictures.get(&path, shown).await.unwrap(), first);
        assert_eq!(pictures.get(&path, PictureBox::default()).await.unwrap(), red, "as it is");

        std::fs::write(&path, b"\x89PNG\r\n\x1a\nbroken").unwrap();
        assert_eq!(&pictures.get(&path, shown).await.unwrap()[..], b"\x89PNG\r\n\x1a\nbroken");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
