//! The library on screen: the list a UI driver publishes, a wall of posters or cards under a big picture (`scenes`). A
//! library can hold thousands of titles, so only the ones around the highlight are given to the window, and their
//! pictures are fetched nearest first as it moves.

use slint::ComponentHandle;
use crate::art::{Cut, LibraryPicture};
use crate::Lib;
use crate::view::scenes;
use crate::view::stage::{library_beside, library_stage, reveal_library};
use crate::view::ui;
use crate::{AppWindow, LibItem, LibMode, Pages};
use r3cui_sdk::api::{Library, LibraryItem, LibraryList, Look};
use slint::{Model as _, VecModel};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Rows given to the window over and under the highlighted one: more than it shows, so the wall can scroll to the next
/// row before its titles change.
const ROWS_OVER: usize = 4;
/// The same where each row is one entry: at the end of such a list the highlight is at the foot.
const ENTRIES_OVER: usize = 9;
const ROWS_UNDER: usize = 9;
/// Pictures fetched at a time. A server across the internet takes a while over each.
const FETCHERS: usize = 4;
/// One that could not be fetched, as while there was no net, is tried again after this long, and once more after this.
const AGAIN: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];
/// Bytes of pictures kept for when they come back on screen: a poster is 83 KB, a card 74, a scene 536.
const KEPT: usize = 20 << 20;

pub(crate) struct Wall {
    weak: slint::Weak<AppWindow>,
    shown: Option<Library>,
    /// Whose it is, when it is beside the input's own screen.
    of: Option<String>,
    pictures: Pictures,
}

impl Wall {
    pub(crate) fn new(weak: slint::Weak<AppWindow>) -> Self {
        Self { weak, shown: None, of: None, pictures: Pictures::default() }
    }

    /// Shows the input's `own` library, or else the one `beside` its screen: whose that is, and what it has once it is there.
    pub(crate) fn show(&mut self, own: Option<&Library>, beside: Option<(String, Option<Library>)>) {
        let (next, of) = match (own, beside) {
            (Some(own), _) => (Some(own.clone()), None),
            // There may be none for a moment, as while the remote wakes: what was there stands.
            (None, Some((of, None))) if self.of.as_ref() == Some(&of) => return,
            (None, Some((of, library))) => (library, Some(of)),
            (None, None) => (None, None),
        };
        if (&self.shown, &self.of) == (&next, &of) {
            return;
        }
        let same_owner = self.of == of;
        self.of = of.clone();
        let Some(lib) = next else {
            self.shown = None;
            self.pictures.want((0, 0), VecDeque::new());
            ui(&self.weak, |app| {
                library_stage(&app, LibMode::Off);
                scenes::off(&app);
            });
            return;
        };
        let same_list = same_owner && self.shown.as_ref().is_some_and(|s| s.list.id == lib.list.id);
        let same_titles = same_list && self.shown.as_ref().is_some_and(|s| s.list == lib.list);
        let window = window(lib.focus, lib.list.items.len(), lib.list.look.columns());
        let (list, pictures) = (lib.list.clone(), self.pictures.clone());
        let (at, notice, back) = (lib.focus, lib.notice.clone(), lib.back);
        // Before the rows are put up: what comes from here on is either there by then, or told to them.
        self.pictures.want(which(&lib.list), wanted(&lib.list, window.clone(), at));
        ui(&self.weak, move |app| {
            put(&app, &list, window, &pictures, same_list, same_titles);
            let g = app.global::<Lib>();
            // Its first list says no more than that it is a library.
            if let Some(name) = of.as_ref().filter(|_| !same_list && list.look == Look::Cards) {
                g.set_heading(name.to_uppercase().into());
            }
            g.set_focus(at as i32);
            g.set_notice(notice.into());
            g.set_can_go_back(back);
            match list.look {
                Look::Posters | Look::Channels => scenes::off(&app),
                Look::Cards => scenes::highlight(&app, &list, at, &pictures),
            }
            match of {
                Some(_) => library_beside(&app, true),
                None => library_stage(&app, LibMode::Wall),
            }
        });
        self.pictures.fetch(&self.weak, arrived);
        self.shown = Some(lib);
    }
}

/// The titles the window gets while `at` is highlighted: whole rows.
fn window(at: usize, len: usize, columns: usize) -> Range<usize> {
    let row = at / columns;
    let over = if columns == 1 { ENTRIES_OVER } else { ROWS_OVER };
    let first = row.saturating_sub(over) * columns;
    first.min(len)..((row + ROWS_UNDER + 1) * columns).min(len)
}

/// Where a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    /// An entry of the list.
    Entry(usize),
    /// The big picture: an entry, and which of its scenes.
    Scene(usize, usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    spot: Spot,
    cut: Cut,
    url: String,
    /// In its place, if that leads nowhere.
    or: String,
}

/// Which list it is, and which reading of it: the places in it are good for that one alone.
fn which(list: &LibraryList) -> (u64, u64) {
    (list.id, list.revision)
}

/// How an entry's own picture is drawn.
fn cut(look: Look) -> Cut {
    match look {
        Look::Posters => Cut::Wall,
        Look::Cards => Cut::Card,
        Look::Channels => Cut::Logo,
    }
}

/// The pictures of `window`, the ones nearest the highlight first. Over cards the big picture is what the eye is on, so
/// it comes before them; then what it would start with on each of the others, for the next key; and then what follows here.
fn wanted(list: &LibraryList, window: Range<usize>, at: usize) -> VecDeque<Wanted> {
    let mut near: Vec<usize> = window.collect();
    near.sort_by_key(|i| i.abs_diff(at));
    let entry = |i: &usize| Wanted { spot: Spot::Entry(*i), cut: cut(list.look), url: list.items[*i].poster.clone(), or: list.items[*i].poster_else.clone() };
    let scene = |i: usize, n: usize| list.items[i].scenes.get(n).map(|s| Wanted { spot: Spot::Scene(i, n), cut: Cut::Scene, url: s.picture.clone(), or: String::new() });
    let (here, others) = near.split_at(near.len().min(1));
    let after = here.iter().flat_map(|i| (1..list.items[*i].scenes.len()).filter_map(|n| scene(*i, n)));
    let first = |i: &usize| scene(*i, 0);
    here.iter().filter_map(first).chain(near.iter().map(entry)).chain(others.iter().filter_map(first)).chain(after).filter(|w| !w.url.is_empty() || !w.or.is_empty()).collect()
}

