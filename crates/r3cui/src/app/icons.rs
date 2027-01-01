//! The icons of the apps pinned for a TV box. Each is asked for once, of Apple's store where the app is known to be there, or
//! else of its box or its own store, whichever its integration knows, and kept as a file in the data folder. So is the logo for
//! the larger buttons, which is cut out of the picture the app has for the Apple TV.

use crate::app::session::data_dir;
use crate::art::{app_icon, app_logo, fetch_image, may_come, Pixels};
use crate::view::{pages, ui};
use crate::AppWindow;
use host::{Does, Host, Pin};
use r3cui_sdk::api::{NoAnswer, Picture, TargetKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub(crate) const FOLDER: &str = "store-icons";
/// Where earlier versions kept them, from stores that take icons of any shape: all are asked for anew.
const FORMER: [&str; 2] = ["apps", "app-icons"];
/// One that nobody told of, as while the box was off, is asked for again after so long.
const AGAIN: Duration = Duration::from_secs(300);

/// So many icons are asked for at a time: Apple answers only so many questions a minute.
static APPLE: Semaphore = Semaphore::const_new(2);

/// Which icons were asked for: by the app, and when it failed if it did.
#[derive(Clone, Default)]
pub(crate) struct Icons(Arc<Mutex<HashMap<String, Option<Instant>>>>);

/// Clears away what an earlier version kept.
pub(crate) fn tidy(dir: &Path) {
    for former in FORMER.map(|name| dir.join(name)).iter().filter(|former| former.is_dir()) {
        if let Err(e) = std::fs::remove_dir_all(former) {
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
        // Another box's own name for an app says nothing to Apple.
        let is_apples = host.modules().drivers.get(on).is_some_and(|d| d.kind == appletv::driver::SPEC.id);
        let or_own = |known: Option<&str>| known.or_else(|| TargetKind::App.name_in(target).filter(|_| is_apples)).map(str::to_string);
        if self.is_new(target) {
            self.fetch(weak, target.to_string(), first(or_own(marks::app_store(name)), lookup::app_store_icon, host.app_icon(on, target)), |img| Some(app_icon(img)));
        }
        if let Some(what) = logo_name(target, name).filter(|what| marks::wordmark(name).is_none() && self.is_new(what)) {
            self.fetch(weak, what, first(or_own(marks::on_apple_tv(name)), lookup::apple_tv_picture, host.app_icon(on, target)), app_logo);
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

    fn fetch(&self, weak: &slint::Weak<AppWindow>, what: String, from: Picture, make: Make) {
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

/// Makes of a picture what is kept, if that can be done.
type Make = fn(&image::DynamicImage) -> Option<image::RgbaImage>;

/// What the logo of an app is kept as: "logo.com.netflix.Netflix".
pub(crate) fn logo_name(target: &str, name: &str) -> Option<String> {
    marks::on_apple_tv(name).or_else(|| TargetKind::App.name_in(target)).map(|id| format!("logo.{id}"))
}

/// The picture Apple's store has, asked for by `ask`, as all in there are of one shape; or else the one the app's box or its own
/// store has.
fn first(at_apple: Option<String>, ask: fn(&str) -> lookup::Found, own: Option<Picture>) -> Picture {
    Box::pin(async move {
        if let Some(id) = at_apple {
            let _turn = APPLE.acquire().await;
            let found = tokio::task::spawn_blocking(move || ask(&id)).await.unwrap_or(Err(lookup::NoAnswer)).map_err(|_| NoAnswer)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        own.ok_or(NoAnswer)?.await
    })
}

/// The icon or the logo of an app: the one kept, or else what is made of the one to be had `from` somewhere, which is kept then.
async fn get(dir: &Path, target: &str, from: Picture, make: Make) -> Result<Option<Pixels>, NoAnswer> {
    let Some(path) = file(dir, target) else { return Ok(None) };
    let kept = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || std::fs::read(path).ok().and_then(|png| image::load_from_memory(&png).ok())).await.map_err(|_| NoAnswer)?
    };
    if let Some(icon) = kept {
        return Ok(Some(crate::art::pixels(icon.to_rgba8())));
    }
    let Some(address) = from.await? else { return Ok(None) };
    let fetched = tokio::task::spawn_blocking(move || {
        let icon = match fetch_image(&address).map(|img| make(&img)) {
            Ok(Some(icon)) => icon,
            Ok(None) => return Ok(None),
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

/// The one that is kept, as a PNG file: an icon by the app's target, or a logo by `logo_name`.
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
        let icon: Make = |img| Some(app_icon(img));
        assert_eq!(get(&dir, "app.com.example.films", Box::pin(async { Err(NoAnswer) }), icon).await.err(), Some(NoAnswer), "its box may come back");
        assert!(get(&dir, "app.com.example.films", Box::pin(async { Ok(None) }), icon).await.unwrap().is_none(), "its store has none");
        let from = || -> Picture { let address = address.clone(); Box::pin(async move { Ok(Some(address)) }) };
        assert!(get(&dir, "logo.com.example.films", from(), app_logo).await.unwrap().is_none(), "there is none on it");
        let picture = get(&dir, "app.com.example.films", from(), icon).await.unwrap().unwrap();
        assert_eq!(picture.width(), picture.height(), "wide as it was");
        let again = get(&dir, "app.com.example.films", Box::pin(async { panic!("it is there") }), icon).await.unwrap().unwrap();
        assert_eq!(again.as_bytes(), picture.as_bytes());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icons_kept_by_an_earlier_version_are_asked_for_anew() {
        let dir = std::env::temp_dir().join(format!("r3cui-tidy-{}", std::process::id()));
        for folder in FORMER.into_iter().chain([FOLDER]) {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("app.com.example.films.png"), "x").unwrap();
        }
        tidy(&dir);
        tidy(&dir);
        assert!(FORMER.iter().all(|name| !dir.join(name).exists()) && dir.join(FOLDER).join("app.com.example.films.png").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn an_app_that_apple_does_not_know_has_the_icon_of_its_own_store() {
        let own = |address: &str| -> Option<Picture> { let found = Some(address.to_string()); Some(Box::pin(async move { Ok(found) })) };
        let unknown: fn(&str) -> lookup::Found = |_| Ok(None);
        for id in [None, Some("com.example.films".to_string())] {
            assert_eq!(first(id, unknown, own("http://x/play.png")).await, Ok(Some("http://x/play.png".into())));
        }
        assert_eq!(first(Some("com.example.films".into()), |_| Err(lookup::NoAnswer), own("x")).await, Err(NoAnswer), "Apple may know it another time");
        assert_eq!(first(None, unknown, None).await, Err(NoAnswer));
        assert_eq!(logo_name("app.com.netflix.ninja", "Netflix"), logo_name("app.com.netflix.Netflix", "netflix"), "one for all boxes");
        assert_eq!((logo_name("app.com.example.films", "Films").as_deref(), logo_name("script.a", "Films")), (Some("logo.com.example.films"), None));
    }

    #[test]
    fn only_an_apps_name_leads_to_a_file() {
        let of = |target: &str| file(Path::new("/data"), target);
        assert_eq!(of("app.com.netflix.ninja"), Some("/data/store-icons/app.com.netflix.ninja.png".into()));
        for bad in ["../../etc/passwd", "app.a/b", ".app", "app.a b", ""] {
            assert!(of(bad).is_none() || bad.is_empty(), "{bad}");
        }
    }
}
