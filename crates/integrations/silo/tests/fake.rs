//! The driver against the made-up server: everything a user does with it.

use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::testing::{entry, until};
use silo::driver::{field, Silo, SPEC};
use silo::lan::testing::FakeTv;
use silo::testing::{FakeSilo, FILMS, IDENTITY, REFRESH, TV};
use serde_json::json;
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
    assert_eq!(stage.borrow().library.as_ref().unwrap().list.items[1].meta, "240 films");
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    let s = until(&mut stage, |s| heading(s) == "MOVIES").await;
    let lib = s.library.unwrap();
    assert_eq!((lib.list.items.len(), lib.back, lib.list.count.as_str()), (FILMS, true, "240 films"));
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
    links: Mutex<Vec<String>>,
}

impl Links for Shield {
    fn on(&self) -> Option<String> {
        Some("Nvidia Shield".into())
    }

    fn open(&self, link: &str) -> Option<Answer<()>> {
        self.links.lock().unwrap().push(link.into());
        let content = link.strip_prefix("silo://play/")?.split('?').next()?.to_string();
        let fake = self.fake.clone();
        Some(Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            fake.tv_on(true);
            fake.plays(&content, 30.0);
            Ok(())
        }))
    }
}

fn shield(fake: &FakeSilo, silo: &Silo) -> Arc<Shield> {
    let shield = Arc::new(Shield { fake: fake.clone(), links: Mutex::default() });
    silo.links(shield.clone());
    shield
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
    assert_eq!(*shield.links.lock().unwrap(), ["silo://play/film-3?type=movie"]);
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
    assert_eq!((fake.called("operations launch"), shield.links.lock().unwrap().len()), (1, 1));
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
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "Nvidia Shield was told to play it")).await;
    assert_eq!(shield.links.lock().unwrap().len(), 1);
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
    assert_eq!(said.library.unwrap().notice, "Open Silo on Living room first");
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
async fn a_server_without_redis_has_a_library_and_says_that_it_plays_nothing() {
    let fake = FakeSilo::start().await;
    fake.no_redis();
    let (silo, _ui, mut stage) = shown(&fake, &[]).await;
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "This Silo server cannot control other devices")).await;
    press(&silo, &[RemoteKey::Right, RemoteKey::Select]);
    until(&mut stage, |s| heading(s) == "MOVIES").await;
    press(&silo, &[RemoteKey::Select]);
    until(&mut stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "This Silo server cannot start titles on a TV")).await;
    assert_eq!((fake.called("/playback/remote/sync"), fake.called("/playback/remote/operations")), (0, 0), "it is not asked for what it said it has not");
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
