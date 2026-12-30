//! Where the channels come from: a list at an address, or a server one signs in to.

use crate::guide::{self, Guide, Time};
use crate::playlist::{self, Playlist};
use crate::xtream::{Category, Listings, Login, Many, Stream, WRONG};
use crate::Channel;
use shelf::http::{base_url, is_at_home, name_and_port, with_query, Error, Http, Request, Result};
use std::collections::HashSet;
use std::io::{Chain, Cursor, Read};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A provider's whole list, or its guide, takes a while to come.
const LIST_WITHIN: Duration = Duration::from_secs(60);
const GUIDE_WITHIN: Duration = Duration::from_secs(180);
/// To see whether a server is there at all.
const TRY_WITHIN: Duration = Duration::from_secs(10);
const MAX_BYTES: u64 = 96 << 20;
const AGENT: &str = concat!("Mozilla/5.0 (compatible; r3ME/", env!("CARGO_PKG_VERSION"), ")");
const DISPATCHARR_PORT: u16 = 9191;
/// What a Dispatcharr offers its list and its guide at.
const LIST_AT: &str = "/output/m3u";
const GUIDE_AT: &str = "/output/epg";
/// So many programmes are asked for of each channel: the one on now, and some to come.
const AHEAD: &str = "4";

/// What the user set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setup {
    pub address: String,
    pub login: Option<(String, String)>,
    /// Where the guide is, for a list that does not say so itself.
    pub guide: Option<String>,
    pub group: Option<String>,
}

/// The channels of the group, and what there is besides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Channels {
    pub groups: Vec<String>,
    /// The group these are of.
    pub group: String,
    pub channels: Vec<Channel>,
    guide: Option<String>,
    /// They are those anybody gets there: the login was not taken.
    pub without_login: bool,
    /// What is on is asked for one channel at a time.
    pub one_by_one: bool,
}

#[derive(Clone, Default)]
pub struct Source {
    http: Http,
    setup: Arc<Setup>,
    /// Which of the places the address may mean it is.
    found: Arc<Mutex<Option<String>>>,
}

/// A server alone, with no path to anything on it.
fn is_server(url: &str) -> bool {
    url.split_once("://").is_some_and(|(_, rest)| !rest.contains(['/', '?']))
}

/// Where what was typed may lead, the likeliest first: people leave out how a server is spoken to, or the port a Dispatcharr
/// has by itself. An address that says all of it is taken at its word.
fn places(typed: &str) -> Vec<String> {
    let first = base_url(typed);
    let (name, port) = name_and_port(&first);
    let mut all = vec![first.clone()];
    if !typed.contains("://") {
        // A provider on the internet mostly has no certificate; one at home hardly ever does.
        let (how, rest) = first.split_once("://").unwrap_or(("", &first));
        all.push(format!("{}://{rest}", if how == "https" { "http" } else { "https" }));
    }
    if port.is_none() && is_at_home(name) && is_server(&first) {
        all.insert(1, format!("http://{name}:{DISPATCHARR_PORT}"));
    }
    // One with a name on the internet mostly stands behind a web server, which has no use for that port.
    if port == Some(DISPATCHARR_PORT) && !is_at_home(name) {
        all.push(format!("https://{name}"));
    }
    // It may have been copied from the browser, with the page that was open there.
    if let Some((how, rest)) = first.split_once("://").filter(|_| !is_server(&first)) {
        all.push(format!("{how}://{}", rest.split(['/', '?']).next().unwrap_or_default()));
    }
    all
}

/// Whether to look elsewhere after this: what is there is no such server, or there is none.
fn goes_on(e: &Error) -> bool {
    !matches!(e, Error::SignedOut | Error::Missing(_) | Error::Refused { status: 429, .. })
}

/// Unpacks what is packed, whatever its name says.
fn unpacked(from: &mut dyn Read) -> std::io::Result<Box<dyn Read + '_>> {
    let mut first = [0u8; 2];
    let mut had = 0;
    while had < first.len() {
        match from.read(&mut first[had..])? {
            0 => break,
            n => had += n,
        }
    }
    let whole: Chain<Cursor<Vec<u8>>, &mut dyn Read> = Cursor::new(first[..had].to_vec()).chain(from);
    Ok(if first == [0x1f, 0x8b] { Box::new(flate2::read::MultiGzDecoder::new(whole)) } else { Box::new(whole) })
}

