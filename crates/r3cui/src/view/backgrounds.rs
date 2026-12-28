//! Puts the user's own pictures behind the pages, and into the choice between them.

use crate::app::backgrounds::{load, page_id, shading, Pixels, PAGES};
use crate::view::ui;
use crate::{AppWindow, Behind, OwnPicture};
use host::Background;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Which are on the screen.
#[derive(Default)]
pub(crate) struct Backgrounds {
    shown: Option<Vec<Background>>,
    /// Counts the times they changed: what was begun for an earlier one is not to end up over a later.
    changes: Arc<AtomicU64>,
}

/// One as it was read from its file. Those behind no page come small only.
struct Read {
    of: Background,
    whole: Option<Pixels>,
    small: Pixels,
    light: f32,
}

impl Backgrounds {
    /// Shows these, if they are others than before. Within a tokio runtime.
    pub(crate) fn show(&mut self, weak: &slint::Weak<AppWindow>, dir: PathBuf, all: &[Background]) {
        if self.shown.as_deref() == Some(all) {
            return;
        }
        self.shown = Some(all.to_vec());
        let (changes, own) = (self.changes.clone(), self.changes.fetch_add(1, Ordering::Relaxed) + 1);
        let (weak, all) = (weak.clone(), all.to_vec());
        tokio::task::spawn_blocking(move || {
            let read: Vec<Read> = all
                .into_iter()
                .filter_map(|of| {
                    let ready = load(&dir, &of.id)?;
                    Some(Read { whole: (!of.pages.is_empty()).then_some(ready.whole), small: ready.small, light: ready.light, of })
                })
                .collect();
            ui(&weak, move |app| {
                if changes.load(Ordering::Relaxed) == own {
                    put(&app, read);
                }
            });
        });
    }

    /// The files may be gone, or others.
    pub(crate) fn forget(&mut self) {
        self.shown = None;
    }
}

