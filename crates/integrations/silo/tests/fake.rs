//! The driver against the made-up server: everything a user does with it.

use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::testing::{entry, until};
use silo::driver::{field, Silo, SPEC};
use silo::lan::testing::FakeTv;
use silo::testing::{FakeSilo, Film, Shelf, FILMS, IDENTITY, REFRESH, TV};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

fn driver(fake: &FakeSilo, more: &[(&str, &str)]) -> Silo {
    let address = fake.address();
    let mut fields = vec![(field::SERVER, address.as_str()), (field::SESSION, REFRESH)];
    fields.extend(more);
    Silo::start(&entry(&SPEC, &fields))
}

/// Connected and on screen, with the first list up.
async fn shown(fake: &FakeSilo, more: &[(&str, &str)]) -> (Silo, UiPort, watch::Receiver<Stage>) {
    let silo = driver(fake, more);
    until(&mut silo.status(), |s| s.health == Health::Up).await;
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some()).await;
    (silo, ui, stage)
}

fn titles(s: &Stage) -> Vec<String> {
    s.library.as_ref().unwrap().list.items.iter().map(|i| i.title.clone()).collect()
}

fn heading(s: &Stage) -> &str {
    s.library.as_ref().map_or("", |l| l.list.heading.as_str())
}

fn press(silo: &Silo, keys: &[RemoteKey]) {
    for key in keys {
        silo.remote().unwrap().send(*key).unwrap();
    }
}

async fn eventually(what: &str, ok: impl Fn() -> bool) {
    r3cui_sdk::ws::testing::eventually(what, || std::future::ready(ok())).await;
}

#[tokio::test]
async fn setting_up_goes_from_no_address_to_a_code_to_signed_in() {
    assert_eq!(Silo::start(&entry(&SPEC, &[])).status().borrow().word(), "Address missing");
    let fake = FakeSilo::start().await;
    let silo = Silo::start(&entry(&SPEC, &[(field::SERVER, &fake.address())]));
    assert_eq!(silo.status().borrow().health, Health::NotPaired);
    let Ok(mut pairer) = silo.pair().unwrap().await else { panic!("the server gives a code") };
    let shown = pairer.shown().unwrap();
    assert_eq!((shown.code.as_str(), shown.link), ("4821 7730", format!("{}/activate?code=48217730", fake.address())));
    fake.approve();
    let paired = pairer.finish("").await.unwrap();
    assert_eq!(paired[0], (field::SESSION, REFRESH.to_string()));
    assert_eq!(paired[1].0, field::DEVICE);
    drop(pairer);
    let fields: Vec<(&str, &str)> = paired.iter().map(|(k, v)| (*k, v.as_str())).chain([(field::SERVER, fake.address().leak() as &str)]).collect();
    until(&mut Silo::start(&entry(&SPEC, &fields)).status(), |s| s.health == Health::Up).await;
    assert_eq!(fake.called("cancel"), 0, "an approved code is not withdrawn");
}

#[tokio::test]
async fn a_sign_in_given_up_withdraws_its_code() {
    let fake = FakeSilo::start().await;
    let silo = Silo::start(&entry(&SPEC, &[(field::SERVER, &fake.address())]));
    drop(silo.pair().unwrap().await.ok().unwrap());
    eventually("the cancel", || fake.called("/auth/device/cancel") == 1).await;
}

#[tokio::test]
async fn the_library_opens_from_the_first_list_down_to_a_film_that_plays_on_the_tv() {
    let fake = FakeSilo::start().await;
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    assert_eq!(titles(&stage.borrow()), ["Continue watching", "Movies", "TV Shows"], "no books, and no empty watchlist");
    assert_eq!(stage.borrow().library.as_ref().unwrap().list.items[1].meta, "240 movies");
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    let s = until(&mut stage, |s| heading(s) == "MOVIES").await;
    let lib = s.library.unwrap();
    assert_eq!((lib.list.items.len(), lib.back, lib.list.count.as_str(), lib.list.look), (FILMS, true, "240 movies", Look::Posters));
    press(&silo, &[RemoteKey::Down, RemoteKey::Right, RemoteKey::Select]);
    let s = until(&mut stage, |s| s.media.is_some()).await;
    let m = s.media.unwrap();
    assert!(s.library.is_none(), "the wall gives way to Now Playing");
    assert_eq!((m.title.as_str(), m.position.as_secs(), m.paused), ("A004", 1800, false), "from where it was left");
    assert_eq!(m.total, Duration::from_secs(94 * 60));
    assert_eq!((m.audio.len(), m.audio_current, m.format.as_str()), (2, Some(0), "truehd Atmos 8 channels"));
    assert_eq!(fake.acted_as(), "p1", "the household's main profile");
}

#[tokio::test]
async fn the_first_list_is_cards_under_the_newest_of_each() {
    let film = |title: &str, library: &str, file: &str, wide: &str| Film { title: title.into(), year: 2016, minutes: 100, library: library.into(), file: file.into(), wide: wide.into(), ..Default::default() };
    let shelf = |id: &str, name: &str, kind: &str, picture: &str| Shelf { id: id.into(), name: name.into(), kind: kind.into(), picture: picture.into() };
    let mut films: Vec<Film> = ["A", "B", "C", "D", "E", "F", "G"].map(|t| film(t, "1", "", &format!("{t}.jpg"))).into();
    films[1].wide = String::new();
    films.extend([film("K1", "4", "k1.jpg", "k1-wide.jpg"), film("K2", "4", "k2.jpg", "k2-wide.jpg")]);
    let fake = FakeSilo::at("127.0.0.1:0", films, None).await.unwrap();
    fake.stock(vec![shelf("1", "Movies", "movies", "movies.jpg"), shelf("4", "Kids", "movies", ""), shelf("5", "Nothing yet", "series", "")], vec![Film { title: "Severance".into(), wide: "severance.jpg".into(), library: "2".into(), ..Default::default() }]);
    fake.watch_later(1);
    let (_silo, _ui, stage) = shown(&fake, &[]).await;
    let list = stage.borrow().library.as_ref().unwrap().list.clone();
    assert_eq!((list.look, list.items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>()), (Look::Cards, vec!["Continue watching", "Movies", "Kids", "Nothing yet", "Watchlist"]));
    let picture = |file: &str| format!("{}/pictures/{file}", fake.address());
    let lines = |i: usize| list.items[i].scenes.iter().map(|s| s.line.as_str()).collect::<Vec<_>>();
    let [started, movies, kids, nothing, watchlist] = [0, 1, 2, 3, 4].map(|i| &list.items[i]);
    assert_eq!((movies.poster.as_str(), movies.named, movies.meta.as_str()), (picture("movies.jpg").as_str(), false, "7 movies"), "its own picture says what it is");
    assert_eq!(lines(1), ["New: A (2016)", "New: C (2016)", "New: D (2016)", "New: E (2016)"], "of the five newest the ones with a wide picture");
    assert_eq!(movies.scenes[1].picture, picture("C.jpg"));
    assert_eq!((kids.poster.as_str(), kids.named), (picture("k1-wide.jpg").as_str(), true), "without one, its newest title's, and its name");
    assert_eq!((started.poster.as_str(), lines(0)), (picture("severance.jpg").as_str(), vec!["Severance · S1 E2 · 40 min left", "E · 1h 10m left"]));
    assert_eq!((nothing.poster.as_str(), nothing.meta.as_str(), nothing.scenes.len()), ("", "", 0));
    assert_eq!((watchlist.meta.as_str(), lines(4)), ("1 title", vec!["A (2016)"]));
}

