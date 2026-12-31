//! The icons of the apps pinned for a TV box. Each is asked for once, of the box or of the app's store, whichever its
//! integration knows, and kept as a file in the data folder. So is the picture its maker drew for the Apple TV, for the larger
//! buttons: that has the same shape for every app.

use crate::app::session::data_dir;
use crate::art::{app_icon, fetch_image, may_come, tv_picture, Pixels};
use crate::view::{pages, ui};
use crate::AppWindow;
use host::{Does, Host, Pin, TileShows, TileSize};
use r3cui_sdk::api::{NoAnswer, Picture, TargetKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub(crate) const FOLDER: &str = "app-icons";
/// Where 0.13.0 kept them. Some had words written over them, so all are asked for anew.
const FORMER: &str = "apps";
/// One that nobody told of, as while the box was off, is asked for again after so long.
const AGAIN: Duration = Duration::from_secs(300);

/// So many pictures are asked for at a time: Apple answers only so many questions a minute.
static APPLE: Semaphore = Semaphore::const_new(2);

/// Which icons were asked for: by the app, and when it failed if it did.
#[derive(Clone, Default)]
pub(crate) struct Icons(Arc<Mutex<HashMap<String, Option<Instant>>>>);

/// Clears away what an earlier version kept.
pub(crate) fn tidy(dir: &Path) {
    let former = dir.join(FORMER);
    if former.is_dir() {
        if let Err(e) = std::fs::remove_dir_all(&former) {
            tracing::warn!("{}: {e}", former.display());
        }
    }
}

impl Icons {
    fn asked(&self) -> MutexGuard<'_, HashMap<String, Option<Instant>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sees to it that the icons of the apps pinned for the box `on` get on the screen. Within a tokio runtime.
    pub(crate) fn want(&self, weak: &slint::Weak<AppWindow>, host: &Host, on: &str) {
        host.modules().pins(on).iter().for_each(|Pin { target, name }| self.want_one(weak, host, on, target, name, true));
    }

    /// The same for the apps on the user's own pages beside `input`, whichever box each is for.
    pub(crate) fn want_on_pages(&self, weak: &slint::Weak<AppWindow>, host: &Host, input: &str) {
        for tile in host.modules().pages_beside(input).flat_map(|p| &p.tiles) {
            if let Does::Run { driver, target } = &tile.does {
                if TargetKind::App.name_in(target).is_some() {
                    let is_pictured = tile.size != TileSize::Small && tile.shows == TileShows::Logo && tile.mark.is_none() && tile.colour.is_none();
                    self.want_one(weak, host, driver, target, &tile.name, is_pictured);
                }
            }
        }
    }

    fn want_one(&self, weak: &slint::Weak<AppWindow>, host: &Host, on: &str, target: &str, name: &str, is_pictured: bool) {
        if self.is_new(target) {
            self.fetch(weak, target.to_string(), host.app_icon(on, target), app_icon);
        }
        if is_pictured && marks::pictured_by_icon(name) {
            if let Some(what) = picture_name(target, name).filter(|what| self.is_new(what)) {
                self.fetch(weak, what, host.app_icon(on, target), tv_picture);
            }
            return;
        }
        // Another box's own name for an app says nothing to Apple.
        let is_apples = || host.modules().drivers.get(on).is_some_and(|d| d.kind == appletv::driver::SPEC.id);
        if let Some(id) = apple_id(target, name).filter(|_| is_pictured && (marks::apple_tv(name).is_some() || is_apples())).map(str::to_string) {
            let what = tv_name(&id);
            if self.is_new(&what) {
                let asked = async move {
                    let _turn = APPLE.acquire().await;
                    tokio::task::spawn_blocking(move || lookup::apple_tv_picture(&id)).await.unwrap_or(Err(lookup::NoAnswer)).map_err(|_| NoAnswer)
                };
                self.fetch(weak, what, Some(Box::pin(asked)), tv_picture);
            }
        }
    }

    /// Whether this is to be asked for now. It counts as asked for from here on.
    fn is_new(&self, what: &str) -> bool {
        let mut asked = self.asked();
        let known = asked.get(what).is_some_and(|failed| failed.is_none_or(|at| at.elapsed() < AGAIN));
        if !known {
            asked.insert(what.to_string(), None);
        }
        !known
    }

    fn fetch(&self, weak: &slint::Weak<AppWindow>, what: String, from: Option<Picture>, make: Make) {
        let (asked, weak) = (self.clone(), weak.clone());
        tokio::spawn(async move {
            match get(&data_dir(), &what, from, make).await {
                Ok(Some(icon)) => ui(&weak, move |app| pages::icon_arrived(&app, &what, icon)),
                // There is none.
                Ok(None) => {}
                Err(NoAnswer) => drop(asked.asked().insert(what, Some(Instant::now()))),
            }
        });
    }

    /// The files are gone: whatever is wanted from here on is asked for anew.
    pub(crate) fn forget(&self) {
        self.asked().clear();
    }
}

/// The same for a button of the user's own, unless they gave it another name than the app has: that is not on the picture.
pub(crate) fn picture_on_tile(target: &str, name: &str) -> Option<String> {
    let id = apple_id(target, name)?;
    marks::apple_tv_name(id).is_none_or(|known| known.eq_ignore_ascii_case(name)).then(|| tv_name(id))
}

/// Makes of a picture what is kept.
type Make = fn(&image::DynamicImage) -> image::RgbaImage;

/// What an app is called on an Apple TV: by its name, or else as its box has it, which may be one, or have the same for it.
fn apple_id<'a>(target: &'a str, name: &str) -> Option<&'a str> {
    marks::apple_tv(name).or_else(|| TargetKind::App.name_in(target))
}

