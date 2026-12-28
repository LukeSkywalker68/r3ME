//! Which of a server's players the remote is about. A server may be used by many people, in this house and in others, and
//! tells an administrator of all of them. So one is only taken by whose it is, or by the TV it is on.

use crate::said::Said;
use crate::server::Player;
use r3cui_sdk::api::Media;
use r3cui_sdk::spot::Spot;
use std::time::Instant;

/// How far apart, in seconds, a TV and the server may be about the point a title is at: the server hears of it only now
/// and then.
const SAME_POINT: f64 = 60.0;

/// What is known of the device the remote is for, and of whom.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    /// The device the setup names, when it is none of the boxes.
    pub named: Option<String>,
    /// The box that is looked at.
    pub place: Option<Spot>,
    /// The setup names that box, so what plays elsewhere does not count.
    pub only: bool,
    /// The library is looked at over that box's own screen. Then it does not count either, once the server names a player
    /// that is there.
    pub beside: bool,
    /// The box titles go to. The input on now may be about another one.
    pub to: Option<Spot>,
    /// What the `place` says it plays, while it has the server's app in front.
    pub said: Option<Media>,
    /// The `place` has the app in front, and the server lists every device with that open: so one of them is it.
    pub open: bool,
    /// Once the app was opened on the `place` from here: the players there were just before that, by their ids.
    pub before: Option<Vec<String>>,
    /// The players that came as the app was opened on a box from here, by their ids.
    pub found: Vec<(Spot, String)>,
    /// Every box set up. What is at one of them is at home.
    pub boxes: Vec<Spot>,
    /// The device last used from here, by its name.
    pub last: Option<String>,
    /// Whose playback is wanted, by name. `None` is that of whom the remote is for, and of whoever is at the TV itself.
    pub viewer: Option<String>,
    /// What was started from here, by its player and its title: that is wanted, whoever is signed in there.
    pub started: Option<(String, String)>,
}

impl Choice {
    /// Whether it is the playback of the one wanted: named in the setup, or else whom the remote is for.
    pub fn is_ours(&self, p: &Player) -> bool {
        let title = p.playing.as_ref().map(|now| now.title.id.as_str());
        let started = self.started.as_ref().is_some_and(|(player, begun)| p.id == *player && title == Some(begun));
        started || self.viewer.as_ref().map_or(p.mine, |name| p.is_watched_by(name))
    }

    fn is_at_home(&self, p: &Player) -> bool {
        p.near || self.boxes.iter().any(|b| p.is_at(b))
    }

    /// Whether it may be told what to play: nothing is to start in somebody else's house.
    pub fn is_known(&self, p: &Player) -> bool {
        p.mine || self.is_ours(p) || self.is_at_home(p)
    }

    /// Called like this box, and not nearer to another one: a Shield is called an Android TV too.
    pub fn is_like(&self, p: &Player, spot: &Spot) -> bool {
        let is_nearer = |b: &Spot| p.is_at(b) || p.is_named_like(b) && !p.is_named_like(spot);
        p.is_called_like(spot) && (p.is_at(spot) || !self.boxes.iter().any(|b| b != spot && is_nearer(b)))
    }

    /// It came as the app was opened on this box from here.
    pub fn is_found(&self, p: &Player, spot: &Spot) -> bool {
        self.found.iter().any(|(at, id)| at == spot && *id == p.id)
    }

    /// Whether anything says that it is at this box: its address, its name, or how it came.
    fn is_of(&self, p: &Player, spot: &Spot) -> bool {
        p.is_at(spot) || self.is_found(p, spot) || self.is_known(p) && self.is_like(p, spot)
    }

