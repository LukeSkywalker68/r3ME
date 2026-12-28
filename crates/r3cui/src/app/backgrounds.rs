//! The user's own pictures behind r3cui's pages, uploaded in the web configurator. `modules.json` says which there are and
//! which pages they are behind (`Modules::backgrounds`); the pictures are here, a file each in the data folder, cut to the
//! remote's screen.

use crate::app::kept::{self, Folder};
use crate::BackgroundOf;
use host::{Background, Modules};
use image::{imageops::FilterType, DynamicImage, RgbImage};
use std::path::Path;

pub(crate) const FOLDER: Folder = Folder { name: "backgrounds", ending: "jpg" };
/// So many can be kept.
pub(crate) const MOST: usize = 24;
/// What one is called whose file has no name to go by.
pub(crate) const UNNAMED: &str = "Picture";
/// Of the JPG files, of 100.
const QUALITY: u8 = 90;
/// How wide one is in the choice between several, for a screen of more pixels too.
const SMALL_WIDTH: u32 = 180;
/// Darker than this it might as well not be there.
const DARKEST: f32 = 0.94;

/// The pages that can have one, in the order they are offered in.
pub(crate) const PAGES: [BackgroundOf; 6] = [BackgroundOf::Home, BackgroundOf::Playing, BackgroundOf::Apps, BackgroundOf::Library, BackgroundOf::Inputs, BackgroundOf::Menus];

/// What `modules.json` and the web configurator call a page.
pub(crate) fn page_id(of: BackgroundOf) -> &'static str {
    match of {
        BackgroundOf::Home => "home",
        BackgroundOf::Playing => "playing",
        BackgroundOf::Apps => "apps",
        BackgroundOf::Library => "library",
        BackgroundOf::Inputs => "inputs",
        BackgroundOf::Menus => "menus",
    }
}

pub(crate) fn is_page(id: &str) -> bool {
    PAGES.into_iter().any(|p| page_id(p) == id)
}

/// How dark a picture is made for what is over it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub(crate) struct Shading {
    /// The light parts of the picture are to be no lighter than this, of 1. The more there is to read, the darker.
    light: f32,
    /// It takes at least so much of the picture's light, of 1.
    least: f32,
}

pub(crate) fn shading(of: BackgroundOf) -> Shading {
    let (light, least) = match of {
        BackgroundOf::Home => (0.55, 0.1),
        BackgroundOf::Playing => (0.32, 0.3),
        BackgroundOf::Apps => (0.43, 0.15),
        BackgroundOf::Library => (0.32, 0.3),
        BackgroundOf::Inputs => (0.43, 0.2),
        BackgroundOf::Menus => (0.21, 0.5),
    };
    Shading { light, least }
}

impl Shading {
    /// How much of its light is taken from a picture whose light parts are this `light`, of 1, and that the user wants
    /// `darker` by so many percent, or lighter. The web configurator's preview goes by the same.
    pub(crate) fn of(self, light: f32, darker: i8) -> f32 {
        let by_itself = (1.0 - self.light / light.max(0.01)).max(self.least);
        let more = f32::from(darker) / 100.0;
        let wanted = if more > 0.0 { by_itself + (1.0 - by_itself) * more } else { by_itself * (1.0 + more) };
        wanted.clamp(0.0, DARKEST)
    }
}

/// An uploaded picture, made ready to be kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) id: String,
    jpg: Vec<u8>,
}

/// Reads an uploaded picture and cuts it to the screen, if it is not yet. Takes a moment.
pub(crate) fn read(bytes: &[u8]) -> Result<Picture, String> {
    let (w, h) = crate::remote::model::get().screen();
    let whole = on_black(kept::decode(bytes)?);
    let cut = if (whole.width(), whole.height()) == (w, h) { whole } else { DynamicImage::from(whole).resize_to_fill(w, h, FilterType::Triangle).to_rgb8() };
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, QUALITY).encode_image(&cut).map_err(|e| e.to_string())?;
    Ok(Picture { id: kept::id_of(&jpg), jpg })
}

pub(crate) fn keep(dir: &Path, picture: &Picture) -> std::io::Result<()> {
    FOLDER.keep(dir, &picture.id, &picture.jpg)
}

/// Pictures that are there but not listed are listed again, behind no page: an earlier version of r3cui knows of none, and
/// leaves them out of the setup when it saves that.
pub(crate) fn find(dir: &Path, modules: &mut Modules) {
    let Ok(files) = std::fs::read_dir(dir.join(FOLDER.name)) else { return };
    let mut ids: Vec<String> = files.flatten().filter_map(|f| f.file_name().to_str()?.strip_suffix(".jpg").map(str::to_string)).collect();
    ids.retain(|id| FOLDER.file(dir, id).is_some() && modules.backgrounds.iter().all(|b| b.id != *id));
    ids.sort();
    ids.truncate(MOST.saturating_sub(modules.backgrounds.len()));
    modules.backgrounds.extend(ids.into_iter().map(|id| Background { id, name: UNNAMED.into(), ..Default::default() }));
}

/// What can be seen through is the screen's black.
fn on_black(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let img = img.to_rgba8();
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        image::Rgb([r, g, b].map(|c| ((u16::from(c) * u16::from(a) + 127) / 255) as u8))
    })
}

pub(crate) type Pixels = slint::SharedPixelBuffer<slint::Rgb8Pixel>;

fn pixels(img: &RgbImage) -> Pixels {
    Pixels::clone_from_slice(img.as_raw(), img.width(), img.height())
}