#[tokio::test]
async fn far_titles_arrive_as_the_highlight_gets_there() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    ui.send(UiIntent::Focus(200));
    let s = until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.focus == 200 && !l.list.items[200].title.is_empty())).await;
    let lib = s.library.unwrap();
    assert!(lib.list.items[200].title.ends_with("200") && lib.list.items[100].title.is_empty(), "only what is near");
    press(&silo, &[RemoteKey::ChannelDown]);
    let next = until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.focus > 200)).await.library.unwrap();
    assert_ne!(lib.list.items[200].title.chars().next(), next.list.items[next.focus].title.chars().next(), "the next letter");
}

#[tokio::test]
async fn a_part_that_fails_is_asked_for_again_with_a_pause() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    fake.parts_fail(true);
    let before = fake.called("GET /catalog");
    ui.send(UiIntent::Focus(80));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fake.called("GET /catalog") - before, 1, "not over and over");
    assert_eq!(silo.status().borrow().health, Health::Up, "one refusal does not make the server unreachable");
    fake.parts_fail(false);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| !l.list.items[80].title.is_empty())).await;
}

#[tokio::test]
async fn a_series_opens_on_the_season_and_episode_to_watch_next() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "TV SHOWS").await;
    ui.send(UiIntent::Select);
    let s = until(&mut stage, |s| heading(s) == "SEVERANCE").await;
    assert_eq!((titles(&s), s.library.unwrap().focus), (vec!["Season 1".to_string(), "Season 2".into()], 1));
    ui.send(UiIntent::Focus(0));
    ui.send(UiIntent::Select);
    let s = until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.list.count == "Season 1 · 9 episodes")).await;
    let lib = s.library.unwrap();
    assert_eq!((lib.focus, lib.list.items[2].title.as_str(), lib.list.items[2].wide), (2, "3. Episode title 3", true));
    press(&silo, &[RemoteKey::Select]);
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!(m.subtitle, "Season 1 · Episode 3");
    press(&silo, &[RemoteKey::Next]);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle == "Season 1 · Episode 4")).await;
    press(&silo, &[RemoteKey::Back]);
    until(&mut stage, |s| s.library.is_some()).await;
}

#[tokio::test]
async fn what_the_tv_plays_is_followed_and_controlled() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    fake.plays("ep-1-2", 100.0);
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs()), ("Half Loop", "Season 1 · Episode 2", 3000));
    ui.send(UiIntent::PlayPause);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    for _ in 0..3 {
        ui.send(UiIntent::Seek(10));
    }
    let m = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.position.as_secs() >= 130)).await.media.unwrap();
    assert!(m.position.as_secs() < 134, "{:?}", m.position);
    eventually("the seek", || fake.tv()["position"].as_f64().unwrap_or(0.0) >= 130.0).await;
    assert_eq!(fake.called("operations seek"), 1, "three presses, one jump");
    press(&silo, &[RemoteKey::Stop]);
    let s = until(&mut stage, |s| s.media.is_none()).await;
    assert!(s.library.is_some(), "back to the wall");
}

#[tokio::test]
async fn the_library_can_be_browsed_while_something_plays() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    fake.plays("ep-1-2", 0.0);
    until(&mut stage, |s| s.media.is_some()).await;
    ui.send(UiIntent::Back);
    let s = until(&mut stage, |s| s.library.is_some()).await;
    assert_eq!(s.media.unwrap().title, "Half Loop", "what plays is told of under it");
    assert!(s.library.unwrap().back, "a touch leads back to what plays");
    ui.send(UiIntent::PlayPause);
    until(&mut stage, |s| s.library.is_some() && s.media.as_ref().is_some_and(|m| m.paused)).await;
    press(&silo, &[RemoteKey::Menu]);
    until(&mut stage, |s| s.library.is_none()).await;
    ui.send(UiIntent::Back);
    until(&mut stage, |s| s.library.is_some()).await;
    ui.send(UiIntent::NowPlaying);
    until(&mut stage, |s| s.library.is_none()).await;
    press(&silo, &[RemoteKey::Menu, RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!(m.title, "A000", "the other title was stopped and this one started");
    assert_eq!(fake.called("operations stop_all"), 1);
}

#[tokio::test]
async fn a_touch_plays_a_title_at_once_and_asks_before_it_ends_another() {
    let fake = FakeSilo::start().await;
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    let touch = |at: usize| {
        ui.send(UiIntent::Focus(at));
        ui.send(UiIntent::Select);
    };
    touch(1);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    touch(7);
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!(m.title, "A007", "one touch");

    ui.send(UiIntent::Back);
    until(&mut stage, |s| s.library.is_some()).await;
    touch(9);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "Tap again to play this instead")).await;
    touch(10);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((fake.called("operations stop_all"), fake.called("operations launch")), (0, 1), "another title is another question");
    touch(10);
    until(&mut stage, |s| s.library.is_none() && s.media.as_ref().is_some_and(|m| m.title == "B010")).await;

    ui.send(UiIntent::Back);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.focus == 10)).await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.library.is_none()).await;
    assert_eq!(fake.called("operations launch"), 2, "the one that plays is only gone back to");
}

/// The box under the TV, which opens Silo on what it is told to.
struct Shield {
    fake: FakeSilo,
    /// Its Silo, when it is one to be found at home.
    tv: Option<FakeTv>,
    boxes: Vec<LinkBox>,
    /// Its Silo opens, and makes nothing of the title in a link.
    only_opens: bool,
    links: Mutex<Vec<String>>,
    pressed: Mutex<Vec<RemoteKey>>,
}

const SHIELD: &str = "Nvidia Shield";

fn a_box(name: &str, address: &str, watched: bool) -> LinkBox {
    LinkBox { id: name.into(), name: name.into(), address: address.into(), watched, ..Default::default() }
}

impl Links for Shield {
    fn boxes(&self) -> Vec<LinkBox> {
        self.boxes.clone()
    }

    fn press(&self, _: &str, key: RemoteKey) -> bool {
        self.pressed.lock().unwrap().push(key);
        true
    }

    fn open(&self, id: &str, link: &str) -> Option<Answer<()>> {
        self.links.lock().unwrap().push(format!("{id}: {link}"));
        let content = link.strip_prefix("silo://play/").and_then(|rest| rest.split('?').next()).map(str::to_string);
        let (fake, tv, content) = (self.fake.clone(), self.tv.clone(), content.filter(|_| !self.only_opens));
        Some(Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            match (tv, content) {
                (Some(tv), content) => {
                    tv.open();
                    if let Some(content) = content {
                        tv.play("by-link", &content, 30.0);
                    }
                }
                (None, Some(content)) => {
                    fake.tv_on(true);
                    fake.plays(&content, 30.0);
                }
                (None, None) => fake.tv_on(true),
            }
            Ok(())
        }))
    }
}

