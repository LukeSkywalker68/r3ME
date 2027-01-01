//! Typing on the TV box: opens the keyboard here as a text field gets the focus there, and keeps what was searched for, to offer
//! it again. What was typed anywhere else is never kept.

use crate::app::UiAction;
use crate::view::screen::Screen;
use crate::view::ui;
use crate::{AppWindow, Home, HomeView, InputKind, Kb, KbPurpose, Nav, PageId, Pages, Prefs, Sys, Typing};
use r3cui_sdk::api::{self, FieldSort, TextField, TypingIntent};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub(crate) const FILE: &str = "searches.json";
/// So many searches are offered, the latest first, and no shorter ones.
const OFFERED: usize = 8;
const SHORTEST: usize = 2;
/// What the box says of the text so soon after a letter was typed here may be from before it.
const SETTLES: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct State {
    dir: PathBuf,
    earlier: Vec<String>,
    field: Option<TextField>,
    /// The id of the last one there was: it is not new as it comes back, such as after the remote slept.
    last: u32,
    /// All the text on the keyboard here.
    here: String,
    /// Looks once more as the letters have settled.
    later: slint::Timer,
    /// What is typed into a field to search with, until the keyboard goes.
    search: Option<String>,
    typed_at: Option<Instant>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Puts a search before the others, in place of the same one from before.
fn put_first(earlier: &mut Vec<String>, search: &str) -> bool {
    let search = search.split_whitespace().collect::<Vec<_>>().join(" ");
    if search.chars().count() < SHORTEST {
        return false;
    }
    earlier.retain(|e| e.to_lowercase() != search.to_lowercase());
    earlier.insert(0, search);
    earlier.truncate(OFFERED);
    true
}

fn load(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(FILE)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn save(dir: &Path, earlier: &[String]) {
    let kept = if earlier.is_empty() { crate::app::session::forget(&dir.join(FILE)) } else { serde_json::to_vec(earlier).map_err(std::io::Error::other).and_then(|all| std::fs::write(dir.join(FILE), all)) };
    if let Err(e) = kept {
        tracing::warn!("the earlier searches: {e}");
    }
}

pub(crate) fn listen(app: &AppWindow, dir: PathBuf, actions: &mpsc::UnboundedSender<UiAction>) {
    let g = app.global::<Typing>();
    reload(app, &dir);
    let (weak, to) = (app.as_weak(), actions.clone());
    g.on_open(move || {
        let Some(app) = weak.upgrade() else { return };
        let _ = to.send(UiAction::Type(TypingIntent::Begin));
        let field = STATE.with_borrow(|s| s.field.clone());
        open(&app, field.as_ref());
    });
    let weak = app.as_weak();
    g.on_ended(move || {
        if let Some(app) = weak.upgrade() {
            ended(&app);
        }
    });
    let weak = app.as_weak();
    g.on_forget(move || {
        let Some(app) = weak.upgrade() else { return };
        STATE.with_borrow_mut(|s| {
            s.earlier.clear();
            save(&s.dir, &s.earlier);
        });
        app.global::<Typing>().set_has_earlier(false);
    });
}

/// Reads the searches kept in `dir`: as the app starts, and after they were erased there.
pub(crate) fn reload(app: &AppWindow, dir: &Path) {
    let has = STATE.with_borrow_mut(|s| {
        (s.dir, s.earlier) = (dir.into(), load(dir));
        !s.earlier.is_empty()
    });
    app.global::<Typing>().set_has_earlier(has);
}

/// Shows what can be typed on the box of the input on now.
pub(crate) fn show(weak: &slint::Weak<AppWindow>, typing: Option<api::Typing>) {
    ui(weak, move |app| take(&app, typing.unwrap_or_default()));
}

fn is_open(app: &AppWindow) -> bool {
    app.on_page(PageId::Keyboard) && app.global::<Kb>().get_purpose() == KbPurpose::Tv
}

fn take(app: &AppWindow, typing: api::Typing) {
    let g = app.global::<Typing>();
    g.set_blind(typing.blind);
    let id = typing.field.as_ref().map_or(0, |f| f.id);
    let is_gone = id == 0 && g.get_field() != 0;
    g.set_field(id as i32);
    let is_new = STATE.with_borrow_mut(|s| {
        s.field.clone_from(&typing.field);
        id != 0 && std::mem::replace(&mut s.last, id) != id
    });
    match &typing.field {
        Some(field) if is_open(app) && open_for(app) != id => {
            ended(app);
            open(app, Some(field));
        }
        Some(field) if is_new => {
            // Only over what plays, and only for who sees it: who looks through a library here wants nothing of the TV's.
            let (nav, pages) = (app.global::<Nav>(), app.global::<Pages>());
            let looks_through = app.global::<Home>().get_view() == HomeView::Wall || pages.get_page() == pages.get_of_library();
            let on_stage = (app.on_page(PageId::Home) || nav.get_at_rest()) && !looks_through && app.global::<Sys>().get_lit() && !nav.get_held();
            if app.global::<Prefs>().get_types_itself() && on_stage {
                open(app, Some(field));
            }
        }
        Some(_) => follow(app),
        None if is_gone && is_open(app) && open_for(app) != 0 => {
            ended(app);
            app.global::<Nav>().invoke_leave();
        }
        None => {}
    }
}

/// The field the keyboard is open for, 0 for none.
pub(crate) fn open_for(app: &AppWindow) -> u32 {
    app.global::<Typing>().get_open_for() as u32
}

/// Takes over what was changed on the TV itself.
fn follow(app: &AppWindow) {
    if !is_open(app) {
        return;
    }
    let there = STATE.with_borrow_mut(|s| {
        let field = s.field.as_ref().filter(|field| field.text != s.here)?;
        // One for a password says it is empty, or has dots. Which one that is not every TV tells.
        if field.sort == FieldSort::Password || field.sort == FieldSort::Unknown && field.text.is_empty() {
            return None;
        }
        if let Some(left) = s.typed_at.and_then(|at| SETTLES.checked_sub(at.elapsed())) {
            let weak = app.as_weak();
            s.later.start(slint::TimerMode::SingleShot, left + Duration::from_millis(1), move || if let Some(app) = weak.upgrade() { follow(&app) });
            return None;
        }
        s.here.clone_from(&field.text);
        Some(field.text.clone())
    });
    if let Some(text) = there {
        app.global::<Kb>().invoke_changed_there(text.into());
    }
}

/// Opens the keyboard for this field, or for an app that does not tell of its own.
fn open(app: &AppWindow, field: Option<&TextField>) {
    let sort = field.map_or(FieldSort::Unknown, |f| f.sort);
    let kb = app.global::<Kb>();
    let named = field.map(|f| f.hint.as_str()).filter(|hint| !hint.is_empty());
    kb.set_title(match sort {
        FieldSort::Password => named.unwrap_or(i18n::tr("Password")).into(),
        FieldSort::Search => named.unwrap_or(i18n::tr("Search")).into(),
        _ => named.unwrap_or(i18n::tr("Type on the TV")).into(),
    });
    kb.set_caption(match sort {
        FieldSort::Password => i18n::tr("Goes to the TV. The remote does not keep it.").into(),
        _ => i18n::tr("Appears on the TV as you type").into(),
    });
    let offers = sort == FieldSort::Search && app.global::<Prefs>().get_keeps_searches();
    let earlier: Vec<SharedString> = STATE.with_borrow_mut(|s| {
        (s.search, s.typed_at) = (None, None);
        s.here = field.map(|f| f.text.clone()).unwrap_or_default();
        s.earlier.iter().filter(|_| offers).map(|e| e.as_str().into()).collect()
    });
    kb.set_earlier(ModelRc::new(VecModel::from(earlier)));
    kb.set_purpose(KbPurpose::Tv);
    kb.set_kind(if sort == FieldSort::Password { InputKind::Password } else { InputKind::Text });
    kb.set_searches(sort == FieldSort::Search);
    app.global::<Typing>().set_open_for(field.map_or(0, |f| f.id as i32));
    kb.invoke_start(field.map(|f| f.text.as_str()).unwrap_or_default().into());
    app.go_to(PageId::Keyboard, 0);
}

/// Something was typed here: this is all the text now.
pub(crate) fn typed(text: &str) {
    STATE.with_borrow_mut(|s| {
        s.typed_at = Some(Instant::now());
        s.here = text.into();
        if s.field.as_ref().is_some_and(|f| f.sort == FieldSort::Search) {
            s.search = Some(text.into());
        }
    });
}

/// The keyboard goes, or is for another field next: what was searched for with it is kept, if the user wants that.
fn ended(app: &AppWindow) {
    let keeps = app.global::<Prefs>().get_keeps_searches();
    let has = STATE.with_borrow_mut(|s| {
        let search = s.search.take().filter(|_| keeps);
        if search.is_some_and(|search| put_first(&mut s.earlier, &search)) {
            save(&s.dir, &s.earlier);
        }
        !s.earlier.is_empty()
    });
    app.global::<Typing>().set_has_earlier(has);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::library::tests::a_window;
    use slint::Model as _;

    fn field(id: u32, sort: FieldSort, text: &str) -> api::Typing {
        api::Typing { field: Some(TextField { id, text: text.into(), hint: String::new(), sort }), blind: true }
    }

    fn a_place(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("r3cui-typing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The window with its keyboard, and what it tells the TV.
    fn a_remote(dir: &Path) -> (AppWindow, mpsc::UnboundedReceiver<UiAction>) {
        let app = a_window();
        let (tx, rx) = mpsc::unbounded_channel();
        crate::input::wire_keyboard(&app, tx.clone());
        listen(&app, dir.into(), &tx);
        crate::view::apply(&app, &crate::app::model::Model { awake: true, power_on: true, ..Default::default() });
        app.go_to(PageId::Home, 0);
        (app, rx)
    }

    fn told(rx: &mut mpsc::UnboundedReceiver<UiAction>) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|a| match a { UiAction::Type(TypingIntent::Text(to, text)) => Some(format!("{to}:{text}")), UiAction::Type(TypingIntent::Enter(to)) => Some(format!("{to}!")), UiAction::Type(intent) => Some(format!("{intent:?}")), _ => None }).collect()
    }

    /// Touches the key with this on it.
    fn touch(app: &AppWindow, label: &str) {
        let kb = app.global::<Kb>();
        let at = kb.get_keys().iter().position(|k| k.label == label).unwrap_or_else(|| panic!("no key {label:?}"));
        kb.invoke_tap(at as i32);
    }

    #[test]
    fn the_keyboard_comes_and_goes_with_the_field_on_the_tv() {
        let dir = a_place("field");
        let (app, mut rx) = a_remote(&dir);
        let kb = app.global::<Kb>();
        take(&app, field(1, FieldSort::Search, "up"));
        assert!(is_open(&app) && kb.get_text() == "up");
        touch(&app, "s");
        touch(&app, "space");
        assert_eq!(told(&mut rx), ["1:ups", "1:ups "], "each letter as it is typed");
        take(&app, field(1, FieldSort::Search, "u"));
        assert_eq!(kb.get_text(), "ups ", "that is from before the last one");
        // A password is another field: nothing of it is offered later.
        take(&app, field(2, FieldSort::Password, ""));
        assert_eq!((kb.get_text().as_str(), kb.get_has_eye()), ("", true));
        touch(&app, "x");
        assert_eq!((kb.get_text().as_str(), told(&mut rx)), ("•", vec!["2:x".to_string()]));
        touch(&app, "Done");
        assert!(app.on_page(PageId::Home));
        assert_eq!(told(&mut rx), ["2!"]);
        take(&app, api::Typing::default());
        take(&app, field(3, FieldSort::Search, ""));
        assert_eq!(kb.get_quick().iter().map(|q| q.label.to_string()).collect::<Vec<_>>(), ["ups"]);
        kb.invoke_tap_quick(0);
        assert_eq!((kb.get_text().as_str(), told(&mut rx)), ("ups", vec!["3:ups".to_string()]));
        take(&app, api::Typing::default());
        assert!(app.on_page(PageId::Home), "the field is gone");
        assert_eq!(load(&dir), ["ups"]);
        app.global::<Typing>().invoke_forget();
        assert!(!dir.join(FILE).exists() && !app.global::<Typing>().get_has_earlier());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn it_opens_by_itself_only_where_that_is_wanted() {
        let dir = a_place("button");
        let (app, mut rx) = a_remote(&dir);
        app.global::<Prefs>().set_types_itself(false);
        take(&app, field(1, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Home));
        app.global::<Typing>().invoke_open();
        assert!(is_open(&app));
        app.global::<Nav>().invoke_back();
        assert!(app.on_page(PageId::Home));
        // In the menu it does not get in the way, and the one the user left does not come again.
        app.global::<Prefs>().set_types_itself(true);
        app.go_to(PageId::Menu, 0);
        take(&app, field(2, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Menu));
        app.go_to(PageId::Home, 0);
        take(&app, field(2, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Home));
        // Nor as the remote wakes up and finds it again.
        take(&app, api::Typing::default());
        take(&app, field(2, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Home));
        // Nor over a library.
        app.global::<crate::Lib>().set_mode(crate::LibMode::Wall);
        take(&app, field(3, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Home));
        app.global::<crate::Lib>().set_mode(crate::LibMode::Off);
        let pages = app.global::<Pages>();
        pages.set_has_library(true);
        pages.set_page(pages.get_of_library());
        take(&app, field(4, FieldSort::Plain, ""));
        assert!(app.on_page(PageId::Home));
        pages.set_page(0);
        // An app that tells of no field: the button alone opens it, and it stays.
        take(&app, api::Typing { field: None, blind: true });
        told(&mut rx);
        app.global::<Typing>().invoke_open();
        touch(&app, "a");
        take(&app, api::Typing { field: None, blind: true });
        assert!(is_open(&app));
        assert_eq!(told(&mut rx), ["Begin", "0:a"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_changed_on_the_tv_comes_here_and_an_answer_from_before_does_not() {
        let dir = a_place("there");
        let (app, mut rx) = a_remote(&dir);
        let kb = app.global::<Kb>();
        let long = "long ".repeat(80);
        take(&app, field(1, FieldSort::Plain, &long));
        touch(&app, "s");
        assert_eq!(told(&mut rx), [format!("1:{long}s")], "all of it, or the rest would be gone there");
        take(&app, field(1, FieldSort::Plain, "corrected"));
        assert_eq!(kb.get_text(), format!("{long}s"), "so soon that is from before");
        let settles = || { STATE.with_borrow_mut(|s| s.typed_at = s.typed_at.and_then(|at| at.checked_sub(SETTLES))); i_slint_backend_testing::mock_elapsed_time(SETTLES + Duration::from_millis(10)) };
        settles();
        assert_eq!((kb.get_text().as_str(), told(&mut rx).len()), ("corrected", 0), "without one more word from the TV, and it is not told that");
        // It says nothing new, and the keyboard has what it has.
        touch(&app, "s");
        settles();
        take(&app, field(1, FieldSort::Plain, "corrected"));
        assert_eq!(kb.get_text(), "corrected");
        // One that hides what is in it takes nothing away here.
        for (id, sort) in [(2, FieldSort::Unknown), (3, FieldSort::Password)] {
            take(&app, field(id, sort, ""));
            touch(&app, "x");
            settles();
            take(&app, field(id, sort, ""));
            touch(&app, "y");
            assert_eq!(told(&mut rx).last(), Some(&format!("{id}:xy")));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_latest_searches_are_kept_once_each() {
        let mut all = Vec::new();
        for n in 0..12 {
            assert!(put_first(&mut all, &format!("film {n}")));
        }
        assert!(put_first(&mut all, "  Film   9 ") && !put_first(&mut all, "x") && !put_first(&mut all, "   "));
        assert_eq!((all.len(), all[0].as_str(), all[1].as_str()), (OFFERED, "Film 9", "film 11"));
    }
}
