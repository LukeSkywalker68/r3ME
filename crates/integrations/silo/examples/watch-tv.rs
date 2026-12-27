//! Follows a TV that has Silo open and says what it plays: `watch-tv <address:port> <server identity>`. With `try` after
//! that it also pauses, seeks, switches the audio and the subtitles and skips what can be skipped, and plays on. With
//! `start <profile> <title>…` it starts these titles one after the other, each over a connection of its own, and takes
//! any loan of the profile the TV asks for as approved. It is what `scripts/silo-remote-interop.sh` runs against Silo's
//! own code.

use silo::lan::discover::{Found, Transport};
use silo::lan::link::{connect, Command, Who};
use silo::lan::start::{self, Loans};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [address, identity, more @ ..] = args.as_slice() else { return Err("usage: watch-tv <address:port> <server identity> [try]".into()) };
    let found = Found { name: "TV".into(), at: address.parse()?, transport: Transport::Tls, server: String::new(), identity: identity.clone(), playing: false };
    // The server's id is its address in base64: http://silo.
    let mut who = Who { device_id: "watch-tv".into(), device_name: "watch-tv".into(), server: "aHR0cDovL3NpbG8".into(), address: "http://silo".into(), identity: identity.clone(), ..Who::default() };
    if let [mode, profile, titles @ ..] = more {
        if mode == "start" {
            who.profile = profile.clone();
            let loans = Loans::default();
            for title in titles {
                let tv = connect(&found, &who).await?;
                let approve = |asked: start::Challenge| async move {
                    println!("approved {}", asked.user_code);
                    Ok(())
                };
                match start::start(&tv, &who, &loans, title, "A title", approve).await {
                    Ok(()) => println!("{title}: plays, at {:.0}", tv.state().borrow().as_ref().map_or(0.0, |p| p.position())),
                    Err(e) => println!("{title}: {e:?}"),
                }
            }
            return Ok(());
        }
    }
    let tv = connect(&found, &who).await?;
    let mut state = tv.state();
    println!("let in");
    let show = |p: &silo::lan::link::Playing| {
        let s = &p.state;
        let moments: Vec<_> = s.context_actions.iter().flatten().map(|m| m.name.as_str()).collect();
        println!("{:?} playing={} at={:.0}/{:.0} audio={:?} of {} subtitles={:?} of {} next={} moments={moments:?}", s.session_id, s.is_playing, p.position(), s.duration, s.selected_audio_track_id, s.audio_tracks.len(), s.selected_subtitle_track_id, s.subtitle_tracks.len(), s.has_next_episode);
    };
    if more.first().is_some_and(|m| m == "try") {
        let now = state.wait_for(|p| p.as_ref().is_some_and(|p| p.state.session_id.is_some())).await?.clone().expect("waited for");
        show(&now);
        let last = |tracks: &[silo::lan::link::TvTrack]| tracks.last().map(|t| t.track_id);
        let (audio, subtitle) = (last(&now.state.audio_tracks), last(&now.state.subtitle_tracks));
        let skip = now.state.context_actions.iter().flatten().next().map(|m| Command::Moment(m.id.clone()));
        let commands = [Some(Command::Pause), Some(Command::Seek(600.0)), audio.map(Command::Audio), subtitle.map(|s| Command::Subtitle(Some(s))), Some(Command::Subtitle(None)), skip, Some(Command::Play)];
        for command in commands.into_iter().flatten() {
            let taken = tv.tell(command.clone()).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            println!("{command:?}: {taken:?}");
            if let Some(p) = state.borrow_and_update().as_ref() {
                show(p);
            }
        }
        return Ok(());
    }
    while state.changed().await.is_ok() {
        if let Some(p) = state.borrow_and_update().as_ref() {
            show(p);
        }
    }
    println!("gone");
    Ok(())
}