impl Shield {
    fn opened(&self) -> Vec<String> {
        self.links.lock().unwrap().clone()
    }
}

fn boxes(fake: &FakeSilo, silo: &Silo, tv: Option<&FakeTv>, boxes: Vec<LinkBox>) -> Arc<Shield> {
    let shield = Arc::new(Shield { fake: fake.clone(), tv: tv.cloned(), boxes, only_opens: false, links: Mutex::default(), pressed: Mutex::default() });
    silo.links(shield.clone());
    shield
}

fn shield(fake: &FakeSilo, silo: &Silo) -> Arc<Shield> {
    boxes(fake, silo, None, vec![a_box(SHIELD, "192.168.1.28", false)])
}

#[tokio::test]
async fn with_silo_closed_on_the_tv_its_box_opens_it_on_the_title() {
    let fake = FakeSilo::start().await;
    fake.tv_on(false);
    let (silo, ui, mut stage) = shown(&fake, &[]).await;
    let shield = shield(&fake, &silo);
    ui.send(UiIntent::Focus(1));
    ui.send(UiIntent::Select);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    ui.send(UiIntent::Focus(3));
    ui.send(UiIntent::Select);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "Opening Silo on Nvidia Shield…")).await;
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.position.as_secs()), ("A003", 30));
    assert_eq!(shield.opened(), ["Nvidia Shield: silo://play/film-3?type=movie"]);
    assert_eq!(fake.called("operations launch"), 0);
}

#[tokio::test]
async fn a_tv_that_does_not_answer_the_server_is_opened_by_its_box() {
    let fake = FakeSilo::start().await;
    fake.tv_asleep();
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    let shield = shield(&fake, &silo);
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.library.is_none() && s.media.is_some()).await;
    assert_eq!((fake.called("operations launch"), shield.opened().len()), (1, 1));
}

#[tokio::test]
async fn without_redis_the_box_plays_it_and_that_is_all_there_is_to_say() {
    let fake = FakeSilo::start().await;
    fake.no_redis();
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    let shield = shield(&fake, &silo);
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    let told = |s: &Stage| s.library.as_ref().is_some_and(|l| l.notice == "Nvidia Shield was told to play it");
    tokio::time::timeout(Duration::from_secs(20), stage.wait_for(told)).await.expect("in time").unwrap();
    assert_eq!(shield.opened().len(), 1);
}

#[tokio::test]
async fn another_track_starts_the_title_again_where_it_was() {
    let fake = FakeSilo::start().await;
    let (_silo, ui, mut stage) = shown(&fake, &[]).await;
    fake.plays("film-7", 500.0);
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!(m.subtitles.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["Dutch", "English"], "as Silo numbers them");
    ui.send(UiIntent::Subtitle(Some(1)));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle_current == Some(1))).await;
    assert_eq!(fake.tv()["subtitle_track_id"], "file:11:subtitle:1");
    ui.send(UiIntent::Audio(1));
    let m = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.audio_current == Some(1))).await.media.unwrap();
    assert_eq!((m.subtitle_current, m.audio[1].label.as_str()), (Some(1), "Dutch"), "the subtitles stay");
    assert!((500..510).contains(&m.position.as_secs()), "{:?}", m.position);
}

#[tokio::test]
async fn a_file_the_tv_cannot_play_gives_way_to_another() {
    let fake = FakeSilo::start().await;
    fake.cannot_play("11");
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.media.is_some()).await;
    assert_eq!(fake.tv()["file_id"], "12");
}

#[tokio::test(start_paused = false)]
async fn with_no_tv_open_the_wall_says_so() {
    let fake = FakeSilo::start().await;
    fake.tv_on(false);
    let (silo, _ui, mut stage) = shown(&fake, &[(field::TV, TV)]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "Starting A000…")).await;
    let said = tokio::time::timeout(Duration::from_secs(12), stage.wait_for(|s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("Open Silo")))).await.unwrap().unwrap().clone();
    assert!(said.library.unwrap().notice.starts_with("Open Silo on Living room first. "));

    // Two boxes, and nothing tells which of them the TV is on.
    let _boxes = boxes(&fake, &silo, None, vec![a_box("Apple TV", "192.168.1.40", false), a_box(SHIELD, "192.168.1.28", false)]);
    press(&silo, &[RemoteKey::Select]);
    let said = tokio::time::timeout(Duration::from_secs(12), stage.wait_for(|s| s.library.as_ref().is_some_and(|l| l.notice.ends_with("the remote of this input.")))).await;
    assert!(said.is_ok());
}

#[tokio::test]
async fn a_locked_profile_needs_its_pin() {
    let fake = FakeSilo::start().await;
    fake.lock_profile("1234");
    let word = |s: &Status| s.word().to_string();
    assert_eq!(word(&until(&mut driver(&fake, &[]).status(), |s| s.health == Health::NotSetUp).await), "Profile PIN missing");
    assert_eq!(word(&until(&mut driver(&fake, &[(field::PIN, "9")]).status(), |s| s.health == Health::NotSetUp).await), "Wrong profile PIN");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(fake.called("verify-pin"), 1, "a wrong PIN is not tried again: it would lock the profile");
    until(&mut driver(&fake, &[(field::PIN, "1234")]).status(), |s| s.health == Health::Up).await;
}

#[tokio::test]
async fn signed_out_in_silo_asks_for_pairing_again() {
    let fake = FakeSilo::start().await;
    let (silo, ui, _stage) = shown(&fake, &[]).await;
    let kept = silo.renewed().unwrap().borrow().clone();
    assert_eq!(kept, [(field::SESSION, "refresh-2".to_string())], "the renewed session is handed out to be kept");
    fake.sign_out();
    ui.send(UiIntent::Focus(1));
    ui.send(UiIntent::Select);
    let s = until(&mut silo.status(), |s| s.health == Health::NotPaired).await;
    assert_eq!(s.word(), "Signed out");
}

#[tokio::test]
async fn profiles_and_devices_are_offered_by_name_and_the_remote_refuses_to_play() {
    let fake = FakeSilo::start().await;
    let (silo, _ui, _stage) = shown(&fake, &[(field::PROFILE, "kids")]).await;
    assert_eq!(fake.acted_as(), "p2");
    let names = |t: Vec<Target>| t.into_iter().map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(names(silo.targets(TargetKind::Profile).await), ["Kids", "Luke"]);
    assert_eq!(names(silo.targets(TargetKind::MediaPlayer).await), [TV]);
    fake.offer();
    eventually("the refusal", || fake.called("/playback/remote/responses") == 1).await;
}

