//! The way to a channel, with no IO and no clock of its own: what the user wants, what the TV was told, and what it says it
//! plays lead to the next thing to tell it.
//!
//! A TV app is slow to follow, and slower to say so. Digits count as one number until about three seconds after the last, a box
//! with a list is led from wherever that is, and what a box says may be from before it was told something. So one change is
//! brought to its end before the next begins, and of what the user wants meanwhile only the last counts.

use std::time::{Duration, Instant};

/// All times here are those found on real boxes. The tests live eight times as fast.
const fn ms(n: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { n / 8 } else { n })
}

/// Presses of the channel keys that follow each other are one way to go: so long another one is waited for.
pub(crate) const GATHER: Duration = ms(450);
/// So long an app may take a digit for one more of the number before.
pub(crate) const NUMBER_ENDS: Duration = ms(4000);
/// It goes to no number sooner than this. What the box says until then is from before: it is asked every two seconds.
pub(crate) const NUMBER_TAKES: Duration = ms(2500);
/// How long a TV app may take to say that it is on another channel. iMPlayer on an Apple TV took up to ten seconds.
const ARRIVES_WITHIN: Duration = ms(20_000);
/// The same for one that goes there by its own keys.
const FOLLOWS_WITHIN: Duration = ms(5000);
/// No box takes longer to be told, through however long a list.
const TOLD_WITHIN: Duration = ms(300_000);
/// An app that was led through its list leaves that open over the picture. One more OK puts it away, once the channel is there.
pub(crate) const SETTLES: Duration = ms(700);

pub const ELSEWHERE: &str = "The TV went to another channel";
pub const STAYED: &str = "The TV stayed where it was";

/// The TV that is watched, as it says it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tv {
    /// It has keys for digits. One without them is led through the list of its app.
    pub digits: bool,
    /// Its app goes up and down a channel at once by the keys for that.
    pub by_keys: bool,
    /// The channel that is on, by its place in the list; `None` while that is not known, or for one that is not in it.
    pub at: Option<usize>,
}

/// What is to be done next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Go to this channel, so many steps down the list from the one that is on. How that went is told by `told`.
    Tune { id: u64, to: usize, steps: Option<i32> },
    /// The list of the app is to go.
    PutAway,
    Say(&'static str),
}

/// Where the user wants to go, and until when more presses may follow.
#[derive(Debug)]
struct Wanted {
    to: usize,
    after: Instant,
}

/// What the TV was told last, and is not known to have done.
#[derive(Debug)]
struct Going {
    to: usize,
    from: Option<usize>,
    /// When all the keys for it were pressed; `None` until they are.
    pressed: Option<Instant>,
    /// It is there already, though not all of them are known to be pressed.
    is_there: bool,
    until: Instant,
    /// It came out elsewhere once, and was led on from there.
    led_on: bool,
    /// The app goes there by its own keys, one channel after the other, and passes those from the first to the last of these.
    passes: Option<(usize, usize)>,
}

#[derive(Debug, Default)]
pub struct Way {
    wanted: Option<Wanted>,
    going: Option<Going>,
    /// Until then more digits would be taken for the same number.
    typing: Option<Instant>,
    /// The TV has the list of its app over the picture, as it was led through that, and when that is to go.
    list_up: bool,
    put_away: Option<Instant>,
    /// Counts what the TV was told.
    told: u64,
}

impl Way {
    /// Where the TV is to be, or else where it is.
    pub fn target(&self, tv: Tv) -> Option<usize> {
        self.wanted.as_ref().map(|w| w.to).or_else(|| self.going.as_ref().map(|g| g.to)).or(tv.at)
    }

    /// Whether there is still something to be done, for which the TV has to be looked at.
    pub fn is_busy(&self) -> bool {
        self.is_going() || self.put_away.is_some()
    }

    fn is_going(&self) -> bool {
        self.wanted.is_some() || self.going.is_some()
    }

    /// The user picked this channel.
    pub fn pick(&mut self, to: usize, now: Instant) {
        self.wanted = Some(Wanted { to, after: now });
    }