/// Gives the window its titles. Moving on within a list, the rows both windows have stay as they are.
fn put(app: &AppWindow, list: &LibraryList, window: Range<usize>, pictures: &Pictures, same_list: bool, same_titles: bool) {
    let g = app.global::<Lib>();
    let row = |i: usize| {
        let e = &list.items[i];
        let (poster, awaited) = pictures.here(cut(list.look), [&e.poster, &e.poster_else]);
        LibItem { awaited, ..item(e, poster.map(LibraryPicture::image).unwrap_or_default()) }
    };
    g.set_total(list.items.len() as i32);
    let model = g.get_items();
    let had = g.get_first() as usize..g.get_first() as usize + model.row_count();
    let kept = window.start.max(had.start)..window.end.min(had.end);
    match model.as_any().downcast_ref::<VecModel<LibItem>>().filter(|_| same_list && !kept.is_empty()) {
        Some(rows) => {
            for _ in had.start..kept.start {
                rows.remove(0);
            }
            for _ in kept.end..had.end {
                rows.remove(rows.row_count() - 1);
            }
            for i in (window.start..kept.start).rev() {
                rows.insert(0, row(i));
            }
            for i in kept.end..window.end {
                rows.push(row(i));
            }
            // One that still waits may have been left out, if its picture came while it was on its way to another.
            for (n, i) in kept.map(|i| (i - window.start, i)) {
                if !same_titles || rows.row_data(n).is_some_and(|row| row.awaited) {
                    rows.set_row_data(n, row(i));
                }
            }
            g.set_first(window.start as i32);
        }
        None => {
            g.set_items(std::rc::Rc::new(VecModel::from(window.clone().map(row).collect::<Vec<_>>())).into());
            g.set_first(window.start as i32);
        }
    }
    if !same_list {
        g.set_wall_style(crate::app::settings::wall_style(crate::app::settings::get().wall_style));
        g.set_heading(list.heading.as_str().into());
        g.set_count(list.count.as_str().into());
        if (g.get_cards(), g.get_channels()) != (list.look == Look::Cards, list.look == Look::Channels) {
            // What a finger is on goes, and is not told when that is let go.
            app.global::<Pages>().set_carried(false);
        }
        g.set_cards(list.look == Look::Cards);
        g.set_channels(list.look == Look::Channels);
        // A different list while the wall is up comes in the same way.
        if g.get_mode() == LibMode::Wall {
            reveal_library(app, Duration::ZERO);
        }
    }
}

pub(crate) fn item(e: &LibraryItem, poster: slint::Image) -> LibItem {
    LibItem {
        poster,
        title: e.title.as_str().into(),
        meta: e.meta.as_str().into(),
        rating: e.rating.as_str().into(),
        tail: e.tail.as_str().into(),
        genre: e.genre.as_str().into(),
        plot: e.plot.as_str().into(),
        detail: e.detail.as_str().into(),
        progress: e.progress,
        awaited: false,
        wide: e.wide,
        named: e.named,
        on: e.on,
    }
}

/// The pictures to fetch, and those here already.
#[derive(Clone, Default)]
pub(super) struct Pictures(Arc<Mutex<Queue>>);

#[derive(Default)]
struct Queue {
    /// The list the queue is for, and which reading of it.
    list: (u64, u64),
    want: VecDeque<Wanted>,
    /// The addresses being fetched: whoever else wants one of them waits for that.
    asked: HashSet<(Cut, String)>,
    /// Those that led nowhere, with when they may be tried again. `None` is not while the list is up.
    gone: HashMap<(Cut, String), Option<Instant>>,
    /// How often those failed that may be tried again.
    failed: HashMap<(Cut, String), usize>,
    fetchers: usize,
    kept: HashMap<(Cut, String), LibraryPicture>,
    /// The kept ones, the longest unused first, and how much they take.
    order: VecDeque<(Cut, String)>,
    bytes: usize,
}

/// What a picture is known by: a signed address changes with every reading of its list, but only in what signs it. All else
/// counts: the pictures of Plex differ in nothing but what comes after the `?`.
pub(super) fn known_by(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else { return url.to_string() };
    let kept: Vec<&str> = query.split('&').filter(|part| !signs(part.split('=').next().unwrap_or_default())).collect();
    if kept.is_empty() { path.to_string() } else { format!("{path}?{}", kept.join("&")) }
}

/// Whether this part of an address says until when it is good, and that it is: as Silo itself has them, and the usual stores.
fn signs(name: &str) -> bool {
    const NAMES: [&str; 11] = ["exp", "expires", "sig", "signature", "token", "token_path", "policy", "key-pair-id", "kid", "x-id", "hdnts"];
    const BEGINNINGS: [&str; 3] = ["x-amz-", "x-goog-", "x-bz-"];
    let name = name.to_ascii_lowercase();
    NAMES.contains(&name.as_str()) || BEGINNINGS.iter().any(|b| name.starts_with(b))
}

fn key(cut: Cut, url: &str) -> (Cut, String) {
    // A provider may well tell the logos of its channels apart by a token.
    (cut, if matches!(cut, Cut::Logo | Cut::Bare) { url.to_string() } else { known_by(url) })
}