#[tokio::test]
async fn a_server_without_redis_is_not_asked_for_what_it_said_it_has_not() {
    let fake = FakeSilo::start().await;
    fake.no_redis();
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    let said = tokio::time::timeout(Duration::from_secs(12), stage.wait_for(|s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("Open Silo")))).await.unwrap().unwrap().clone();
    assert_eq!(said.library.unwrap().notice, "Open Silo on your TV first. To have it opened from here, add the TV's box under Integrations.");
    assert_eq!((fake.called("/playback/remote/sync"), fake.called("/playback/remote/operations")), (0, 0));
}

#[tokio::test]
async fn a_busy_server_gets_the_pause_it_asks_for() {
    let fake = FakeSilo::start().await;
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    let before = std::time::Instant::now();
    fake.busy("/catalog", 1);
    press(&silo, &[RemoteKey::Right, RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "TV SHOWS").await;
    assert!(before.elapsed() >= Duration::from_secs(1), "not before the pause is over");
    fake.busy("/catalog", 120);
    let calls = fake.called("/catalog");
    press(&silo, &[RemoteKey::Home, RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("Slow down") || l.notice.starts_with("The server is busy"))).await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("The server is busy"))).await;
    assert!(fake.called("/catalog") <= calls + 2, "and it is left alone meanwhile");
}

#[tokio::test]
async fn a_long_watchlist_is_read_to_its_end() {
    let fake = FakeSilo::start().await;
    fake.watch_later(130);
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    let at = stage.borrow().library.as_ref().unwrap().list.items.iter().position(|i| i.title == "Watchlist").unwrap();
    assert_eq!(stage.borrow().library.as_ref().unwrap().list.items[at].meta, "130 titles");
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Focus(at));
    ui.send(UiIntent::Select);
    let s = until(&mut stage, |s| heading(s) == "WATCHLIST").await;
    assert_eq!(titles(&s).len(), 130);
}

#[tokio::test]
async fn a_pins_proof_that_ran_out_is_given_again() {
    let fake = FakeSilo::start().await;
    fake.lock_profile("1234");
    let (silo, _ui, mut stage) = shown(&fake, &[(field::PIN, "1234")]).await;
    fake.forget_pin();
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    assert_eq!(fake.called("verify-pin"), 2, "the list picked opens, without the user doing anything");
}

#[tokio::test]
async fn the_server_is_told_which_program_this_is_and_one_without_codes_is_said() {
    let fake = FakeSilo::start().await;
    let (_silo, _ui, _stage) = shown(&fake, &[]).await;
    let head = fake.last_head();
    for line in ["X-Silo-Client: r3ME", "X-Silo-Client-Version: ", "X-Silo-Device-Name: r3ME remote", "X-Silo-Device-Platform: Unfolded Circle Remote 3"] {
        assert!(head.contains(line), "{line} in {head}");
    }
    fake.no_code_sign_in();
    let silo = Silo::start(&entry(&SPEC, &[(field::SERVER, &fake.address())]));
    let Err(PairError::Failed(why)) = silo.pair().unwrap().await else { panic!("no code to be had") };
    assert_eq!(why, "This server does not let devices sign in with a code");
}

/// A driver that finds these TVs at home, on screen; the server's own list is as `fake` has it.
async fn shown_with(fake: &FakeSilo, tvs: &[FakeTv], more: &[(&str, &str)]) -> (Silo, UiPort, watch::Receiver<Stage>) {
    let address = fake.address();
    let mut fields = vec![(field::SERVER, address.as_str()), (field::SESSION, REFRESH)];
    fields.extend(more);
    let silo = Silo::with_tvs(&entry(&SPEC, &fields), FakeTv::found(tvs));
    until(&mut silo.status(), |s| s.health == Health::Up).await;
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some() || s.media.is_some()).await;
    (silo, ui, stage)
}

/// Goes to the films, and touches this one.
async fn touch_film(ui: &UiPort, stage: &mut watch::Receiver<Stage>, at: usize) {
    if heading(&stage.borrow()) != "MOVIES" {
        ui.send(UiIntent::Focus(1));
        ui.send(UiIntent::Select);
        until(stage, |s| heading(s) == "MOVIES").await;
    }
    ui.send(UiIntent::Focus(at));
    ui.send(UiIntent::Select);
}

fn notice(s: &Stage) -> &str {
    s.library.as_ref().map_or("", |l| l.notice.as_str())
}

/// An Android TV app from before 1.2.0-beta.35, which does not report to the server: the server lists no TV.
#[tokio::test]
async fn a_tv_the_server_does_not_list_is_found_at_home_and_plays_what_is_touched() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p1");
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    touch_film(&ui, &mut stage, 4).await;
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.position.as_secs(), m.total.as_secs(), m.paused), ("A004", 1800, 6000, false), "from where it was left, and as long as the TV says");
    assert_eq!((m.audio[0].detail.as_str(), m.audio_current, m.subtitles.len()), ("TrueHD Atmos 7.1", Some(0), 2));
    assert_eq!(tv.launches()[0]["playback"]["contentId"], "film-4");
    assert_eq!((&tv.offers()[0]["title"], &tv.offers()[0]["userId"], &tv.offers()[0]["serverURL"]), (&json!("A004"), &json!("7"), &json!(fake.address())));

    ui.send(UiIntent::PlayPause);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    ui.send(UiIntent::Seek(30));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.position.as_secs() >= 1830)).await;
    ui.send(UiIntent::Subtitle(Some(1)));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle_current == Some(1))).await;

    ui.send(UiIntent::Back);
    until(&mut stage, |s| s.library.is_some()).await;
    touch_film(&ui, &mut stage, 6).await;
    until(&mut stage, |s| notice(s) == "Tap again to play this instead").await;
    touch_film(&ui, &mut stage, 6).await;
    until(&mut stage, |s| s.library.is_none() && s.media.as_ref().is_some_and(|m| m.title == "A006")).await;
    press(&silo, &[RemoteKey::Stop]);
    until(&mut stage, |s| s.media.is_none()).await;
    assert_eq!((fake.called("/playback/remote/operations"), fake.loans().len()), (0, 0), "all of it between the two of them");
}

/// The remote falls asleep and wakes: the TV is let go, and has to be found again.
#[tokio::test]
async fn as_the_remote_wakes_what_played_is_still_there_and_a_key_reaches_the_tv() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.play("s1", "film-4", 600.0);
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    until(&mut stage, |s| s.media.is_some()).await;
    ui.send(UiIntent::Shown(false));
    tv.hung_up_on().await;
    assert!(stage.borrow_and_update().media.is_some(), "it stands");

    tv.close_to_newcomers();
    ui.send(UiIntent::Shown(true));
    ui.send(UiIntent::PlayPause);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let s = stage.borrow_and_update().clone();
    assert!(s.library.is_none() && s.media.is_some(), "no wall in between");
    tv.open();
    assert_eq!(tv.commands(1).await, [json!({"name": "pause"})], "pressed before the TV was found");
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;

    // It ended meanwhile: the TV says so as soon as it is found.
    ui.send(UiIntent::Shown(false));
    tv.hung_up_on().await;
    tv.stop();
    ui.send(UiIntent::Shown(true));
    let wall = tokio::time::timeout(Duration::from_secs(2), stage.wait_for(|s| s.media.is_none() && s.library.is_some())).await.is_ok();
    assert!(wall);

    // Silo was closed meanwhile: after a moment there is the wall.
    tv.play("s2", "film-5", 600.0);
    until(&mut stage, |s| s.media.is_some() && s.library.is_none()).await;
    ui.send(UiIntent::Shown(false));
    tv.hung_up_on().await;
    tv.close();
    ui.send(UiIntent::Shown(true));
    let wall = tokio::time::timeout(Duration::from_secs(8), stage.wait_for(|s| s.media.is_none() && s.library.is_some())).await.is_ok();
    assert!(wall);
}