    /// The one that has come since the app was opened on the box looked at from here, where nothing else says which it is:
    /// behind a proxy a server does not know where a TV is, and it may call it something else than we do. One that was
    /// there before is never it, however much it is used now, as it may be in another room; nor is one that another box or
    /// an address of its own speaks for.
    pub fn came<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        let (spot, before) = self.place.as_ref().zip(self.before.as_ref())?;
        let is_new = |p: &&Player| p.starts && p.is_tv && p.playing.is_none() && self.is_known(p) && !before.contains(&p.id) && !self.boxes.iter().any(|b| self.is_of(p, b));
        let mut new = players.iter().filter(is_new);
        new.next().filter(|p| new.next().is_none() && !p.is_elsewhere(spot, players))
    }

    /// How far, in seconds, this is from the point the place says its title is at; `None` when it plays another title.
    fn apart(&self, p: &Player) -> Option<f64> {
        let (said, now) = self.said.as_ref().zip(p.playing.as_ref())?;
        let at = Instant::now();
        Said::from(said).is(&now.title).then(|| (said.position_at(at).as_secs_f64() - now.position_at(at)).abs())
    }

    /// Whether the place says that it plays this. Many may watch the same title, so one that nothing else speaks for has to
    /// be at the same point in it too.
    fn is_said(&self, p: &Player) -> bool {
        let is_told = self.said.as_ref().is_some_and(|said| !said.position.is_zero());
        let fits = || self.place.as_ref().is_some_and(|spot| self.is_like(p, spot)) || self.is_known(p);
        self.apart(p).is_some_and(|apart| fits() || is_told && apart < SAME_POINT)
    }

    /// Whether it is on the box looked at: heard from there, or playing what that says it plays. By the box's name alone
    /// only one of ours, or at home, or the only one of that name while the app is open there. That no other can be meant is
    /// never enough: a TV in another room may not be set up here.
    pub fn is_there(&self, p: &Player, players: &[Player]) -> bool {
        let Some(spot) = &self.place else { return false };
        let like = |p: &Player| p.is_tv && self.is_like(p, spot);
        let only = || self.open && like(p) && players.iter().filter(|p| like(p)).count() == 1;
        p.is_at(spot) || self.is_found(p, spot) || self.is_said(p) || self.is_like(p, spot) && (self.is_ours(p) || p.near) || only()
    }

    /// What Now Playing shows.
    pub fn playing<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        // With somebody named in the setup it is only theirs.
        let wanted = |p: &&Player| p.playing.is_some() && (self.viewer.is_none() || self.is_ours(p));
        let playing = || players.iter().filter(wanted);
        if let Some(spot) = &self.place {
            let order = |p: &&Player| (!p.is_at(spot), !self.is_said(p), !self.is_ours(p), !self.is_of(p, spot), self.apart(p).map(|s| s as u64));
            let there = playing().filter(|p| self.is_there(p, players)).min_by_key(order);
            let is_known_of = || self.beside && players.iter().any(|p| p.is_tv && self.is_of(p, spot));
            if there.is_some() || self.only || is_known_of() {
                return there;
            }
        }
        if let Some(name) = &self.named {
            return playing().filter(|p| p.is_called(name) && (self.is_ours(p) || self.is_at_home(p))).min_by_key(|p| !self.is_ours(p));
        }
        let order = |p: &&Player| (!self.was_used(p), !p.is_tv);
        let ours = playing().filter(|p| self.is_ours(p)).min_by_key(order);
        // Where it is about no TV in particular, anybody's at home is better than nothing.
        ours.or_else(|| playing().filter(|p| self.place.is_none() && self.is_at_home(p)).min_by_key(order))
    }

    /// Whether the app is open where it is to be, so far as the server knows.
    pub fn is_open(&self, players: &[Player]) -> bool {
        let there = |p: &Player| p.is_tv && (self.place.is_none() || self.is_there(p, players));
        self.target(players).is_some() || self.playing(players).is_some_and(there)
    }

    fn was_used(&self, p: &Player) -> bool {
        self.last.as_deref().is_some_and(|name| p.is_called(name))
    }

    /// Where a title picked on the remote goes: a TV, or what the setup names. With an input on that is about one box, no
    /// other TV will do: it may be in another room.
    pub fn target<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        let ready = || players.iter().filter(|p| p.starts);
        if let Some(name) = &self.named {
            return ready().filter(|p| p.is_called(name) && self.is_known(p)).min_by_key(|p| !p.mine);
        }
        let tvs = || ready().filter(|p| p.is_tv);
        if let Some(spot) = &self.to {
            let came = || self.came(players).filter(|_| self.place.as_ref() == Some(spot));
            return tvs().filter(|p| self.is_of(p, spot)).min_by_key(|p| (!p.is_at(spot), !self.is_said(p), !p.mine)).or_else(came);
        }
        tvs().filter(|p| self.is_known(p)).min_by_key(|p| (!self.was_used(p), p.playing.is_none(), !p.mine))
    }

    /// A TV at the box that takes titles, but may be another person's of the same name: whose it is, is to be said first.
    pub fn stranger<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        let spot = self.to.as_ref()?;
        players.iter().find(|p| p.starts && p.is_tv && self.is_like(p, spot) && !self.is_known(p) && !p.is_at(spot))
    }

    /// Whether a title that was just started on the box `on` may be the one this plays: many may watch the same.
    pub fn may_be(&self, p: &Player, on: &Spot) -> bool {
        self.is_known(p) || p.is_at(on) || self.is_like(p, on) || self.is_said(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Playing;
    use crate::title::Title;

    const HOME: &str = "192.168.1.28";

    fn title(name: &str) -> Title {
        Title { id: name.to_lowercase(), name: name.into(), ..Default::default() }
    }

    /// A TV of Ann's, whom the remote is for, that plays nothing.
    fn tv(name: &str) -> Player {
        Player { id: name.into(), name: name.into(), is_tv: true, starts: true, obeys: true, viewers: vec!["Ann".into()], mine: true, ..Default::default() }
    }

    fn of(who: &str, p: Player) -> Player {
        Player { id: format!("{} of {who}", p.name), viewers: vec![who.into()], mine: false, ..p }
    }

    fn plays(what: &str, p: Player) -> Player {
        Player { playing: Some(Playing::new(title(what), false, 0.0)), ..p }
    }

    fn at(address: &str, p: Player) -> Player {
        Player { address: address.into(), ..p }
    }

    fn shield() -> Spot {
        Spot::new(HOME, "Nvidia Shield")
    }

    /// With an input on that is about the Shield.
    fn on_shield() -> Choice {
        about(shield())
    }

    fn about(spot: Spot) -> Choice {
        Choice { place: Some(spot.clone()), to: Some(spot), boxes: vec![shield(), Spot::new("192.168.1.20", "Apple TV")], ..Default::default() }
    }

    fn id(p: Option<&Player>) -> Option<&str> {
        p.map(|p| p.id.as_str())
    }

    #[test]
    fn what_others_play_elsewhere_is_not_shown() {
        let all = [plays("Alien", of("Bob", tv("Bedroom"))), plays("Up", of("Cid", tv("SHIELD"))), plays("Cars", of("Dee", at("10.0.0.7", tv("Living room"))))];
        assert_eq!(id(Choice::default().playing(&all)), None);
        assert_eq!(id(on_shield().playing(&all)), None, "one of the same name may be in any house");
        assert_eq!((id(Choice::default().target(&all)), id(on_shield().target(&all))), (None, None), "and nothing is started there");
        let mine = [all.to_vec(), vec![plays("Heat", tv("SHIELD"))]].concat();
        assert_eq!((id(Choice::default().playing(&mine)), id(on_shield().playing(&mine))), (Some("SHIELD"), Some("SHIELD")));
        assert_eq!((id(Choice::default().target(&mine)), id(on_shield().target(&mine))), (Some("SHIELD"), Some("SHIELD")));
    }

    #[test]
    fn whoever_is_at_the_tv_itself_is_shown_by_its_address() {
        let all = [plays("Alien", tv("Bedroom")), plays("Up", of("Bob", at(HOME, tv("Den"))))];
        assert_eq!((id(on_shield().playing(&all)), id(on_shield().target(&all))), (Some("Den of Bob"), Some("Den of Bob")));
        assert_eq!(id(Choice::default().playing(&all)), Some("Bedroom"), "with no TV in particular, one's own comes first");
        let nobody = Choice { place: None, to: None, ..on_shield() };
        assert_eq!(id(nobody.playing(&all[1..])), Some("Den of Bob"), "then who is at home");
        let apple = about(Spot::new("192.168.1.20", "Apple TV"));
        assert_eq!(id(apple.playing(&all[1..])), None, "but not on the input of another TV");
        assert_eq!(id(apple.playing(&all)), Some("Bedroom"), "where one's own is still shown");
    }

    #[test]
    fn what_the_tv_says_it_plays_tells_who_is_watching() {
        let all = [plays("Alien", of("Bob", tv("SHIELD"))), plays("Up", of("Cid", tv("SHIELD"))), plays("Heat", tv("Phone"))];
        let says = |name: &str| Choice { said: Some(Media::titled(name)), ..on_shield() };
        assert_eq!((id(says("Up").playing(&all)), id(says("ALIEN").playing(&all))), (Some("SHIELD of Cid"), Some("SHIELD of Bob")));
        assert_eq!(id(says("Another").playing(&all)), Some("Phone"), "none of theirs, so one's own");
        let two = [plays("Up", of("Bob", tv("Attic"))), plays("Up", tv("SHIELD"))];
        assert_eq!(id(says("Up").playing(&two)), Some("SHIELD"), "of two who watch the same, one's own");
        let home = [plays("Up", tv("SHIELD")), plays("Alien", of("Bob", at(HOME, tv("Den"))))];
        assert_eq!(id(says("Up").playing(&home)), Some("Den of Bob"), "its address is surer than a title");
    }

    #[test]
    fn of_many_who_watch_the_same_it_is_the_one_at_the_same_point() {
        let film = |who: &str, name: &str, position: f64| Player { playing: Some(Playing::new(Title { length: 6000.0, ..title("Up") }, false, position)), ..of(who, tv(name)) };
        let says = |seconds: u64| Choice { said: Some(Media { position: std::time::Duration::from_secs(seconds), ..Media::titled("Up") }), ..on_shield() };
        let all = [film("Bob", "Attic", 100.0), film("Cid", "Den", 3000.0)];
        assert_eq!((id(says(3010).playing(&all)), id(says(130).playing(&all))), (Some("Den of Cid"), Some("Attic of Bob")));
        assert_eq!((id(says(1500).playing(&all)), id(says(0).playing(&all))), (None, None), "neither of the two is here, or it is not known");
        let two = [film("Bob", "SHIELD", 100.0), film("Cid", "SHIELD", 3000.0)];
        assert_eq!((id(says(2800).playing(&two)), id(says(300).playing(&two))), (Some("SHIELD of Cid"), Some("SHIELD of Bob")), "with the TV's name the nearer one will do");
    }

    #[test]
    fn the_only_one_of_the_name_is_it_while_the_app_is_open_there() {
        let open = Choice { open: true, ..on_shield() };
        let one = [plays("Up", of("Bob", tv("SHIELD"))), plays("Heat", of("Cid", tv("Attic")))];
        assert_eq!(id(open.playing(&one)), Some("SHIELD of Bob"));
        assert!(open.target(&one).is_none(), "that is not sure enough to start something there");
        assert_eq!(id(open.stranger(&one)), Some("SHIELD of Bob"));
        let two = [one.to_vec(), vec![of("Dee", tv("SHIELD"))]].concat();
        assert_eq!(id(open.playing(&two)), None, "it may be the other one, which plays nothing");
        let own = [one.to_vec(), vec![tv("SHIELD")]].concat();
        assert_eq!((id(open.playing(&own)), id(open.target(&own))), (None, Some("SHIELD")), "one's own is known, and plays nothing");
    }

    #[test]
    fn a_shield_is_not_the_other_android_tv() {
        let (sony, shield) = (Spot::new("192.168.1.50", "Android TV"), shield());
        let on = |spot: &Spot| Choice { place: Some(spot.clone()), to: Some(spot.clone()), boxes: vec![sony.clone(), shield.clone()], ..Default::default() };
        // As a server may call it, with its address and without.
        for shields in [at(HOME, tv("SHIELD Android TV")), tv("SHIELD Android TV")] {
            let all = [plays("Up", shields)];
            assert_eq!((id(on(&sony).playing(&all)), id(on(&sony).target(&all))), (Some("SHIELD Android TV"), None), "one's own is shown, and no title goes there");
            assert!(!on(&sony).is_there(&all[0], &all) && on(&shield).is_there(&all[0], &all));
            assert_eq!(id(on(&shield).target(&all)), Some("SHIELD Android TV"));
        }
        let other = [tv("Sony Android TV"), tv("SHIELD Android TV")];
        assert_eq!((id(on(&sony).target(&other)), id(on(&shield).target(&other))), (Some("Sony Android TV"), Some("SHIELD Android TV")));
        let alone = Choice { boxes: vec![sony.clone()], ..on(&sony) };
        assert_eq!(id(alone.target(&[tv("SHIELD Android TV")])), Some("SHIELD Android TV"), "with one box it is the only word there is");
    }

    /// Behind a proxy: all come from its address.
    fn bravia(p: Player) -> Player {
        at("172.18.0.1", Player { id: "bravia".into(), name: "BRAVIA 4K VH22".into(), ..p })
    }

    fn on_sony() -> Choice {
        let sony = Spot::new("192.168.1.50", "Android TV");
        Choice { place: Some(sony.clone()), to: Some(sony.clone()), beside: true, boxes: vec![sony, shield()], open: true, ..Default::default() }
    }

    #[test]
    fn that_no_other_tv_can_be_meant_does_not_place_what_plays() {
        let on = on_sony();
        let ours = bravia(plays("Up", tv("")));
        // It is shown, but as what the server calls it: it may be in another room.
        for more in [vec![], vec![of("Bob", tv("Attic"))], vec![at("172.18.0.1", tv("SHIELD"))]] {
            let all = [vec![ours.clone()], more].concat();
            assert_eq!((id(on.playing(&all)), on.is_there(&ours, &all)), (Some("bravia"), false));
        }
        let idle_there = [ours.clone(), tv("Sony Android TV")];
        assert_eq!(id(on.playing(&idle_there)), None, "the one that is there plays nothing");
        assert_eq!(id(Choice { beside: false, ..on.clone() }.playing(&idle_there)), Some("bravia"));
        assert_eq!(id(Choice { only: true, ..on.clone() }.playing(std::slice::from_ref(&ours))), None, "the setup wants no other");
        // Once it was found there, it is.
        let found = Choice { found: vec![(on.place.clone().unwrap(), "bravia".into())], ..on.clone() };
        assert!(found.is_there(&ours, std::slice::from_ref(&ours)) && !Choice { place: Some(shield()), ..found.clone() }.is_there(&ours, std::slice::from_ref(&ours)));
        assert_eq!((id(found.playing(&[plays("Heat", tv("Bedroom")), ours.clone()])), id(found.target(&[tv("Bedroom"), ours]))), (Some("bravia"), Some("bravia")));
        // Somebody else's, on another TV of the house.
        let kids = [Player { near: true, ..plays("Cars", of("Kids", tv("Samsung"))) }];
        assert_eq!((id(on.playing(&kids)), on.is_there(&kids[0], &kids)), (None, false));
    }

    #[test]
    fn a_title_goes_to_a_tv_by_another_name_only_once_it_has_come() {
        let on = on_sony();
        let there = tv("LG webOS TV");
        assert_eq!(id(on.target(std::slice::from_ref(&there))), None, "it may be in another room");
        let opened = Choice { before: Some(vec!["LG webOS TV".into()]), ..on.clone() };
        assert_eq!(id(opened.target(std::slice::from_ref(&there))), None, "it was there before, whatever it does now");
        let came = [there.clone(), bravia(tv(""))];
        assert_eq!((id(opened.target(&came)), id(on.target(&came))), (Some("bravia"), None), "and who was there has to be known");
        let nobody = Choice { before: Some(vec![]), ..on };
        assert_eq!(id(nobody.target(&came)), None, "either could be it");
        assert_eq!(id(nobody.target(&[bravia(plays("Up", tv("")))])), None, "somebody watches there");
        assert_eq!(id(nobody.target(&[of("Bob", bravia(tv("")))])), None, "it is not ours");
        // An address of its own beside the box's is that of another TV, unless several have it: then it is a proxy's.
        let near = |name: &str| at("192.168.1.77", tv(name));
        assert_eq!((id(nobody.target(&[near("LG webOS TV")])), id(opened.target(&[near("LG webOS TV"), near("BRAVIA 4K VH22")]))), (None, Some("BRAVIA 4K VH22")));
    }

    #[test]
    fn a_viewer_named_in_the_setup_is_the_only_one() {
        let bob = |c: Choice| Choice { viewer: Some("bob".into()), ..c };
        let all = [plays("Alien", at(HOME, tv("SHIELD"))), plays("Up", of("Bob", tv("Attic"))), plays("Cars", of("Bob", tv("Phone")))];
        assert_eq!(id(bob(on_shield()).playing(&all)), Some("Attic of Bob"), "wherever that is");
        assert_eq!(id(bob(on_shield()).playing(&all[..1])), None, "even with somebody else at the TV");
        assert_eq!(id(bob(on_shield()).target(&all)), Some("SHIELD"), "a title still goes to this TV");
        let there = [plays("Up", of("Bob", tv("SHIELD"))), plays("Cars", of("Bob", tv("Attic")))];
        assert_eq!((id(bob(on_shield()).playing(&there)), id(bob(on_shield()).target(&there))), (Some("SHIELD of Bob"), Some("SHIELD of Bob")));
        let along = Player { viewers: vec!["Cid".into(), "Bob".into()], ..plays("Up", of("Cid", tv("Attic"))) };
        assert_eq!(id(bob(Choice::default()).playing(std::slice::from_ref(&along))), Some("Attic of Cid"), "or watches along");
    }

    #[test]
    fn what_was_started_from_here_is_shown_whoever_is_signed_in_there() {
        let begun = Choice { started: Some(("SHIELD of Bob".into(), "up".into())), viewer: Some("Ann".into()), ..on_shield() };
        let all = [plays("Up", of("Bob", tv("SHIELD")))];
        assert_eq!(id(begun.playing(&all)), Some("SHIELD of Bob"));
        assert_eq!(id(begun.playing(&[plays("Cars", of("Bob", tv("SHIELD")))])), None, "until something else plays there");
        assert!(begun.may_be(&of("Bob", tv("SHIELD")), &shield()) && !begun.may_be(&of("Bob", tv("Attic")), &shield()));
    }

    #[test]
    fn a_tv_comes_before_a_phone_and_the_last_one_used_before_another() {
        let phone = Player { is_tv: false, ..tv("Phone") };
        let all = [plays("Up", phone.clone()), plays("Up", tv("Bedroom")), tv("Living room")];
        let auto = Choice::default();
        assert_eq!((id(auto.playing(&all)), id(auto.target(&all))), (Some("Bedroom"), Some("Bedroom")));
        let last = Choice { last: Some("Living room".into()), ..Default::default() };
        assert_eq!((id(last.playing(&all)), id(last.target(&all))), (Some("Bedroom"), Some("Living room")));
        assert_eq!((id(auto.playing(&all[..1])), id(auto.target(&all[..1]))), (Some("Phone"), None), "a phone is not picked by itself");
        let set = Choice { named: Some("phone".into()), ..Default::default() };
        assert_eq!((id(set.playing(&all)), id(set.target(&all))), (Some("Phone"), Some("Phone")));
    }

    #[test]
    fn a_device_named_in_the_setup_is_ones_own_or_at_home() {
        let set = Choice { named: Some("Bedroom".into()), ..Default::default() };
        let near = Player { near: true, ..plays("Up", of("Bob", tv("Bedroom"))) };
        let all = [plays("Alien", of("Cid", tv("Bedroom"))), near];
        assert_eq!((id(set.playing(&all)), id(set.playing(&all[..1]))), (Some("Bedroom of Bob"), None));
        assert_eq!((id(set.target(&all)), id(set.target(&all[..1]))), (Some("Bedroom of Bob"), None));
        assert_eq!(id(Choice { viewer: Some("Ann".into()), ..set.clone() }.playing(&all)), None);
        let here = Choice { place: Some(shield()), ..set };
        let there = [all.to_vec(), vec![plays("Heat", tv("SHIELD"))]].concat();
        assert_eq!((id(here.playing(&there)), id(here.target(&there))), (Some("SHIELD"), Some("Bedroom of Bob")), "the TV looked at is shown, and titles go to the one named");
    }

    #[test]
    fn a_box_the_setup_names_is_the_only_one() {
        let set = Choice { only: true, last: Some("Bedroom".into()), ..on_shield() };
        let all = [plays("Alien", tv("Bedroom")), plays("Up", at(HOME, tv("Den")))];
        assert_eq!((id(set.playing(&all[..1])), id(set.playing(&all))), (None, Some("Den")));
        assert_eq!((id(set.target(&all[..1])), id(set.target(&all))), (None, Some("Den")));
    }

    #[test]
    fn one_that_takes_no_title_is_no_place_for_one() {
        let deaf = [Player { starts: false, ..plays("Up", tv("SHIELD")) }];
        assert_eq!((id(Choice::default().playing(&deaf)), id(Choice::default().target(&deaf))), (Some("SHIELD"), None));
    }
}