impl Queue {
    /// Where the picture is to come from: the first of its addresses that is not known to lead nowhere.
    fn source(&self, cut: Cut, urls: [&str; 2]) -> Option<String> {
        let now = Instant::now();
        let is_gone = |url: &String| self.gone.get(&(cut, url.clone())).is_some_and(|again| again.is_none_or(|again| again > now));
        urls.into_iter().filter(|url| !url.is_empty()).map(str::to_string).find(|url| !is_gone(url))
    }

    fn source_of(&self, w: &Wanted) -> Option<String> {
        self.source(w.cut, [&w.url, &w.or])
    }

    /// `url` was asked for `w`, of the list `of`, and led to this, or nowhere: for good, or for now. Keeps it, and says who is to
    /// be told: all that waited for it, or those that have to do without. Who has another address goes on to that.
    fn done(&mut self, of: (u64, u64), w: Wanted, url: &str, picture: Result<&LibraryPicture, bool>) -> Vec<Spot> {
        let address = (w.cut, url.to_string());
        self.asked.remove(&address);
        // In another reading of the list it may have another place. What is still wanted is among those that wait by then.
        if self.list == of {
            self.want.push_front(w.clone());
        }
        match picture {
            Ok(picture) => {
                self.failed.remove(&address);
                self.keep(w.cut, url, picture.clone());
            }
            Err(for_now) => {
                let times = self.failed.entry(address.clone()).or_default();
                let again = AGAIN.get(*times).filter(|_| for_now).map(|wait| Instant::now() + *wait);
                *times += 1;
                self.gone.insert(address, again);
            }
        }
        let is_through = |q: &Self, other: &Wanted| if picture.is_ok() { other.cut == w.cut && q.source_of(other).as_deref() == Some(url) } else { q.source_of(other).is_none() };
        let (through, want): (Vec<_>, VecDeque<_>) = {
            let all = std::mem::take(&mut self.want).into_iter();
            all.fold((Vec::new(), VecDeque::new()), |(mut through, mut want), other| {
                if is_through(self, &other) { through.push(other.spot) } else { want.push_back(other) }
                (through, want)
            })
        };
        self.want = want;
        through
    }

    /// What is here and wanted counts as just used.
    fn is_kept(&mut self, cut: Cut, url: &str) -> bool {
        let key = key(cut, url);
        if let Some(used) = self.order.iter().position(|k| *k == key).and_then(|at| self.order.remove(at)) {
            self.order.push_back(used);
        }
        self.kept.contains_key(&key)
    }

    fn keep(&mut self, cut: Cut, url: &str, picture: LibraryPicture) {
        let key = key(cut, url);
        self.order.retain(|k| *k != key);
        self.order.push_back(key.clone());
        self.bytes += picture.bytes();
        let mut gone = self.kept.insert(key, picture);
        loop {
            self.bytes -= gone.as_ref().map_or(0, LibraryPicture::bytes);
            if self.bytes <= KEPT {
                return;
            }
            let Some(oldest) = self.order.pop_front() else { return };
            gone = self.kept.remove(&oldest);
        }
    }
}

impl Pictures {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn kept(&self, cut: Cut, url: &str) -> Option<LibraryPicture> {
        if url.is_empty() {
            return None;
        }
        self.queue().kept.get(&key(cut, url)).cloned()
    }

    /// The picture at the first of these addresses that is here, and whether there is one to wait for.
    pub(super) fn here(&self, cut: Cut, urls: [&str; 2]) -> (Option<LibraryPicture>, bool) {
        let picture = urls.into_iter().find_map(|url| self.kept(cut, url));
        let awaited = picture.is_none() && self.queue().source(cut, urls).is_some();
        (picture, awaited)
    }

    /// What to fetch from here on, in place of what was still to come.
    fn want(&self, list: (u64, u64), want: VecDeque<Wanted>) {
        let mut q = self.queue();
        if q.list.0 != list.0 {
            (q.gone, q.failed) = (HashMap::new(), HashMap::new());
        }
        q.list = list;
        // From the last one on, so that the nearest is the one used last.
        let still: VecDeque<_> = want.into_iter().rev().filter(|w| q.source_of(w).is_some_and(|url| !q.is_kept(w.cut, &url))).collect();
        // Where nothing answers it takes long to find that out, so what failed before comes last.
        let failed = |w: &Wanted| q.source_of(w).is_some_and(|url| q.failed.contains_key(&(w.cut, url)));
        let (again, first): (Vec<_>, Vec<_>) = still.into_iter().rev().partition(failed);
        q.want = first.into_iter().chain(again).collect();
    }

    /// Wants the pictures of all entries cut so, for a list that is shown whole.
    pub(super) fn want_all(&self, list: &LibraryList, cut: Cut) {
        self.want(which(list), wanted(list, 0..list.items.len(), 0).into_iter().map(|w| Wanted { cut, ..w }).collect());
    }

    /// Fetches what is wanted on tokio's blocking pool, until nothing is. `told` puts each in its place.
    pub(super) fn fetch(&self, weak: &slint::Weak<AppWindow>, told: fn(&AppWindow, Spot, Option<LibraryPicture>)) {
        loop {
            {
                let mut q = self.queue();
                if q.fetchers >= FETCHERS.min(q.fetchers + q.want.len()) {
                    return;
                }
                q.fetchers += 1;
            }
            let (this, weak) = (self.clone(), weak.clone());
            tokio::task::spawn_blocking(move || {
                while let Some((of, w, url)) = this.next() {
                    let fetch = || {
                        crate::art::fetch_image(&url).map(|img| w.cut.pixels(&img)).map_err(|e| {
                            // There are not many of these, and each is one the user looks for.
                            if matches!(w.cut, Cut::Logo | Cut::Bare) {
                                tracing::info!("logo {}: {e:#}", crate::art::shown(&url));
                            } else {
                                tracing::debug!("library picture {}: {e:#}", crate::art::shown(&url));
                            }
                            crate::art::may_come(&e)
                        })
                    };
                    // It may have come for another meanwhile.
                    let picture = this.kept(w.cut, &url).map_or_else(fetch, Ok);
                    let (list, spots) = {
                        let mut q = this.queue();
                        (q.list, q.done(of, w, &url, picture.as_ref().map_err(|for_now| *for_now)))
                    };
                    let queue = this.clone();
                    ui(&weak, move |app| {
                        if queue.queue().list == list {
                            spots.into_iter().for_each(|spot| told(&app, spot, picture.clone().ok()));
                        }
                    });
                }
            });
        }
    }