#[tokio::test]
async fn what_the_server_says_nothing_of_goes_by_the_tvs_own_words() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    tv.play("s1", "channel", 0.0);
    tv.set("subtitle", json!("The news at eight"));
    let (_silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.subtitle.as_str()), ("On the TV", "The news at eight"));
}

/// One of the account's profiles in front of a live channel on an Apple TV.
fn watches(profile: (&str, &str), programme: &str) -> Value {
    json!({ "session_id": format!("live-{}", profile.0), "user_id": "7", "profile_id": profile.0, "profile_name": profile.1, "state": "ready", "paused": false, "channel_id": "c5", "channel_name": "Harbour One", "channel_number": "5", "channel_logo_url": "/api/v2/tv/channel-logos/c5/abc?sig=1", "program_title": programme, "device_platform": "tvOS" })
}

/// Silo on a TV says that it plays nothing while it shows a live channel. The server knows, and tells an administrator.
#[tokio::test]
async fn a_live_channel_is_shown_as_the_server_has_it() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start(TV, IDENTITY).await);
    let of_another = |mut v: Value| {
        (v["user_id"], v["session_id"], v["channel_name"]) = (json!("8"), json!("live-8"), json!("Somebody else's"));
        v
    };
    fake.live(vec![of_another(watches(("p9", "Mia"), "")), watches(("p1", "Luke"), "The news at eight")]);
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let on = boxes(&fake, &silo, Some(&tv), vec![a_box(TV, "127.0.0.1", true)]);
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.paused, m.seekable, m.viewer.as_str()), ("The news at eight", "5 · Harbour One", false, false, ""));
    assert_eq!((m.poster, m.poster_is_logo), (format!("{}/api/v2/tv/channel-logos/c5/abc?sig=1", fake.address()), true));
    assert_eq!(fake.called("/catalog/items/c5"), 0, "it is no title of the library");

    // The keys go to the TV itself, but for those that lead to the library.
    press(&silo, &[RemoteKey::Select, RemoteKey::ChannelUp]);
    eventually("the keys", || *on.pressed.lock().unwrap() == [RemoteKey::Select, RemoteKey::ChannelUp]).await;
    ui.send(UiIntent::PlayPause);
    eventually("the button on the screen", || *on.pressed.lock().unwrap() == [RemoteKey::Select, RemoteKey::ChannelUp, RemoteKey::PlayPause]).await;
    assert_eq!(fake.called("/playback/remote/operations"), 0);
    press(&silo, &[RemoteKey::Back]);
    until(&mut stage, |s| s.library.is_some()).await;
    press(&silo, &[RemoteKey::Menu]);
    until(&mut stage, |s| s.library.is_none()).await;

    // As the remote is put down and taken up again, it is there at once, and nobody is asked more often for it.
    let asked = fake.called("/admin/tv/streams");
    ui.send(UiIntent::Shown(false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    press(&silo, &[RemoteKey::Up; 6]);
    ui.send(UiIntent::Shown(true));
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(stage.borrow().library.is_none() && stage.borrow().media.as_ref().is_some_and(|m| m.title == "The news at eight"));
    }
    assert!(fake.called("/admin/tv/streams") <= asked + 1);
    assert_eq!(fake.called("/account/me"), 2, "once for whom the remote is, and once for this");

    // The next programme has no name in the guide, and then a film is started on the TV.
    fake.live(vec![watches(("p1", "Luke"), "")]);
    let m = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "Harbour One")).await.media.unwrap();
    assert_eq!(m.subtitle, "Channel 5");
    tv.play("s1", "film-2", 60.0);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A002")).await;
    fake.live(vec![]);
    tv.stop();
    until(&mut stage, |s| s.media.is_none() && s.library.is_some()).await;
}

/// Nobody is on Silo's page yet, and the TV is only on the server's list, by a name of its own: that a live channel is on tells
/// that Silo is open there, and on which box.
#[tokio::test]
async fn a_live_channel_tells_that_silo_is_open_on_the_apple_tv() {
    let fake = FakeSilo::start().await;
    fake.live(vec![watches(("p1", "Luke"), "The news at eight")]);
    let silo = driver(&fake, &[(field::SESSION, REFRESH)]);
    let shield = LinkBox { digits: true, ..a_box(SHIELD, "192.168.1.28", false) };
    let _on = boxes(&fake, &silo, None, vec![shield, a_box("Apple TV", "192.168.1.11", true)]);
    until(&mut silo.status(), |s| s.health == Health::Up).await;
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Look(true));
    let s = until(&mut ui.view.clone(), |s| s.media.is_some() && s.open.is_some()).await;
    assert_eq!(s.media.unwrap().on.unwrap(), r3cui_sdk::spot::Spot::new("192.168.1.11", "Apple TV"), "{TV} is what Silo calls it");
}

