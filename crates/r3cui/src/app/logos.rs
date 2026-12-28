//! The logos the user uploads in the web configurator, for inputs and so for activities. `modules.json` says which there
//! are (`Modules::logos`); their pictures are here, a file each in the data folder, and `Art.own` in the window asks for
//! them.

use crate::app::kept::{self, Folder};
use image::{imageops, RgbaImage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

pub(crate) const FOLDER: Folder = Folder { name: "logos", ending: "png" };
/// The most room one gets on the screen, on the home screen, and twice that, which is how it is kept.
const LARGE: (u32, u32) = (280, 140);
const KEPT: (u32, u32) = (2 * LARGE.0, 2 * LARGE.1);
/// In lists, pickers and the top bar.
const SMALL: (u32, u32) = (64, 64);
/// So many can be kept.
pub(crate) const MOST: usize = 60;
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
    let whole = kept::decode(bytes)?.to_rgba8();
    let logo = trimmed(&whole).ok_or("There is nothing to see on this picture.")?;
    let mut png = Vec::new();
    straight(fitted(premultiplied(logo), KEPT)).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(Picture { id: format!("{}{}", marks::OWN, kept::id_of(&png)), png })
}

/// What a logo's file is called, from its id. Nothing for what is no uploaded logo.
fn kept_as(id: &str) -> &str {
    id.strip_prefix(marks::OWN).unwrap_or_default()
}

pub(crate) fn keep(dir: &Path, picture: &Picture) -> std::io::Result<()> {
    FOLDER.keep(dir, kept_as(&picture.id), &picture.png)
}

pub(crate) fn forget(dir: &Path, id: &str) {
    FOLDER.forget(dir, kept_as(id));
}

/// The file of a logo's picture, for the web configurator to show.
pub(crate) fn png(dir: &Path, id: &str) -> Option<Vec<u8>> {
    FOLDER.read(dir, kept_as(id))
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

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::path::PathBuf;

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
            assert_eq!(png(&dir, bad), None, "{bad}");
        }
        forget(&dir, &logo.id);
        assert_eq!((png(&dir, &logo.id), std::fs::read_dir(dir.join(FOLDER.name)).unwrap().count()), (None, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
