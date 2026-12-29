//! The big picture over a list of cards. It goes through the scenes of the highlighted one, a few seconds each, and starts
//! over as the highlight moves on. All of it on the UI thread.

use crate::art::{Cut, LibraryPicture};
use crate::view::library::{known_by, Pictures};
use crate::view::screen::Screen;
use crate::{AppWindow, Lib, LibMode, PageId, Pages, Sys};
use r3cui_sdk::api::{LibraryList, Scene};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::time::Duration;

/// How long a scene stays.
const STAYS: Duration = Duration::from_secs(5);
/// What stands there when a list has no wide picture to show.
const DARK: [u8; 3] = [16, 17, 19];

#[derive(Default)]
struct Show {
    timer: slint::Timer,
    /// Whose scenes these are: the list, and the entry in it.
    of: Option<(u64, usize)>,
    scenes: Vec<Scene>,
    at: usize,
    /// The picture of this scene is still on its way: the one before stays until it is here.
    awaited: bool,
    pictures: Pictures,
}

thread_local!(static SHOW: RefCell<Show> = RefCell::default());

/// The highlight is on entry `at` of `list`, or the list was read again.
pub(super) fn highlight(app: &AppWindow, list: &LibraryList, at: usize, pictures: &Pictures) {
    SHOW.with_borrow_mut(|show| {
        let scenes = list.items.get(at).map(|e| e.scenes.clone()).unwrap_or_default();
        let same = show.of == Some((list.id, at)) && show.scenes.iter().map(|s| known_by(&s.picture)).eq(scenes.iter().map(|s| known_by(&s.picture)));
        (show.scenes, show.pictures) = (scenes, pictures.clone());
        if same {
            // At most a line says something else.
            return show.tell(app);
        }
        show.of = Some((list.id, at));
        show.go(app, 0);
        let weak = app.as_weak();
        show.timer.start(slint::TimerMode::Repeated, STAYS, move || {
            if let Some(app) = weak.upgrade() {
                next(&app);
            }
        });
    });
}

/// The picture of scene `n` of entry `of` is here, or not to be had.
pub(super) fn arrived(app: &AppWindow, of: usize, n: usize, picture: Option<LibraryPicture>) {
    SHOW.with_borrow_mut(|show| {
        if show.awaited && show.at == n && show.of.is_some_and(|(_, at)| at == of) {
            show.awaited = false;
            put_up(app, picture);
        }
    });
}

/// No cards are on screen.
pub(super) fn off(app: &AppWindow) {
    SHOW.with_borrow_mut(|show| {
        if show.of.take().is_none() {
            return;
        }
        show.timer.stop();
        show.scenes.clear();
        show.awaited = false;
        let g = app.global::<Lib>();
        g.set_scene_under(slint::Image::default());
        g.set_scene_over(slint::Image::default());
        g.set_scene_over_shown(false);
    });
}

/// On to the next scene whose picture is here, while somebody can see it.
fn next(app: &AppWindow) {
    let (lib, pages) = (app.global::<Lib>(), app.global::<Pages>());
    let aside = lib.get_beside() && pages.get_page() != pages.get_of_library();
    if aside || !app.on_page(PageId::Home) || !app.global::<Sys>().get_lit() || lib.get_mode() != LibMode::Wall {
        return;
    }
    SHOW.with_borrow_mut(|show| {
        let all = show.scenes.len();
        let next = (1..all).map(|by| (show.at + by) % all).find(|n| show.pictures.kept(Cut::Scene, &show.scenes[*n].picture).is_some());
        if let Some(n) = next {
            show.go(app, n);
        }
    });
}

impl Show {
    fn go(&mut self, app: &AppWindow, n: usize) {
        self.at = n;
        self.tell(app);
        // One that leads nowhere is not waited for.
        let (picture, awaited) = self.scenes.get(n).map_or((None, false), |s| self.pictures.here(Cut::Scene, [&s.picture, ""]));
        self.awaited = awaited;
        if !awaited {
            put_up(app, picture);
        }
    }

    /// The line about the scene, and which of how many it is.
    fn tell(&self, app: &AppWindow) {
        let g = app.global::<Lib>();
        g.set_scene_line(self.scenes.get(self.at).map(|s| s.line.as_str()).unwrap_or_default().into());
        g.set_scene(self.at as i32);
        g.set_scenes(self.scenes.len() as i32);
    }
}

/// Fades to a picture. There are two layers, and the lower one is always there whole: the new picture comes in on the upper
/// one, or on the lower one as the upper one goes.
fn put_up(app: &AppWindow, picture: Option<LibraryPicture>) {
    let picture = picture.unwrap_or_else(|| LibraryPicture::clone_from_slice(&DARK, 1, 1));
    let picture = slint::Image::from_rgb8(picture);
    let g = app.global::<Lib>();
    let over = !g.get_scene_over_shown();
    if over {
        g.set_scene_over(picture);
    } else {
        g.set_scene_under(picture);
    }
    g.set_scene_over_shown(over);
    #[cfg(feature = "device")]
    crate::hardware::frames::kick();
}
