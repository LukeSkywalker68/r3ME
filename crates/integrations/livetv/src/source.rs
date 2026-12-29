//! Where the channels come from: a list at an address, or a server one signs in to.

use crate::guide::{self, Guide, Time};
use crate::playlist::{self, Playlist};
use crate::xtream::{Category, Listings, Login, Stream};
use crate::Channel;
use shelf::http::{base_url, Error, Http, Request, Result};
use std::collections::HashSet;
use std::io::{Chain, Cursor, Read};
use std::sync::Arc;
use std::time::Duration;

/// A provider's whole list, or its guide, takes a while to come.
const LIST_WITHIN: Duration = Duration::from_secs(60);
const GUIDE_WITHIN: Duration = Duration::from_secs(180);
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
}

#[derive(Clone, Default)]
pub struct Source {
    http: Http,
    setup: Arc<Setup>,
}

/// The address of a list, as typed: that of a server alone is taken for a Dispatcharr's.
fn list_at(typed: &str) -> (String, Option<String>) {
    let url = base_url(typed);
    let is_server = url.split_once("://").is_some_and(|(_, rest)| !rest.contains('/'));
    if is_server { (format!("{url}{LIST_AT}"), Some(format!("{url}{GUIDE_AT}"))) } else { (url, None) }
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
        Self { http: Http::default(), setup: Arc::new(setup) }
    }

    /// After a sleep.
    pub fn reconnect(&self) {
        self.http.reconnect();
    }

    fn asks(&self, action: &str, more: &[(&str, &str)]) -> Request {
        let (user, password) = self.setup.login.as_ref().map_or(("", ""), |(u, p)| (u, p));
        // Some give an address with the file they were told to use.
        let base = base_url(&self.setup.address);
        let base = base.split("/player_api.php").next().unwrap_or(&base).split("/get.php").next().unwrap_or(&base);
        let mut query = vec![("username", user), ("password", password)];
        if !action.is_empty() {
            query.push(("action", action));
        }
        query.extend(more);
        Request::get(format!("{base}/player_api.php")).query(&query).within(LIST_WITHIN)
    }

    pub async fn channels(&self) -> Result<Channels> {
        if self.setup.login.is_none() {
            let (url, guide) = list_at(&self.setup.address);
            let group = self.setup.group.clone();
            let Playlist { guide: own, groups, channels } = self.http.read(Request::get(url).within(LIST_WITHIN), move |r| playlist::read(&mut *unpacked(r)?, group.as_deref())).await?;
            if groups.is_empty() {
                return Err(Error::Missing("There are no channels at this address".into()));
            }
            let group = self.setup.group.clone().unwrap_or_else(|| groups[0].clone());
            return Ok(Channels { groups, group, channels, guide: self.setup.guide.clone().or(own).or(guide) });
        }
        if let Some(why) = self.http.json::<Login>(self.asks("", &[])).await?.refusal() {
            return Err(Error::Missing(why.into()));
        }
        let all: Vec<Category> = self.http.json(self.asks("get_live_categories", &[])).await?;
        let groups = all.iter().map(|c| c.name.clone()).collect();
        let wanted = self.setup.group.as_ref();
        let Some(of) = all.iter().find(|c| wanted.is_none_or(|g| *g == c.name)) else {
            return Ok(Channels { groups, group: wanted.cloned().unwrap_or_default(), ..Default::default() });
        };
        let streams: Vec<Stream> = self.http.json(self.asks("get_live_streams", &[("category_id", &of.id)])).await?;
        Ok(Channels { groups, group: of.name.clone(), channels: streams.into_iter().map(Channel::from).collect(), guide: None })
    }

    /// What is on, and comes, on the channels a file tells of. `None` where they are asked for one by one (`programmes`).
    pub async fn guide(&self, of: &Channels, now: Time) -> Option<Result<Guide>> {
        let url = of.guide.clone().filter(|_| self.setup.login.is_none())?;
        let wanted: HashSet<String> = of.channels.iter().map(|c| c.guide.clone()).filter(|g| !g.is_empty()).collect();
        Some(self.http.read(Request::get(url).within(GUIDE_WITHIN), move |r| guide::read(&mut *unpacked(r)?, &wanted, now)).await)
    }

    /// What is on, and comes, on one channel, from a server that tells it so.
    pub async fn programmes(&self, channel: &str) -> Result<Vec<guide::Programme>> {
        Ok(self.http.json::<Listings>(self.asks("get_short_epg", &[("stream_id", channel), ("limit", AHEAD)])).await?.programmes())
    }

    /// Whether it is asked for one channel at a time.
    pub fn tells_each(&self) -> bool {
        self.setup.login.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::server;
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
        assert!(source.guide(&channels, 0).await.is_none() && source.tells_each());
        assert_eq!(source.programmes("22").await.unwrap()[0].title, "Rowing");
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn what_is_wrong_is_said_in_words() {
        let (at, _) = server(vec![("/list", b"<html>".to_vec()), ("/player_api.php", br#"{"user_info":{"auth":0}}"#.to_vec())]).await;
        let why = |setup: Setup| async move { Source::new(setup).channels().await.unwrap_err().to_string() };
        assert_eq!(why(Setup { address: format!("{at}/list"), ..Default::default() }).await, "There are no channels at this address");
        assert_eq!(why(Setup { address: at.clone(), login: Some(("a".into(), "b".into())), ..Default::default() }).await, "Wrong name or password");
        assert_eq!(why(Setup { address: format!("{at}/gone"), ..Default::default() }).await, "The server answered 404");
    }
}
