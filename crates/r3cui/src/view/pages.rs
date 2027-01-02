//! The pages beside an input's own screen: whose library there is, and the apps pinned for its TV box.

use crate::app::icons::logo_name;
use crate::app::model::{self, Model};
use crate::art::Pixels;
use crate::{AppWindow, Owner, OwnPage, OwnTile, Pages, PinnedApp};
use host::{Page, TileShows};
use slint::{ComponentHandle, Model as _, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The input shown last.
    static INPUT: RefCell<String> = RefCell::default();
    /// The pages of the user's own that were beside it, by their ids.
    static OWN: RefCell<Vec<String>> = RefCell::default();
    /// The icons that have arrived, by their apps.
    static ICONS: RefCell<HashMap<String, slint::Image>> = RefCell::default();
}

pub(super) fn colour((r, g, b): (u8, u8, u8)) -> slint::Color {
    slint::Color::from_rgb_u8(r, g, b)
}

/// The colour an app's logo is drawn in on a dark tile or button: its own, or white for one that would not be seen there.
pub(super) fn on_dark(rgb: (u8, u8, u8)) -> slint::Color {
    const SEEN: u8 = 160;
    colour(if rgb.0.max(rgb.1).max(rgb.2) < SEEN { (241, 243, 243) } else { rgb })
}

pub(super) fn show(app: &AppWindow, m: &Model) {
    let g = app.global::<Pages>();
    // Each input begins with its own screen.
    let another = INPUT.with_borrow_mut(|last| std::mem::replace(last, m.input.clone()) != m.input);
    if another {
        g.set_carried(false);
    }
    let was = g.get_page();
    let is_at = |page: i32| was > 0 && was == page;
    let (at_favourites, at_library, at_apps) = (is_at(g.get_of_favourites()), is_at(g.get_of_library()), is_at(g.get_of_apps()));
    let own_ids = m.pages.own.iter().map(|p| p.id.clone()).collect();
    let at_own = OWN.with_borrow_mut(|before| std::mem::replace(before, own_ids)).into_iter().nth((was - g.get_of_own()).try_into().unwrap_or(usize::MAX));
    let owner = m.pages.library.as_ref();
    g.set_library(owner.map(|o| Owner { name: (&o.name).into(), icon: o.icon.into(), tint: marks::colour(o.icon).map(colour).unwrap_or_default(), trouble: (&o.trouble).into() }).unwrap_or_default());
    let apps: Vec<PinnedApp> = m.pages.apps.iter().flatten().map(pinned).collect();
    if g.get_apps().iter().ne(apps.iter().cloned()) {
        g.set_apps(ModelRc::new(VecModel::from(apps)));
    }
    g.set_box(m.pages.on.as_str().into());
    g.set_has_library(owner.is_some());
    g.set_has_favourites(m.pages.favourites);
    g.set_has_apps(m.pages.apps.is_some());
    let before = g.get_own();
    let own = m.pages.own.iter().enumerate().map(|(i, p)| {
        let places = host::pages::places(p.tiles.iter().map(|t| t.size));
        let tiles = p.tiles.iter().zip(&places).map(|(t, place)| own_tile(t, *place)).collect();
        OwnPage { name: (&p.name).into(), rows: places.last().map_or(0, |(row, _)| *row as i32 + 1), tiles: renewed(before.row_data(i).map(|b| b.tiles).unwrap_or_default(), tiles) }
    });
    let own = renewed(before.clone(), own.collect());
    if own != before {
        g.set_own(own);
    }
    // The library comes and goes with the app on the TV, and the page the user is on stays the same.
    let still = at_own.and_then(|id| m.pages.own.iter().position(|p| p.id == id));
    let now = match (another || !m.power_on, at_library, at_apps) {
        // As the last of them goes, the user is among all channels again.
        (false, ..) if at_favourites => if m.pages.favourites { g.get_of_favourites() } else { g.get_of_library().max(0) },
        (false, true, _) => g.get_of_library().max(0),
        (false, _, true) => g.get_of_apps().max(0),
        (false, ..) => still.map_or(0, |i| g.get_of_own() + i as i32),
        _ => 0,
    };
    if now != g.get_page() {
        g.set_at_once(true);
        g.set_page(now);
    }
}

/// Turns to where the user is led to.
pub(crate) fn turn(app: &AppWindow, to: Page) {
    let g = app.global::<Pages>();
    g.invoke_turn(if to == Page::Library { g.get_of_library() } else { 0 });
}

/// The rows of `model` as they are `now`. The model itself stays while there are as many: a finger may rest on one of them.
fn renewed<T: Clone + PartialEq + 'static>(model: ModelRc<T>, now: Vec<T>) -> ModelRc<T> {
    if model.row_count() != now.len() {
        return ModelRc::new(VecModel::from(now));
    }
    for (i, row) in now.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
    model
}

