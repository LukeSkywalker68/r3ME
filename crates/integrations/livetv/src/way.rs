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
const TOLD_WITHIN: Duration = ms(900_000);
/// A TV that is led to a channel names that no sooner than this. What it names until then may be the one before.
const NAMED_AFTER: Duration = ms(4000);
/// An app that was led through its list leaves that open. It is put away once the channel is there.
pub(crate) const SETTLES: Duration = ms(700);

pub const ELSEWHERE: &str = "The TV went to another channel";
pub const STAYED: &str = "The TV stayed where it was";
/// One that was led there may well be there: it says nothing of a channel that does not play.
pub const UNSAID: &str = "No sign of that channel: it may be off air";

/// The TV that is watched, as it says it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tv {
    /// It has keys for digits. One without them is led through the list of its app.
    pub digits: bool,
    /// Its app goes up and down a channel at once by the keys for that.
    pub by_keys: bool,
    /// Back opens the list of its app at the channel that is on, and closes it.
    pub by_back: bool,
    /// The channel that is on, by its place in the list; `None` while that is not known, or for one that is not in it.
    pub at: Option<usize>,
}

/// What is to be done next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Go to this channel, so many steps down the list from the one that is on. The list may be up from the way before. How that
    /// went is told by `told`.
    Tune { id: u64, to: usize, steps: Option<i32>, list_up: bool },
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
    /// What the TV said as it was told, or since then of the time before.
    from: Option<usize>,
    /// Where the steps were counted from, if that was one it had not named.
    left: Option<usize>,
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
    /// Where one that is led through its list was left, though it never said so: a channel that does not play has no name there.
    left_at: Option<usize>,
    /// The TV has the list of its app up, as it was led through that, and when that is to go.
    list_up: bool,
    put_away: Option<Instant>,
    /// Until then at most it is still pressed through that, and takes nothing else; and whether the list was up before.
    leading: Option<(Instant, bool)>,
    /// Until then the list is on its way out.
    closing: Option<Instant>,
    /// Counts what the TV was told.
    told: u64,
}

impl Way {
    /// Where the TV is to be, or else where it is.
    pub fn target(&self, tv: Tv) -> Option<usize> {
        self.wanted.as_ref().map(|w| w.to).or_else(|| self.going.as_ref().map(|g| g.to)).or(tv.at)
    }

    /// From where the channel keys go one up or down. That may be a channel that does not play, so that they get past it.
    pub fn stands(&self, tv: Tv) -> Option<usize> {
        self.left_at.filter(|_| !self.is_going()).or(self.target(tv))
    }

    /// Whether there is still something to be done, for which the TV has to be looked at.
    pub fn is_busy(&self) -> bool {
        self.is_going() || self.put_away.is_some() || self.leading.is_some()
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
        self.going = Some(Going { to, from: tv.at, left: None, pressed: Some(now), is_there: false, until: now + FOLLOWS_WITHIN, led_on: false, passes: Some((first.min(to), last.max(to))) });
        true
    }

    /// The keys of the order `id` are pressed, or could not be. Whether that still matters to anybody.
    pub fn told(&mut self, id: u64, went: bool, now: Instant) -> bool {
        if self.told != id {
            return false;
        }
        self.typing = self.typing.filter(|_| went).map(|_| now + NUMBER_ENDS);
        let (going, led) = (self.going.take(), self.leading.take());
        let matters = going.is_some();
        self.going = going.filter(|g| went && !g.is_there).map(|going| Going { pressed: Some(now), until: now + ARRIVES_WITHIN, ..going });
        match led {
            // What did not get through opened no list.
            Some((_, was_up)) if !went => self.list_up = was_up,
            Some(_) if self.going.is_none() => self.clear_the_picture(now),
            _ => {}
        }
        matters
    }