    /// The user went one up or down, to `to`, by the key for that. Whether the TV is to get that key as it is; otherwise it is
    /// told once nobody presses on.
    pub fn zap(&mut self, to: usize, tv: Tv, now: Instant) -> bool {
        if !tv.by_keys || self.wanted.is_some() || self.free_at(tv).is_some_and(|at| at > now) {
            self.wanted = Some(Wanted { to, after: now + GATHER });
            return false;
        }
        let from = self.target(tv).unwrap_or(to);
        let (first, last) = self.going.as_ref().and_then(|g| g.passes).unwrap_or((from, from));
        self.told += 1;
        self.going = Some(Going { to, from: tv.at, pressed: Some(now), is_there: false, until: now + FOLLOWS_WITHIN, led_on: false, passes: Some((first.min(to), last.max(to))) });
        true
    }

    /// The keys of the order `id` are pressed, or could not be. Whether that still matters to anybody.
    pub fn told(&mut self, id: u64, went: bool, now: Instant) -> bool {
        if self.told != id {
            return false;
        }
        self.typing = self.typing.filter(|_| went).map(|_| now + NUMBER_ENDS);
        let going = self.going.take();
        let matters = going.is_some();
        self.going = going.filter(|_| went).map(|going| Going { pressed: Some(now), until: now + ARRIVES_WITHIN, ..going });
        if self.going.take_if(|g| g.is_there).is_some() {
            self.clear_the_picture(now);
        }
        matters
    }

    /// The TV says that it is on another channel than before, `tv.at`.
    pub fn heard(&mut self, tv: Tv, now: Instant) -> Option<Order> {
        let (at, going) = (tv.at?, self.going.as_mut()?);
        let is_early = tv.digits && going.pressed.is_none_or(|pressed| now < pressed + NUMBER_TAKES);
        if going.to == at {
            // One that is led through its list gets its keys to the end first: another OK among them would pick a channel.
            going.is_there = !tv.digits && going.pressed.is_none();
            if !going.is_there {
                self.going = None;
                self.typing.take_if(|_| !is_early);
                self.clear_the_picture(now);
            }
            return None;
        }
        if let Some((first, last)) = going.passes {
            // By its own keys the app goes in its own order, which may be another.
            self.going.take_if(|_| !(first..=last).contains(&at));
            return None;
        }
        if is_early || going.from == Some(at) {
            going.from = Some(at);
            return None;
        }
        let (to, led_on) = (going.to, going.led_on);
        self.going = None;
        match (self.wanted.is_some(), tv.digits || led_on) {
            // From here it goes on to that one.
            (true, _) => None,
            (false, true) => {
                self.clear_the_picture(now);
                Some(Order::Say(ELSEWHERE))
            }
            // An app that opens its list with the first press comes out one off. From here the way is known.
            (false, false) => Some(self.tune(to, tv, now, true)),
        }
    }

    /// What is to be done now, until there is nothing.
    pub fn next(&mut self, tv: Tv, now: Instant) -> Option<Order> {
        if let Some(over) = self.going.take_if(|g| g.until <= now) {
            // It may have been away and back before it was asked again, and one that never says what it plays may well be there.
            let is_there = tv.at == Some(over.to);
            let tells = tv.at.is_some() || over.from.is_some();
            if is_there {
                self.clear_the_picture(now);
            } else if over.passes.is_none() && self.wanted.is_none() && tells {
                // Nobody knows what an OK would do there.
                self.list_up = false;
                return Some(Order::Say(STAYED));
            }
        }
        let is_free = self.free_at(tv).is_none_or(|at| at <= now);
        if let Some(wanted) = self.wanted.take_if(|w| w.after <= now && is_free) {
            if self.going.is_some() || tv.at != Some(wanted.to) {
                return Some(self.tune(wanted.to, tv, now, false));
            }
            // It is there already.
            self.clear_the_picture(now);
        }
        self.put_away.take_if(|at| *at <= now && self.wanted.is_none() && self.going.is_none())?;
        self.list_up = false;
        Some(Order::PutAway)
    }

    /// When `next` has something to do by itself.
    pub fn due(&self, tv: Tv) -> Option<Instant> {
        let set_off = self.wanted.as_ref().map(|w| self.free_at(tv).map_or(w.after, |free| free.max(w.after)));
        let put_away = self.put_away.filter(|_| !self.is_going());
        [set_off, self.going.as_ref().map(|g| g.until), put_away].into_iter().flatten().min()
    }