impl Source {
    pub fn new(setup: Setup) -> Self {
        Self { http: Http::default(), setup: Arc::new(setup), found: Arc::default() }
    }

    /// After a sleep.
    pub fn reconnect(&self) {
        self.http.reconnect();
    }

    /// The address with nothing of the files behind it: some give one with the file they were told to use.
    fn server(place: &str) -> &str {
        let cut = |all, file| str::split(all, file).next().unwrap_or(all);
        ["/player_api.php", "/panel_api.php", "/get.php", "/xmltv.php"].into_iter().fold(place, cut).trim_end_matches('/')
    }

    fn login(&self) -> [(&str, &str); 2] {
        let (user, password) = self.setup.login.as_ref().map_or(("", ""), |(u, p)| (u, p));
        [("username", user), ("password", password)]
    }

    fn request(url: String) -> Request {
        // Many a provider turns away what does not call itself a browser of some kind.
        Request::get(url).header("User-Agent", AGENT)
    }

    /// `at` is the server, once it is found.
    fn asks(&self, at: &str, action: &str, more: &[(&str, &str)]) -> Request {
        let mut query = self.login().to_vec();
        if !action.is_empty() {
            query.push(("action", action));
        }
        query.extend(more);
        Self::request(format!("{at}/player_api.php")).query(&query).within(LIST_WITHIN)
    }

    /// That nobody is there, in words that say where to look.
    pub fn nobody(&self) -> String {
        let url = base_url(&self.setup.address);
        match name_and_port(&url).1 {
            Some(port) => format!("Nothing answers at port {port}"),
            None if is_server(Self::server(&url)) => "Nothing answers. Is a port missing?".into(),
            None => "Nothing answers at this address".into(),
        }
    }

    /// The channels, from the first of the places the address may mean that has some. If none has, what is wrong with the
    /// one that was the most like it.
    pub async fn channels(&self) -> Result<Channels> {
        let known = self.found.lock().unwrap().clone();
        let places = known.map_or_else(|| places(&self.setup.address), |at| vec![at]);
        let mut wrong = None::<Error>;
        for place in &places {
            // Where there may be another, one that does not answer is not waited for long.
            let within = if places.len() > 1 { TRY_WITHIN } else { LIST_WITHIN };
            let answer = if self.setup.login.is_some() { self.behind_login(Self::server(place), within).await } else { self.in_list(place, within).await };
            match answer {
                Ok(channels) => {
                    *self.found.lock().unwrap() = Some(place.clone());
                    return Ok(channels);
                }
                Err(e) => {
                    let ends = !goes_on(&e);
                    if ends || wrong.as_ref().is_none_or(|w| matches!(w, Error::Unreachable(_)) && !matches!(e, Error::Unreachable(_))) {
                        wrong = Some(e);
                    }
                    if ends {
                        break;
                    }
                }
            }
        }
        // It may have moved.
        *self.found.lock().unwrap() = None;
        Err(wrong.unwrap_or_else(|| Error::Missing("Address missing".into())))
    }

    /// The channels of a list, which is at `place`, or is a Dispatcharr's own there.
    async fn in_list(&self, place: &str, within: Duration) -> Result<Channels> {
        let (url, guide) = if is_server(place) { (format!("{place}{LIST_AT}"), Some(format!("{place}{GUIDE_AT}"))) } else { (place.to_string(), None) };
        if within < LIST_WITHIN {
            // The list itself may take longer than it takes to see that there is one.
            self.http.read(Self::request(url.clone()).within(within), |r| std::io::copy(&mut r.take(1), &mut std::io::sink())).await?;
        }
        self.list(url, guide).await
    }

    async fn list(&self, url: String, guide: Option<String>) -> Result<Channels> {
        let group = self.setup.group.clone();
        let Playlist { guide: own, groups, channels } = self.http.read(Self::request(url).within(LIST_WITHIN), move |r| playlist::read(&mut *unpacked(r)?, group.as_deref())).await?;
        let Some(first) = groups.first().cloned() else { return Err(Error::Strange("There are no channels at this address".into())) };
        let group = self.setup.group.clone().unwrap_or(first);
        Ok(Channels { groups, group, channels, guide: self.setup.guide.clone().or(own).or(guide), ..Default::default() })
    }