/// Its keys are those of the box it is, and of no other one that is in front of the user.
#[tokio::test]
async fn the_keys_for_a_live_channel_go_to_the_tv_that_shows_it() {
    for (address, goes) in [("127.0.0.1", true), ("127.0.0.9", false)] {
        let (fake, tv) = (FakeSilo::start().await, FakeTv::start(TV, IDENTITY).await);
        fake.live(vec![watches(("p1", "Luke"), "The news at eight")]);
        let (silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[(field::TV, TV)]).await;
        let on = boxes(&fake, &silo, Some(&tv), vec![a_box("Bedroom", address, true)]);
        // Until the TV itself is found, it is only known by its name.
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.on.as_ref().is_some_and(|on| on.address == "127.0.0.1"))).await;
        press(&silo, &[RemoteKey::Right]);
        if goes {
            eventually("the key", || *on.pressed.lock().unwrap() == [RemoteKey::Right]).await;
        } else {
            until(&mut stage, |s| s.library.is_some()).await;
            press(&silo, &[RemoteKey::PlayPause]);
            until(&mut stage, |s| notice(s) == format!("There is no input for {TV}")).await;
            assert!(on.pressed.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn whose_live_channel_it_is_is_said_and_who_is_no_administrator_is_told_nothing() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start(TV, IDENTITY).await);
    // On a profile that is not the remote's: the server does not list that TV.
    fake.tv_on(false);
    fake.live(vec![watches(("p2", "Kids"), "Cartoons")]);
    let (_silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    assert_eq!(until(&mut stage, |s| s.media.is_some()).await.media.unwrap().viewer, "Kids");
    let (_silo, _ui, stage) = shown_with(&fake, std::slice::from_ref(&tv), &[(VIEWER, "Luke")]).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(stage.borrow().media.is_none(), "somebody else was asked for");

    let fake = FakeSilo::start().await;
    let (_silo, _ui, stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((stage.borrow().media.is_none(), fake.called("/admin/tv/streams")), (true, 0));
}

#[tokio::test]
async fn a_tv_on_another_profile_is_lent_the_remotes() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p2");
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    touch_film(&ui, &mut stage, 2).await;
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!((m.title.as_str(), fake.loans()), ("A002", vec!["p1".to_string()]));

    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.code_is_for("device_login");
    tv.on_profile("p2");
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    touch_film(&ui, &mut stage, 2).await;
    until(&mut stage, |s| notice(s) == "The TV asked for something other than to play").await;
    tv.told_that_nothing_comes_of_it().await;
    assert_eq!(fake.loans().len(), 0, "nobody signs in with the remote's word");
}

#[tokio::test]
async fn without_redis_a_tv_at_home_plays_all_the_same_and_may_say_why_not() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.no_redis();
    tv.on_profile("p1");
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    tv.launch_fails("watch_party_active", "Leave the Watch Party on the TV first.", 1);
    touch_film(&ui, &mut stage, 2).await;
    until(&mut stage, |s| notice(s) == "Leave the Watch Party on the TV first").await;
    touch_film(&ui, &mut stage, 2).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A002")).await;
}

#[tokio::test]
async fn a_tv_that_does_not_answer_at_home_is_started_through_the_server() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start(TV, IDENTITY).await);
    tv.mute_handoffs();
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    touch_film(&ui, &mut stage, 2).await;
    until(&mut stage, |s| notice(s) == "Starting A002…").await;
    eventually("the offer", || tv.offers().len() == 1).await;
    tv.close();
    eventually("the server's way", || fake.called("operations launch") == 1).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A002")).await;
}

#[tokio::test]
async fn going_to_silo_opens_it_on_the_box_unless_it_is_open() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p1");
    tv.close();
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    ui.send(UiIntent::Picked);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(notice(&stage.borrow()), "", "with no box to open it, it is nothing to speak of");
    let shield = boxes(&fake, &silo, Some(&tv), vec![a_box(SHIELD, "127.0.0.1", false)]);
    ui.send(UiIntent::Picked);
    until(&mut stage, |s| notice(s) == "Opening Silo on Nvidia Shield…").await;
    until(&mut stage, |s| notice(s).is_empty()).await;
    assert_eq!(shield.opened(), ["Nvidia Shield: silo://home"]);
    ui.send(UiIntent::Picked);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(shield.opened().len(), 1, "it is open");

    // Closed again, a title opens it, and is followed from there.
    tv.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    touch_film(&ui, &mut stage, 3).await;
    let m = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
    assert_eq!((m.title.as_str(), shield.opened()[1].as_str()), ("A003", "Nvidia Shield: silo://play/film-3?type=movie"));
}

#[tokio::test]
async fn where_the_link_only_opens_silo_the_title_is_started_there_directly() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p1");
    tv.close();
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let shield = Arc::new(Shield { fake: fake.clone(), tv: Some(tv.clone()), boxes: vec![a_box(SHIELD, "127.0.0.1", true)], only_opens: true, links: Mutex::default(), pressed: Mutex::default() });
    silo.links(shield.clone());
    touch_film(&ui, &mut stage, 3).await;
    let started = tokio::time::timeout(Duration::from_secs(20), stage.wait_for(|s| s.media.as_ref().is_some_and(|m| m.title == "A003"))).await;
    assert!(started.is_ok());
    assert_eq!((shield.opened().len(), tv.launches().len()), (1, 1));
}

#[tokio::test]
async fn a_second_touch_changes_nothing_and_another_title_takes_the_first_ones_place() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p1");
    let (_silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    touch_film(&ui, &mut stage, 2).await;
    ui.send(UiIntent::Select);
    until(&mut stage, |s| s.library.is_none()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((tv.offers().len(), tv.launches().len()), (1, 1));

    // The TV is slow to take the next one, and by then it is to be another.
    ui.send(UiIntent::Back);
    until(&mut stage, |s| s.library.is_some()).await;
    tv.launch_fails("launch_pending", "The TV is still starting the last title.", 2);
    for film in [5, 5, 7, 7] {
        touch_film(&ui, &mut stage, film).await;
        until(&mut stage, |s| matches!(notice(s), "Tap again to play this instead" | "Starting A005…" | "Starting A007…")).await;
    }
    until(&mut stage, |s| s.library.is_none() && s.media.as_ref().is_some_and(|m| m.title == "A007")).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let titles: Vec<_> = tv.launches().iter().map(|l| l["playback"]["contentId"].clone()).collect();
    assert_eq!(titles, ["film-2", "film-7"], "the fifth was given up");
}

/// The server is away as the user goes to Silo, and is back soon.
#[tokio::test]
async fn silo_is_opened_once_the_server_has_answered() {
    let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let tv = FakeTv::start("SHIELD", IDENTITY).await;
    tv.close();
    let silo = Silo::with_tvs(&entry(&SPEC, &[(field::SERVER, &addr), (field::SESSION, REFRESH)]), FakeTv::found(std::slice::from_ref(&tv)));
    until(&mut silo.status(), |s| s.health == Health::Down).await;
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    ui.send(UiIntent::Picked);
    let fake = FakeSilo::at(&addr, vec![], None).await.unwrap();
    fake.tv_on(false);
    let shield = boxes(&fake, &silo, Some(&tv), vec![a_box(SHIELD, "127.0.0.1", true)]);
    let opened = async {
        while shield.opened().is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(12), opened).await.expect("in time");
    assert_eq!(shield.opened(), ["Nvidia Shield: silo://home"]);
}

#[tokio::test]
async fn a_title_goes_to_the_box_of_the_input_on_now_and_to_no_other_room() {
    let (fake, bedroom, tv) = (FakeSilo::start().await, FakeTv::start("Bedroom", IDENTITY).await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    for tv in [&bedroom, &tv] {
        tv.on_profile("p1");
    }
    tv.close();
    let (silo, ui, mut stage) = shown_with(&fake, &[bedroom.clone(), tv.clone()], &[]).await;
    // By a name for an address, so that the two on this machine can be told apart.
    let shield = boxes(&fake, &silo, Some(&tv), vec![a_box("Apple TV", "appletv.local", false), a_box(SHIELD, "shield.local", true)]);
    touch_film(&ui, &mut stage, 3).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A003")).await;
    assert_eq!((bedroom.launches().len(), shield.opened().len()), (0, 1), "Silo is open in the bedroom only, so it is opened here");
    ui.send(UiIntent::Back);
    touch_film(&ui, &mut stage, 5).await;
    until(&mut stage, |s| notice(s) == "Tap again to play this instead").await;
    touch_film(&ui, &mut stage, 5).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A005")).await;
    assert_eq!((bedroom.launches().len(), tv.launches().len()), (0, 1));
}

#[tokio::test]
async fn a_library_looked_at_over_a_tvs_own_screen_stays_up_and_is_for_that_tv() {
    let (fake, bedroom, tv) = (FakeSilo::start().await, FakeTv::start("Bedroom", IDENTITY).await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    for tv in [&bedroom, &tv] {
        tv.on_profile("p1");
    }
    // The same profile has the very title on in the bedroom that is to be started here.
    fake.plays_for("s-bedroom", "p1", "Ann");
    bedroom.play("s-bedroom", "film-3", 600.0);
    // Silo's setup names the other TV.
    let (silo, ui, mut stage) = shown_with(&fake, &[bedroom.clone(), tv.clone()], &[(field::TV, "Bedroom")]).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.on.as_ref().is_some_and(|on| on.name == "Bedroom"))).await;
    let here = LinkBox { here: true, ..a_box(SHIELD, "shield.local", true) };
    let _on = boxes(&fake, &silo, Some(&tv), vec![a_box("Bedroom", "bedroom.local", false), here]);
    ui.send(UiIntent::Browse(true));
    until(&mut stage, |s| s.media.is_none() && s.library.is_some()).await;
    press(&silo, &[RemoteKey::Stop]);
    touch_film(&ui, &mut stage, 3).await;
    let started = until(&mut stage, |s| s.left == 1 && s.media.is_some()).await;
    let (media, library) = (started.media.unwrap(), started.library.expect("over what plays"));
    assert_eq!((media.title.as_str(), media.on.unwrap().name.as_str()), ("A003", "SHIELD"));
    assert_eq!((bedroom.launches().len(), tv.launches().len(), bedroom.commands(0).await), (0, 1, vec![]), "the bedroom is left alone");
    assert_eq!((library.list.heading.as_str(), library.focus), ("MOVIES", 3));
    press(&silo, &[RemoteKey::Back]);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.list.look == Look::Cards && !l.back)).await;
    press(&silo, &[RemoteKey::PlayPause]);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    ui.send(UiIntent::Browse(false));
    until(&mut stage, |s| s.library.is_none() && s.media.is_some()).await;
}