    /// The list is another one: `place` is where the channel of a place is in it.
    pub fn listed(&mut self, place: impl Fn(usize) -> Option<usize>) {
        self.wanted = self.wanted.take().and_then(|w| Some(Wanted { to: place(w.to)?, ..w }));
        self.going = self.going.take().and_then(|g| Some(Going { to: place(g.to)?, from: g.from.and_then(&place), passes: g.passes.and_then(|(first, last)| Some((place(first)?, place(last)?))), ..g }));
    }

    /// The user went to another TV, or left the app: neither has to do with this.
    pub fn leave(&mut self) {
        *self = Self { told: self.told, typing: self.typing, ..Self::default() };
    }

    fn tune(&mut self, to: usize, tv: Tv, now: Instant, led_on: bool) -> Order {
        self.told += 1;
        let until = now + TOLD_WITHIN;
        self.going = Some(Going { to, from: tv.at, pressed: None, is_there: false, until, led_on, passes: None });
        if tv.digits {
            self.typing = Some(until);
        } else {
            // It is not led anywhere while nobody knows from where.
            (self.list_up, self.put_away) = (self.list_up || tv.at.is_some(), None);
        }
        Order::Tune { id: self.told, to, steps: tv.at.map(|at| to as i32 - at as i32) }
    }

    fn clear_the_picture(&mut self, now: Instant) {
        self.put_away = self.list_up.then(|| now + SETTLES);
    }

