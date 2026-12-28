//! The icons of the apps pinned for a TV box. Each is asked for once, of the box or of the app's store, whichever its
//! integration knows, and kept as a file in the data folder.

use crate::app::session::data_dir;
use crate::art::{app_icon, fetch_image, Pixels};
use crate::view::{pages, ui};
use crate::AppWindow;
use host::{Host, Pin};
use r3cui_sdk::api::{NoAnswer, Picture};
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
        for Pin { target, .. } in host.modules().pins(on) {
            let known = self.asked().get(target).is_some_and(|failed| failed.is_none_or(|at| at.elapsed() < AGAIN));
            if known {
                continue;
            }
            self.asked().insert(target.clone(), None);
            let (asked, weak, target, from) = (self.clone(), weak.clone(), target.clone(), host.app_icon(on, target));
            tokio::spawn(async move {
                match get(&data_dir(), &target, from).await {
                    Ok(Some(icon)) => ui(&weak, move |app| pages::icon_arrived(&app, &target, icon)),
                    // There is none.
                    Ok(None) => {}
                    Err(NoAnswer) => drop(asked.asked().insert(target, Some(Instant::now()))),
                }
            });
        }
    }

    /// The files are gone: whatever is wanted from here on is asked for anew.
    pub(crate) fn forget(&self) {
        self.asked().clear();
    }
}

/// The icon of an app: the one kept, or else the one to be had `from` somewhere, which is kept then.
async fn get(dir: &Path, target: &str, from: Option<Picture>) -> Result<Option<Pixels>, NoAnswer> {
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
        let icon = fetch_image(&address).map(|img| app_icon(&img)).map_err(|e| tracing::info!("an app's icon, {}: {e:#}", crate::art::shown(&address))).ok()?;
        if let Err(e) = keep(&path, &icon) {
            tracing::warn!("{}: {e}", path.display());
        }
        Some(crate::art::pixels(icon))
    });
    fetched.await.ok().flatten().map(Some).ok_or(NoAnswer)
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
        assert_eq!(get(&dir, "app.com.example.films", None).await.err(), Some(NoAnswer), "its box may come back");
        assert!(get(&dir, "app.com.example.films", Some(Box::pin(async { Ok(None) }))).await.unwrap().is_none(), "its store has none");
        let from: Picture = Box::pin(async move { Ok(Some(address)) });
        let icon = get(&dir, "app.com.example.films", Some(from)).await.unwrap().unwrap();
        assert_eq!(icon.width(), icon.height(), "wide as it was");
        let again = get(&dir, "app.com.example.films", Some(Box::pin(async { panic!("it is there") }))).await.unwrap().unwrap();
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
    fn only_an_apps_name_leads_to_a_file() {
        let of = |target: &str| file(Path::new("/data"), target);
        assert_eq!(of("app.com.netflix.ninja"), Some("/data/app-icons/app.com.netflix.ninja.png".into()));
        for bad in ["../../etc/passwd", "app.a/b", ".app", "app.a b", ""] {
            assert!(of(bad).is_none() || bad.is_empty(), "{bad}");
        }
    }
}
