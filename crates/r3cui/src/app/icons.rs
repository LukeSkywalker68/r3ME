//! The icons of the apps pinned for a TV box. Each is asked for once, of the box or of the app's store, whichever its
//! integration knows, and kept as a file in the data folder. So are the wide logos some have, for the wide buttons.

use crate::app::session::data_dir;
use crate::art::{app_icon, fetch_image, may_come, wide_logo, Pixels};
use crate::view::{pages, ui};
use crate::AppWindow;
use host::{Does, Host, Pin};
use r3cui_sdk::api::{NoAnswer, Picture, TargetKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub(crate) const FOLDER: &str = "app-icons";
/// Where 0.13.0 kept them. Some had words written over them, so all are asked for anew.
const FORMER: &str = "apps";
/// One that nobody told of, as while the box was off, is asked for again after so long.
const AGAIN: Duration = Duration::from_secs(300);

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
        host.modules().pins(on).iter().for_each(|Pin { target, name }| self.want_one(weak, host, on, target, name));
    }

    /// The same for the apps on the user's own pages beside `input`, whichever box each is for.
    pub(crate) fn want_on_pages(&self, weak: &slint::Weak<AppWindow>, host: &Host, input: &str) {
        for tile in host.modules().pages_beside(input).flat_map(|p| &p.tiles) {
            if let Does::Run { driver, target } = &tile.does {
                if TargetKind::App.name_in(target).is_some() {
                    self.want_one(weak, host, driver, target, &tile.name);
                }
            }
        }
    }

    fn want_one(&self, weak: &slint::Weak<AppWindow>, host: &Host, on: &str, target: &str, name: &str) {
        if self.is_new(target) {
            self.fetch(weak, target.to_string(), host.app_icon(on, target), app_icon);
        }
        if let Some(wide) = wide_name(name).filter(|wide| self.is_new(wide)) {
            let address = marks::wide(name).map(lookup::channels::at);
            self.fetch(weak, wide, Some(Box::pin(async move { Ok(address) })), wide_logo);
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

/// Makes of a picture what is kept.
type Make = fn(&image::DynamicImage) -> image::RgbaImage;

/// What the wide logo of the app of this name is kept as, if there is one: "wide.espn-us".
pub(crate) fn wide_name(app: &str) -> Option<String> {
    let place = marks::wide(app)?;
    Some(format!("wide.{}", place.rsplit('/').next()?.trim_end_matches(".png")))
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

/// The one that is kept, as a PNG file: an app's icon by its target, or its wide logo by `wide_name`.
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
    fn a_wide_logo_is_kept_as_wide_as_it_is_under_a_name_of_its_own() {
        assert_eq!((wide_name("espn").as_deref(), wide_name("Weatherbox")), (Some("wide.espn-us"), None));
        assert!(file(Path::new("/data"), &wide_name("ESPN").unwrap()).is_some());
        // A word with much around it that is empty.
        let mut img = image::RgbaImage::new(500, 300);
        (100..400).for_each(|x| (130..170).for_each(|y| img.put_pixel(x, y, image::Rgba([229, 9, 20, 255]))));
        let kept = wide_logo(&img.into());
        assert_eq!((kept.width(), kept.height()), (540, 72));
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