/// A place on a page of the user's own, with what is to be seen of its app or mark alone.
fn own_tile(t: &model::Tile, (row, at): (usize, u8)) -> OwnTile {
    let mut app = if t.target.is_empty() { PinnedApp { name: (&t.name).into(), ..PinnedApp::default() } } else { app_tile(&t.target, &t.name, "") };
    // The name is the user's to give: only a logo that is known to say it stands for it.
    app.says_name &= marks::wordmark(&t.name).is_some() || marks::logo_says_name(&t.name).is_some();
    if let Some(mark) = t.mark {
        (app.mark, app.tint) = (mark.into(), on_dark(marks::colour(mark).unwrap_or((241, 243, 243))));
        (app.picture, app.logo) = Default::default();
    }
    match t.shows {
        TileShows::Logo => {}
        TileShows::Icon => {
            app.logo = Default::default();
            // One that has none is not to be a button with nothing on it.
            if !app.mark.is_empty() || app.picture.size().width > 0 {
                app.name = Default::default();
            }
        }
        TileShows::Name => (app.picture, app.logo, app.mark) = Default::default(),
    }
    OwnTile { kind: t.kind, app, row: row as i32, at: at.into(), parts: t.size.parts().into(), colour: t.colour.map(colour).unwrap_or_default(), on: t.on, level: t.level.into() }
}

fn pinned(a: &model::PinnedApp) -> PinnedApp {
    app_tile(&a.target, &a.name, "")
}

/// An app as its tile shows it. `place` is the box it opens on, where that needs to be said.
pub(super) fn app_tile(target: &str, name: &str, place: &str) -> PinnedApp {
    let mark = marks::app(name);
    let own = written(name);
    let says_name = own.is_some() || marks::logo_says_name(name) == Some(true);
    let logo = own.or_else(|| logo_name(target, name).and_then(|what| ICONS.with_borrow(|all| all.get(&what).cloned()))).unwrap_or_default();
    PinnedApp {
        name: name.into(),
        picture: ICONS.with_borrow(|all| all.get(target).cloned()).unwrap_or_default(),
        mark: mark.map_or("", |m| m.path).into(),
        tint: mark.map(|m| on_dark(m.rgb)).unwrap_or_default(),
        // Of an app nobody knows, one that is long is taken to be its name.
        says_name: says_name || marks::logo_says_name(name).is_none() && logo.size().width > logo.size().height * 2,
        logo,
        place: place.into(),
    }
}

/// The logo of an app with its name written out.
pub(super) fn written(app: &str) -> Option<slint::Image> {
    thread_local! {
        static DRAWN: RefCell<HashMap<&'static [u8], slint::Image>> = RefCell::default();
    }
    let draw = |svg: &'static [u8]| DRAWN.with_borrow_mut(|all| all.entry(svg).or_insert_with(|| drawing(svg)).clone());
    marks::wordmark(app).map(draw)
}

/// A picture out of a file that comes along.
fn drawing(logo: &[u8]) -> slint::Image {
    if marks::is_png(logo) {
        // About as large as a button shows it, or its edges would be rough.
        return image::load_from_memory(logo).map(|img| slint::Image::from_rgba8(crate::art::pixels(img.resize(240, 80, image::imageops::FilterType::Triangle).to_rgba8()))).unwrap_or_default();
    }
    slint::Image::load_from_svg_data(logo).unwrap_or_else(|e| {
        tracing::warn!("a logo: {e}");
        slint::Image::default()
    })
}

/// The signs of TV apps in their own colours, for `Logo`.
pub(crate) fn listen_for_signs(app: &AppWindow) {
    let drawn: RefCell<HashMap<String, slint::Image>> = RefCell::default();
    app.global::<crate::Art>().on_sign(move |art| drawn.borrow_mut().entry(art.to_string()).or_insert_with(|| marks::sign(&art).map(drawing).unwrap_or_default()).clone());
}