    /// The channels of a server one signs in to. One that does not know the usual questions may still give its list.
    async fn behind_login(&self, at: &str, within: Duration) -> Result<Channels> {
        let wrong = match self.http.json::<Login>(self.asks(at, "", &[]).within(within)).await {
            Ok(login) => match login.refusal() {
                None => return self.of_server(at).await,
                Some(WRONG) => Error::SignedOut,
                Some(why) => return Err(Error::Missing(why.into())),
            },
            Err(e) => e,
        };
        match wrong {
            // At home a Dispatcharr gives its list to anybody, whether or not its login is the right one: that has a password
            // of its own, which is easily taken for that of its web page.
            Error::SignedOut => {
                let own = self.list(format!("{at}{LIST_AT}"), Some(format!("{at}{GUIDE_AT}"))).await;
                own.map(|channels| Channels { without_login: true, ..channels }).map_err(|_| Error::SignedOut)
            }
            Error::Refused { status, .. } if status != 429 => {
                let file = |name: &str, more: &[(&str, &str)]| with_query(&format!("{at}/{name}"), &[&self.login()[..], more].concat());
                self.list(file("get.php", &[("type", "m3u_plus"), ("output", "ts")]), Some(file("xmltv.php", &[]))).await.map_err(|_| wrong)
            }
            wrong => Err(wrong),
        }
    }

    async fn of_server(&self, at: &str) -> Result<Channels> {
        let all: Vec<Category> = self.http.json::<Many<Category>>(self.asks(at, "get_live_categories", &[])).await?.0;
        let groups = all.iter().map(|c| c.name.clone()).collect();
        let wanted = self.setup.group.as_ref();
        let of = match all.iter().find(|c| wanted.is_none_or(|g| *g == c.name)) {
            Some(of) => of.clone(),
            // Without any groups, there are only channels.
            None if all.is_empty() => Category::default(),
            None => return Ok(Channels { groups, group: wanted.cloned().unwrap_or_default(), ..Default::default() }),
        };
        let more: &[(&str, &str)] = if of.id.is_empty() { &[] } else { &[("category_id", &of.id)] };
        let id = of.id.clone();
        // All that a provider has may be far more than its answers are otherwise.
        let streams = self.http.read(self.asks(at, "get_live_streams", more), move |r| {
            let all: Many<Stream> = serde_json::from_reader(std::io::BufReader::new(r.take(MAX_BYTES))).map_err(std::io::Error::other)?;
            Ok(all.0.into_iter().filter(|s| s.is_of(&id)).map(Channel::from).collect::<Vec<_>>())
        });
        Ok(Channels { groups, group: of.name, channels: streams.await?, one_by_one: true, ..Default::default() })
    }

    /// What is on, and comes, on the channels a file tells of. `None` where they are asked for one by one (`programmes`).
    pub async fn guide(&self, of: &Channels, now: Time) -> Option<Result<Guide>> {
        let url = of.guide.clone()?;
        let wanted: HashSet<String> = of.channels.iter().map(|c| c.guide.clone()).filter(|g| !g.is_empty()).collect();
        Some(self.http.read(Self::request(url).within(GUIDE_WITHIN), move |r| guide::read(&mut *unpacked(r)?, &wanted, now)).await)
    }

