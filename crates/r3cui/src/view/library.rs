//! The library wall on screen: the list a UI driver publishes. A library can hold thousands of titles, so only the ones
//! around the highlight are given to the window, and their posters are fetched nearest first as it moves.

use slint::ComponentHandle;
use crate::art::WallPoster;
use crate::Lib;
use crate::view::stage::{library_stage, reveal_library};
use crate::view::ui;
use crate::{AppWindow, LibItem, LibMode};
use r3cui_sdk::api::{Library, LibraryItem, LibraryList};
use slint::{Model as _, VecModel};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Posters per row on the wall.
const COLUMNS: usize = 3;
/// Rows given to the window over and under the highlighted one: more than it shows, so the wall can scroll to the next
/// row before its titles change.
const ROWS_OVER: usize = 4;
const ROWS_UNDER: usize = 9;
/// Posters fetched at a time. A server across the internet takes a while over each.
const FETCHERS: usize = 4;
/// Posters kept for when their titles come back on the wall, at 83 KB each.
const KEPT: usize = 160;

pub(crate) struct Wall {
    weak: slint::Weak<AppWindow>,
    shown: Option<Library>,
    posters: Posters,
}

impl Wall {
    pub(crate) fn new(weak: slint::Weak<AppWindow>) -> Self {
        Self { weak, shown: None, posters: Posters::default() }
    }

    pub(crate) fn show(&mut self, next: Option<&Library>) {
        if self.shown.as_ref() == next {
            return;
        }
        let Some(lib) = next else {
            self.shown = None;
            self.posters.want(0, VecDeque::new());
            ui(&self.weak, |app| library_stage(&app, LibMode::Off));
            return;
        };
        let same_list = self.shown.as_ref().is_some_and(|s| s.list.id == lib.list.id);
        let same_titles = same_list && self.shown.as_ref().is_some_and(|s| s.list == lib.list);
        let window = window(lib.focus, lib.list.items.len());
        let (list, posters) = (lib.list.clone(), self.posters.clone());
        let (at, notice, back, titles) = (lib.focus, lib.notice.clone(), lib.back, window.clone());
        ui(&self.weak, move |app| {
            put(&app, &list, titles, &posters, same_list, same_titles);
            let g = app.global::<Lib>();
            g.set_focus(at as i32);
            g.set_notice(notice.into());
            g.set_can_go_back(back);
            library_stage(&app, LibMode::Wall);
        });
        self.posters.want(lib.list.id, nearest(&lib.list, window, at));
        self.posters.fetch(&self.weak);
        self.shown = Some(lib.clone());
    }
}

/// The titles the window gets while `at` is highlighted: whole rows.
fn window(at: usize, len: usize) -> Range<usize> {
    let row = at / COLUMNS;
    let first = row.saturating_sub(ROWS_OVER) * COLUMNS;
    first.min(len)..((row + ROWS_UNDER + 1) * COLUMNS).min(len)
}

/// The posters of `window`, the ones nearest the highlight first.
fn nearest(list: &LibraryList, window: Range<usize>, at: usize) -> VecDeque<(usize, String)> {
    let mut want: Vec<usize> = window.filter(|i| !list.items[*i].poster.is_empty()).collect();
    want.sort_by_key(|i| i.abs_diff(at));
    want.into_iter().map(|i| (i, list.items[i].poster.clone())).collect()
}

