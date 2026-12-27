//! The logos the user uploads in the web configurator, for inputs and so for activities. `modules.json` says which there
//! are (`Modules::logos`); their pictures are here, a file each in the data folder, and `Art.own` in the window asks for
//! them.

use image::{imageops, RgbaImage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub(crate) const FOLDER: &str = "logos";
/// The most room one gets on the screen, on the home screen, and twice that, which is how it is kept.
const LARGE: (u32, u32) = (280, 140);
const KEPT: (u32, u32) = (2 * LARGE.0, 2 * LARGE.1);
/// In lists, pickers and the top bar.
const SMALL: (u32, u32) = (64, 64);
/// So many can be kept.
pub(crate) const MOST: usize = 60;
const LONGEST_SIDE: u32 = 4096;
const LONGEST_NAME: usize = 32;
/// Fainter than this, out of 255, nothing is seen.
const FAINT: u8 = 8;

/// An uploaded picture, made ready to be kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) id: String,
    png: Vec<u8>,
}

/// Reads an uploaded picture, and leaves off what is empty around it. Takes a moment.
pub(crate) fn read(bytes: &[u8]) -> Result<Picture, String> {
    let unreadable = |_| "The remote cannot read this picture. Use a PNG, JPG or WebP file.".to_string();
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(LONGEST_SIDE), Some(LONGEST_SIDE));
    reader.limits(limits);
    let whole = reader.decode().map_err(unreadable)?.to_rgba8();
    let logo = trimmed(&whole).ok_or("There is nothing to see on this picture.")?;
    let mut png = Vec::new();
    straight(fitted(premultiplied(logo), KEPT)).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(Picture { id: format!("{}{:016x}", marks::OWN, hash(&png)), png })
}

/// The name of an uploaded file as the name of its logo: "apple-tv_4k.png" is "apple tv 4k".
pub(crate) fn named(file: &str) -> String {
    let stem = file.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = stem.rsplit_once('.').map_or(stem, |(name, _)| name);
    let words = stem.replace(['-', '_', '.'], " ");
    let name: String = words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST_NAME).collect();
    if name.is_empty() { "Logo".into() } else { name.trim_end().into() }
}

pub(crate) fn keep(dir: &Path, picture: &Picture) -> std::io::Result<()> {
    let path = file(dir, &picture.id).ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir.join(FOLDER))?;
    // Whole or not at all: the remote may be switched off at any time.
    let half = path.with_extension("tmp");
    std::fs::write(&half, &picture.png)?;
    std::fs::rename(half, path)
}

pub(crate) fn forget(dir: &Path, id: &str) {
    if let Some(Err(e)) = file(dir, id).map(|path| crate::app::session::forget(&path)) {
        tracing::warn!("logo {id}: {e}");
    }
}

/// The file of a logo's picture, for the web configurator to show.
pub(crate) fn png(dir: &Path, id: &str) -> Option<Vec<u8>> {
    std::fs::read(file(dir, id)?).ok()
}