fn tv_name(id: &str) -> String {
    format!("tv.{id}")
}

/// What the picture of an app is kept as: "tv.com.netflix.Netflix".
pub(crate) fn picture_name(target: &str, name: &str) -> Option<String> {
    apple_id(target, name).map(tv_name)
}

/// The icon of an app: the one kept, or else the one to be had `from` somewhere, which is kept then.
async fn get(dir: &Path, target: &str, from: Option<Picture>, make: Make) -> Result<Option<Pixels>, NoAnswer> {
    let Some(path) = file(dir, target) else { return Ok(None) };
    let kept = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || std::fs::read(path).ok().and_then(|png| image::load_from_memory(&png).ok())).await.map_err(|_| NoAnswer)?
    };
    if let Some(icon) = kept {
        return Ok(Some(crate::art::pixels(icon.to_rgba8())));
    }
    let Some(address) = from.ok_or(NoAnswer)?.await? else { return Ok(None) };
    let fetched = tokio::task::spawn_blocking(move || {
        let icon = match fetch_image(&address) {
            Ok(img) => make(&img),
            Err(e) => {
                tracing::info!("an app's icon, {}: {e:#}", crate::art::shown(&address));
                return if may_come(&e) { Err(NoAnswer) } else { Ok(None) };
            }
        };
        if let Err(e) = keep(&path, &icon) {
            tracing::warn!("{}: {e}", path.display());
        }
        Ok(Some(crate::art::pixels(icon)))
    });
    fetched.await.map_err(|_| NoAnswer)?
}

fn keep(path: &Path, icon: &image::RgbaImage) -> std::io::Result<()> {
    let mut png = std::io::Cursor::new(Vec::new());
    icon.write_to(&mut png, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    // Whole or not at all: the remote may be switched off at any time.
    let half = path.with_extension("tmp");
    std::fs::write(&half, png.get_ref())?;
    std::fs::rename(half, path)
}

/// The one that is kept, as a PNG file: an app's icon by its target, or its picture by `picture_name`.
pub(crate) fn kept(dir: &Path, what: &str) -> Option<Vec<u8>> {
    std::fs::read(file(dir, what)?).ok()
}

/// Only what an app can be called leads to a file.
fn file(dir: &Path, target: &str) -> Option<PathBuf> {
    let is_name = !target.starts_with('.') && target.len() < 200 && target.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    is_name.then(|| dir.join(FOLDER).join(format!("{target}.png")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_icon_is_fetched_once_and_kept_as_a_file() {
        use base64::Engine;
        let dir = std::env::temp_dir().join(format!("r3cui-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(50, 30, image::Rgba([200, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let address = format!("data:image;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.get_ref()));
        assert_eq!(get(&dir, "app.com.example.films", None, app_icon).await.err(), Some(NoAnswer), "its box may come back");
        assert!(get(&dir, "app.com.example.films", Some(Box::pin(async { Ok(None) })), app_icon).await.unwrap().is_none(), "its store has none");
        let from: Picture = Box::pin(async move { Ok(Some(address)) });
        let icon = get(&dir, "app.com.example.films", Some(from), app_icon).await.unwrap().unwrap();
        assert_eq!(icon.width(), icon.height(), "wide as it was");
        let again = get(&dir, "app.com.example.films", Some(Box::pin(async { panic!("it is there") })), app_icon).await.unwrap().unwrap();
        assert_eq!(again.as_bytes(), icon.as_bytes());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icons_kept_by_an_earlier_version_are_asked_for_anew() {
        let dir = std::env::temp_dir().join(format!("r3cui-tidy-{}", std::process::id()));
        for folder in [FORMER, FOLDER] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("app.com.example.films.png"), "x").unwrap();
        }
        tidy(&dir);
        tidy(&dir);
        assert!(!dir.join(FORMER).exists() && dir.join(FOLDER).join("app.com.example.films.png").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_is_one_for_all_boxes_and_all_have_the_same_size() {
        let of = |target: &str, name: &str| picture_name(target, name);
        assert_eq!(of("app.com.netflix.ninja", "Netflix").as_deref(), Some("tv.com.netflix.Netflix"));
        assert_eq!(of("app.com.netflix.Netflix", "Netflix"), of("app.com.netflix.ninja", "netflix"), "on a Shield and on an Apple TV");
        assert_eq!((of("app.com.example.films", "Films").as_deref(), of("script.a", "Films")), (Some("tv.com.example.films"), None));
        assert!(file(Path::new("/data"), &of("app.com.netflix.ninja", "Netflix").unwrap()).is_some());
        let renamed = |name: &str| picture_on_tile("app.com.netflix.Netflix", name);
        assert_eq!((renamed("Netflix"), renamed("Kids")), (of("app.com.netflix.ninja", "Netflix"), None), "the name would be nowhere");
        assert_eq!((picture_on_tile("app.ar.tvplayer.tv", "TiviMate"), picture_on_tile("app.ar.tvplayer.tv", "Channels at home")), (of("app.ar.tvplayer.tv", "TiviMate"), None));
        for (w, h) in [(480, 288), (800, 480), (300, 300)] {
            let kept = tv_picture(&image::RgbaImage::new(w, h).into());
            assert_eq!((kept.width(), kept.height()), (240, 144));
        }
    }

    #[test]
    fn only_an_apps_name_leads_to_a_file() {
        let of = |target: &str| file(Path::new("/data"), target);
        assert_eq!(of("app.com.netflix.ninja"), Some("/data/app-icons/app.com.netflix.ninja.png".into()));
        for bad in ["../../etc/passwd", "app.a/b", ".app", "app.a b", ""] {
            assert!(of(bad).is_none() || bad.is_empty(), "{bad}");
        }
    }
}