    /// The next one to fetch, with the list it is of and where it is; `None` ends the fetcher that asks. What waits for an
    /// address that is being fetched is told by the one that does.
    fn next(&self) -> Option<((u64, u64), Wanted, String)> {
        let mut q = self.queue();
        let next = q.want.iter().enumerate().find_map(|(i, w)| Some((i, q.source_of(w).filter(|url| !q.asked.contains(&(w.cut, url.clone())))?)));
        let Some((w, url)) = next.and_then(|(i, url)| Some((q.want.remove(i)?, url))) else {
            q.fetchers -= 1;
            return None;
        };
        q.asked.insert((w.cut, url.clone()));
        Some((q.list, w, url))
    }
}

/// A picture is here, or not to be had.
fn arrived(app: &AppWindow, spot: Spot, poster: Option<LibraryPicture>) {
    let i = match spot {
        Spot::Scene(i, n) => return scenes::arrived(app, i, n, poster),
        Spot::Entry(i) => i,
    };
    let g = app.global::<Lib>();
    let items = g.get_items();
    let Some(n) = i.checked_sub(g.get_first() as usize) else { return };
    if let Some(mut row) = items.row_data(n) {
        row.awaited = false;
        if let Some(poster) = poster {
            row.poster = poster.image();
        }
        items.set_row_data(n, row);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_window_is_whole_rows_around_the_highlight() {
        assert_eq!(window(0, 240, 3), 0..30);
        assert_eq!(window(100, 240, 3), 87..129);
        assert_eq!(window(239, 240, 3), 225..240);
        assert_eq!(window(13, 40, 2), 4..32);
        assert_eq!(window(0, 2, 3), 0..2);
        assert_eq!((window(9, 10, 1), window(40, 100, 1)), (0..10, 31..50), "a list to its top row");
        assert_eq!(window(0, 0, 3), 0..0);
    }

    /// A finger on the window: where it goes down, how long it rests, and where it is let go.
    pub(in crate::view) fn finger(app: &AppWindow, from: (f32, f32), rests: u64, to: (f32, f32)) {
        use slint::platform::{PointerEventButton, WindowEvent};
        let at = |(x, y)| slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(from), button });
        // Step by step: what waits before it takes a touch does so while the finger is down.
        for step in (0..rests).step_by(20) {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis((rests - step).min(20)));
        }
        if from != to {
            app.window().dispatch_event(WindowEvent::PointerMoved { position: at(to) });
        }
        app.window().dispatch_event(WindowEvent::PointerReleased { position: at(to), button });
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
    }

    #[test]
    fn a_tap_opens_a_title_and_a_longer_touch_only_highlights_it() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let app = a_window();
        let wall = app.global::<Lib>();
        let title = |i: usize| LibItem { title: format!("{i}").into(), ..Default::default() };
        wall.set_items(Rc::new(VecModel::from((0..12).map(title).collect::<Vec<_>>())).into());
        wall.set_total(12);
        wall.set_mode(LibMode::Wall);
        let done: Rc<RefCell<Vec<String>>> = Rc::default();
        let note = |what: &str| {
            let (done, what) = (done.clone(), what.to_string());
            move || done.borrow_mut().push(what.clone())
        };
        wall.on_touch_title({
            let (done, weak) = (done.clone(), app.as_weak());
            move |i| {
                weak.unwrap().global::<Lib>().set_focus(i);
                done.borrow_mut().push(format!("title {i}"));
            }
        });
        wall.on_touch_open(note("open"));
        wall.on_touch_playing(note("now playing"));
        app.global::<crate::Control>().on_play_pause(note("pause"));
        let did = || std::mem::take(&mut *done.borrow_mut());

        // The first row, highlighted, is at 110; the second at 332; the words are from 564 on.
        finger(&app, (240.0, 434.0), 60, (240.0, 434.0));
        assert_eq!(did(), ["title 4", "open"], "one tap");
        wall.set_focus(0);
        finger(&app, (92.0, 212.0), 60, (92.0, 212.0));
        assert_eq!(did(), ["open"], "it was highlighted already");
        finger(&app, (388.0, 434.0), 700, (388.0, 434.0));
        assert_eq!(did(), ["title 5"], "held, it is only to be read about");
        wall.set_focus(1);
        finger(&app, (240.0, 500.0), 60, (240.0, 420.0));
        assert_eq!(did(), ["title 4"], "a drag scrolls by a row");
        wall.set_focus(1);
        finger(&app, (240.0, 700.0), 60, (240.0, 700.0));
        assert_eq!(did(), ["open"], "the words are about the highlighted one, whatever is under them");
        wall.set_focus(4);
        finger(&app, (240.0, 90.0), 60, (240.0, 90.0));
        assert_eq!(did(), Vec::<String>::new(), "nor does the heading play what is behind it");

        finger(&app, (400.0, 434.0), 60, (100.0, 434.0));
        finger(&app, (100.0, 434.0), 60, (400.0, 434.0));
        assert_eq!(did(), Vec::<String>::new(), "nor does a finger to the side open what is under it");
        wall.on_touch_back(note("back"));
        wall.set_can_go_back(true);
        finger(&app, (100.0, 434.0), 60, (400.0, 434.0));
        finger(&app, (400.0, 434.0), 60, (100.0, 434.0));
        assert_eq!(did(), ["back"], "to the right it leads back");
        wall.set_can_go_back(false);

        wall.set_playing(true);
        finger(&app, (200.0, 750.0), 60, (200.0, 750.0));
        finger(&app, (430.0, 750.0), 60, (430.0, 750.0));
        assert_eq!(did(), ["now playing", "pause"]);
        finger(&app, (240.0, 500.0), 60, (240.0, 500.0));
        assert_eq!(did(), ["open"], "the words have moved up for it");
    }

    pub(crate) fn a_window() -> AppWindow {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::PhysicalSize::new(480, 800));
        app.show().unwrap();
        app.global::<crate::Sys>().set_awake(true);
        app
    }

    #[test]
    fn a_tap_goes_to_a_channel_and_a_drag_moves_through_them() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let app = a_window();
        let lib = app.global::<Lib>();
        let channel = |i: usize| LibItem { title: format!("{i}").into(), rating: format!("{}", i + 1).into(), on: i == 2, ..Default::default() };
        lib.set_items(Rc::new(VecModel::from((0..20).map(channel).collect::<Vec<_>>())).into());
        lib.set_total(20);
        lib.set_channels(true);
        lib.set_mode(LibMode::Wall);
        let done: Rc<RefCell<Vec<String>>> = Rc::default();
        lib.on_touch_title({
            let (done, weak) = (done.clone(), app.as_weak());
            move |i| {
                weak.unwrap().global::<Lib>().set_focus(i);
                done.borrow_mut().push(format!("to {i}"));
            }
        });
        lib.on_touch_open({
            let done = done.clone();
            move || done.borrow_mut().push("go".into())
        });
        let did = || std::mem::take(&mut *done.borrow_mut());
        let tap = |y: f32| {
            finger(&app, (240.0, y), 60, (240.0, y));
            did()
        };
        let at_rest = || i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        // The first row is at 106, and each is 102 under the one before, the highlighted one 66 more.
        assert_eq!((tap(150.0), tap(265.0)), (vec!["go".to_string()], vec!["go".to_string()]), "the highlighted one");
        assert_eq!(tap(285.0), ["to 1", "go"]);
        at_rest();
        assert_eq!((tap(200.0), tap(480.0)), (vec!["to 0".to_string(), "go".into()], vec!["to 3".to_string(), "go".into()]), "over it, and under it");
        lib.set_focus(1);
        at_rest();
        assert_eq!(tap(80.0), Vec::<String>::new(), "the heading is no channel");
        assert_eq!(tap(700.0), ["to 5", "go"]);
        at_rest();
        // Two rows are left to be seen over the highlighted one.
        assert_eq!(tap(150.0), ["to 3", "go"]);
        at_rest();
        finger(&app, (240.0, 620.0), 700, (240.0, 620.0));
        assert_eq!(did(), ["to 5"], "held, it is only highlighted");
        at_rest();
        finger(&app, (240.0, 500.0), 60, (240.0, 396.0));
        assert_eq!(did(), ["to 7"], "a drag goes on");
        // While the large row is on its way, what is under the finger is what is seen there: a third of it is still at the top.
        lib.set_focus(0);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1000));
        did();
        lib.set_focus(1);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(40));
        assert_eq!(tap(212.0), ["to 0", "go"]);
        // What plays is marked among them, and takes no room at the foot.
        lib.set_focus(0);
        lib.set_playing(true);
        // The list has come to rest.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(tap(765.0), ["to 5", "go"]);
    }

    #[test]
    fn a_tap_opens_a_card_and_one_on_the_big_picture_what_that_is_about() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let app = a_window();
        let lib = app.global::<Lib>();
        let card = |i: usize| LibItem { title: format!("{i}").into(), ..Default::default() };
        lib.set_items(Rc::new(VecModel::from((0..11).map(card).collect::<Vec<_>>())).into());
        lib.set_total(11);
        lib.set_cards(true);
        lib.set_mode(LibMode::Wall);
        let done: Rc<RefCell<Vec<String>>> = Rc::default();
        lib.on_touch_title({
            let (done, weak) = (done.clone(), app.as_weak());
            move |i| {
                weak.unwrap().global::<Lib>().set_focus(i);
                done.borrow_mut().push(format!("card {i}"));
            }
        });
        lib.on_touch_open({
            let done = done.clone();
            move || done.borrow_mut().push("open".into())
        });
        let tap = |x: f32, y: f32| {
            finger(&app, (x, y), 60, (x, y));
            std::mem::take(&mut *done.borrow_mut())
        };

        // Two to a row, the first at 388 and each 130 under the one before.
        assert_eq!(tap(350.0, 440.0), ["card 1", "open"]);
        assert_eq!(tap(240.0, 200.0), ["open"], "the big picture is about the highlighted one");
        assert_eq!(tap(120.0, 80.0), Vec::<String>::new(), "the heading is not the picture's");
        assert_eq!(tap(120.0, 700.0), ["card 4", "open"]);
        // Of the six rows the highlighted third now stands in the middle.
        assert_eq!(tap(120.0, 440.0), ["card 2", "open"]);
        assert_eq!(tap(350.0, 700.0), ["card 5", "open"], "back at the top");
        lib.set_focus(10);
        assert_eq!(tap(350.0, 700.0), Vec::<String>::new(), "beside the last one there is nothing");
        assert_eq!(tap(350.0, 440.0), ["card 7", "open"]);
        lib.set_focus(4);
        finger(&app, (120.0, 440.0), 700, (120.0, 440.0));
        assert_eq!(std::mem::take(&mut *done.borrow_mut()), ["card 2"], "held, it is only highlighted");
        finger(&app, (120.0, 700.0), 60, (120.0, 610.0));
        assert_eq!(std::mem::take(&mut *done.borrow_mut()), ["card 4"], "a drag goes on by a row");
        lib.on_touch_back({
            let done = done.clone();
            move || done.borrow_mut().push("back".into())
        });
        for back in [false, true] {
            lib.set_can_go_back(back);
            finger(&app, (400.0, 440.0), 60, (100.0, 440.0));
            finger(&app, (100.0, 440.0), 60, (400.0, 440.0));
        }
        assert_eq!(std::mem::take(&mut *done.borrow_mut()), ["back"], "to the side it opens nothing, and to the right it leads back");

        // What plays takes the foot, and there is room for two rows over it.
        lib.set_playing(true);
        assert_eq!(tap(350.0, 440.0), ["card 5", "open"]);
        assert_eq!(tap(350.0, 640.0), ["card 7", "open"]);
    }

    #[test]
    fn the_big_picture_goes_on_by_itself_and_starts_over_with_the_highlight() {
        let app = a_window();
        let lib = app.global::<Lib>();
        lib.set_mode(LibMode::Wall);
        let scene = |of: &str, n: usize| r3cui_sdk::api::Scene { picture: format!("https://x/{of}{n}.webp?sig=a"), line: format!("{of}{n}") };
        let card = |of: &str| LibraryItem { scenes: (0..3).map(|n| scene(of, n)).collect(), ..Default::default() };
        let mut list = LibraryList { id: 7, revision: 0, heading: String::new(), count: String::new(), look: Look::Cards, items: vec![card("a"), card("b"), LibraryItem::default()] };
        // Told apart by how wide they are.
        let wide = |w: u32| LibraryPicture::new(w, 1);
        let pictures = Pictures::default();
        let here = |of: &str, n: usize, w: u32| pictures.queue().keep(Cut::Scene, &format!("https://x/{of}{n}.webp?sig=b"), wide(w));
        let up = || {
            let picture = if lib.get_scene_over_shown() { lib.get_scene_over() } else { lib.get_scene_under() };
            (lib.get_scene_line().to_string(), lib.get_scene(), picture.size().width)
        };
        let wait = |secs| i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(secs));

        scenes::highlight(&app, &list, 0, &pictures);
        assert_eq!((up(), lib.get_scenes()), (("a0".into(), 0, 0), 3), "the line at once, the picture as it comes");
        scenes::arrived(&app, 0, 0, Some(wide(10)));
        assert_eq!(up(), ("a0".into(), 0, 10));
        wait(6);
        assert_eq!(up(), ("a0".into(), 0, 10), "no other is here");
        here("a", 0, 10);
        here("a", 2, 12);
        wait(5);
        assert_eq!(up(), ("a2".into(), 2, 12), "past the one that is not");
        wait(5);
        assert_eq!(up(), ("a0".into(), 0, 10), "round again");

        // Read again: other links and another line, the same pictures.
        list.items[0].scenes = (0..3).map(|n| r3cui_sdk::api::Scene { picture: format!("https://x/a{n}.webp?sig=c"), line: format!("less of a{n}") }).collect();
        scenes::highlight(&app, &list, 0, &pictures);
        assert_eq!(up(), ("less of a0".into(), 0, 10), "goes on from where it was");

        app.global::<crate::Sys>().set_awake(false);
        wait(20);
        assert_eq!(up().1, 0, "it stands still while nobody can see it");
        app.global::<crate::Sys>().set_awake(true);

        wait(4);
        scenes::highlight(&app, &list, 1, &pictures);
        assert_eq!(up(), ("b0".into(), 0, 10), "the one before stays until the new one is here");
        scenes::arrived(&app, 0, 1, Some(wide(11)));
        assert_eq!(up().2, 10, "a late one of the card before is only kept");
        here("b", 0, 20);
        here("b", 1, 21);
        scenes::arrived(&app, 1, 0, Some(wide(20)));
        wait(4);
        assert_eq!(up(), ("b0".into(), 0, 20), "a new highlight has its full time");
        wait(2);
        assert_eq!(up(), ("b1".into(), 1, 21));

        scenes::highlight(&app, &list, 2, &pictures);
        assert_eq!((up(), lib.get_scenes()), ((String::new(), 0, 1), 0), "dark where there is nothing to show");
        scenes::highlight(&app, &list, 0, &pictures);
        assert_eq!(up().2, 10, "at once when it is here");
        scenes::off(&app);
        assert_eq!((lib.get_scene_over().size().width, lib.get_scene_under().size().width), (0, 0), "nothing is held on to");
        wait(20);
        assert_eq!(lib.get_scene_over().size().width, 0);
    }

    #[test]
    fn posters_are_fetched_nearest_first_and_once() {
        let poster = |i: usize| LibraryItem { poster: if i == 4 { String::new() } else { format!("https://x/{i}.webp?sig=a") }, ..Default::default() };
        let list = LibraryList { id: 7, revision: 0, heading: String::new(), count: String::new(), look: Look::Posters, items: (0..9).map(poster).collect() };
        let want = wanted(&list, 0..9, 5);
        assert_eq!(want.iter().map(|w| w.spot).collect::<Vec<_>>(), [5, 6, 3, 7, 2, 8, 1, 0].map(Spot::Entry), "and none for a title without one");
        let posters = Pictures::default();
        posters.queue().keep(Cut::Wall, "https://x/6.webp?sig=old", LibraryPicture::new(1, 1));
        posters.want((7, 0), want.clone());
        let next = |p: &Pictures| p.next().map(|(_, w, _)| w.spot);
        assert_eq!(next(&posters), Some(Spot::Entry(5)));
        posters.want((7, 0), want);
        assert_eq!(next(&posters), Some(Spot::Entry(3)), "5 is on its way, 6 is here under an older signature");
    }

    #[test]
    fn pictures_that_differ_after_the_question_mark_are_others() {
        let plex = |i: usize| format!("http://plex.test/photo/:/transcode?width=300&height=450&minSize=1&url=%2Flibrary%2F{i}%2Fthumb&X-Plex-Token=secret");
        let list = LibraryList { id: 1, revision: 0, heading: String::new(), count: String::new(), look: Look::Posters, items: (0..60).map(|i| LibraryItem { poster: plex(i), ..Default::default() }).collect() };
        let posters = Pictures::default();
        posters.want((1, 0), wanted(&list, 0..30, 0));
        let all: Vec<String> = (0..60).map(plex).collect();
        let there: Vec<&str> = all.iter().map(String::as_str).collect();
        assert_eq!(fetched(&posters, &there).0.len(), 30);
        posters.want((1, 0), wanted(&list, 30..60, 30));
        assert_eq!(fetched(&posters, &there).0.len(), 30, "each has its own");
        assert_eq!(posters.kept(Cut::Wall, &plex(41)).map(|p| p.width()), Some(42));
        for (signed, known) in [("a.webp?exp=1&sig=b", "a.webp"), ("a?X-Amz-Date=1&X-Amz-Signature=b&x-id=GetObject", "a"), ("a?token=b&expires=1&width=300", "a?width=300"), ("a?tag=b", "a?tag=b"), ("a", "a")] {
            assert_eq!(known_by(signed), known);
        }
    }

    /// Rows of channels, each with the addresses of its logo.
    fn channels(id: u64, logos: &[(&str, &str)]) -> LibraryList {
        let row = |(poster, or): &(&str, &str)| LibraryItem { poster: (*poster).into(), poster_else: (*or).into(), ..Default::default() };
        LibraryList { id, revision: 0, heading: String::new(), count: String::new(), look: Look::Channels, items: logos.iter().map(row).collect() }
    }

    /// Fetches all there is to fetch, where `there` are the addresses that lead somewhere. What was asked for, and who was told of
    /// what.
    fn fetched(p: &Pictures, there: &[&str]) -> (Vec<String>, Vec<(Spot, Option<u32>)>) {
        let (mut asked, mut told) = (Vec::new(), Vec::new());
        p.queue().fetchers = 1;
        while let Some((of, w, url)) = p.next() {
            // As wide as its place among them says.
            let picture = there.iter().position(|t| *t == url).map(|n| LibraryPicture::new(n as u32 + 1, 1));
            let spots = p.queue().done(of, w, &url, picture.as_ref().ok_or(false));
            told.extend(spots.into_iter().map(|spot| (spot, picture.as_ref().map(|p| p.width()))));
            asked.push(url);
        }
        (asked, told)
    }

    #[test]
    fn channels_that_share_a_logo_all_get_it() {
        let list = channels(1, &[("a", ""), ("a", ""), ("b", ""), ("a", "")]);
        let logos = Pictures::default();
        logos.want((1, 0), wanted(&list, 0..4, 0));
        // One is on its way as the user goes on, and more rows want it.
        let (of, w, url) = logos.next().unwrap();
        logos.want((1, 0), wanted(&list, 0..4, 1));
        logos.queue().fetchers = 2;
        assert_eq!(logos.next().map(|(_, w, _)| w.url).as_deref(), Some("b"), "nobody else asks for it meanwhile");
        assert!(logos.next().is_none() && logos.queue().fetchers == 1, "they are told by the one that does");
        let mut spots = logos.queue().done(of, w, &url, Ok(&LibraryPicture::new(1, 1)));
        spots.sort_by_key(|s| format!("{s:?}"));
        spots.dedup();
        assert_eq!(spots, [0, 1, 3].map(Spot::Entry));
        assert!(!logos.here(Cut::Logo, ["a", ""]).1);
        // The list goes while one is on its way, and the next list has it too.
        logos.want((2, 0), wanted(&channels(2, &[("c", "")]), 0..1, 0));
        let (of, w, url) = logos.next().unwrap();
        logos.want((3, 0), wanted(&channels(3, &[("x", ""), ("c", "")]), 0..2, 0));
        assert_eq!(logos.queue().done(of, w, &url, Ok(&LibraryPicture::new(1, 1))), [Spot::Entry(1)], "in the place it has there");
    }

    #[test]
    fn an_address_that_leads_nowhere_leaves_each_channel_its_other_one() {
        let list = channels(1, &[("dead", "one"), ("dead", "two"), ("dead", ""), ("dead", "gone")]);
        let logos = Pictures::default();
        logos.want((1, 0), wanted(&list, 0..4, 0));
        let (asked, told) = fetched(&logos, &["one", "two"]);
        assert_eq!(asked, ["dead", "one", "two", "gone"], "each once");
        let of = |i: usize| told.iter().filter(|(spot, _)| *spot == Spot::Entry(i)).map(|(_, picture)| *picture).collect::<Vec<_>>();
        assert_eq!([0, 1, 2, 3].map(of), [vec![Some(1)], vec![Some(2)], vec![None], vec![None]]);
        let here = |urls| { let (picture, awaited) = logos.here(Cut::Logo, urls); (picture.map(|p| p.width()), awaited) };
        assert_eq!((here(["dead", "one"]), here(["dead", "two"]), here(["dead", ""])), ((Some(1), false), (Some(2), false), (None, false)));
        logos.want((1, 0), wanted(&list, 0..4, 0));
        assert_eq!(fetched(&logos, &[]).0, [""; 0], "nothing is asked for again");
        logos.want((2, 0), wanted(&list, 0..4, 0));
        assert_eq!(fetched(&logos, &["dead"]).0, ["dead"], "but with another list, and one that is here is not");
        assert_eq!((here(["l?of=a", ""]), key(Cut::Logo, "l?token=a") == key(Cut::Logo, "l?token=b")), ((None, true), false));
    }

    #[test]
    fn a_net_that_was_away_does_not_leave_the_rows_bare() {
        let list = channels(1, &[("a", ""), ("b", "c")]);
        let logos = Pictures::default();
        logos.queue().fetchers = 20;
        let fails = |for_now: bool| {
            logos.want((1, 0), wanted(&list, 0..1, 0));
            let (of, w, url) = logos.next()?;
            logos.queue().done(of, w, &url, Err(for_now));
            Some(logos.queue().gone[&(Cut::Logo, url)].map(|again| again.saturating_duration_since(Instant::now()).as_secs() + 1))
        };
        let time_goes_by = || logos.queue().gone.values_mut().for_each(|again| *again = again.map(|_| Instant::now()));
        for wait in AGAIN {
            assert_eq!(fails(true), Some(Some(wait.as_secs())));
            assert_eq!(fails(true), None, "not before that");
            time_goes_by();
        }
        assert_eq!((fails(true), { time_goes_by(); fails(true) }), (Some(None), None), "and not for ever");
        // While it is tried again, the others come first.
        logos.want((2, 0), wanted(&list, 0..1, 0));
        let (of, w, url) = logos.next().unwrap();
        logos.queue().done(of, w, &url, Err(true));
        time_goes_by();
        logos.want((2, 0), wanted(&list, 0..2, 0));
        assert_eq!(logos.queue().want.iter().map(|w| w.url.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        // Not there at all is never tried again, and who has another address goes on to it.
        logos.want((3, 0), wanted(&list, 1..2, 1));
        let (of, w, url) = logos.next().unwrap();
        assert_eq!((url.as_str(), logos.queue().done(of, w, "b", Err(false))), ("b", vec![]));
        assert_eq!(logos.next().map(|(_, _, url)| url).as_deref(), Some("c"));
    }

    #[test]
    fn a_picture_on_its_way_finds_its_title_when_the_list_is_read_again() {
        let logos = Pictures::default();
        logos.want((1, 0), wanted(&channels(1, &[("a", ""), ("slow", ""), ("b", "")]), 0..3, 1));
        let (of, w, url) = logos.next().unwrap();
        assert_eq!(url, "slow");
        logos.want((1, 1), wanted(&channels(1, &[("a", ""), ("b", ""), ("slow", "")]), 0..3, 1));
        assert_eq!(logos.queue().done(of, w, &url, Ok(&LibraryPicture::new(1, 1))), [Spot::Entry(2)], "where it is now, and not where it was");
        // And one whose title has gone goes to nobody.
        logos.want((1, 1), wanted(&channels(1, &[("late", "")]), 0..1, 0));
        let (of, w, url) = logos.next().unwrap();
        logos.want((1, 2), wanted(&channels(1, &[("a", "")]), 0..1, 0));
        assert_eq!(logos.queue().done(of, w, &url, Ok(&LibraryPicture::new(1, 1))), []);
    }

    #[test]
    fn a_picture_that_had_to_go_is_fetched_again() {
        let list = channels(1, &[("a", "")]);
        let logos = Pictures::default();
        logos.want((1, 0), wanted(&list, 0..1, 0));
        assert_eq!(fetched(&logos, &["a"]).0, ["a"]);
        for i in 0..KEPT / (3 << 20) + 1 {
            logos.queue().keep(Cut::Wall, &format!("{i}"), LibraryPicture::new(1024, 1024));
        }
        logos.want((1, 0), wanted(&list, 0..1, 0));
        assert_eq!(fetched(&logos, &["a"]).0, ["a"]);
        // What is wanted again and again is not what has to go.
        for i in 0..KEPT / (3 << 20) + 1 {
            logos.queue().keep(Cut::Wall, &format!("again {i}"), LibraryPicture::new(1024, 1024));
            logos.want((1, 0), wanted(&list, 0..1, 0));
        }
        assert_eq!(fetched(&logos, &["a"]).0, [""; 0]);
    }

    #[test]
    fn over_cards_the_big_picture_comes_first() {
        let card = |i: usize| LibraryItem { poster: format!("{i}"), scenes: (0..i).map(|n| r3cui_sdk::api::Scene { picture: format!("{i}/{n}"), ..Default::default() }).collect(), ..Default::default() };
        let list = LibraryList { id: 7, revision: 0, heading: String::new(), count: String::new(), look: Look::Cards, items: (0..4).map(card).collect() };
        let want: Vec<String> = wanted(&list, 0..4, 3).into_iter().map(|w| w.url).collect();
        assert_eq!(want, ["3/0", "3", "2", "1", "0", "2/0", "1/0", "3/1", "3/2"], "then the cards, what the next key shows, and what follows by itself");
        assert_eq!(wanted(&list, 0..0, 0), [], "an empty list");
        let pictures = Pictures::default();
        pictures.queue().keep(Cut::Card, "3/0", LibraryPicture::new(1, 1));
        assert!(pictures.kept(Cut::Card, "3/0").is_some() && pictures.kept(Cut::Scene, "3/0").is_none(), "one picture, cut in two ways");
    }

    #[test]
    fn the_longest_unused_pictures_go_first() {
        let mut q = Queue::default();
        let mib = || LibraryPicture::new(1024, 1024);
        let most = KEPT / (3 << 20);
        for i in 0..most + 5 {
            q.keep(Cut::Wall, &format!("{i}"), mib());
        }
        let here = |q: &Queue, i: usize| q.kept.contains_key(&(Cut::Wall, i.to_string()));
        assert_eq!((q.kept.len(), q.bytes, here(&q, 4), here(&q, 5)), (most, most * (3 << 20), false, true));
        q.keep(Cut::Wall, "5", mib());
        q.keep(Cut::Wall, "new", mib());
        assert_eq!((q.kept.len(), q.bytes, here(&q, 5), here(&q, 6)), (most, most * (3 << 20), true, false), "one that came again counts once, and as just used");
    }
}