/// Gives the window its titles. Moving on within a list, the rows both windows have stay as they are.
fn put(app: &AppWindow, list: &LibraryList, window: Range<usize>, posters: &Posters, same_list: bool, same_titles: bool) {
    let g = app.global::<Lib>();
    let row = |i: usize| {
        let e = &list.items[i];
        let poster = posters.kept(&e.poster);
        let awaited = !e.poster.is_empty() && poster.is_none();
        LibItem { awaited, ..item(e, poster.map(slint::Image::from_rgb8).unwrap_or_default()) }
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
            if !same_titles {
                for i in kept {
                    rows.set_row_data(i - window.start, row(i));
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
    }
}

/// The posters to fetch, and those here already.
#[derive(Clone, Default)]
struct Posters(Arc<Mutex<Queue>>);

#[derive(Default)]
struct Queue {
    /// The list the queue is for.
    list: u64,
    want: VecDeque<(usize, String)>,
    /// Being fetched, or not to be had: not asked for again while the list is up.
    asked: HashSet<String>,
    fetchers: usize,
    kept: HashMap<String, WallPoster>,
    /// The kept ones, the longest unused first.
    order: VecDeque<String>,
}

/// What a poster is known by: a signed address changes with every reading of its list, its path does not.
fn key(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

impl Queue {
    fn keep(&mut self, url: &str, poster: WallPoster) {
        let key = key(url);
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
        self.kept.insert(key.to_string(), poster);
        while self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.kept.remove(&old);
            }
        }
    }
}

impl Posters {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn kept(&self, url: &str) -> Option<WallPoster> {
        if url.is_empty() {
            return None;
        }
        self.queue().kept.get(key(url)).cloned()
    }

    /// What to fetch from here on, in place of what was still to come.
    fn want(&self, list: u64, want: VecDeque<(usize, String)>) {
        let mut q = self.queue();
        if q.list != list {
            (q.list, q.asked) = (list, HashSet::new());
        }
        q.want = want;
        let q = &mut *q;
        q.want.retain(|(_, url)| !q.kept.contains_key(key(url)) && !q.asked.contains(url));
    }

    /// Fetches what is wanted on tokio's blocking pool, until nothing is.
    fn fetch(&self, weak: &slint::Weak<AppWindow>) {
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
                while let Some((list, i, url)) = this.next() {
                    match crate::art::fetch_image(&url) {
                        Ok(img) => {
                            let poster = crate::art::wall_poster_pixels(&img);
                            this.queue().keep(&url, poster.clone());
                            let queue = this.clone();
                            ui(&weak, move |app| {
                                if queue.queue().list == list {
                                    arrived(&app, i, Some(poster));
                                }
                            });
                        }
                        Err(e) => {
                            tracing::debug!("library poster {}: {e:#}", crate::art::shown(&url));
                            let queue = this.clone();
                            ui(&weak, move |app| {
                                if queue.queue().list == list {
                                    arrived(&app, i, None);
                                }
                            });
                        }
                    }
                }
            });
        }
    }

    /// The next one to fetch; `None` ends the fetcher that asks.
    fn next(&self) -> Option<(u64, usize, String)> {
        let mut q = self.queue();
        let Some((i, url)) = q.want.pop_front() else {
            q.fetchers -= 1;
            return None;
        };
        q.asked.insert(url.clone());
        Some((q.list, i, url))
    }
}

/// A title's poster is here, or not to be had.
fn arrived(app: &AppWindow, i: usize, poster: Option<WallPoster>) {
    let g = app.global::<Lib>();
    let items = g.get_items();
    let Some(n) = i.checked_sub(g.get_first() as usize) else { return };
    if let Some(mut row) = items.row_data(n) {
        row.awaited = false;
        if let Some(poster) = poster {
            row.poster = slint::Image::from_rgb8(poster);
        }
        items.set_row_data(n, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_whole_rows_around_the_highlight() {
        assert_eq!(window(0, 240), 0..30);
        assert_eq!(window(100, 240), 87..129);
        assert_eq!(window(239, 240), 225..240);
        assert_eq!(window(0, 2), 0..2);
        assert_eq!(window(0, 0), 0..0);
    }

    /// A finger on the window: where it goes down, how long it rests, and where it is let go.
    fn finger(app: &AppWindow, from: (f32, f32), rests: u64, to: (f32, f32)) {
        use slint::platform::{PointerEventButton, WindowEvent};
        let at = |(x, y)| slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(from), button });
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(rests));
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
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::PhysicalSize::new(480, 800));
        app.show().unwrap();
        app.global::<crate::Sys>().set_awake(true);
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

        wall.set_playing(true);
        finger(&app, (200.0, 750.0), 60, (200.0, 750.0));
        finger(&app, (430.0, 750.0), 60, (430.0, 750.0));
        assert_eq!(did(), ["now playing", "pause"]);
        finger(&app, (240.0, 500.0), 60, (240.0, 500.0));
        assert_eq!(did(), ["open"], "the words have moved up for it");
    }

    #[test]
    fn posters_are_fetched_nearest_first_and_once() {
        let poster = |i: usize| LibraryItem { poster: if i == 4 { String::new() } else { format!("https://x/{i}.webp?sig=a") }, ..Default::default() };
        let list = LibraryList { id: 7, revision: 0, heading: String::new(), count: String::new(), items: (0..9).map(poster).collect() };
        let want = nearest(&list, 0..9, 5);
        assert_eq!(want.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [5, 6, 3, 7, 2, 8, 1, 0], "and none for a title without one");
        let posters = Posters::default();
        posters.queue().keep("https://x/6.webp?sig=old", WallPoster::new(1, 1));
        posters.want(7, want.clone());
        let next = |p: &Posters| p.queue().want.front().map(|(i, _)| *i);
        assert_eq!(next(&posters), Some(5));
        posters.queue().fetchers = 1;
        assert_eq!(posters.next().unwrap().1, 5);
        posters.want(7, want.clone());
        assert_eq!(next(&posters), Some(3), "5 is on its way, 6 is here under an older signature");
        posters.want(8, want);
        assert_eq!(next(&posters), Some(5), "another list starts over");
    }

    #[test]
    fn the_longest_unused_posters_go_first() {
        let mut q = Queue::default();
        for i in 0..KEPT + 5 {
            q.keep(&format!("{i}"), WallPoster::new(1, 1));
        }
        assert_eq!((q.kept.len(), q.kept.contains_key("4"), q.kept.contains_key("5")), (KEPT, false, true));
    }
}