    /// What is on, and comes, on one channel, from a server that tells it so.
    pub async fn programmes(&self, channel: &str) -> Result<Vec<guide::Programme>> {
        let at = self.found.lock().unwrap().clone().unwrap_or_else(|| base_url(&self.setup.address));
        Ok(self.http.json::<Listings>(self.asks(Self::server(&at), "get_short_epg", &[("stream_id", channel), ("limit", AHEAD)])).await?.programmes())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{server, server_saying};
    use std::io::Write;

    fn names(c: &Channels) -> Vec<&str> {
        c.channels.iter().map(|c| c.name.as_str()).collect()
    }

    const LIST: &str = "#EXTM3U\n#EXTINF:-1 tvg-id=\"1\" group-title=\"Films\",One\nhttp://x/1\n#EXTINF:-1 tvg-id=\"2\" group-title=\"Sport\",Two\nhttp://x/2\n";
    const GUIDE: &str = "<tv><programme start=\"20261229130000 +0000\" stop=\"20261229143000 +0000\" channel=\"2\"><title>Rowing</title></programme></tv>";

    #[tokio::test]
    async fn the_address_of_a_dispatcharr_alone_is_enough() {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(GUIDE.as_bytes()).unwrap();
        let (at, asked) = server(vec![("/output/m3u", LIST.into()), ("/output/epg", packed.finish().unwrap())]).await;
        let source = Source::new(Setup { address: at, group: Some("Sport".into()), ..Default::default() });
        let channels = source.channels().await.unwrap();
        assert_eq!((names(&channels), channels.groups.len(), channels.group.as_str()), (vec!["Two"], 2, "Sport"));
        let now = guide::time("20261229133000").unwrap();
        let guide = source.guide(&channels, now).await.unwrap().unwrap();
        assert_eq!(guide.at("2", now).0.unwrap().title, "Rowing");
        assert_eq!(*asked.lock().unwrap(), ["/output/m3u", "/output/epg"]);
    }

    #[tokio::test]
    async fn a_server_with_a_login_is_asked_for_one_group_and_each_channel() {
        let (at, asked) = server(vec![
            ("/player_api.php?username=me%20too&password=secret&action=get_live_categories", br#"[{"category_id":"4","category_name":"Films"},{"category_id":5,"category_name":"Sport"}]"#.to_vec()),
            ("/player_api.php?username=me%20too&password=secret&action=get_live_streams&category_id=5", br#"[{"name":"Two","stream_id":22}]"#.to_vec()),
            ("/player_api.php?username=me%20too&password=secret&action=get_short_epg&stream_id=22&limit=4", br#"{"epg_listings":[{"title":"Um93aW5n","start_timestamp":1,"stop_timestamp":2}]}"#.to_vec()),
            ("/player_api.php?username=me%20too&password=secret", br#"{"user_info":{"auth":1,"status":"Active"}}"#.to_vec()),
        ])
        .await;
        let source = Source::new(Setup { address: format!("{at}/get.php?x=1"), login: Some(("me too".into(), "secret".into())), group: Some("Sport".into()), guide: None });
        let channels = source.channels().await.unwrap();
        assert_eq!((names(&channels), channels.groups.len()), (vec!["Two"], 2));
        assert!(source.guide(&channels, 0).await.is_none() && channels.one_by_one);
        assert_eq!(source.programmes("22").await.unwrap()[0].title, "Rowing");
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn what_is_wrong_is_said_in_words() {
        let (at, _) = server(vec![("/list", b"<html>".to_vec()), ("/player_api.php", br#"{"user_info":{"auth":0}}"#.to_vec())]).await;
        let why = |setup: Setup| async move { Source::new(setup).channels().await.unwrap_err() };
        assert!(matches!(why(Setup { address: format!("{at}/list"), ..Default::default() }).await, Error::Strange(_)));
        assert_eq!(why(Setup { address: at.clone(), login: me(), ..Default::default() }).await, Error::SignedOut);
        assert_eq!(why(Setup { address: format!("{at}/gone"), ..Default::default() }).await.to_string(), "The server answered 404");
        let nobody = why(Setup { address: "http://127.0.0.1:1".into(), login: me(), ..Default::default() }).await;
        assert!(nobody.is_nobody());
    }

    #[test]
    fn where_nobody_is_says_what_to_look_at() {
        let said = |address: &str| Source::new(Setup { address: address.into(), ..Default::default() }).nobody();
        for typed in ["tv.example.com:9191", "http://tv.example.com:9191/channels"] {
            assert_eq!(said(typed), "Nothing answers at port 9191");
        }
        for typed in ["http://line.example.com", "line.example.com/", "http://line.example.com/get.php?username=a&password=b"] {
            assert_eq!(said(typed), "Nothing answers. Is a port missing?");
        }
        assert_eq!(said("https://example.com/list.m3u"), "Nothing answers at this address");
    }

    fn me() -> Option<(String, String)> {
        Some(("me".into(), "secret".into()))
    }

    #[test]
    fn an_address_is_taken_for_what_it_may_be() {
        assert_eq!(places("http://192.0.2.5:9191/"), ["http://192.0.2.5:9191"], "it says all there is to say");
        assert_eq!(places("192.0.2.5"), ["http://192.0.2.5", "http://192.0.2.5:9191", "https://192.0.2.5"]);
        assert_eq!(places("http://tv.local"), ["http://tv.local", "http://tv.local:9191"]);
        assert_eq!(places("line.example.com"), ["https://line.example.com", "http://line.example.com"]);
        assert_eq!(places("line.example.com:8080"), ["http://line.example.com:8080", "https://line.example.com:8080"]);
        assert_eq!(places("tv.example.com:9191"), ["http://tv.example.com:9191", "https://tv.example.com:9191", "https://tv.example.com"], "behind a web server");
        assert_eq!(places("https://tv.example.com:9191"), ["https://tv.example.com:9191", "https://tv.example.com"]);
        assert_eq!(places("http://192.0.2.5:9191/channels"), ["http://192.0.2.5:9191/channels", "http://192.0.2.5:9191"], "a page of its web site");
        for typed in ["http://x.example:80/get.php?username=a&password=b&type=m3u_plus", "http://x.example:80/player_api.php?username=a", "http://x.example:80/"] {
            assert_eq!(Source::server(typed), "http://x.example:80");
        }
    }

    #[tokio::test]
    async fn a_dispatcharr_that_does_not_take_the_login_still_gives_its_list_at_home() {
        let (at, asked) = server_saying(vec![("/output/m3u", 200, LIST.into()), ("/player_api.php", 401, br#"{"error": "Unauthorized"}"#.to_vec()), ("/", 200, b"<!doctype html>".to_vec())]).await;
        let source = Source::new(Setup { address: format!("{at}/channels"), login: me(), ..Default::default() });
        let channels = source.channels().await.unwrap();
        assert_eq!((names(&channels), channels.without_login, channels.one_by_one), (vec!["One"], true, false));
        assert_eq!(channels.guide.as_deref(), Some(format!("{at}/output/epg").as_str()));
        assert_eq!(asked.lock().unwrap().iter().filter(|p| p.starts_with("/player_api.php")).count(), 1, "a wrong password is tried once");
        source.channels().await.unwrap();
        assert!(!asked.lock().unwrap().last().unwrap().starts_with("/channels"), "it knows the place now");
        // One that is closed to the remote says why.
        let (at, _) = server_saying(vec![("/output/m3u", 403, Vec::new()), ("/player_api.php", 401, Vec::new())]).await;
        assert_eq!(Source::new(Setup { address: at, login: me(), ..Default::default() }).channels().await, Err(Error::SignedOut));
    }

    #[tokio::test]
    async fn a_provider_may_answer_in_its_own_way() {
        // Entries with numbers, no word on being let in, and every channel whatever is asked for.
        let (at, _) = server(vec![
            ("/player_api.php?username=me&password=secret&action=get_live_categories", br#"{"1":{"category_id":7,"category_name":"Films"},"2":{"category_id":"8","category_name":"Sport"}}"#.to_vec()),
            ("/player_api.php?username=me&password=secret&action=get_live_streams", br#"[{"name":"One","stream_id":1,"category_id":"7"},{"name":"Two","stream_id":2,"category_id":8}]"#.to_vec()),
            ("/player_api.php", br#"{"user_info":{"username":"me","status":"ACTIVE"},"server_info":{}}"#.to_vec()),
        ])
        .await;
        let channels = Source::new(Setup { address: at, login: me(), group: Some("Sport".into()), guide: None }).channels().await.unwrap();
        assert_eq!((names(&channels), channels.groups.clone()), (vec!["Two"], vec!["Films".to_string(), "Sport".into()]));
        // No groups at all.
        let (at, _) = server(vec![
            ("/player_api.php?username=me&password=secret&action=get_live_categories", b"null".to_vec()),
            ("/player_api.php?username=me&password=secret&action=get_live_streams", br#"[{"name":"One","stream_id":1}]"#.to_vec()),
            ("/player_api.php", br#"{"user_info":{"auth":true}}"#.to_vec()),
        ])
        .await;
        assert_eq!(names(&Source::new(Setup { address: at, login: me(), ..Default::default() }).channels().await.unwrap()), ["One"]);
        // Only the list, for this login.
        let (at, asked) = server_saying(vec![("/get.php?username=me&password=secret&type=m3u_plus&output=ts", 200, LIST.into()), ("/player_api.php", 404, Vec::new())]).await;
        let channels = Source::new(Setup { address: at.clone(), login: me(), ..Default::default() }).channels().await.unwrap();
        assert_eq!((names(&channels), channels.without_login), (vec!["One"], false));
        assert_eq!(channels.guide, Some(format!("{at}/xmltv.php?username=me&password=secret")));
        assert_eq!(asked.lock().unwrap().len(), 2);
    }
}