/// A kept picture as the window shows it.
pub(crate) struct Ready {
    pub(crate) whole: Pixels,
    pub(crate) small: Pixels,
    /// How light its light parts are, of 1.
    pub(crate) light: f32,
}

/// Takes a moment. None for one whose file is gone.
pub(crate) fn load(dir: &Path, id: &str) -> Option<Ready> {
    let img = image::load_from_memory(&FOLDER.read(dir, id)?).map_err(|e| tracing::warn!("background {id}: {e}")).ok()?;
    let small = img.resize(SMALL_WIDTH, u32::MAX, FilterType::Triangle).to_rgb8();
    Some(Ready { light: light_parts(&small), small: pixels(&small), whole: pixels(&img.to_rgb8()) })
}

/// How light the light parts of a picture are, of 1: nine spots of ten are darker. A few lights in the dark count for
/// nothing, and a bright sky does.
fn light_parts(img: &RgbImage) -> f32 {
    let spots = image::imageops::resize(img, 24, 40, FilterType::Triangle);
    let mut all: Vec<f32> = spots.pixels().map(|p| (0.3 * f32::from(p.0[0]) + 0.59 * f32::from(p.0[1]) + 0.11 * f32::from(p.0[2])) / 255.0).collect();
    all.sort_by(f32::total_cmp);
    all[all.len() * 9 / 10]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, Rgba, RgbaImage};
    use std::io::Cursor;

    fn png(img: impl Into<DynamicImage>) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        img.into().write_to(&mut png, image::ImageFormat::Png).unwrap();
        png.into_inner()
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12)
    }

    #[test]
    fn an_uploaded_picture_fills_the_screen_and_is_kept_shown_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("r3cui-backgrounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Wide, with a red middle as wide as the screen would be.
        let wide = RgbImage::from_fn(1600, 800, |x, _| if (560..1040).contains(&x) { Rgb([200, 0, 0]) } else { Rgb([0, 0, 200]) });
        let picture = read(&png(wide.clone())).unwrap();
        assert!(load(&dir, &picture.id).is_none());
        keep(&dir, &picture).unwrap();
        let shown = load(&dir, &picture.id).unwrap();
        assert_eq!((shown.whole.width(), shown.whole.height()), (480, 800));
        assert_eq!((shown.small.width(), shown.small.height()), (180, 300));
        assert!(shown.whole.as_slice().iter().all(|p| near([p.r, p.g, p.b], [200, 0, 0])), "its middle, over all the screen");
        assert_eq!(read(&png(wide)).unwrap(), picture, "the same picture again");
        FOLDER.forget(&dir, &picture.id);
        assert!(load(&dir, &picture.id).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_picture_the_setup_has_lost_is_listed_again() {
        let dir = std::env::temp_dir().join(format!("r3cui-backgrounds-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = Modules::default();
        find(&dir, &mut m);
        assert!(m.backgrounds.is_empty(), "there is no folder yet");
        let ids = ["00000000000000aa", "00000000000000bb"];
        ids.iter().for_each(|id| FOLDER.keep(&dir, id, b"x").unwrap());
        std::fs::write(dir.join(FOLDER.name).join("00000000000000cc.tmp"), "half").unwrap();
        std::fs::write(dir.join(FOLDER.name).join("notes.jpg"), "x").unwrap();
        m.add_background(Background { id: ids[0].into(), name: "beach".into(), pages: vec!["home".into()], darker: 5 });
        let listed = m.backgrounds[0].clone();
        find(&dir, &mut m);
        assert_eq!(m.backgrounds, [listed, Background { id: ids[1].into(), name: "Picture".into(), ..Default::default() }]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_can_be_seen_through_is_black() {
        let glass = RgbaImage::from_fn(480, 800, |_, y| if y < 400 { Rgba([255, 255, 255, 0]) } else { Rgba([255, 255, 255, 255]) });
        let kept = image::load_from_memory(&read(&png(glass)).unwrap().jpg).unwrap().to_rgb8();
        assert!(near(kept.get_pixel(100, 100).0, [0; 3]) && near(kept.get_pixel(100, 700).0, [255; 3]));
    }

    #[test]
    fn a_light_picture_is_made_darker_than_a_dark_one_and_the_more_so_the_more_there_is_to_read() {
        let light = |part: u32| light_parts(&RgbImage::from_fn(180, 300, |_, y| if y < part { Rgb([240; 3]) } else { Rgb([40; 3]) }));
        assert!(light(100) > 0.9 && light(10) < 0.4, "a sky, and a strip of light");
        let shade = |of: BackgroundOf, light: f32| shading(of).of(light, 0);
        for of in PAGES {
            let Shading { light, least } = shading(of);
            assert!((1.0 - shade(of, 0.95)) * 0.95 <= light + 0.001, "{of:?}: it can be read over a bright sky");
            assert_eq!(shade(of, 0.1), least, "{of:?}");
        }
        assert!(shade(BackgroundOf::Menus, 0.8) > shade(BackgroundOf::Apps, 0.8) && shade(BackgroundOf::Apps, 0.8) > shade(BackgroundOf::Home, 0.8));
        let wanted = |darker: i8| shading(BackgroundOf::Apps).of(0.8, darker);
        assert!(wanted(30) > wanted(0) && wanted(0) > wanted(-30) && wanted(-100) == 0.0 && wanted(100) == DARKEST);
    }

    #[test]
    fn every_page_has_a_name_of_its_own() {
        let ids: std::collections::BTreeSet<&str> = PAGES.into_iter().map(page_id).collect();
        assert!(ids.len() == PAGES.len() && ids.iter().all(|id| is_page(id)) && !is_page("off"));
    }
}