fn put(app: &AppWindow, read: Vec<Read>) {
    let whole: Vec<slint::Image> = read.iter().map(|r| r.whole.clone().map(slint::Image::from_rgb8).unwrap_or_default()).collect();
    let at = PAGES.map(|page| read.iter().position(|r| r.of.pages.iter().any(|p| p == page_id(page))));
    let behind = PAGES.into_iter().zip(at).map(|(page, at)| at.map(|i| Behind { picture: whole[i].clone(), shade: shading(page).of(read[i].light, read[i].of.darker) }).unwrap_or_default());
    let g = app.global::<crate::Backgrounds>();
    g.set_behind(ModelRc::new(VecModel::from_iter(behind)));
    g.set_chosen(ModelRc::new(VecModel::from_iter(at.map(|i| i.map_or(-1, |i| i as i32)))));
    g.set_pictures(ModelRc::new(VecModel::from_iter(read.into_iter().map(|r| OwnPicture { id: r.of.id.into(), name: r.of.name.into(), picture: slint::Image::from_rgb8(r.small) }))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::library::tests::{a_window, finger};
    use crate::view::screen::Screen;
    use crate::{BackgroundOf, Configurator, Menu, MenuItem, Nav, PageId, Theme};
    use slint::platform::{Key, WindowEvent};
    use slint::Model;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn small(light: u8) -> Pixels {
        Pixels::clone_from_slice(&[light; 180 * 300 * 3], 180, 300)
    }

    /// Pictures by their names, each with the pages it is behind.
    fn read(all: &[(&str, &[BackgroundOf])]) -> Vec<Read> {
        let one = |(name, pages): &(&str, &[BackgroundOf])| Read {
            of: Background { id: format!("id-{name}"), name: name.to_string(), pages: pages.iter().map(|p| page_id(*p).to_string()).collect(), darker: 0 },
            whole: (!pages.is_empty()).then(|| small(200)),
            small: small(200),
            light: 0.8,
        };
        all.iter().map(one).collect()
    }

    /// Notes what is picked: for which page, by its place, and the picture's id.
    fn picked(app: &AppWindow) -> Rc<RefCell<Vec<(i32, String)>>> {
        let all: Rc<RefCell<Vec<(i32, String)>>> = Rc::default();
        app.global::<crate::Backgrounds>().on_choose({
            let all = all.clone();
            move |page, id| all.borrow_mut().push((page, id.into()))
        });
        all
    }

    fn press(app: &AppWindow, key: Key) -> (PageId, i32) {
        let text: slint::SharedString = key.into();
        app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        app.window().dispatch_event(WindowEvent::KeyReleased { text });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        (app.global::<Nav>().get_page(), app.global::<Nav>().get_focus())
    }

    #[test]
    fn a_picture_goes_behind_the_pages_it_is_for() {
        let app = a_window();
        let g = app.global::<crate::Backgrounds>();
        assert!(!g.invoke_has(BackgroundOf::Home), "none at first");
        assert!(app.get_lava_on());
        put(&app, read(&[("beach", &[BackgroundOf::Home, BackgroundOf::Menus]), ("dusk", &[]), ("night", &[BackgroundOf::Apps])]));
        let has: Vec<bool> = PAGES.into_iter().map(|p| g.invoke_has(p)).collect();
        assert_eq!(has, [true, false, true, false, false, true]);
        assert!(!app.get_lava_on(), "nothing moves under a picture");
        assert_eq!(g.get_chosen().iter().collect::<Vec<_>>(), [0, -1, 2, -1, -1, 0]);
        assert_eq!(g.get_pictures().iter().map(|p| p.name.to_string()).collect::<Vec<_>>(), ["beach", "dusk", "night"]);
        let shade = |of| g.invoke_of(of).shade;
        assert!(shade(BackgroundOf::Menus) > shade(BackgroundOf::Home) && shade(BackgroundOf::Home) > 0.0);
        put(&app, Vec::new());
        assert!(!g.invoke_has(BackgroundOf::Home) && app.get_lava_on());
    }

    #[test]
    fn the_greys_are_lighter_over_a_picture_and_only_there() {
        let app = a_window();
        let theme = app.global::<Theme>();
        let grey = || {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
            (theme.get_on_picture(), theme.get_t2().red())
        };
        let on_black = grey().1;
        put(&app, read(&[("beach", &[BackgroundOf::Home, BackgroundOf::Inputs])]));
        for (page, over) in [(PageId::Home, true), (PageId::Menu, false), (PageId::Inputs, true), (PageId::System, false), (PageId::Home, true)] {
            app.go_to(page, 0);
            let (on_picture, now) = grey();
            assert_eq!((on_picture, now > on_black), (over, over), "{page:?}");
        }
        put(&app, Vec::new());
        assert_eq!(grey(), (false, on_black));
    }

    #[test]
    fn the_keys_lead_from_the_menu_to_a_picture_for_a_page_and_back() {
        let app = a_window();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        let picked = picked(&app);
        put(&app, read(&[("beach", &[BackgroundOf::Home]), ("dusk", &[]), ("night", &[BackgroundOf::Library])]));
        app.go_to(PageId::Menu, app.global::<Menu>().invoke_row(MenuItem::Backgrounds));
        assert_eq!(press(&app, Key::Return), (PageId::Backgrounds, 0));
        // Three to a row, two rows, and one for all pages under them.
        assert_eq!([Key::RightArrow, Key::RightArrow, Key::RightArrow].map(|k| press(&app, k).1), [1, 2, 2]);
        assert_eq!([Key::DownArrow, Key::DownArrow, Key::DownArrow, Key::UpArrow, Key::UpArrow, Key::UpArrow].map(|k| press(&app, k).1), [5, 6, 6, 3, 0, 0]);
        // The first page has the first picture, after the tile for none.
        assert_eq!(press(&app, Key::Return), (PageId::Background, 1));
        assert_eq!(app.global::<crate::Backgrounds>().invoke_current(0), 1);
        // None, beach and dusk; night and the way to upload one.
        assert_eq!([Key::RightArrow, Key::RightArrow, Key::DownArrow, Key::RightArrow, Key::DownArrow, Key::UpArrow].map(|k| press(&app, k).1), [2, 2, 4, 4, 4, 1]);
        assert_eq!(press(&app, Key::RightArrow).1, 2);
        assert_eq!(press(&app, Key::Return), (PageId::Backgrounds, 0));
        assert_eq!(picked.take(), [(0, "id-dusk".to_string())]);
        // To the left of the first there is only the way back.
        assert_eq!(press(&app, Key::Return), (PageId::Background, 1));
        assert_eq!([press(&app, Key::LeftArrow), press(&app, Key::Return)], [(PageId::Background, 0), (PageId::Backgrounds, 0)]);
        assert_eq!(picked.take(), [(0, String::new())], "none");
        assert_eq!([press(&app, Key::LeftArrow), press(&app, Key::Escape)], [(PageId::Menu, app.global::<Menu>().invoke_row(MenuItem::Backgrounds)), (PageId::Home, 0)]);
        assert_eq!(picked.take(), []);
    }

    #[test]
    fn ok_that_is_held_opens_one_page_and_presses_nothing_there() {
        let app = a_window();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        let picked = picked(&app);
        put(&app, read(&[("beach", &PAGES)]));
        app.go_to(PageId::Backgrounds, 0);
        let text: slint::SharedString = Key::Return.into();
        app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        for _ in 0..5 {
            app.window().dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
        }
        app.window().dispatch_event(WindowEvent::KeyReleased { text });
        assert_eq!((app.global::<Nav>().get_page(), picked.take()), (PageId::Background, vec![]));
    }

    #[test]
    fn ok_that_is_held_on_the_power_button_does_not_restart_the_remote() {
        let app = a_window();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        let (power, asked) = (app.global::<crate::Power>(), Rc::new(std::cell::Cell::new(0)));
        app.global::<crate::Control>().on_power_action({
            let asked = asked.clone();
            move |_| asked.set(asked.get() + 1)
        });
        app.go_to(PageId::Menu, 0);
        press(&app, Key::UpArrow);
        let text: slint::SharedString = Key::Return.into();
        app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        for _ in 0..5 {
            app.window().dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
        }
        app.window().dispatch_event(WindowEvent::KeyReleased { text });
        assert_eq!((power.get_shown(), asked.get()), (true, 0));
        press(&app, Key::Return);
        assert_eq!(asked.get(), 1, "a press of its own does");
    }

    #[test]
    fn the_choice_stays_on_a_tile_that_is_there() {
        let app = a_window();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        let picked = picked(&app);
        let some = |n: usize| read(&["a", "b", "c", "d", "e"].map(|name| (name, &[] as &[BackgroundOf]))[..n]);
        put(&app, some(4));
        app.go_to(PageId::Background, 3);
        assert_eq!([Key::DownArrow, Key::RightArrow, Key::DownArrow].map(|k| press(&app, k).1), [3, 4, 4], "there is nothing under the last row");
        put(&app, some(5));
        app.go_to(PageId::Background, 6);
        put(&app, some(2));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        assert_eq!(app.global::<Nav>().get_focus(), 3, "the last of those left");
        app.global::<Nav>().invoke_activate(9);
        assert_eq!((app.global::<Nav>().get_page(), picked.take()), (PageId::Configurator, vec![]), "none that is gone means no picture");
    }

    #[test]
    fn a_touch_picks_one_for_all_pages_and_shows_where_to_upload_another() {
        let app = a_window();
        let (picked, g) = (picked(&app), app.global::<crate::Backgrounds>());
        let nav = app.global::<Nav>();
        put(&app, read(&[("beach", &PAGES)]));
        let tap = |x: f32, y: f32| {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
            finger(&app, (x, y), 60, (x, y));
            nav.get_page()
        };
        app.go_to(PageId::Backgrounds, 0);
        assert_eq!((tap(240.0, 744.0), g.get_picking(), g.invoke_current(g.get_for_all())), (PageId::Background, g.get_for_all(), 1));
        assert_eq!((tap(100.0, 280.0), picked.take()), (PageId::Backgrounds, vec![(g.get_for_all(), String::new())]));
        put(&app, read(&[("beach", &PAGES[1..])]));
        assert_eq!(g.invoke_current(g.get_for_all()), -1, "not all of them have it");
        // The library, the first of the second row.
        assert_eq!((tap(100.0, 560.0), g.get_picking()), (PageId::Background, 3));
        assert_eq!((tap(380.0, 280.0), picked.take()), (PageId::Configurator, vec![]), "after the last picture");
        assert_eq!(app.global::<Configurator>().get_opened_from(), PageId::Background);
        assert_eq!((press(&app, Key::Escape), press(&app, Key::Escape)), ((PageId::Background, 2), (PageId::Backgrounds, 3)));
    }
}