#[tokio::test]
async fn silo_opens_on_the_tv_in_use_though_it_is_open_on_another() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    fake.tv_on(false);
    tv.on_profile("p1");
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    eventually("the other one is known", || !tv.hellos().is_empty()).await;
    let both = vec![a_box(SHIELD, "127.0.0.1", false), a_box("Apple TV", "192.0.2.40", true)];
    let on = boxes(&fake, &silo, Some(&tv), both.clone());
    ui.send(UiIntent::Look(true));
    ui.send(UiIntent::Picked);
    until(&mut stage, |s| notice(s) == "Opening Silo on Apple TV…").await;
    eventually("the link", || on.opened() == ["Apple TV: silo://home"]).await;
    assert!(stage.borrow().open.is_none(), "it is not open there");
    drop((silo, ui, stage));

    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[(field::TV, "SHIELD")]).await;
    let _on = boxes(&fake, &silo, Some(&tv), both);
    ui.send(UiIntent::Picked);
    until(&mut stage, |s| notice(s) == "Titles play on Nvidia Shield, as set under Play on").await;

    let _on = boxes(&fake, &silo, Some(&tv), vec![a_box(SHIELD, "127.0.0.1", true), a_box("Apple TV", "192.0.2.40", false)]);
    ui.send(UiIntent::Shown(false));
    ui.send(UiIntent::Look(true));
    until(&mut stage, |s| s.open.is_some()).await;
    // The remote was dark: the TV is let go, and until it is found again it is as it was.
    for look in [false, true] {
        ui.send(UiIntent::Look(look));
    }
    let closed = tokio::time::timeout(Duration::from_millis(1500), until(&mut stage, |s| s.open.is_none())).await;
    assert!(closed.is_err(), "it is open all the while");
    tv.close();
    until(&mut stage, |s| s.open.is_none()).await;
}

#[tokio::test]
async fn that_silo_was_closed_is_known_without_a_list_from_the_server_too() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("Apple TV", IDENTITY).await);
    fake.no_redis();
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let _on = boxes(&fake, &silo, Some(&tv), vec![a_box("Apple TV", "127.0.0.1", true)]);
    ui.send(UiIntent::Look(true));
    until(&mut stage, |s| s.open.is_some()).await;
    tv.close();
    until(&mut stage, |s| s.open.is_none()).await;
    tv.open();
    until(&mut stage, |s| s.open.is_some()).await;
}

#[tokio::test]
async fn where_silo_was_last_open_is_kept_and_tells_one_box_from_another() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("Living room", IDENTITY).await);
    fake.tv_on(false);
    let (silo, _ui, _stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let kept = until(&mut silo.renewed().unwrap(), |all| all.iter().any(|(k, _)| *k == field::SEEN)).await;
    let kept: Vec<_> = kept.into_iter().filter(|(k, _)| *k == field::SEEN).map(|(_, v)| v).collect();
    assert_eq!(kept, ["127.0.0.1 Living room"]);
    drop(silo);

    tv.close();
    let (silo, ui, mut stage) = shown_with(&fake, std::slice::from_ref(&tv), &[(field::SEEN, &kept[0])]).await;
    let shield = boxes(&fake, &silo, Some(&tv), vec![a_box("Apple TV", "192.168.1.40", false), a_box(SHIELD, "127.0.0.1", false)]);
    ui.send(UiIntent::Picked);
    until(&mut stage, |s| notice(s) == "Opening Silo on Nvidia Shield…").await;
    eventually("the link", || shield.opened() == ["Nvidia Shield: silo://home"]).await;
}

#[tokio::test]
async fn a_tv_at_home_can_be_picked_to_play_on() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    let (silo, _ui, _stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    let names = silo.targets(TargetKind::MediaPlayer).await.into_iter().map(|t| t.name).collect::<Vec<_>>();
    assert_eq!(names, [TV, "SHIELD"]);
}

/// Changing its setup starts the driver anew.
#[tokio::test]
async fn a_driver_that_is_gone_leaves_the_server_and_the_tvs_alone() {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start("SHIELD", IDENTITY).await);
    let (silo, ui, stage) = shown_with(&fake, std::slice::from_ref(&tv), &[]).await;
    eventually("the TV", || tv.hellos().len() == 1).await;
    eventually("the poll", || fake.called("/playback/remote/sync") >= 2).await;
    drop((silo, ui, stage));
    tv.hung_up_on().await;
    // The last poll runs out as soon as anything happens; no other follows.
    let before = fake.called("/playback/remote/sync");
    for _ in 0..3 {
        fake.plays("film-1", 0.0);
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    assert_eq!(fake.called("/playback/remote/sync"), before);
}