    /// From when on the TV can be told something else: a number is at its end, or steps can be counted from where it is.
    fn free_at(&self, tv: Tv) -> Option<Instant> {
        if tv.digits { self.typing } else { self.going.as_ref().map(|g| g.until) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A TV app, as each was found to be.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum App {
        /// iMPlayer on a Shield: digits, and channel keys that work at once.
        KnowsKeys,
        /// TiviMate on a Shield: digits alone.
        TakesDigits,
        /// iMPlayer on an Apple TV: led through its list, by arrows and OK.
        HasAList,
    }

    const COUNT: usize = 130;

    /// The same numbers every time.
    struct Dice(u64);

    impl Dice {
        fn between(&mut self, least: u64, most: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            least + (self.0 >> 33) % (most - least + 1)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Key {
        Digit(usize),
        Arrow(i32),
        Ok,
        /// Tells that the keys before it were pressed.
        Told(u64),
    }

    #[derive(Debug, Clone, Copy)]
    enum Does {
        Up,
        Down,
        Pick(usize),
    }

    /// A TV, the user in front of it, and the way between them. Its times are in milliseconds of the real ones.
    struct Room {
        app: App,
        way: Way,
        began: Instant,
        at_ms: u64,
        /// What plays, and what it last said.
        plays: usize,
        said: usize,
        /// The digits typed, and when they are taken for a number; the place in its list while that is up.
        typed: Option<(usize, u64)>,
        list: Option<usize>,
        /// Keys on their way, each with its time.
        keys: VecDeque<(u64, Key)>,
        /// It is asked every two seconds, or says by itself what it plays some time after it went there.
        says: VecDeque<(u64, usize)>,
        asked_next: u64,
        /// How it is this time.
        takes_digits_for: u64,
        answers_after: u64,
        arrives_after: u64,
        notices: Vec<&'static str>,
        /// The places marked, as they changed.
        marked: Vec<usize>,
        log: Vec<String>,
    }

    impl Room {
        fn new(app: App, plays: usize, dice: &mut Dice) -> Self {
            Self {
                app, way: Way::default(), began: Instant::now(), at_ms: 0, plays, said: plays, typed: None, list: None, keys: VecDeque::new(), says: VecDeque::new(), asked_next: dice.between(0, 2000),
                takes_digits_for: dice.between(2700, 3300), answers_after: dice.between(50, 300), arrives_after: dice.between(5000, 10_000), notices: Vec::new(), marked: vec![plays], log: Vec::new(),
            }
        }

        fn now(&self) -> Instant {
            self.began + ms(self.at_ms)
        }

        fn tv(&self) -> Tv {
            Tv { digits: self.app != App::HasAList, by_keys: self.app == App::KnowsKeys, at: Some(self.said) }
        }

        fn note(&mut self, what: String) {
            self.log.push(format!("{:>6} {what}", self.at_ms));
        }

        fn order(&mut self, order: Order) {
            self.note(format!("-> {order:?}"));
            match order {
                Order::Say(what) => self.notices.push(what),
                Order::PutAway => self.keys.push_back((self.at_ms, Key::Ok)),
                Order::Tune { id, to, steps } => {
                    let (keys, pause) = match self.app {
                        App::HasAList => {
                            let steps = steps.expect("it is known where it is");
                            (std::iter::repeat_n(Key::Arrow(steps.signum()), steps.unsigned_abs() as usize).chain([Key::Ok]).collect::<Vec<_>>(), 350)
                        }
                        _ => ((to + 1).to_string().bytes().map(|d| Key::Digit((d - b'0') as usize)).collect(), 150),
                    };
                    let end = self.at_ms + pause * keys.len() as u64;
                    let all = keys.into_iter().enumerate().map(|(n, key)| (self.at_ms + pause * n as u64, key)).collect::<Vec<_>>();
                    assert!(self.keys.iter().all(|(_, key)| *key == Key::Ok), "told while it was still being told:\n{}", self.log.join("\n"));
                    self.keys.extend(all);
                    self.keys.push_back((end, Key::Told(id)));
                }
            }
        }

        fn takes(&mut self, key: Key) {
            self.note(format!("   {key:?}"));
            match key {
                Key::Told(id) => drop(self.way.told(id, true, self.now())),
                Key::Digit(d) => self.typed = Some((self.typed.map_or(0, |(n, _)| n * 10) + d, self.at_ms + self.takes_digits_for)),
                Key::Arrow(by) => self.list = Some((self.list.unwrap_or(self.plays) as i32 + by).clamp(0, COUNT as i32 - 1) as usize),
                Key::Ok => match self.list {
                    Some(on) if on != self.plays => {
                        self.plays = on;
                        self.says.push_back((self.at_ms + self.arrives_after, on));
                    }
                    Some(_) => self.list = None,
                    None => self.list = Some(self.plays),
                },
            }
        }

        fn does(&mut self, what: Does) {
            let (now, tv) = (self.now(), self.tv());
            let from = self.way.target(tv).unwrap();
            self.note(format!("USER {what:?} from {from}"));
            match what {
                Does::Pick(to) => self.way.pick(to, now),
                Does::Up | Does::Down => {
                    let to = if matches!(what, Does::Up) { from + 1 } else { from - 1 };
                    if self.way.zap(to, tv, now) {
                        assert!(self.typed.is_none(), "in the middle of a number:\n{}", self.log.join("\n"));
                        self.plays = if matches!(what, Does::Up) { self.plays + 1 } else { self.plays - 1 };
                    }
                }
            }
        }

        /// Ten milliseconds go by.
        fn ticks(&mut self) {
            while let Some((_, key)) = self.keys.pop_front_if(|(at, _)| *at <= self.at_ms) {
                self.takes(key);
            }
            if let Some((number, _)) = self.typed.take_if(|(_, at)| *at <= self.at_ms) {
                self.note(format!("   the number is {number}"));
                self.plays = if (1..=COUNT).contains(&number) { number - 1 } else { self.plays };
            }
            if self.app != App::HasAList && self.asked_next <= self.at_ms {
                self.says.push_back((self.at_ms + self.answers_after, self.plays));
                self.asked_next += 2000 + self.answers_after;
            }
            while let Some((_, on)) = self.says.pop_front_if(|(at, _)| *at <= self.at_ms) {
                // An Apple TV that went on meanwhile says nothing of the one before.
                if on != self.said && (self.app != App::HasAList || on == self.plays) {
                    self.said = on;
                    self.note(format!("   it says {on}"));
                    if let Some(order) = self.way.heard(self.tv(), self.now()) {
                        self.order(order);
                    }
                }
            }
            while let Some(order) = self.way.next(self.tv(), self.now()) {
                self.order(order);
            }
            let marked = self.way.target(self.tv()).unwrap();
            if self.marked.last() != Some(&marked) {
                self.marked.push(marked);
                self.note(format!("   marked {marked}"));
            }
            // It would not wake up in time for what it has to do.
            assert!(self.way.due(self.tv()).is_none_or(|due| due > self.now()), "due and not done:\n{}", self.log.join("\n"));
            self.at_ms += 10;
        }

        fn passes(&mut self, time: u64) {
            for _ in 0..time.div_ceil(10) {
                self.ticks();
            }
        }
    }

    /// Many users, each with some keys and picks after pauses of `least` to `most`. All come out where they wanted to, see the
    /// mark go there and never back, are told nothing, and have the picture to themselves in the end.
    fn many(app: App, least: u64, most: u64) {
        let mut dice = Dice(least + 7);
        for user in 0..400 {
            let mut room = Room::new(app, 60, &mut dice);
            let (mut wanted, mut marks) = (60, vec![60]);
            room.passes(500);
            for _ in 0..dice.between(1, 6) {
                let what = match dice.between(0, 9) {
                    0..=3 => Does::Up,
                    4..=5 => Does::Down,
                    6 => Does::Pick(wanted),
                    7..=8 => Does::Pick((wanted + dice.between(0, 8) as usize).saturating_sub(4).clamp(10, 120)),
                    _ => Does::Pick(dice.between(10, 120) as usize),
                };
                wanted = match what {
                    Does::Up => wanted + 1,
                    Does::Down => wanted - 1,
                    Does::Pick(to) => to,
                };
                marks.push(wanted);
                room.does(what);
                room.passes(dice.between(least, most));
            }
            room.passes(90_000);
            marks.dedup();
            let told = format!("{app:?}, pauses of {least} to {most} ms, user {user}: wanted {marks:?}, marked {:?}, notices {:?}\n{}", room.marked, room.notices, room.log.join("\n"));
            assert_eq!(room.plays, wanted, "on the wrong channel: {told}");
            assert_eq!(room.marked, marks, "the mark went elsewhere: {told}");
            assert!(room.notices.is_empty() && room.list.is_none(), "{told}");
        }
    }

    /// A room in which nothing is left to chance: the box is asked at once, and answers at once.
    fn room(app: App, plays: usize) -> Room {
        Room { takes_digits_for: 3000, answers_after: 50, arrives_after: 7000, asked_next: 0, ..Room::new(app, plays, &mut Dice(1)) }
    }

    #[test]
    fn who_goes_to_another_tv_leaves_nothing_behind() {
        for app in [App::TakesDigits, App::HasAList] {
            let mut room = room(app, 2);
            room.does(Does::Pick(9));
            room.passes(1000);
            room.does(Does::Pick(11));
            room.passes(500);
            room.way.leave();
            assert!(!room.way.is_going() && room.way.target(room.tv()) == Some(2));
            let told = room.log.iter().filter(|line| line.contains("Tune")).count();
            room.passes(60_000);
            assert_eq!((told, room.log.iter().filter(|line| line.contains("->")).count(), room.plays), (1, 1, 9), "{app:?}: {}", room.log.join("\n"));
        }
    }

    #[test]
    fn a_tv_that_goes_elsewhere_says_so_once() {
        // The app has another group open, where the number is another channel.
        let mut digits = room(App::TakesDigits, 2);
        digits.does(Does::Pick(9));
        digits.passes(2000);
        digits.typed = Some((41, digits.at_ms + 500));
        digits.passes(60_000);
        assert_eq!((digits.notices, digits.marked), (vec![ELSEWHERE], vec![2, 9, 40]));
        // One that opens its list with the first press comes out one off, and is led on.
        let mut list = room(App::HasAList, 2);
        list.does(Does::Pick(9));
        list.ticks();
        list.list = Some(1);
        list.passes(60_000);
        assert_eq!((list.plays, list.list, list.marked), (9, None, vec![2, 9]), "{}", list.log.join("\n"));
        assert!(list.notices.is_empty());
    }

    #[test]
    fn a_tv_that_does_not_follow_is_given_up() {
        let mut room = room(App::TakesDigits, 2);
        room.does(Does::Pick(200));
        room.passes(60_000);
        assert_eq!((room.notices, room.marked), (vec![STAYED], vec![2, 200, 2]), "there is no such number");
        // One that never says what it plays is not said to have stayed.
        let (mut way, tv, now) = (Way::default(), Tv { digits: true, ..Tv::default() }, Instant::now());
        way.pick(4, now);
        assert_eq!(way.next(tv, now), Some(Order::Tune { id: 1, to: 4, steps: None }));
        way.told(1, true, now);
        assert_eq!((way.target(tv), way.next(tv, now + ARRIVES_WITHIN), way.target(tv)), (Some(4), None, None));
        // Nor is one waited for that could not be told.
        let later = now + ARRIVES_WITHIN;
        way.pick(5, later);
        assert!(matches!(way.next(tv, later), Some(Order::Tune { id: 2, .. })));
        assert!(way.told(2, false, later) && !way.is_going() && !way.told(2, false, later));
        way.pick(6, later);
        assert!(matches!(way.next(tv, later), Some(Order::Tune { id: 3, .. })));
    }

    #[test]
    fn no_ok_goes_out_that_could_pick_a_channel() {
        let (now, led) = (Instant::now(), Tv { digits: false, by_keys: false, at: Some(1) });
        // The TV says it is there while it is still being led: there are two channels of that name.
        let mut way = Way::default();
        way.pick(21, now);
        assert!(matches!(way.next(led, now), Some(Order::Tune { id: 1, steps: Some(20), .. })));
        let there = Tv { at: Some(21), ..led };
        assert_eq!((way.heard(there, now + SETTLES), way.next(there, now + SETTLES * 3)), (None, None));
        way.told(1, true, now + SETTLES * 4);
        assert_eq!(way.next(there, now + SETTLES * 4), None);
        assert!(way.is_busy() && !way.is_going(), "its list has yet to go");
        assert_eq!((way.next(there, now + SETTLES * 5), way.is_busy()), (Some(Order::PutAway), false));
        // It could not be led, as nobody knew from where: there is no list to put away.
        let mut way = Way::default();
        way.pick(4, now);
        assert!(matches!(way.next(Tv { at: None, ..led }, now), Some(Order::Tune { steps: None, .. })));
        way.told(1, false, now);
        way.pick(1, now);
        assert_eq!((way.next(led, now), way.next(led, now + SETTLES * 2)), (None, None));
    }

    #[test]
    fn a_long_way_through_a_list_is_waited_for() {
        let mut room = room(App::HasAList, 2);
        room.does(Does::Pick(120));
        room.passes(30_000);
        room.does(Does::Pick(100));
        room.passes(120_000);
        assert_eq!((room.plays, room.list, room.marked), (100, None, vec![2, 120, 100]), "{}", room.log.join("\n"));
        assert!(room.notices.is_empty());
    }

    #[test]
    fn another_list_keeps_what_is_still_in_it() {
        let (now, tv) = (Instant::now(), Tv { digits: true, at: Some(3), ..Tv::default() });
        let mut way = Way::default();
        way.pick(5, now);
        way.listed(|i| Some(i + 1));
        assert_eq!(way.target(tv), Some(6), "one more came before it");
        way.next(tv, now);
        way.listed(|i| Some(i + 1));
        assert_eq!(way.target(tv), Some(7));
        way.listed(|_| None);
        assert_eq!((way.target(tv), way.is_going()), (Some(3), false));
    }

    const PAUSES: [(u64, u64); 6] = [(80, 400), (300, 1000), (600, 2000), (1500, 3000), (2500, 4500), (4000, 9000)];

    #[test]
    fn an_app_with_digits_goes_where_the_user_wants() {
        PAUSES.iter().for_each(|(least, most)| many(App::TakesDigits, *least, *most));
    }

    #[test]
    fn an_app_that_knows_the_channel_keys_goes_where_the_user_wants() {
        PAUSES.iter().for_each(|(least, most)| many(App::KnowsKeys, *least, *most));
    }

    #[test]
    fn an_app_that_is_led_through_its_list_goes_where_the_user_wants() {
        PAUSES.iter().for_each(|(least, most)| many(App::HasAList, *least, *most));
    }
}