    /// The TV says that it is on another channel than before, `tv.at`.
    pub fn heard(&mut self, tv: Tv, now: Instant) -> Option<Order> {
        self.left_at = None;
        let (at, going) = (tv.at?, self.going.as_mut()?);
        // What it says while it is still being told is from before.
        let is_early = going.pressed.is_none_or(|pressed| tv.digits && now < pressed + NUMBER_TAKES);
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
        // It may name late where it was left; but later still it came out there now, as it was not there before.
        let is_late = going.left == Some(at) && going.pressed.is_some_and(|pressed| now < pressed + NAMED_AFTER);
        if is_early || is_late || going.from == Some(at) {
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

    /// The TV says that it plays something that is not in the list.
    pub fn strays(&mut self) {
        self.left_at = None;
    }

    /// What is to be done now, until there is nothing.
    pub fn next(&mut self, tv: Tv, now: Instant) -> Option<Order> {
        if let Some(over) = self.going.take_if(|g| g.until <= now) {
            // It may have been away and back before it was asked again, and one that never says what it plays may well be there.
            let is_there = tv.at == Some(over.to);
            let tells = tv.at.is_some() || over.from.is_some();
            if is_there {
                self.clear_the_picture(now);
            } else if over.passes.is_none() && tells {
                let is_led = !tv.digits && tv.by_back;
                if is_led {
                    self.left_at = Some(over.to);
                    self.clear_the_picture(now);
                } else {
                    // Nobody knows whether that list is still up, or what an OK would do there.
                    self.list_up = false;
                }
                if self.wanted.is_none() {
                    return Some(Order::Say(if is_led { UNSAID } else { STAYED }));
                }
            }
        }
        let is_free = self.free_at(tv).is_none_or(|at| at <= now);
        if let Some(wanted) = self.wanted.take_if(|w| w.after <= now && is_free) {
            if self.going.is_some() || self.left_at.is_some() || tv.at != Some(wanted.to) {
                return Some(self.tune(wanted.to, tv, now, false));
            }
            // It is there already.
            self.clear_the_picture(now);
        }
        self.put_away.take_if(|at| *at <= now && self.wanted.is_none() && self.going.is_none())?;
        (self.list_up, self.closing) = (false, tv.by_back.then(|| now + SETTLES));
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
        self.left_at = self.left_at.and_then(&place);
        self.wanted = self.wanted.take().and_then(|w| Some(Wanted { to: place(w.to)?, ..w }));
        self.going = self.going.take().and_then(|g| Some(Going { to: place(g.to)?, from: g.from.and_then(&place), left: g.left.and_then(&place), passes: g.passes.and_then(|(first, last)| Some((place(first)?, place(last)?))), ..g }));
    }

    /// The user went to another TV, or left the app: neither has to do with this.
    pub fn leave(&mut self) {
        *self = Self { told: self.told, typing: self.typing, ..Self::default() };
    }

    /// Another group is open in the app, where the places are others. If its list is up, that is still to go.
    pub fn regroup(&mut self, tv: Tv, now: Instant) {
        let (list_up, leading) = (self.list_up && tv.by_back, self.leading.filter(|_| tv.by_back));
        self.leave();
        (self.list_up, self.leading) = (list_up, leading);
        if leading.is_none() {
            self.clear_the_picture(now);
        }
    }

    /// How far down the list of the app it is to the channel `to`, from the one at which that comes up.
    fn steps(to: usize, left: Option<usize>, at: Option<usize>) -> Option<i32> {
        let from = match (left, at) {
            // Who picks the same one again saw that the TV is not there. If it is after all, this goes as far past it, and it is
            // led back. Above the first one is the search, so where it could end there it goes down a little, to one the TV will
            // name anew, and is led on from that.
            (Some(left), Some(at)) if left == to && to * 2 >= at => at,
            (Some(left), _) if left == to => return Some(if at == Some(left + 1) { 2 } else { 1 }),
            _ => left.or(at)?,
        };
        Some(to as i32 - from as i32)
    }

    fn tune(&mut self, to: usize, tv: Tv, now: Instant, led_on: bool) -> Order {
        self.told += 1;
        let left = self.left_at.take().filter(|_| !tv.digits);
        let (steps, until, list_up) = (Self::steps(to, left, tv.at), now + TOLD_WITHIN, self.list_up);
        self.going = Some(Going { to, from: tv.at, left, pressed: None, is_there: false, until, led_on, passes: None });
        if tv.digits {
            self.typing = Some(until);
        } else {
            // It is not led anywhere while nobody knows from where.
            (self.list_up, self.put_away, self.leading) = (list_up || steps.is_some(), None, Some((until, list_up)));
        }
        Order::Tune { id: self.told, to, steps, list_up }
    }

    fn clear_the_picture(&mut self, now: Instant) {
        self.put_away = self.list_up.then(|| now + SETTLES);
    }

    /// From when on the TV can be told something else: a number is at its end, or steps can be counted from where it is.
    fn free_at(&self, tv: Tv) -> Option<Instant> {
        if tv.digits {
            return self.typing;
        }
        [self.going.as_ref().map(|g| g.until), self.leading.map(|(until, _)| until), self.closing].into_iter().flatten().max()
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
        Back,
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
        /// Until then the list is only just opening or closing, and presses are lost.
        moves_until: u64,
        /// It was led above the first channel, where the search is.
        searches: bool,
        /// There are channels that do not play: the TV says nothing of them.
        silent: Option<usize>,
        /// An OK without the list stops the picture.
        stopped: bool,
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
                app, way: Way::default(), began: Instant::now(), at_ms: 0, plays, said: plays, typed: None, list: None, moves_until: 0, searches: false, silent: None, stopped: false, keys: VecDeque::new(), says: VecDeque::new(), asked_next: dice.between(0, 2000),
                takes_digits_for: dice.between(2700, 3300), answers_after: dice.between(50, 300), arrives_after: dice.between(5000, 10_000), notices: Vec::new(), marked: vec![plays], log: Vec::new(),
            }
        }

        fn now(&self) -> Instant {
            self.began + ms(self.at_ms)
        }

        fn tv(&self) -> Tv {
            Tv { digits: self.app != App::HasAList, by_keys: self.app == App::KnowsKeys, by_back: self.app == App::HasAList, at: Some(self.said) }
        }

        fn note(&mut self, what: String) {
            self.log.push(format!("{:>6} {what}", self.at_ms));
        }

        fn order(&mut self, order: Order) {
            self.note(format!("-> {order:?}"));
            match order {
                Order::Say(what) => self.notices.push(what),
                Order::PutAway => self.keys.push_back((self.at_ms, Key::Back)),
                Order::Tune { id, to, steps, list_up } => {
                    let opens = self.app == App::HasAList && !list_up;
                    let begins = self.at_ms + if opens { 1500 } else { 0 };
                    let (keys, pause) = match self.app {
                        App::HasAList => {
                            let steps = steps.expect("it is known where it is");
                            (std::iter::repeat_n(Key::Arrow(steps.signum()), steps.unsigned_abs() as usize).chain([Key::Ok]).collect::<Vec<_>>(), 200)
                        }
                        _ => ((to + 1).to_string().bytes().map(|d| Key::Digit((d - b'0') as usize)).collect(), 150),
                    };
                    let end = begins + pause * keys.len() as u64;
                    let all = keys.into_iter().enumerate().map(|(n, key)| (begins + pause * n as u64, key)).collect::<Vec<_>>();
                    assert!(self.keys.iter().all(|(_, key)| *key == Key::Back), "told while it was still being told:\n{}", self.log.join("\n"));
                    self.keys.extend(opens.then_some((self.at_ms, Key::Back)));
                    self.keys.extend(all);
                    self.keys.push_back((end, Key::Told(id)));
                }
            }
        }

        fn takes(&mut self, key: Key) {
            let is_lost = self.at_ms < self.moves_until && matches!(key, Key::Arrow(_) | Key::Ok | Key::Back);
            self.note(format!("   {key:?}{}", if is_lost { ", lost" } else { "" }));
            match key {
                _ if is_lost => {}
                Key::Told(id) => drop(self.way.told(id, true, self.now())),
                Key::Digit(d) => self.typed = Some((self.typed.map_or(0, |(n, _)| n * 10) + d, self.at_ms + self.takes_digits_for)),
                Key::Arrow(by) => match &mut self.list {
                    Some(on) => match on.checked_add_signed(by as isize) {
                        Some(next) => *on = next.min(COUNT - 1),
                        None => self.searches = true,
                    },
                    None => self.opens(),
                },
                Key::Ok => match self.list {
                    Some(on) if on != self.plays => {
                        self.plays = on;
                        if self.silent != Some(on) {
                            self.says.push_back((self.at_ms + self.arrives_after, on));
                        }
                    }
                    Some(_) => {}
                    None => self.stopped = true,
                },
                Key::Back if self.list.is_some() => (self.list, self.moves_until) = (None, self.at_ms + 500),
                Key::Back => self.opens(),
            }
        }

        /// The list comes up at the channel that plays.
        fn opens(&mut self) {
            (self.list, self.moves_until) = (Some(self.plays), self.at_ms + 1000);
        }

        fn does(&mut self, what: Does) {
            let from = self.way.stands(self.tv()).unwrap();
            self.does_from(what, from);
        }

        fn does_from(&mut self, what: Does, from: usize) {
            let (now, tv) = (self.now(), self.tv());
            assert_eq!(self.way.stands(tv), Some(from));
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
            assert!(room.notices.is_empty() && room.list.is_none() && !room.stopped && !room.searches, "{told}");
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
        // So does one whose list the user had opened at the TV: it is closed at first, and takes a few of the presses to open.
        let mut list = room(App::HasAList, 2);
        list.opens();
        list.passes(2000);
        list.does(Does::Pick(40));
        list.passes(60_000);
        assert_eq!((list.plays, list.list, list.marked, list.stopped), (40, None, vec![2, 40], false), "{}", list.log.join("\n"));
    }

    #[test]
    fn a_channel_that_does_not_play_is_counted_from_all_the_same() {
        let mut room = room(App::HasAList, 2);
        room.silent = Some(9);
        room.does(Does::Pick(9));
        room.passes(40_000);
        assert_eq!((room.plays, room.list, room.notices.as_slice()), (9, None, &[UNSAID][..]), "{}", room.log.join("\n"));
        room.does(Does::Pick(12));
        room.passes(40_000);
        assert_eq!((room.plays, room.list, room.notices.len()), (12, None, 1), "{}", room.log.join("\n"));
        assert_eq!(room.log.iter().filter(|line| line.contains("Tune")).count(), 2, "at once, and not by way of another");
        // Back to the one it still says it is on.
        room.silent = Some(20);
        room.does(Does::Pick(20));
        room.passes(40_000);
        room.does(Does::Pick(12));
        room.passes(40_000);
        assert_eq!(room.plays, 12, "{}", room.log.join("\n"));
    }

    /// Whoever sees that the TV did not go there tries again, and it does: from however little was wrong, and at the top too.
    #[test]
    fn a_second_try_goes_there() {
        for (plays, to) in [(2, 3), (2, 4), (2, 6), (5, 4), (9, 6), (2, 1), (2, 0), (9, 1)] {
            let mut room = room(App::HasAList, plays);
            // The user has the list open at the TV, so that this closes it, and the presses are lost.
            room.opens();
            room.passes(2000);
            let mut tries = 0;
            while room.plays != to && tries < 3 {
                room.does(Does::Pick(to));
                room.passes(60_000);
                tries += 1;
            }
            let told = format!("from {plays} to {to}, {tries} tries: {:?}\n{}", room.notices, room.log.join("\n"));
            assert!(room.plays == to && room.said == to && room.list.is_none() && !room.searches, "{told}");
            assert!(tries <= 2, "{told}");
        }
    }

    /// So does whoever goes on by the channel keys: one press may get lost, and those after it count again.
    #[test]
    fn the_channel_keys_do_not_stay_one_behind() {
        for (what, by) in [(Does::Up, 1), (Does::Down, -1)] {
            let mut room = room(App::HasAList, 50);
            room.opens();
            room.passes(2000);
            for press in 1..=5 {
                room.does(what);
                room.passes(60_000);
                let on = 50 + if press == 1 { 0 } else { press * by };
                assert_eq!((room.plays as i32, room.list, room.notices.len()), (on, None, 1), "press {press}: {}", room.log.join("\n"));
            }
        }
    }

    #[test]
    fn the_channel_keys_get_past_one_that_does_not_play() {
        for (what, silent, to) in [(Does::Up, 3, 4), (Does::Down, 1, 0)] {
            let mut room = room(App::HasAList, 2);
            room.silent = Some(silent);
            room.does(what);
            room.passes(40_000);
            assert_eq!((room.plays, room.list, room.way.target(room.tv())), (silent, None, Some(2)));
            room.does_from(what, silent);
            room.passes(40_000);
            assert_eq!((room.plays, room.list, room.notices.as_slice(), room.searches), (to, None, &[UNSAID][..], false), "{}", room.log.join("\n"));
        }
        // One that does not play and is picked again is gone past, and led back to: nobody knows better.
        let mut room = room(App::HasAList, 20);
        room.silent = Some(18);
        for _ in 0..2 {
            room.does(Does::Pick(18));
            room.passes(60_000);
            assert_eq!((room.plays, room.list, room.searches), (18, None, false), "{}", room.log.join("\n"));
        }
        // Near the top that would end in the search, however often it is tried.
        for (plays, silent) in [(3, 0), (9, 1), (9, 4)] {
            let mut room = self::room(App::HasAList, plays);
            room.silent = Some(silent);
            for _ in 0..4 {
                room.does(Does::Pick(silent));
                room.passes(60_000);
                assert_eq!((room.plays, room.list, room.searches), (silent, None, false), "{}", room.log.join("\n"));
            }
            // And back to the one it still names.
            room.does(Does::Pick(plays));
            room.passes(60_000);
            assert_eq!((room.plays, room.list, room.searches), (plays, None, false), "{}", room.log.join("\n"));
        }
    }

    #[test]
    fn a_name_that_comes_late_does_not_lead_astray() {
        for late in [20_300, 22_000, 24_000, 27_000] {
            let mut room = room(App::HasAList, 2);
            room.arrives_after = late;
            room.does(Does::Pick(9));
            room.passes(3000);
            room.does(Does::Pick(12));
            room.passes(19_000);
            room.arrives_after = 7000;
            room.passes(60_000);
            assert_eq!((room.plays, room.list, room.notices.len()), (12, None, 0), "{late}: {}", room.log.join("\n"));
        }
    }

    #[test]
    fn the_list_goes_when_the_app_has_another_group_open() {
        // While the keys are still being pressed, and while the name is waited for.
        for after in [2000, 7000] {
            let mut room = room(App::HasAList, 2);
            room.does(Does::Pick(9));
            room.passes(after);
            room.way.regroup(room.tv(), room.now());
            room.does(Does::Pick(9));
            room.way.listed(|_| None);
            room.passes(10_000);
            assert_eq!((room.plays, room.list, room.way.list_up), (9, None, false), "{}", room.log.join("\n"));
            room.passes(20_000);
            room.does(Does::Up);
            room.passes(40_000);
            assert_eq!((room.plays, room.list), (10, None), "{}", room.log.join("\n"));
        }
    }

    #[test]
    fn what_did_not_get_through_opened_no_list() {
        let (now, led) = (Instant::now(), Tv { by_back: true, at: Some(2), ..Tv::default() });
        let mut way = Way::default();
        for id in 1..=2 {
            way.pick(9, now);
            assert_eq!(way.next(led, now), Some(Order::Tune { id, to: 9, steps: Some(7), list_up: false }));
            assert!(way.told(id, false, now) && !way.is_busy());
        }
        // One that says nothing any more after a channel that does not play still has its list put away.
        way.pick(9, now);
        assert!(way.next(led, now).is_some() && way.told(3, true, now));
        let (silent, later) = (Tv { at: None, ..led }, now + ARRIVES_WITHIN);
        assert_eq!((way.next(silent, later), way.next(silent, later + SETTLES)), (Some(Order::Say(UNSAID)), Some(Order::PutAway)));
        way.pick(12, later + SETTLES);
        assert_eq!(way.next(silent, later + SETTLES), None, "the list is on its way out");
        assert_eq!(way.next(silent, later + SETTLES * 2), Some(Order::Tune { id: 4, to: 12, steps: Some(3), list_up: false }));
        way.told(4, true, later + SETTLES * 3);
        assert_eq!(way.heard(Tv { at: Some(12), ..led }, later + SETTLES * 4), None);
        assert_eq!(way.next(led, later + SETTLES * 6), Some(Order::PutAway));
    }

    /// Nobody knows what Back does in IPTVX, or an OK where it did not go.
    #[test]
    fn an_app_nobody_knows_is_left_alone_where_it_stayed() {
        let (now, tv) = (Instant::now(), Tv { at: Some(2), ..Tv::default() });
        let mut way = Way::default();
        for id in 1..=2 {
            way.pick(3, now);
            assert!(matches!(way.next(tv, now), Some(Order::Tune { steps: Some(1), .. })), "always from where it says it is");
            way.told(id, true, now);
            assert_eq!((way.next(tv, now + ARRIVES_WITHIN), way.next(tv, now + ARRIVES_WITHIN * 2)), (Some(Order::Say(STAYED)), None));
        }
        way.pick(2, now);
        assert_eq!((way.next(tv, now), way.next(tv, now + SETTLES * 2)), (None, None), "it is there, and no OK goes out");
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
        assert_eq!(way.next(tv, now), Some(Order::Tune { id: 1, to: 4, steps: None, list_up: false }));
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
        let (now, led) = (Instant::now(), Tv { digits: false, by_keys: false, by_back: true, at: Some(1) });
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