/// The server's TV and the same one at home, playing the second film.
async fn at_home() -> (FakeSilo, FakeTv, Silo, UiPort, watch::Receiver<Stage>) {
    let (fake, tv) = (FakeSilo::start().await, FakeTv::start(TV, IDENTITY).await);
    let silo = Silo::with_tvs(&entry(&SPEC, &[(field::SERVER, &fake.address()), (field::SESSION, REFRESH)]), FakeTv::found(std::slice::from_ref(&tv)));
    until(&mut silo.status(), |s| s.health == Health::Up).await;
    fake.plays("film-1", 100.0);
    tv.play(&fake.session(), "film-1", 250.0);
    let ui = silo.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.audio.first().is_some_and(|t| t.detail == "TrueHD Atmos 7.1") && m.audio.len() == 2 && m.position >= Duration::from_secs(250))).await;
    (fake, tv, silo, ui, stage)
}

#[tokio::test]
async fn a_tv_at_home_is_told_directly_and_switches_tracks_while_it_plays() {
    let (fake, tv, silo, ui, mut stage) = at_home().await;
    ui.send(UiIntent::Audio(1));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.audio_current == Some(1))).await;
    ui.send(UiIntent::Subtitle(Some(0)));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle_current == Some(0))).await;
    ui.send(UiIntent::Subtitle(None));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle_current.is_none())).await;
    press(&silo, &[RemoteKey::PlayPause]);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    ui.send(UiIntent::Seek(30));
    let told = tv.commands(5).await;
    assert_eq!(told[..4], [json!({"name": "select_audio_track", "trackId": 12}), json!({"name": "select_subtitle_track", "trackId": 21}), json!({"name": "select_subtitle_track"}), json!({"name": "pause"})]);
    assert!(told[4]["name"] == "seek" && (280.0..283.0).contains(&told[4]["seconds"].as_f64().unwrap()), "{}", told[4]);
    assert_eq!(fake.called("/playback/remote/operations"), 0, "nothing of it took the way through the server, and nothing was started again");
}

#[tokio::test]
async fn next_skips_the_intro_and_then_goes_to_the_next_episode() {
    let (fake, tv, silo, _ui, _stage) = at_home().await;
    tv.set("contextActions", json!([{ "id": "k", "name": "keep_watching" }, { "id": "i1", "name": "skip_intro" }]));
    tv.set("hasNextEpisode", json!(true));
    tokio::time::sleep(Duration::from_millis(100)).await;
    press(&silo, &[RemoteKey::Next]);
    assert_eq!(tv.commands(1).await, [json!({"name": "context_action", "value": "i1"})]);
    tv.set("contextActions", json!([]));
    tokio::time::sleep(Duration::from_millis(100)).await;
    press(&silo, &[RemoteKey::Next]);
    assert_eq!(tv.commands(2).await[1], json!({"name": "play_next"}));
    assert_eq!(fake.called("launch"), 0);
}

#[tokio::test]
async fn what_a_tv_at_home_does_not_take_goes_through_the_server() {
    let (fake, tv, silo, _ui, mut stage) = at_home().await;
    tv.refuse(Some("rate_limited"));
    press(&silo, &[RemoteKey::PlayPause]);
    eventually("the server's way", || fake.called("operations pause") == 1).await;
    tv.kick();
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused && m.audio.first().is_some_and(|t| t.detail != "TrueHD Atmos 7.1" || m.position < Duration::from_secs(200)))).await;
    press(&silo, &[RemoteKey::Stop]);
    eventually("the stop", || fake.called("operations stop_all") == 1).await;
}

/// Two TVs at home, each with another profile's film.
async fn two_at_home() -> (FakeSilo, FakeTv, FakeTv) {
    let fake = FakeSilo::start().await;
    fake.tv_on(false);
    let (shield, bedroom) = (FakeTv::start("SHIELD", IDENTITY).await, FakeTv::start("Bedroom", IDENTITY).await);
    fake.plays_for("s-kids", "p2", "Kids");
    fake.plays_for("s-luke", "p1", "Luke");
    shield.play("s-kids", "film-2", 60.0);
    bedroom.play("s-luke", "film-3", 60.0);
    (fake, shield, bedroom)
}

#[tokio::test]
async fn of_two_tvs_at_home_ones_own_profile_is_shown_or_the_one_named() {
    let (fake, shield, bedroom) = two_at_home().await;
    let tvs = [shield, bedroom];
    let (silo, _ui, mut stage) = shown_with(&fake, &tvs, &[]).await;
    let own = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A003")).await.media.unwrap();
    assert_eq!((own.viewer.as_str(), own.on.unwrap().name.as_str()), ("", "Bedroom"));
    let names: Vec<String> = silo.targets(TargetKind::Viewer).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Kids", "Luke"]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.called("household"), 1, "asked once for what they play");

    let (_kids, _ui, mut stage) = shown_with(&fake, &tvs, &[(VIEWER, "kids")]).await;
    let theirs = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A002")).await.media.unwrap();
    assert_eq!((theirs.viewer.as_str(), theirs.on.unwrap().name.as_str()), ("", "SHIELD"));

    // On the kids' own profile the first one is still the one to ask.
    let (_kids, _ui, mut stage) = shown_with(&fake, &tvs, &[(field::PROFILE, "Kids")]).await;
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A002" && m.viewer.is_empty())).await;
}

#[tokio::test]
async fn whoever_watches_on_the_tv_of_the_input_is_shown_by_name() {
    let (fake, shield, _bedroom) = two_at_home().await;
    let (silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&shield), &[]).await;
    let watched = |viewer: Option<&str>| LinkBox { viewer: viewer.map(String::from), ..a_box(SHIELD, "127.0.0.1", true) };
    let _on = boxes(&fake, &silo, Some(&shield), vec![watched(None)]);
    let theirs = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.viewer == "Kids")).await.media.unwrap();
    assert_eq!((theirs.title.as_str(), theirs.on.unwrap()), ("A002", r3cui_sdk::spot::Spot::new("127.0.0.1", "SHIELD")));

    // The setup of this box alone may name somebody; one that is no profile here is another server's.
    for (viewer, title) in [("Luke", None), ("Kids", Some("A002")), ("Somebody", Some("A002"))] {
        let (silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&shield), &[]).await;
        let _on = boxes(&fake, &silo, Some(&shield), vec![watched(Some(viewer))]);
        shield.set("volume", json!(0.5));
        let ok = |s: &Stage| s.media.as_ref().map(|m| m.title.as_str()) == title;
        tokio::time::timeout(Duration::from_secs(5), stage.wait_for(ok)).await.unwrap_or_else(|_| panic!("{viewer}")).unwrap();
    }
}

#[tokio::test]
async fn where_nobody_says_whose_it_is_a_tv_at_home_is_shown_all_the_same() {
    let (fake, shield, _bedroom) = two_at_home().await;
    fake.lock_profile("1234");
    let (_silo, _ui, mut stage) = shown_with(&fake, std::slice::from_ref(&shield), &[(field::PROFILE, "Kids"), (VIEWER, "Luke")]).await;
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.viewer.as_str(), fake.called("household")), ("A002", "", 0), "the first profile has a PIN, which the remote was not given");
}