/// Only an id that `read` makes leads to a file.
fn file(dir: &Path, id: &str) -> Option<PathBuf> {
    let name = id.strip_prefix(marks::OWN).filter(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(dir.join(FOLDER).join(format!("{name}.png")))
}

/// What `Logo` draws for `icon`: the picture of an uploaded one, in the size it is needed. Empty for any other, whose
/// icon is a path. UI thread only.
pub(crate) fn picture(dir: &Path, icon: &str, small: bool, scale: f32) -> slint::Image {
    thread_local!(static SHOWN: RefCell<HashMap<(String, bool), slint::Image>> = RefCell::default());
    if !icon.starts_with(marks::OWN) {
        return slint::Image::default();
    }
    let key = (icon.to_string(), small);
    if let Some(picture) = SHOWN.with_borrow(|s| s.get(&key).cloned()) {
        return picture;
    }
    let Some(kept) = png(dir, icon).and_then(|p| image::load_from_memory(&p).ok()) else { return slint::Image::default() };
    let (w, h) = if small { SMALL } else { LARGE };
    let px = |n: u32| (n as f32 * scale.clamp(1.0, 2.0)).round() as u32;
    let drawn = fitted(premultiplied(kept.to_rgba8()), (px(w), px(h)));
    let picture = slint::Image::from_rgba8_premultiplied(slint::SharedPixelBuffer::clone_from_slice(drawn.as_raw(), drawn.width(), drawn.height()));
    SHOWN.with_borrow_mut(|s| s.insert(key, picture.clone()));
    picture
}

/// The part of a picture there is something on.
fn trimmed(img: &RgbaImage) -> Option<RgbaImage> {
    let seen = || img.enumerate_pixels().filter(|(_, _, p)| p.0[3] > FAINT);
    let (left, right) = (seen().map(|(x, ..)| x).min()?, seen().map(|(x, ..)| x).max()?);
    let (top, bottom) = (seen().map(|(_, y, _)| y).min()?, seen().map(|(_, y, _)| y).max()?);
    Some(imageops::crop_imm(img, left, top, right - left + 1, bottom - top + 1).to_image())
}

/// Colours weighed by how much of them is seen. Made smaller without that, a logo gets a fringe in the colour of what
/// is not seen around it, which is often white.
fn premultiplied(mut img: RgbaImage) -> RgbaImage {
    for p in img.pixels_mut() {
        let [r, g, b, a] = p.0;
        let seen = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        p.0 = [seen(r), seen(g), seen(b), a];
    }
    img
}

fn straight(mut img: RgbaImage) -> RgbaImage {
    for p in img.pixels_mut() {
        let [r, g, b, a] = p.0;
        let whole = |c: u8| (u16::from(c) * 255).checked_div(u16::from(a)).unwrap_or(0).min(255) as u8;
        p.0 = [whole(r), whole(g), whole(b), a];
    }
    img
}

/// No bigger than `to`, in its own shape. A smaller one stays as it is.
fn fitted(img: RgbaImage, to: (u32, u32)) -> RgbaImage {
    let k = (to.0 as f32 / img.width() as f32).min(to.1 as f32 / img.height() as f32);
    if k >= 1.0 {
        return img;
    }
    let side = |n: u32| ((n as f32 * k).round() as u32).max(1);
    imageops::resize(&img, side(img.width()), side(img.height()), imageops::FilterType::Triangle)
}

/// FNV-1a, to tell one picture from another.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([230, 20, 30, 255]);

    fn bytes(img: &RgbaImage) -> Vec<u8> {
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    /// A red bar in the middle of a big, empty sheet that would be white if it were seen.
    fn sheet() -> RgbaImage {
        RgbaImage::from_fn(1600, 1000, |x, y| if (200..1400).contains(&x) && (400..600).contains(&y) { RED } else { Rgba([255, 255, 255, 0]) })
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("r3cui-logos-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_uploaded_picture_loses_its_empty_edges_and_keeps_its_colours() {
        let logo = read(&bytes(&sheet())).unwrap();
        assert!(logo.id.starts_with(marks::OWN));
        let kept = image::load_from_memory(&logo.png).unwrap().to_rgba8();
        assert_eq!((kept.width(), kept.height()), (560, 93), "1200 by 200, made to fit");
        assert!(kept.pixels().filter(|p| p.0[3] > FAINT).all(|p| p.0[..3].iter().zip(RED.0).all(|(a, b)| a.abs_diff(b) < 4)), "no white fringe");
        assert_eq!(read(&bytes(&sheet())).unwrap(), logo, "the same picture is the same logo");
        let small = read(&bytes(&RgbaImage::from_pixel(40, 30, RED))).unwrap();
        assert_eq!(image::load_from_memory(&small.png).unwrap().width(), 40, "a small one is not blown up");
    }

    #[test]
    fn what_is_no_picture_or_an_empty_one_is_refused_in_words() {
        assert!(read(b"GIF89a, or so it says").unwrap_err().contains("PNG, JPG or WebP"));
        assert!(read(&bytes(&RgbaImage::new(20, 20))).unwrap_err().contains("nothing to see"));
        assert!(read(&bytes(&RgbaImage::from_pixel(LONGEST_SIDE + 1, 1, RED))).is_err(), "far too long a side");
    }

    #[test]
    fn a_logo_is_named_after_its_file() {
        for (file, name) in [("apple-tv_4k.png", "apple tv 4k"), ("C:\\logos\\Sony.Bravia.svg", "Sony Bravia"), ("shield", "shield"), (".png", "Logo"), ("", "Logo")] {
            assert_eq!(named(file), name);
        }
        assert_eq!(named(&"é".repeat(90)).chars().count(), LONGEST_NAME);
    }

    #[test]
    fn a_logo_is_kept_shown_and_forgotten() {
        let dir = folder("kept");
        let logo = read(&bytes(&sheet())).unwrap();
        assert_eq!(png(&dir, &logo.id), None);
        assert_eq!(picture(&dir, &logo.id, true, 1.0).size().width, 0);
        keep(&dir, &logo).unwrap();
        assert_eq!(png(&dir, &logo.id).as_deref(), Some(&logo.png[..]));
        let size = |small, scale| {
            let size = picture(&dir, &logo.id, small, scale).size();
            (size.width, size.height)
        };
        assert_eq!((size(false, 1.0), size(true, 1.0)), ((280, 47), (64, 11)), "in its own shape");
        assert_eq!(picture(&dir, marks::GENERIC.path, true, 1.0).size().width, 0, "a path has no picture");
        for bad in ["own:../../modules", "own:", "own:0123", "0123456789abcdef"] {
            assert_eq!((png(&dir, bad), file(&dir, bad)), (None, None), "{bad}");
        }
        forget(&dir, &logo.id);
        assert_eq!((png(&dir, &logo.id), std::fs::read_dir(dir.join(FOLDER)).unwrap().count()), (None, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