/// The icon of a pinned app is here, or its logo. It is shown with whatever is shown next, which is no more than a second away.
pub(crate) fn icon_arrived(_: &AppWindow, target: &str, icon: Pixels) {
    ICONS.with_borrow_mut(|all| all.insert(target.to_string(), slint::Image::from_rgba8(icon)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::library::tests::{a_window, finger};
    use crate::view::{apply, screen::Screen, stage::library_beside};
    use crate::{AppsLook, Control, Lib, LibItem, Menu, MenuItem, Nav, NowLook, PageId, Prefs, TileKind};
    use std::rc::Rc;

    /// An input with the screen of a TV box: whose library there is, and how many `apps` are pinned.
    fn on(input: &str, library: Option<&str>, apps: usize) -> Model {
        let owner = |name: &str| model::Owner { name: name.into(), icon: marks::app(name).unwrap().path, trouble: String::new() };
        let app = |i: usize| model::PinnedApp { target: format!("app.{i}"), name: format!("App {i}") };
        let pages = model::Pages { on: "Nvidia Shield".into(), library: library.map(owner), favourites: false, apps: Some((0..apps).map(app).collect()), own: Vec::new() };
        Model { input: input.into(), power_on: true, awake: true, pages, ..Model::default() }
    }

    type Done = Rc<RefCell<Vec<String>>>;

    /// Notes what the pages are told to do.
    fn noted(app: &AppWindow) -> Done {
        let done = Done::default();
        let note = |what: &str| {
            let (done, what) = (done.clone(), what.to_string());
            move |i: i32| done.borrow_mut().push(format!("{what} {i}"))
        };
        let g = app.global::<Pages>();
        g.on_open_app(note("app"));
        g.on_edit_app(note("edit"));
        let pick = note("pick");
        g.on_pick_apps(move || pick(0));
        let came = done.clone();
        g.on_came_to(move |side| came.borrow_mut().push(format!("at {side:?}")));
        let title = note("title");
        app.global::<Lib>().on_touch_title(title);
        let open = note("open");
        app.global::<Lib>().on_touch_open(move || open(0));
        done
    }

    fn did(done: &Done) -> Vec<String> {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
        std::mem::take(&mut *done.borrow_mut())
    }

    #[test]
    fn a_finger_turns_the_pages_and_opens_the_apps_on_the_last() {
        let app = a_window();
        apply(&app, &on("Watch Shield", Some("Plex"), 4));
        let (g, done) = (app.global::<Pages>(), noted(&app));
        assert_eq!((g.get_count(), g.get_of_library(), g.get_of_apps(), g.get_page()), (3, 1, 2, 0));
        let swipe = |from: f32, to: f32| {
            finger(&app, (from, 500.0), 60, (to, 500.0));
            g.get_page()
        };
        let tap = |x: f32, y: f32| {
            finger(&app, (x, y), 200, (x, y));
            did(&done)
        };
        assert_eq!((swipe(300.0, 260.0), swipe(100.0, 400.0)), (0, 0), "too little, and there is none before it");
        assert_eq!((swipe(400.0, 100.0), did(&done)), (1, vec!["at Library".to_string()]));
        assert_eq!((swipe(400.0, 100.0), swipe(400.0, 100.0)), (2, 2), "the last one");
        assert_eq!(did(&done), ["at Apps"]);
        // Three to a row, each 160 under the one before.
        finger(&app, (240.0, 190.0), 700, (240.0, 190.0));
        assert_eq!((did(&done), g.get_page()), (vec!["edit 1".to_string()], 2), "a long touch is no tap");
        assert_eq!(tap(240.0, 350.0), ["pick 0"], "after the last one there is the place to add another");
        assert_eq!((tap(80.0, 350.0), g.get_page()), (vec!["app 3".to_string()], 2));
        for (to, page) in [(Page::Library, 1), (Page::Screen, 0)] {
            turn(&app, to);
            assert_eq!(g.get_page(), page, "{to:?}: whoever opened it says where to");
        }
    }

    /// A page of the user's own: two buttons side by side, and the volume under them.
    fn own(id: &str) -> model::OwnPage {
        use host::TileSize::{Half, Wide};
        let tile = |name: &str, kind, size| model::Tile { name: name.into(), target: format!("app.{name}"), kind, size, ..model::Tile::default() };
        model::OwnPage { id: id.into(), name: id.into(), tiles: vec![tile("One", TileKind::Button, Half), tile("Two", TileKind::Button, Half), tile("", TileKind::Volume, Wide)] }
    }

    #[test]
    fn the_users_own_pages_come_after_the_apps_and_their_buttons_are_touched_and_held() {
        let app = a_window();
        let with = |library: Option<&str>, ids: &[&str]| { let m = on("Watch Shield", library, 1); Model { pages: model::Pages { own: ids.iter().map(|id| own(id)).collect(), ..m.pages }, ..m } };
        apply(&app, &with(None, &["Movies", "Music"]));
        let (g, done) = (app.global::<Pages>(), noted(&app));
        let note = |what: &'static str| { let done = done.clone(); move |page: i32, at: i32| done.borrow_mut().push(format!("{what} {page} {at}")) };
        g.on_tap_tile(note("tap"));
        g.on_hold_tile(note("hold"));
        let volume = done.clone();
        g.on_volume(move |up| volume.borrow_mut().push(format!("louder {up}")));
        assert_eq!((g.get_count(), g.get_of_apps(), g.get_of_own()), (4, 1, 2));
        g.invoke_turn(3);
        did(&done);
        let touch = |x: f32, y: f32, ms| { finger(&app, (x, y), ms, (x, y)); did(&done) };
        // Rows are 96 apart, from 136 on.
        assert_eq!((touch(120.0, 180.0, 200), touch(360.0, 180.0, 200)), (vec!["tap 1 0".to_string()], vec!["tap 1 1".to_string()]));
        assert_eq!((touch(100.0, 275.0, 200), touch(380.0, 275.0, 200)), (vec!["louder false".to_string()], vec!["louder true".to_string()]));
        assert_eq!(touch(360.0, 180.0, 700), ["hold 1 1"]);
        // The page the user is on stays, whatever comes and goes beside it.
        for (library, ids, page) in [(Some("Plex"), &["Movies", "Music"][..], 4), (None, &["Music", "Movies"], 2), (None, &["Music"], 2), (None, &["Movies"], 0)] {
            apply(&app, &with(library, ids));
            assert_eq!(g.get_page(), page, "{library:?} {ids:?}");
        }
        // As a lamp gets darker its button is the same, or a finger on it would be lost.
        let tiles = g.get_own().row_data(0).unwrap().tiles;
        let mut m = with(None, &["Movies"]);
        m.pages.own[0].tiles[0].level = 40;
        apply(&app, &m);
        assert!(g.get_own().row_data(0).unwrap().tiles == tiles && tiles.row_data(0).unwrap().level == 40);
        // Beside an input that is no box there are only these.
        apply(&app, &Model { pages: model::Pages { own: vec![own("Movies")], ..model::Pages::default() }, ..on("Music", None, 0) });
        assert_eq!((g.get_count(), g.get_of_own(), g.get_page()), (2, 1, 0));
    }

    #[test]
    fn the_channels_the_user_keeps_come_before_all_of_them() {
        let app = a_window();
        let with = |kept: bool| { let m = on("Watch Shield", Some("Silo"), 1); Model { pages: model::Pages { favourites: kept, ..m.pages }, ..m } };
        apply(&app, &with(false));
        let (g, done) = (app.global::<Pages>(), noted(&app));
        for what in ["open", "hold"] {
            let done = done.clone();
            let note = move |i: i32| done.borrow_mut().push(format!("{what} {i}"));
            if what == "open" { g.on_open_favourite(note) } else { g.on_hold_favourite(note) }
        }
        turn(&app, Page::Library);
        // The first one is kept: the user is among all channels still, which are one page further.
        apply(&app, &with(true));
        assert_eq!((g.get_of_favourites(), g.get_of_library(), g.get_of_apps(), g.get_page()), (1, 2, 3, 2));
        g.set_favourites(ModelRc::new(VecModel::from(vec![LibItem::default(); 3])));
        g.invoke_turn(1);
        did(&done);
        // Two to a row, each 150 under the one before.
        finger(&app, (360.0, 200.0), 200, (360.0, 200.0));
        finger(&app, (120.0, 350.0), 700, (120.0, 350.0));
        assert_eq!(did(&done), ["open 1", "hold 2"]);
        // With the last one the page goes, and the user is among all channels again.
        apply(&app, &with(false));
        assert_eq!((g.get_of_favourites(), g.get_page()), (-1, 1));
    }

    #[test]
    fn a_button_shows_what_the_user_wants_to_see_of_it() {
        let _app = a_window();
        let of = |name: &str, shows, mark| { let t = own_tile(&model::Tile { name: name.into(), target: "app.x".into(), shows, mark, ..model::Tile::default() }, (0, 0)); (t.app.name.to_string(), t.app.mark.to_string()) };
        let netflix = marks::app("Netflix").unwrap().path.to_string();
        assert_eq!(of("Netflix", TileShows::Logo, None), ("Netflix".into(), netflix.clone()));
        assert_eq!(of("Netflix", TileShows::Icon, None), (String::new(), netflix));
        assert_eq!(of("Netflix", TileShows::Name, None), ("Netflix".into(), String::new()));
        assert_eq!(of("Netflix", TileShows::Logo, Some(marks::PLAYSTATION.path)), ("Netflix".into(), marks::PLAYSTATION.path.into()), "the user gave it another");
        assert_eq!(of("Weatherbox", TileShows::Icon, None), ("Weatherbox".into(), String::new()), "it would be empty");
    }

    #[test]
    fn a_logo_says_the_name_of_its_app_or_has_it_beside_it() {
        let _app = a_window();
        let of = |target: &str, name: &str| { let t = app_tile(target, name, ""); (t.logo.size().width, t.says_name) };
        assert!(matches!(of("app.x", "Netflix"), (1.., true)), "it comes along");
        assert_eq!((of("app.x", "Hulu TV"), of("app.b", "VidHub").0), ((0, false), 0), "none is here yet");
        for (target, name, (w, h), says) in [("app.b", "VidHub", (60, 90), false), ("app.b", "Emby", (200, 60), true), ("app.long", "Longbox", (300, 60), true), ("app.short", "Shortbox", (60, 60), false)] {
            ICONS.with_borrow_mut(|all| all.insert(logo_name(target, name).unwrap(), slint::Image::from_rgba8(Pixels::new(w, h))));
            assert_eq!(of(target, name), (w, says), "{name}");
        }
        let kept = |shows| own_tile(&model::Tile { name: "Emby".into(), target: "app.b".into(), shows, ..model::Tile::default() }, (0, 0)).app.logo.size().width;
        assert_eq!((kept(TileShows::Logo), kept(TileShows::Icon), kept(TileShows::Name)), (200, 0, 0));
        let says = |name: &str| own_tile(&model::Tile { name: name.into(), target: "app.long".into(), ..model::Tile::default() }, (0, 0)).app.says_name;
        assert!(app_tile("app.long", "Our films", "").says_name && !says("Our films") && says("Emby"), "a name the user gave is always to be read");
    }

    #[test]
    fn every_logo_that_comes_along_can_be_drawn() {
        let _app = a_window();
        let logos: Vec<_> = marks::app_names().filter_map(|name| Some((name, written(name)?.size()))).collect();
        assert!(logos.iter().any(|(name, _)| *name == "Stremio"), "a PNG file");
        for (name, size) in logos {
            assert!(size.width > size.height && size.height > 0, "{name}: {size:?}");
        }
    }

    #[test]
    fn a_tap_that_slips_a_little_is_one_and_a_slide_is_none() {
        let app = a_window();
        let playing = Model { staged: true, title: "Up".into(), duration: 6000.0, position: 60.0, seekable: true, ..on("Watch Shield", None, 4) };
        apply(&app, &playing);
        app.go_to(PageId::Home, 0);
        let (g, done) = (app.global::<Pages>(), noted(&app));
        let pause = done.clone();
        app.global::<Control>().on_play_pause(move || pause.borrow_mut().push("pause".into()));
        // The button on Now Playing. It took 8px to lose a tap on it.
        let button = (240.0, 640.0);
        for to in [(222.0, 640.0), (258.0, 640.0), (240.0, 660.0)] {
            finger(&app, button, 120, to);
            assert_eq!((did(&done), g.get_page()), (vec!["pause".to_string()], 0), "slipped to {to:?}");
        }
        finger(&app, button, 120, (290.0, 640.0));
        assert_eq!((did(&done), g.get_page()), (vec![], 0), "to where there is no page");
        finger(&app, button, 120, (100.0, 640.0));
        assert_eq!((did(&done), g.get_page()), (vec!["at Apps".to_string()], 1));
        // On the last page: within one icon, to the side and up.
        let icon = (300.0, 190.0);
        for to in [(200.0, 190.0), (300.0, 250.0)] {
            finger(&app, icon, 200, to);
            assert_eq!((did(&done), g.get_page()), (vec![], 1), "slid to {to:?}");
        }
        finger(&app, icon, 200, (290.0, 200.0));
        assert_eq!(did(&done), ["app 1"]);
        finger(&app, (240.0, 350.0), 700, (240.0, 350.0));
        assert_eq!(did(&done), ["pick 0"], "there is no more to do with it than to add one, however long it is touched");
    }

    /// A film on the Shield, with its library beside it, in this look.
    fn a_film(app: &AppWindow, look: NowLook) -> Model {
        app.global::<Prefs>().set_look(look);
        let m = Model { staged: true, title: "Up".into(), duration: 6000.0, position: 60.0, seekable: true, has_audio: true, has_subtitles: true, ..on("Watch Shield", Some("Plex"), 4) };
        apply(app, &m);
        app.go_to(PageId::Home, 0);
        m
    }

    fn pass(ms: u64) {
        for _ in 0..ms / 20 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn only_a_tap_on_the_picture_itself_opens_the_library() {
        let app = a_window();
        a_film(&app, NowLook::Edge);
        let (g, done) = (app.global::<Pages>(), noted(&app));
        // The title, the bar, beside the button and under it: the picture ends in the dark there.
        for at in [(240.0, 470.0), (300.0, 541.0), (176.0, 640.0), (240.0, 700.0)] {
            finger(&app, at, 60, at);
            finger(&app, at, 700, at);
            assert_eq!((did(&done), g.get_page(), app.on_page(PageId::Home)), (vec![], 0, true), "{at:?}");
        }
        finger(&app, (240.0, 420.0), 60, (240.0, 200.0));
        assert_eq!((did(&done), g.get_page()), (vec![], 0), "a finger that goes up over it");
        finger(&app, (240.0, 300.0), 60, (240.0, 300.0));
        assert_eq!((did(&done), g.get_page()), (vec!["at Library".to_string()], 1));
        // A long touch opens the looks, and the finger may slide on there.
        turn(&app, Page::Screen);
        pass(600);
        did(&done);
        finger(&app, (300.0, 300.0), 700, (120.0, 300.0));
        assert_eq!((app.on_page(PageId::Look), did(&done), g.get_page()), (true, vec![], 0));
    }

    #[test]
    fn a_wide_picture_has_the_screen_from_its_top_on_if_it_is_large_enough() {
        let app = a_window();
        for (look, size, is_logo, fills) in [
            (NowLook::Edge, (1280, 720), false, true),
            (NowLook::Edge, (640, 360), false, false),
            (NowLook::Edge, (816, 460), true, false),
            (NowLook::Whole, (1280, 720), false, false),
        ] {
            a_film(&app, look);
            let (g, done, play) = (app.global::<Pages>(), noted(&app), app.global::<crate::Playback>());
            play.set_poster(slint::Image::from_rgba8(slint::SharedPixelBuffer::new(size.0, size.1)));
            play.set_poster_is_logo(is_logo);
            // Under the clock, where the picture is only if it fills the screen.
            finger(&app, (240.0, 84.0), 60, (240.0, 84.0));
            assert_eq!((did(&done).len(), g.get_page()), if fills { (1, 1) } else { (0, 0) }, "{look:?} {size:?}");
            turn(&app, Page::Screen);
            pass(600);
        }
    }

    #[test]
    fn the_buttons_over_a_picture_stay_while_they_are_used() {
        let app = a_window();
        a_film(&app, NowLook::Picture);
        let skips = Rc::new(std::cell::Cell::new(0));
        app.global::<Control>().on_seek({
            let skips = skips.clone();
            move |_| skips.set(skips.get() + 1)
        });
        let forward = (386.0, 320.0);
        finger(&app, forward, 60, forward);
        assert_eq!(skips.get(), 0, "that only brought them");
        for pressed in 1..=12 {
            pass(300);
            finger(&app, forward, 60, forward);
            assert_eq!(skips.get(), pressed);
        }
        // They do not go from under a finger: the last touch ended 600 ms before this.
        pass(4200);
        finger(&app, forward, 400, forward);
        assert_eq!(skips.get(), 13);
        pass(5400);
        finger(&app, forward, 60, forward);
        assert_eq!(skips.get(), 13, "they went by themselves");
    }

    #[test]
    fn tracks_can_be_picked_while_something_does_not_answer() {
        let app = a_window();
        for look in [NowLook::Edge, NowLook::Whole] {
            let m = a_film(&app, look);
            apply(&app, &Model { warning: "Denon AVR unreachable".into(), ..m });
            let (x, y) = if look == NowLook::Edge { (60.0, 738.0) } else { (81.0, 696.0) };
            finger(&app, (x, y), 60, (x, y));
            assert!(app.on_page(PageId::Tracks), "{look:?}");
            app.go_to(PageId::Home, 0);
            finger(&app, (240.0, 762.0), 60, (240.0, 762.0));
            assert!(app.on_page(PageId::Integrations), "{look:?}: to where that can be put right");
            app.go_to(PageId::Home, 0);
        }
    }

    #[test]
    fn a_key_that_led_to_the_first_page_is_none_for_the_tv_while_it_is_held() {
        use slint::platform::{Key, WindowEvent};
        let app = a_window();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        a_film(&app, NowLook::Edge);
        let (g, nav) = (app.global::<Pages>(), app.global::<crate::Nav>());
        let keys = Rc::new(std::cell::Cell::new(0));
        app.global::<Control>().on_key({
            let (keys, weak) = (keys.clone(), app.as_weak());
            // As the app does with it on the pages beside the screen: Back leads out, and so does OK on what plays.
            move |_| {
                keys.set(keys.get() + 1);
                weak.unwrap().global::<Pages>().invoke_turn(0);
            }
        });
        let press = |key: Key, repeats: usize| {
            let text = slint::SharedString::from(char::from(key).to_string());
            app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            for _ in 0..repeats {
                pass(60);
                app.window().dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
            }
            app.window().dispatch_event(WindowEvent::KeyReleased { text });
            pass(100);
            (app.on_page(PageId::Home), g.get_page(), keys.replace(0))
        };
        // From the looks: OK picks one, and Back leaves them.
        for key in [Key::Return, Key::Escape] {
            nav.invoke_open_looks();
            pass(600);
            assert_eq!(press(key, 4), (true, 0, 0), "no more than that");
        }
        // Left goes to the first of them, and only another press of it leaves them.
        nav.invoke_open_looks();
        pass(600);
        nav.set_focus(2);
        assert_eq!(press(Key::LeftArrow, 6), (false, 0, 0));
        assert_eq!(press(Key::LeftArrow, 6), (true, 0, 0));
        for page in [1, 2] {
            for key in [Key::Return, Key::Escape] {
                g.invoke_turn(page);
                pass(600);
                assert_eq!(press(key, 4), (true, 0, 1), "from page {page}");
            }
        }
        assert_eq!(press(Key::Return, 3), (true, 0, 4), "a new press of it is one for the TV, as long as it is held");
        // One that puts away why an app did not open.
        let shown = app.global::<crate::Activity>();
        for key in [Key::Return, Key::Escape] {
            shown.on_dismiss({
                let weak = app.as_weak();
                move || weak.unwrap().global::<crate::Activity>().set_shown(false)
            });
            shown.set_failed(true);
            shown.set_shown(true);
            pass(100);
            assert_eq!(press(key, 3), (true, 0, 0));
        }
    }

    #[test]
    fn a_swipe_may_begin_on_anything_on_the_library() {
        let app = a_window();
        apply(&app, &on("Watch Shield", Some("Plex"), 0));
        let (g, lib, done) = (app.global::<Pages>(), app.global::<Lib>(), noted(&app));
        lib.set_items(Rc::new(VecModel::from((0..9).map(|i| LibItem { title: format!("{i}").into(), ..Default::default() }).collect::<Vec<_>>())).into());
        lib.set_total(9);
        lib.set_can_go_back(true);
        lib.set_playing(true);
        library_beside(&app, true);
        let says = |what: &str| {
            let (done, what) = (done.clone(), what.to_string());
            move || done.borrow_mut().push(what.clone())
        };
        lib.on_touch_back(says("back"));
        lib.on_touch_playing(says("playing"));
        app.global::<Control>().on_play_pause(says("pause"));
        let to_library = || {
            g.invoke_turn(1);
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
            did(&done);
        };
        to_library();
        for (at, what) in [((200.0, 78.0), "back"), ((200.0, 736.0), "playing"), ((430.0, 736.0), "pause")] {
            finger(&app, at, 60, at);
            assert_eq!((did(&done), g.get_page()), (vec![what.to_string()], 1));
            finger(&app, at, 60, (at.0 - 110.0, at.1));
            assert_eq!((did(&done), g.get_page()), (vec!["at Apps".to_string()], 2), "begun on what leads to {what:?}");
            to_library();
        }
    }

    #[test]
    fn the_pages_are_never_left_half_turned() {
        let app = a_window();
        apply(&app, &on("Watch Shield", Some("Plex"), 0));
        let g = app.global::<Pages>();
        library_beside(&app, true);
        g.invoke_turn(1);
        // The wall goes from under the finger, which is not told when that is let go.
        g.invoke_carry(-150.0);
        assert!(g.get_carried());
        library_beside(&app, false);
        assert!(!g.get_carried());
        // It is on the line of what plays, which goes as that ends.
        let film = a_film(&app, NowLook::Edge);
        g.invoke_turn(1);
        g.invoke_carry(-150.0);
        apply(&app, &Model { staged: false, title: String::new(), ..film });
        assert!(!g.get_carried(), "what plays has ended");
        g.invoke_carry(150.0);
        apply(&app, &on("Watch Apple TV", None, 0));
        assert!(!g.get_carried(), "another input");
        g.invoke_carry(-20.0);
        assert_eq!(g.get_carried_by(), 0.0, "a finger that may still be a tap moves nothing");
    }

    #[test]
    fn a_finger_on_the_library_turns_the_pages_too() {
        let app = a_window();
        apply(&app, &on("Watch Shield", Some("Plex"), 0));
        let (g, lib, done) = (app.global::<Pages>(), app.global::<Lib>(), noted(&app));
        lib.set_items(Rc::new(VecModel::from((0..9).map(|i| LibItem { title: format!("{i}").into(), ..Default::default() }).collect::<Vec<_>>())).into());
        lib.set_total(9);
        for cards in [false, true] {
            lib.set_cards(cards);
            library_beside(&app, true);
            assert!(app.get_lava_on(), "the input's own screen is what is looked at");
            finger(&app, (400.0, 440.0), 60, (100.0, 440.0));
            assert_eq!((g.get_page(), did(&done)), (1, vec!["at Library".to_string()]));
            finger(&app, (240.0, 440.0), 60, (240.0, 440.0));
            assert_eq!(did(&done).last().unwrap(), "open 0", "it is there to be touched");
            finger(&app, (300.0, 440.0), 60, (260.0, 440.0));
            assert_eq!((g.get_page(), did(&done)), (1, vec![]), "too little to turn it, and no tap");
            finger(&app, (400.0, 440.0), 60, (100.0, 440.0));
            assert_eq!(g.get_page(), 2);
            g.invoke_turn(1);
            finger(&app, (100.0, 440.0), 60, (400.0, 440.0));
            assert_eq!((g.get_page(), did(&done).last().cloned()), (0, Some("at Screen".to_string())));
        }
    }

    #[test]
    fn the_library_comes_and_goes_with_the_app_and_the_user_stays_where_they_are() {
        let app = a_window();
        let g = app.global::<Pages>();
        apply(&app, &on("Watch Shield", None, 1));
        assert_eq!((g.get_count(), g.get_of_library(), g.get_of_apps()), (2, -1, 1));
        g.invoke_turn(1);
        apply(&app, &on("Watch Shield", Some("Plex"), 1));
        assert_eq!((g.get_page(), g.get_of_apps()), (2, 2), "still at the apps");
        apply(&app, &on("Watch Shield", None, 1));
        assert_eq!(g.get_page(), 1);
        apply(&app, &on("Watch Shield", Some("Plex"), 1));
        g.invoke_turn(1);
        apply(&app, &on("Watch Shield", Some("Emby"), 1));
        assert_eq!((g.get_page(), g.get_library().name.as_str()), (1, "Emby"), "another app's");
        apply(&app, &on("Watch Shield", None, 1));
        assert_eq!(g.get_page(), 0, "there is none to stay at");
        g.invoke_turn(1);
        apply(&app, &on("Watch Apple TV", None, 1));
        assert_eq!(g.get_page(), 0, "each input begins with its own screen");
        apply(&app, &Model { pages: model::Pages::default(), ..on("Watch Apple TV", None, 0) });
        g.invoke_turn(1);
        assert_eq!((g.get_page(), g.get_count()), (0, 1), "without a box there is no more than that");
    }

    #[test]
    fn the_first_pages_background_rests_while_another_is_looked_at() {
        let app = a_window();
        apply(&app, &on("Watch Shield", None, 0));
        app.go_to(PageId::Home, 0);
        assert!(app.get_lava_on());
        app.global::<Pages>().invoke_turn(1);
        assert!(!app.get_lava_on());
        app.global::<Pages>().invoke_turn(0);
        assert!(app.get_lava_on());
    }

    /// A finger that goes up or down, as fast as one does that looks for something further on.
    fn scrolls(app: &AppWindow, from: f32, to: f32, rests: u64) {
        use slint::platform::{PointerEventButton, WindowEvent};
        let at = |y: f32| slint::LogicalPosition::new(240.0, y);
        let pass = |ms: u64| i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(from), button: PointerEventButton::Left });
        for step in 1..=20 {
            pass(16);
            app.window().dispatch_event(WindowEvent::PointerMoved { position: at(from + (to - from) * step as f32 / 20.0) });
        }
        pass(rests);
        app.window().dispatch_event(WindowEvent::PointerReleased { position: at(to), button: PointerEventButton::Left });
        pass(900);
    }

    #[test]
    fn the_apps_are_where_they_look_to_be_in_every_look() {
        let app = a_window();
        apply(&app, &on("Watch Shield", None, 11));
        app.go_to(PageId::Home, 0);
        let (g, prefs, done) = (app.global::<Pages>(), app.global::<Prefs>(), noted(&app));
        g.invoke_turn(1);
        did(&done);
        // The second app, the fifth, and where the list is after it was scrolled by 400: which one is at its top then.
        for (look, second, fifth, scrolled) in [
            (AppsLook::Icons, (240.0, 190.0), (240.0, 350.0), None),
            (AppsLook::Wide, (240.0, 286.0), (240.0, 598.0), Some("app 4")),
            // All of them are seen at once.
            (AppsLook::Pairs, (360.0, 182.0), (120.0, 390.0), None),
        ] {
            prefs.set_apps(look);
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
            for (at, i) in [(second, 1), (fifth, 4)] {
                finger(&app, at, 120, at);
                assert_eq!(did(&done), [format!("app {i}")], "{look:?}");
                finger(&app, at, 700, at);
                assert_eq!(did(&done), [format!("edit {i}")], "{look:?}");
            }
            if let Some(first) = scrolled {
                scrolls(&app, 700.0, 300.0, 300);
                assert_eq!(did(&done), [] as [&str; 0], "{look:?}: a scroll opens nothing");
                finger(&app, (120.0, 230.0), 120, (120.0, 230.0));
                assert_eq!(did(&done), [first], "{look:?}: scrolled");
                // As far down as it goes, with one quick stroke: the place to add another is the last.
                scrolls(&app, 700.0, 200.0, 0);
                scrolls(&app, 700.0, 200.0, 0);
                finger(&app, (240.0, 720.0), 120, (240.0, 720.0));
                assert_eq!(did(&done), ["pick 0"], "{look:?}: at its end");
            }
        }
    }

    #[test]
    fn the_look_of_the_apps_is_picked_from_the_menu_or_from_beside_them() {
        let app = a_window();
        apply(&app, &on("Watch Shield", None, 4));
        app.go_to(PageId::Home, 0);
        let (g, nav, prefs, menu) = (app.global::<Pages>(), app.global::<Nav>(), app.global::<Prefs>(), app.global::<Menu>());
        let kept = Rc::new(std::cell::Cell::new(0));
        prefs.on_toggled({
            let kept = kept.clone();
            move || kept.set(kept.get() + 1)
        });
        g.invoke_turn(1);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        // The sign at the end of the heading.
        finger(&app, (441.0, 96.0), 80, (441.0, 96.0));
        assert!(app.on_page(PageId::AppsLook));
        for (x, look) in [(240.0, AppsLook::Wide), (390.0, AppsLook::Pairs), (90.0, AppsLook::Icons), (240.0, AppsLook::Wide)] {
            finger(&app, (x, 648.0), 80, (x, 648.0));
            assert_eq!((prefs.get_apps(), app.on_page(PageId::AppsLook)), (look, true), "it stays, to be looked at");
        }
        // The preview is only that.
        finger(&app, (240.0, 300.0), 80, (240.0, 300.0));
        assert_eq!((kept.get(), app.on_page(PageId::AppsLook)), (4, true));
        nav.invoke_back();
        assert_eq!((app.on_page(PageId::Home), g.get_page()), (true, 1), "to the apps again");
        app.go_to(PageId::Menu, menu.invoke_row(MenuItem::Apps));
        nav.invoke_activate(menu.invoke_row(MenuItem::Apps));
        assert_eq!((app.on_page(PageId::AppsLook), nav.get_focus()), (true, 1), "at the one that is on");
        nav.invoke_back();
        assert_eq!((app.on_page(PageId::Menu), nav.get_focus()), (true, menu.invoke_row(MenuItem::Apps)));
    }

    #[test]
    fn the_first_swipe_after_picking_a_look_scrolls_the_apps() {
        let app = a_window();
        apply(&app, &on("Watch Shield", None, 11));
        app.go_to(PageId::Home, 0);
        let (g, nav, done) = (app.global::<Pages>(), app.global::<Nav>(), noted(&app));
        g.invoke_turn(1);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        did(&done);
        finger(&app, (441.0, 96.0), 80, (441.0, 96.0));
        finger(&app, (240.0, 648.0), 80, (240.0, 648.0));
        nav.invoke_back();
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1200));
        scrolls(&app, 700.0, 300.0, 300);
        finger(&app, (240.0, 200.0), 120, (240.0, 200.0));
        assert_eq!(did(&done), ["app 4"]);
    }

    #[test]
    fn a_logo_too_dark_for_the_screen_is_white() {
        let tint = |name: &str| app_tile("app.x", name, "").tint;
        let white = slint::Color::from_rgb_u8(241, 243, 243);
        assert_eq!(["NBA", "Google Play Store", "Pandora"].map(tint), [white; 3]);
        assert_eq!(["Netflix", "Spotify"].map(tint), ["Netflix", "Spotify"].map(|name| colour(marks::app(name).unwrap().rgb)));
    }

    #[test]
    fn an_app_wears_its_icon_or_else_its_logo() {
        let app = a_window();
        let named = |name: &str| model::PinnedApp { target: format!("app.icons.{name}"), name: name.into() };
        let pages = model::Pages { apps: Some(vec![named("Netflix"), named("Weatherbox")]), ..on("x", None, 0).pages };
        let m = Model { pages, ..on("Watch Icons", None, 0) };
        apply(&app, &m);
        let row = |i: usize| app.global::<Pages>().get_apps().row_data(i).unwrap();
        assert_eq!((row(0).mark.as_str(), row(0).picture.size().width, row(1).mark.as_str()), (marks::app("Netflix").unwrap().path, 0, ""));
        icon_arrived(&app, "app.icons.Weatherbox", Pixels::new(4, 4));
        apply(&app, &m);
        assert_eq!((row(1).picture.size().width, row(0).picture.size().width), (4, 0));
    }
}
