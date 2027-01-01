<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/r3me-logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/images/r3me-logo.svg">
    <img alt="R3ME" src="docs/images/r3me-logo.svg" width="340">
  </picture>
</p>

<h1 align="center">R3ME: Remote 3 Media Edition</h1>

<p align="center">
  <b>The remote that knows what's playing.</b>
</p>

<p align="center">
  Your libraries, posters and album covers on the <a href="https://www.unfoldedcircle.com/">Unfolded Circle Remote 3</a>,
  for Silo, Plex, Jellyfin, Emby, Stremio and more.<br>
  <sub>An independent project, not made by Unfolded Circle</sub>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/License-GPL--3.0-blue"></a>
  <img alt="Status: beta" src="https://img.shields.io/badge/Status-beta-orange">
  <a href="https://www.rust-lang.org"><img alt="Rust" src="https://img.shields.io/badge/Rust-B7410E?logo=rust&logoColor=white"></a>
  <a href="https://slint.rs"><img alt="Slint" src="https://img.shields.io/badge/Slint-2379F4?logo=slint&logoColor=white"></a>
</p>

<p align="center">
  <img alt="A Remote 3 in front of a TV, in motion: a film with its poster and the time left, the library, a tap that plays a film, the apps, a song with its cover, who is watching, and an activity that starts" src="docs/images/r3me.webp" width="100%">
</p>

<p align="center">
  <img alt="Four remotes: a series on a Shield with its poster, a song from Spotify on an Apple TV and one on an Eversolo with their covers, and an activity that is starting" src="docs/images/remote.jpg" width="100%"><br>
  <sub>Real screens of a Remote 3, in a drawing of it; the movements above are animated. On this page only the sign-in to Silo and the activity that stopped are made up.<br>Posters, covers and logos belong to their owners.</sub>
</p>

This is a modified version of [r3cui](https://github.com/jackhric/r3cui) by Jack Hric, changed from December 2026 on. On the remote
it still calls itself r3cui.

## What R3ME adds to r3cui

r3cui is the base, and Jack Hric's work: the look, the keys that light up in the colour of what is on, switching inputs with one key,
voice, and updating on the remote itself. R3ME makes a media remote of it, for whatever your TV and your music player have on.

<table>
  <tr>
    <td width="25%" valign="top">
      <img alt="A library as cards with their pictures, under a big picture of what is new" src="docs/images/showcase/libraries.jpg" width="100%"><br>
      <b><a href="#silo">Your libraries</a></b><br>
      <sub>Silo, Plex, Jellyfin and Emby, and the lists of Stremio and Nuvio. A tap plays a title on the TV, even with the app still closed there</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="A film with its poster, the time left and the controls" src="docs/images/showcase/now-playing.jpg" width="100%"><br>
      <b><a href="#now-playing">Now playing</a></b><br>
      <sub>What the TV has on: poster, time left, skipping, audio and subtitles. Netflix, YouTube and others too</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="A song with its cover and its artist" src="docs/images/showcase/music.jpg" width="100%"><br>
      <b><a href="#eversolo">Music with its cover</a></b><br>
      <sub>From an Eversolo, and from Spotify or TIDAL on the TV, music videos included</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="The apps pinned for a Shield, with their icons" src="docs/images/showcase/apps.jpg" width="100%"><br>
      <b><a href="#the-library-and-your-apps-a-swipe-away">Your apps, a swipe away</a></b><br>
      <sub>Pin the ones you use. A tap wakes the TV, opens the app and leads on to its library</sub>
    </td>
  </tr>
  <tr>
    <td width="25%" valign="top">
      <img alt="Activities as large cards, one of them on" src="docs/images/showcase/activities.jpg" width="100%"><br>
      <b><a href="#activities">Your activities</a></b><br>
      <sub>The ones you made for the original UI, with their buttons, and how far each has got</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="Teaching a key: press it on the other remote" src="docs/images/showcase/infrared.jpg" width="100%"><br>
      <b><a href="#infrared">Any infrared remote</a></b><br>
      <sub>Learns its keys one by one, and learns one again when it did not take</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="Picking a background for each page" src="docs/images/showcase/backgrounds.jpg" width="100%"><br>
      <b><a href="#your-own-backgrounds">Your own pictures</a></b><br>
      <sub>Behind every page, and as logos of inputs and activities. Sent from your phone or computer</sub>
    </td>
    <td width="25%" valign="top">
      <img alt="A film, and over it who is watching" src="docs/images/showcase/who.jpg" width="100%"><br>
      <b><a href="#several-people-on-one-server">Your playback</a></b><br>
      <sub>With many people on one server it shows what your TV plays, and whose it is</sub>
    </td>
  </tr>
</table>

### Side by side

| | r3cui 0.7.0, where R3ME began | R3ME |
|---|---|---|
| **Libraries on the remote** | Kodi | Silo, Plex, Jellyfin, Emby, Stremio, Nuvio |
| **Now playing** | Kodi, an Apple TV, and what is cast to an Android TV | Those libraries, the apps on a Shield, Android TV or Apple TV, and music on a Denon or Eversolo |
| **Apps on the TV** | No | Pinned, and opened with a tap or a held key |
| **Activities of the original UI** | No | Yes, with their buttons and what plays in them |
| **Infrared** | No | Yes, learned on the remote |
| **Receivers and streamers** | Through Home Assistant | Denon, Marantz and Eversolo directly, others through Home Assistant |
| **A held key** | Runs a script, scene or button of Home Assistant | That, or opens an app, switches an output, sends a command |
| **Looks of Now Playing** | One | [Three](#three-looks-to-choose-from) |
| **Looks of the pinned apps** | No apps | Three: icons, wide buttons, two in a row |
| **Pages of buttons** | No | [Your own](#your-own-pages), made in the browser by dragging |
| **Backgrounds and logos** | The ones it comes with | Your own as well |
| **Inputs, volume, power, voice, lit keys, updates on the remote** | Yes | Yes |
| **Kodi** | Yes | No, Silo took its place |

If Kodi is what you use, [r3cui](https://github.com/jackhric/r3cui) is the one for you. It may have gained more since version 0.7.0.
What changed here, version by version, is in the [changelog](CHANGELOG.md).

## What it works with

| | On the remote | You need |
|---|---|---|
| [**Silo**](#silo) | The library, starting titles on the TV, now playing | A Silo Server, and Silo's app on the TV |
| [**Plex**](#plex) | The same | A Plex server on your account, and Plex on the TV |
| [**Jellyfin**, **Emby**](#jellyfin-and-emby) | The same | The server, and its app on the TV |
| [**Stremio**, **Nuvio**](#stremio-and-nuvio) | The lists of your add-ons, opening titles on the TV, now playing | The app on the TV |
| [**Activities**](#activities) | The ones from the original UI: starting them, turning them off, their buttons | Activities in the remote's web configurator |
| [**Denon AVR**](#denon-avr) (and Marantz) | Volume, inputs, power, its menus, what its network player plays | The receiver on your network |
| [**Eversolo**](#eversolo) | Volume, inputs, outputs, power, now playing with its cover | The streamer on your network |
| [**Nvidia Shield**](#nvidia-shield), Android TV | The keys, power, apps, now playing | Pairing once with a code |
| **Apple TV** | The keys, power, apps, now playing | Pairing once with a code |
| [**PlayStation 5**](#playstation-5) | The keys, power, every button of the controller | Remote Play turned on, and linking once with a code |
| [**Infrared**](#infrared) | Any device with a remote of its own | A dock, or a Global Caché blaster |
| **Home Assistant** | Volume, inputs, power, voice, scripts and scenes | An access token |

<p align="center">
  <img alt="The integrations on a remote, and how each of them is, with the addresses blurred" src="docs/images/devices/integrations.png" width="23%">
  <img alt="Learning a key: press it on the other remote" src="docs/images/devices/learn.png" width="23%">
  <img alt="The keys of a device, to be learned one by one" src="docs/images/devices/keys.png" width="23%">
</p>

Everything is added the same way: hold **Menu**, then **Integrations**, **Manage integrations**, **Add integration**. After
that:

- **Integrations**, **Global control** says which device the volume keys, the power key and the input list belong to.
- **Integrations**, **Inputs** says, for each input, which device its **Remote** (the keys) and its **Screen** belong to. Left on
  **Automatic**, the screen is that of the device the input is named after.
- **Integrations**, **Global control**, **Key actions** gives a held key something to do.

Give your devices a fixed address in your router, so they are still found after a power cut.

## Now playing

The screen of an input or an activity finds its device by its name: "Watch Shield" shows what the Shield plays, "Music
on Eversolo" the track with its cover. Under **Integrations**, **Inputs**, **Screen** you can pick another one, or **Nothing**.

<p align="center">
  <img alt="A film on the Shield, with its poster, the time left and its tracks" src="docs/images/now-playing/film.png" width="23%">
  <img alt="Netflix on the Shield: its logo, and how far it is" src="docs/images/now-playing/netflix.png" width="23%">
  <img alt="A song from Spotify on an Apple TV, with its cover" src="docs/images/now-playing/apple-tv.png" width="23%">
  <img alt="Music on an Eversolo, with the whole cover" src="docs/images/now-playing/music.png" width="23%">
</p>

What a TV box shows depends on the app in front of it:

| App | On a Shield or Android TV | On an Apple TV |
|---|---|---|
| Silo, Plex, Jellyfin, Emby, with their integration set up | The poster, the time left, and what the app lets you change: skipping, audio tracks, subtitles | The same |
| Stremio, Nuvio, with their integration set up | The poster and the time left. Needs [Developer access](#nvidia-shield) | The same, without anything more |
| Netflix, YouTube, HBO Max and any other | The picture the app gives, or its logo, the title and the time left. Needs [Developer access](#nvidia-shield) | The same, without anything more. YouTube's pictures once it is linked, [see below](#youtube-on-an-apple-tv) |

Not every app tells all of that. Where one does not say how long its title is, there is no bar, only how far it is.

Spotify's songs and music videos have the very cover Spotify has for them, with the artist, on a Shield, an Android TV and an Apple TV.
For a video its app only gives a still, or the same picture for every one, so the remote asks Spotify's public preview pages about the
song, by Spotify's own number for it and without your account.

#### YouTube on an Apple TV

YouTube gives no picture there, and does not even say that it is YouTube. To have both, with the name of the channel, link the remote to
it once:

1. On the Apple TV, open YouTube, then **Settings** and **Link with TV code**. It shows a code.
2. On the remote, hold **Menu**, then **Integrations**, **Manage integrations**, **Apple TV**, **YouTube TV code**, and type it in. Or do
   so on the web page, under the Apple TV.

A few seconds after a new video starts, the remote then asks YouTube which one it is, and the picture follows. It asks while its screen is
on, or on its charger with **Show what comes on**. The TV may say that R3ME is connected. That is the link a phone uses for casting, and
Google does not document it, so it may stop working one day.

YouTube plays no Shorts while anything is linked. So the remote never asks about a video of up to three minutes, which stays without its
picture, and Shorts may have to wait a little after a longer one has started. For a title without a picture in another app, YouTube is
only asked whether it is open on your TV. Empty the code on the remote to end all this.

#### Songs elsewhere

They may come without a cover, as from TIDAL, and some on an Eversolo or a Denon. The remote then looks one up by the
artist and the title, at Deezer, and sends nothing else there.

An Apple TV does not say who the artist is in TIDAL. The remote finds that out by the title and the exact length, at Deezer and for
music videos in Apple's public list, and shows the name with the cover. Only the title is sent. Where nothing tells which of several
songs called "Hello" it is, it stays without a cover, as that is better than a wrong one. Spotify's songs go the same way if Spotify
does not answer.

### The touch strip

The strip under the screen sets the volume. Under **Menu > Hardware > Touch strip** you can have it go **Forward and back** in what
plays instead: slide right to go on, left to go back. The screen shows the place you get to, and the TV goes there as you lift your
finger. All of the strip is about eight minutes of a film, or a whole song.

- **Strip sensitivity**, in the same place, has **Low**, **Normal** and **High**. It counts for the volume too.
- The volume stays on **+** and **−**, and two taps on the strip still mute.
- Apps that cannot be told where to go, as YouTube and Netflix on a Shield, get presses of the left or right arrow instead. How far one
  of those goes is up to the app.
- On a TV channel, and where the length is not known, the strip does nothing. A finger that only rests on it does nothing either.

### Three looks to choose from

Hold the picture, or open **Now Playing** in the menu, and pick one. Each is shown with what plays at that moment.

<p align="center">
  <img alt="Picking a look: three small previews of the film that plays" src="docs/images/now-playing/looks.png" width="23%">
  <img alt="Whole picture: the poster with everything under it" src="docs/images/now-playing/whole.png" width="23%">
  <img alt="Only the picture: the poster, with the title and the time left at its foot" src="docs/images/now-playing/picture.png" width="23%">
  <img alt="Only the picture, once it is touched: the buttons lie over it" src="docs/images/now-playing/buttons.png" width="23%">
</p>

| Look | What it is |
|---|---|
| **Edge to edge** | The picture is as wide as the screen, with the title and the buttons over its lower part. The remote comes with this one |
| **Whole picture** | Nothing covers the picture. The buttons are under it, in one row |
| **Only the picture** | The picture alone, with the title and how far it is at its foot. A touch brings the buttons, and they go after some seconds |

A tap on the picture opens the library, where there is one. In the last look it brings the buttons, and **Library** is one of them.

### Several people on one server

A media server tells its administrator what everybody plays, in your house and in any other. The remote only shows what plays on
the TV of the input you are on, whoever that is, and else what you play yourself. When it is somebody else, it says so over the
picture: "Kids is watching".

<p align="center">
  <img alt="A film on the Shield that somebody else watches, with their name over the poster" src="docs/images/now-playing/who.png" width="23%">
  <img alt="Picking whose playback Now Playing shows" src="docs/images/now-playing/whose.png" width="23%">
</p>

It knows that TV by its address, or by the title the TV itself says it plays. An Apple TV always says it, and a Shield or
Android TV with [Developer access](#nvidia-shield) on. That matters where the server cannot tell your TVs from others, as behind
a reverse proxy.

You can also say whom it is about, under **Integrations**, **Manage integrations**:

| Setting | Of | What it does |
|---|---|---|
| **Profile** | Silo, Plex, Jellyfin and Emby | Whose library the remote has, with what they have started and seen |
| **Now Playing shows** | The same, and each Shield, Android TV and Apple TV | Whose playback is taken from the server, and nobody else's. On a TV's box it is for that TV alone |

A profile can be any of your account in Silo, anybody in your Plex Home, or any user of a Jellyfin or Emby server that you are an
administrator of.

## Home screen

The remote opens on its home screen: what plays with its picture, or the time while nothing does, and under it a tile for each of
your activities or inputs, the apps you [pinned](#the-library-and-your-apps-a-swipe-away), the [lights](#lights), the
[aircon](#aircon) and the [receiver](#denon-avr). To have it open on Now Playing, as before, change **Menu > Opens on**.

- **The keys stay with the TV.** The arrows, OK, Back and Home do on this screen what they do on Now Playing. A finger picks the
  tiles. To pick one with the arrows, hold **Home**: a ring shows which it is. With nothing on, the arrows do so by themselves.
- **A tap on the card of what plays** leads to Now Playing. On it you pause, go back and on, and turn off what is on: hold that
  button, like the power key.
- **Another device that plays**, such as a player in the next room, has a card of its own. You pause it there, and a tap leads to
  its activity or input, if it has one.
- **The apps** are those you pinned for the TV box that is on, and there are none while something else is, such as a console. With
  nothing on, those of all boxes are there, and a tap on one starts its box first.
- **Hold a tile to arrange them.** Then drag each to its place: activities, apps, lights, aircon and receiver in any order. **×** takes one off
  the home screen and nowhere else, and **Add** at the end brings it back. **Done**, Back or OK ends it. What you pin or add later comes
  after the others. Your order here is its own: moving an app on the page of your apps does not change it.
- **On its charger** the remote goes dark after 10 seconds. When something new starts to play, it lights up on Now Playing for about as
  long. To leave it dark, turn off **Menu > Hardware > Display & Lighting > Show what comes on**.
- After it was dark, the remote is on its home screen again. A library, a lamp or your apps stay for a minute, and settings as long
  as you need.

**Menu > Home screen** changes to large cards instead, one under the other. The remote opens on Now Playing then, and holding **Home**
leads to them.

## The library and your apps, a swipe away

The input of a Shield, another Android TV or an Apple TV has more than one page. Swipe to the left to turn them; the dots at the
foot show which one you are on.

<p align="center">
  <img alt="The first page: Silo is open on the Shield" src="docs/images/pages/first.png" width="23%">
  <img alt="The next page: Silo's library" src="docs/images/pages/library.png" width="23%">
  <img alt="The last page: the apps pinned for the Shield, with their icons" src="docs/images/pages/apps.png" width="23%">
  <img alt="Picking the apps to pin" src="docs/images/pages/add.png" width="23%">
</p>

| Page | What is there |
|---|---|
| **First** | What plays, or the app that is open. The keys go to the TV |
| **Favourites** | The [channels you keep](#favourite-channels), while a TV app is open |
| **Library** | That of the app that is open on the TV: Silo's while it is Silo, Plex's while it is Plex. The keys move about in it, and what you pick starts on this TV |
| **Apps** | The apps you pinned. A tap opens one on the TV, waking it if it sleeps, and leads on to its library if it has one. If one does not open, the remote says why |
| **Your own** | [Pages of buttons](#your-own-pages) you made yourself, if you made some |

**Back** leads to the first page again, from the library once you are at its beginning. While an app is open that has no library on
the remote, such as Netflix, your apps are the second page.

- **To pin an app**, tap **Add** and pick it. Hold a pinned one to move it or take it off. In a browser it is the row **Apps** of
  the Shield or Apple TV, under **Integrations**: open **System**, **Configure** on the remote.
- **To have larger logos**, tap the sign at the end of the heading **Apps**, or open **Apps** in the menu, and pick **Wide buttons** or
  **Two in a row** in place of **Icons**. You see your own apps in each before you go back. There each app has its logo alone, on
  black glass, and all are as large for the eye. Where a logo does not say the name, that is beside it.
- A Shield or Android TV lists the apps it really has once [Developer access](#nvidia-shield) is on, and the usual ones until then.
- **Some apps only open with Developer access** on a Shield or Android TV: those without a link of their own, such as Jellyfin,
  Twitch, and Kodi before its version 22. The Play Store opened these for other devices until an update of August 2026.
- **An Apple TV does not say which app is open**, only which one plays. The remote knows of the apps it opened itself, and asks your
  Silo, Plex, Jellyfin and Emby servers whether theirs is open there, which takes some seconds. Plex only tells if its app there
  is set to be found by others ("Advertise as player"). Jellyfin and Emby count while their app was used in the last five minutes, as
  they list one long after it was left: after a longer pause its library is back once you use the app again.
- **Infuse, VidHub and other players** that take their titles from your Emby, Jellyfin or Plex have no library on the remote. While
  one of them is open, the library of that server's own app is not shown either.
- **If a title does not start on a TV**, or its page does not show the poster of what plays, the server may call that TV something
  quite different, such as "BRAVIA 4K VH22" for your Android TV, and not know its address, as behind a reverse proxy. The remote
  does not guess then, as it may be a TV in another room. Give the TV a name on the server that has a word of its name here in it,
  such as "Android" or "Shield". The other way round, with two Shields of which only one is set up here, give the other one a name
  there without that word, such as "Bedroom": the remote may take it for this one otherwise.
- The icons and logos come once from Apple's store, for the apps of a Shield or Android TV too: there every icon fills the same
  square. The remote cuts a logo out of the picture the app has for the Apple TV, and makes black words white, as they would not be
  seen on black. An app that is not in Apple's store has the icon of Google Play. Some logos come along with R3ME.
- The names are mostly those the TV shows under its own icons. A Shield or another Android TV tells them from Android 11 on, with
  [Developer access](#nvidia-shield); without that the remote knows several hundred by itself, and asks Google Play for the others you
  pin.

## Typing on the TV

Open a search on the TV, and the keyboard opens on the remote. What you type appears on the TV letter by letter.

- **Touch is for typing.** The arrows, OK, the volume and all other keys stay with the TV. **Back** puts the keyboard away, and so does
  the TV once its text field is left. It does not open by itself while you look through a library or the channels on the remote.
- **é ñ** has the letters with accents, and **?!#** the signs.
- **Earlier searches** are over the keys, to take one again. Only what was typed into a field to search with is kept, on the remote
  alone, and never a password.
- **Type on the TV** is a button under the logo of the app that is open. It is for apps that do not tell of their text field, such as
  YouTube on a Shield: there the letters arrive as from a keyboard.
- **Menu > Typing** has the keyboard open only with that button, turns the earlier searches off, or forgets them.

It works with a Shield, an Android TV and an Apple TV. The Apple TV does not say whether a field takes a password, except by looking
like its own search, so the remote keeps nothing typed into other fields there, and shows it as you type. It has no key for Search or
Next there either: pick that on the TV.

## Your own pages

Put on one page what you use together: Silo, the lights for a film, the volume and the sound mode, for example.

1. On the remote, open **System**, **Configure**, and scan the code or type the address into a browser.
2. Under **Your pages**, make a page and give it a name.
3. Tap what you want on it, or on a computer drag it onto the remote in the middle. The remote itself changes with it.
4. On the remote, swipe to the left past your apps.

| What | What it does |
|---|---|
| **Apps** | Opens on its TV box. If that is not on, its activity starts first |
| **Commands** | What a held key can do too: a script, scene or button of Home Assistant, a sound mode or output of your receiver, a key you taught the remote |
| **Inputs** | Goes to an input, or starts an activity |
| **Lamps** | On or off. It shows how bright the lamp is |
| **Volume** | A touch on the left makes it quieter, one on the right louder |

- **Tap a button in the browser** for its name, size, colour and icon, and whether it shows its logo, its icon or its name. **Try it**
  does what it is for.
- **On the remote, hold a button** to move it, change its size or take it off. New ones are added in the browser.
- **Beside** says where the page is: beside every input, or only those you pick, such as the one of your Shield.
- While an input shows its own library or list of channels, there are no pages beside it.
- The picture you put behind your [apps](#your-own-backgrounds) is behind these pages too.

## Silo

<p>
  <a href="https://siloserver.org">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/images/silo/brand/silo-wordmark-white.svg">
      <source media="(prefers-color-scheme: light)" srcset="docs/images/silo/brand/silo-wordmark-dark.svg">
      <img alt="Silo" src="docs/images/silo/brand/silo-wordmark-dark.svg" width="110">
    </picture>
  </a>
</p>

R3ME works with [Silo](https://siloserver.org). You need a Silo Server the remote can reach, at home or on the internet, and
Silo's app on your TV (Apple TV, Android TV or Roku), signed in to the same server.

1. Add **Silo**, and enter your server's **Address**, such as `silo.example.org`.
2. The remote shows a code. Scan it with your phone, or open the address under it, check that the codes are the same, and
   choose **Approve sign-in**. No password is kept on the remote.
3. Add the TV's box too: an [Nvidia Shield](#nvidia-shield), another Android TV or an Apple TV, and leave its input's **Screen** on
   Automatic. It then shows what Silo plays there, with [the library a swipe away](#the-library-and-your-apps-a-swipe-away) while
   Silo is open on the TV. Pin Silo among the apps there to open it from the remote.
4. To have Silo opened on the TV and its library on the remote as soon as you pick an input, give that input Silo as its
   **Screen**, under **Integrations**, **Inputs**. Do the same if you have no such box, and open Silo on the TV yourself then. As
   its **Remote**, pick Silo to have the keys browse the library on the remote, or your TV box to have them move around on the TV;
   the library is then used by touch.

<p align="center">
  <img alt="Signing in: a code to approve in Silo" src="docs/images/silo/sign-in.png" width="23%">
  <img alt="A season: each episode with its picture" src="docs/images/silo/episodes.png" width="23%">
</p>

Four settings can stay as they are:

| Setting | Left empty |
|---|---|
| **Profile** | The household's main profile |
| **Profile PIN** | Only a profile with a PIN needs it |
| **Play on** | The TV you are in front of: that of the input you are on, or of the one before. Else the one used last |
| **Now Playing shows** | [Whoever watches on that TV](#several-people-on-one-server), or else the profile of the remote |

With the keys on Silo:

| Key | In the library | While playing |
|---|---|---|
| D-pad | Moves the highlight | Left and right skip 10 seconds |
| OK | Opens, or plays on the TV | Pause and play |
| Channel up, down | The previous or next letter | 5 minutes forward or back |
| Back | One list back | Opens the library |
| Menu | Back to what plays | Opens the library |
| Previous | | From the start |
| Next | | Skips the intro or the credits when the TV offers it, or goes to the next episode |

By touch:

- **Tap** a film or an episode to play it, or a series or a library to open it. While something else plays, it takes a second
  tap, so that a stray finger does not end your film.
- **Hold** a title to only read about it, and **drag** to scroll.
- Tap the heading to go back, and the poster on Now Playing to open the library.
- What plays stands at the foot of the library: tap it to go back to it, or pause it there.

Good to know:

- **Your libraries** show the pictures you gave them in Silo, whole. One without a picture gets its newest title's, with its name
  on it.
- **On the same network as the TV**, the remote finds every Apple TV and Android TV that has Silo open, and talks to it
  directly, as Silo's own phone apps do. Audio and subtitles switch while the title plays on, and Next skips an intro.
- **A live channel** watched in Silo on a TV is on Now Playing too: what is on, the channel and its logo. Silo on the TV says
  nothing of it, so the remote asks your server, which tells only an administrator: sign in with such an account, whose first
  profile has no PIN or is the one the remote uses. The server does not say which TV it is on. Where the remote sees two
  that it could be, such as two Apple TVs on the same profile, it shows nothing. Meanwhile the keys are those of the TV itself, if its box
  has an integration here, and Back opens the library.
- **Any profile will do** on such a TV. One that is on another profile than the remote borrows the remote's for the title, so
  that it goes on where you left it, and gives it back afterwards.
- **Silo can be closed on the TV** if the remote also has its box. Picking the input then wakes the box and opens Silo, and a tap
  on a title opens it right there. With more than one box it takes the one named under **Play on**, or else the one you are in
  front of: go from the Apple TV's input to Silo's, and it opens on the Apple TV. When Silo on the TV asks who is watching,
  choose there.
- **A TV on another network**, or a Roku, is reached through the server. That takes the same account and profile on both, a
  server with Redis, and on Android TV Silo 1.2.0-beta.35 or later. Another track then restarts the title at the same spot.
- In Silo's lists of devices and sessions the remote is called "r3ME remote". It cannot play anything itself.

## Plex

1. Add **Plex**. The remote shows a code of four letters: enter it at [plex.tv/link](https://plex.tv/link), or scan the code
   with your phone. No password is kept on the remote.
2. With several servers on your account, pick one under **Server**. Left empty, it is your own. For the library of somebody else in
   your Plex Home, pick them under **Profile**, and enter their PIN under **Profile PIN** if they have one.
3. Add the TV's box, an [Nvidia Shield](#nvidia-shield), another Android TV or an Apple TV, so that the remote can open titles in
   Plex there. With more than one box it is the one whose input you were on last, unless you pick one under **Play on**.

The keys, touch and the first list are as described for [Silo](#silo). Good to know:

- **Skipping and other tracks** need Plex on the TV to listen to other apps on the network ("Advertise as player" in its
  settings, where it has that). Otherwise pause goes through the TV's box, and left and right move about on the TV itself.
- **What plays** is told only to the server's owner. On a friend's server titles still start.
- With [several people](#several-people-on-one-server) on your server, only what you or those at your own TV play is shown.
- The server is found at home first, and from outside if you have remote access turned on.

## Jellyfin and Emby

1. Add **Jellyfin** or **Emby**, and enter your server's **Address**, such as `192.168.1.20:8096`.
2. Jellyfin shows a code: enter it under **Quick Connect** in your user menu in Jellyfin. Or fill in **User name** and **Password**
   instead, as Emby needs. That is easier in a browser: open **System**, **Configure** on the remote. An administrator can have
   the library of any other user, by picking them under **Profile**.
3. Add the TV's box, so that the remote can open the app on the TV. With more than one box it is the one whose input you were on
   last, unless you pick one under **Play on**. On an Apple TV, Jellyfin's app is called Swiftfin, and Emby's Emby for TV.
   On a Shield or Android TV, turn on [Developer access](#nvidia-shield) for Jellyfin: its app there opens in no other way.

The keys, touch and the first list are as described for [Silo](#silo). A title starts on the TV once its app is open and signed
in to the same server; the remote opens the app if need be. If it asks who is watching, the arrows and OK go to the TV until you
have chosen. It needs Jellyfin 10.9 or later.

If the app on your TV is on another user than the remote, pick that one under **Now Playing shows**. The remote starts nothing on a
device that may be [somebody else's](#several-people-on-one-server), so it has to know them.

## Stremio and Nuvio

1. Add **Stremio** and sign in with the code it shows, at [link.stremio.com](https://link.stremio.com). Your library, what you
   have started and the lists of your add-ons are on the remote then. **Nuvio** has no such account: it starts with the usual
   lists of films and series, and takes the addresses of more add-ons under **Add-ons**, with spaces between them.
2. Add the TV's box, and turn on [Developer access](#nvidia-shield) for a Shield or Android TV: these apps tell nobody on the
   network what they play.

A tap on a title opens it in the app on the TV. Stremio goes on by itself if you have played it before. Otherwise the arrows and OK
on the remote go to the TV, for you to choose there; **Home** brings them back to the library. The remote asks add-ons only for lists
and descriptions, never for what to play.

## Activities

The activities you made for the original UI are still on the remote, and R3ME can run them: nothing has to be set up again.

<p align="center">
  <img alt="Holding Home: the activities to pick from" src="docs/images/devices/activities.png" width="23%">
  <img alt="An activity starting: which step it is at, and for which device" src="docs/images/devices/activity-starting.png" width="23%">
  <img alt="An activity that stopped: at which step, and which device did not answer" src="docs/images/devices/activity-failed.png" width="23%">
</p>

1. Add **Activities**. There is nothing to enter.
2. Under **Global control**, pick it for **Inputs**. **Power** goes along unless you pick something else there.

Then:

- **Hold Home and pick one** to start it. The screen shows each step; any key puts that away, and the activity goes on. If a
  device does not answer, the screen says which one. Pick the activity again to try once more.
- **Hold Power** to turn off everything that is on. Held again, it starts the activity you used last.
- **The screen** shows what plays: a game with its picture, for example, if the activity has a PlayStation from the
  [PlayStation Network integration](https://github.com/JackJPowell/uc-intg-psn) of the original UI. It takes that from a media player in
  the activity, before others from the one the activity is called after. A device that is also set up in R3ME has its own screen there.
- **The buttons** do what they do in the activity. A key it has nothing on goes to the device on its screen, if that is set up in R3ME.
  Under **Integrations**, **Inputs** you can send them elsewhere, and give the
  activity another **Screen**: Silo, for example, for the library and what plays.
- **Volume** can stay with your receiver, which also shows how loud it is. Pick Activities for it to use the activity's own
  volume buttons.
- **Held keys** can start or stop an activity too.

Good to know:

- Activities still run through the integrations you set up in the original UI, so leave those as they are.
- You make and change activities in the remote's web configurator, as before. R3ME notices by itself.
- If the screen shows nothing while something plays, look in the web configurator whether that device is **unavailable** there: its
  integration may have to be signed in again.
- A long press set up in an activity, and its own pages with buttons, are not shown in R3ME.
- An activity can be set, in its options in the web configurator, to keep the remote from sleeping. It then does so for as long
  as it is on, and empties the battery within hours.

## Your own logos

Inputs and activities can wear any logo you like.

<p align="center">
  <img alt="Uploading a logo: how it will look on the remote, before it goes there" src="docs/images/devices/logo-upload.png" width="42%">
  <img alt="Holding Home on an input that has a logo of its own" src="docs/images/devices/logo-starting.png" width="23%">
  <img alt="The icons to pick from on the remote: your own logos come first" src="docs/images/devices/logo-picker.png" width="23%">
</p>

1. On the remote, open **System**, **Configure**, and turn it on. Open the address it shows in a browser on the same Wi-Fi, or
   scan the code with your phone.
2. Under **Inputs**, press **Upload a logo** at the input or activity, and choose a PNG, JPG, WebP or SVG file.
3. See how it looks on the remote's black screen. **Remove the background** takes the white sheet off, and **Make it white** helps a
   dark logo. Then press **Use this logo**.

On the remote your logos come first among the icons of an input, so several inputs can share one.

## Your own backgrounds

Put a photo or a drawing of your own behind the remote's pages: the home screen, Now Playing, the apps, the library, the list of
inputs or activities, and the menus. All of them can have the same one, or each another.

<p align="center">
  <img alt="The home screen with a picture of one's own behind the logo of the app that is open" src="docs/images/backgrounds/home.png" width="23%">
  <img alt="The pinned apps over the same picture" src="docs/images/backgrounds/apps.png" width="23%">
  <img alt="Backgrounds in the menu: each page in small, with the picture it has" src="docs/images/backgrounds/pages.png" width="23%">
</p>

1. On the remote, hold **Menu**, open **Backgrounds** and pick a page, or **One for all pages**. Then pick **Upload**. If the
   configurator is off, turn it on there.
2. Scan the code with your phone, or open the address in a browser on the same Wi-Fi, under **Backgrounds**.
3. Press **Choose a picture**. Drag it to the part you want to see, make it larger if you like, and look at how the pages will be.
4. Under **Show it on**, pick the pages. Then press **Save to the remote**, and it is there at once.

<p align="center">
  <img alt="Cutting a picture to the remote's screen in the browser, with a preview of three pages" src="docs/images/backgrounds/upload.png" width="60%">
</p>

- The remote makes a picture as dark as the page needs to be read: a bright one more than a dark one, and a menu more than the
  home screen. **Brightness** in the browser changes that for each picture.
- On Now Playing your picture shows around an album's cover, and around a film's poster in the look
  [Whole picture](#three-looks-to-choose-from). In the other two, a poster fills the screen.
- Once they are there you can pick another picture on the remote itself, or **None** for the black again.
- Only the part you cut out goes to the remote, and it stays there. There is room for 24 pictures.

## Denon AVR

For Denon and Marantz receivers with a network connection. Enter the receiver's address, then pick **Denon AVR** under
**Global control** for the volume, the inputs and the power. The inputs carry the names you gave them on the receiver, and the
ones you removed there are left out.

Its tile on the [home screen](#home-screen) shows the sound that plays, such as Dolby Atmos, and opens the receiver's page:

- **Sound mode**: **Movie**, **Music**, **Game** and **Direct** are one tap away, and a touch on the mode shows all of them. What comes
  of **Movie**, for instance, is up to the receiver and the film, so the page shows what the receiver says it plays. A receiver without
  **Auro-3D** takes no notice of that mode.
- **Speaker preset** 1 or 2, on receivers that have them.
- **Input** and **Volume**. The bar only shows how loud it is, so that a finger on it cannot make it jump.

More about the receiver:

- A press of a volume key is one decibel. For half of one, turn on **Volume in half steps** in its setup.
- To switch the receiver on from the remote, set its **Network Control** to **Always On** (in its menu under Network).
- Older receivers take one connection at a time. If Home Assistant or another remote holds it, the remote says
  "Refused, maybe in use".
- Held keys can pick a sound mode, a speaker preset, a Quick Select, the HDMI output, the eco mode or the display's brightness.

## Eversolo

For the DMP streamers. Enter the address the streamer shows in its network settings; the port stays 9529. It can be global
volume, inputs and power. An input or activity named after it shows the track with its whole cover, its format and the time left.

- The keys play, pause and change tracks, and **Stop** pauses; **Menu** switches the streamer's display between its meters.
- The remote switches it on over the network, with an address it learns the first time the two talk. That only works on the
  same network.
- Held keys can switch the output, or the display on and off.

## PlayStation 5

The remote speaks to the PS5 the way Sony's Remote Play does, over your network and without anything in between. On the PS5, first
turn on **Settings > System > Remote Play > Enable Remote Play**, and **Settings > System > Power Saving > Features Available in Rest
Mode > Stay Connected to the Internet** and **Enable Turning On PS5 from Network**.

1. Add **PlayStation 5** under **Integrations**, and enter the PS5's address.
2. Tell it your account, best on the [remote's web page](#your-own-logos): choose **Sign in at Sony** there. You end on a white page
   that says only "redirect". Copy the whole address of that page, and paste it into **Account ID or sign-in address**. It is good for a
   few minutes. The remote only keeps your account's number, and your password stays with Sony. Your PSN name does not work there.
3. On the PS5 open **Settings > System > Remote Play > Link Device**. It shows eight digits.
4. Choose **Pair**, and type them.
5. If you have an activity for the PS5, pick it under **Activity**. Its keys go to the PS5 then, and the PS5 wakes once the activity is on.

| On the remote | On the PS5 |
|---|---|
| Arrows, OK, Back | Arrows, ✕, ○ |
| Home | To the home screen. In rest mode, it wakes the PS5 |
| Menu | Options |
| Previous, Next, or Channel down and up | L1, R1 |
| Play/Pause, Record | ✕, Create |

- **All other buttons**, such as △, L2 or the control centre, **Turn on** and **Rest mode** are commands for a held key or for a
  button on [your own pages](#your-own-pages).
- **The first press takes some seconds**, as Remote Play has to start. A minute after the last one it ends, and the PS5 is free for
  others. Meanwhile it says that a device is connected.
- **The game and its picture** on the screen of the activity come from the
  [PlayStation Network integration](https://github.com/JackJPowell/uc-intg-psn) of the original UI, as [before](#activities).

## Nvidia Shield

Enter the address, then type the code the TV shows. The same steps work for any other **Android TV** box; both can be set up
at once.

Held keys can open apps, and on a Shield also its settings, all apps, the recent apps and the context menu.

**Developer access (ADB)** is optional and off. With it the remote knows which apps are installed, opens any of them, and shows what
plays in apps that say nothing otherwise, such as Netflix, Stremio and Nuvio. On the TV, open **Settings**, **Device Preferences**, **About** and
press OK on **Build** seven times, then switch on **Network debugging** under **Developer options**. Switch **Developer access** on in
the remote and allow it on the TV. ADB is not encrypted and can do anything on the box, so leave it off on a network you share with
strangers.

Android's own commands tell the title of what plays, but not how long it is, its picture, or which song it is. So the remote puts a
small helper of its own (6 KB) into the box's folder for temporary files, and has it look whenever something else plays. The helper
reads what the apps say of what they play, tells the remote, and ends. It changes nothing on the box and sends nothing to anybody else,
and you can [read what it does](crates/integrations/androidtv/helper/R3cuiSays.java). It needs Android 10 or later. To remove it, switch
**Developer access** off in the remote and run `adb shell rm "/data/local/tmp/r3cui-says-*"` from a computer, or leave it there:
nothing else starts it.

## Live TV

Your channels on the remote, next to the TV app that plays them. R3ME reads the same list as the app, so it knows each channel's
number, its logo and what is on.

1. Add **Live TV** under Integrations. **Address** takes one of these:
   - your [Dispatcharr](https://github.com/Dispatcharr/Dispatcharr), its address alone is enough: leave **Username** and
     **Password** empty at home. If it runs elsewhere, behind a web address of its own, give that without a port, as in
     `https://tv.example.com`, with the username and XC password of a Dispatcharr user;
   - a playlist (M3U). Its guide is found by itself where the list names one, or goes into **Guide address**;
   - a server with a login (Xtream), with **Username** and **Password**.
2. Leave **Group** on **Automatic**, and the list goes along with the app: it shows the group of the channel that plays. The app
   says which channel that is, not which group you look through there, so the list changes once you play one. Pick a group to
   stay with that.
3. Open the app on the TV. The channels are a swipe away from Now Playing, and OK or a tap goes to one. The channel keys work on
   both pages.

If it does not connect, Integrations says why, under the name of Live TV:

- **Wrong name or password:** Dispatcharr's login for apps is not the one of its web page. An administrator sets it there under
  Users, the user, API & XC, **XC Password**. Without the login it works as well, as long as the remote is on the same network.
- **Nothing answers:** The port is missing or another one. Dispatcharr's is `9191` at home, as in `192.168.1.20:9191`, and mostly
  none behind a web address of its own. A provider's stands in the address it gave you.
- **It does not speak https:** Write the address with `http://` in front, as many a provider has no `https`.
- **There are no channels at this address:** Something else is there, such as a web page.

Now Playing shows what is on, how far it is, and the number and name of the channel.

**Logos** come from [tv-logos](https://github.com/tv-logo/tv-logos), a free collection for channels of over fifty countries, and
from your list where that has none. The remote looks in the country a name begins with, as in `US: HBO`, or else in the one of its
time zone; **Logos from** sets another. Turn on **The list's own logos first** to have those of your list before the others. The
remote fetches a country's overview and the logos it shows from GitHub, and a few of them from Wikimedia Commons and Imgur. Your
list itself is not sent anywhere.

### Favourite channels

Hold a channel in the list, and **Add to favourites**. Your favourites from all categories are on a page of their own, between Now
Playing and the list, each with its logo and how far what is on has got. A tap goes to one. Hold one to move it or take it off.

The TV app counts its channels within the category that is open there. So a favourite of another one is not gone to yet: the remote
says which category to open on the TV first.

### Good to know

- It knows **iMPlayer** on a Shield, an Android TV or an Apple TV, and **TiviMate** and **IPTVX**. Changing channels was tried with
  iMPlayer on both boxes and with TiviMate on a Shield.
- On a Shield or Android TV the number is typed, and the app goes there after about three seconds. iMPlayer goes at once with the
  channel keys. That box needs [Developer access](#nvidia-shield) for the remote to know which channel is on. With it the number
  also gets past an app that has given the number keys another use, such as a button mapper.
- Quick presses count together, and what you press while a channel is changing comes right after it.
- The numbers count within a group, from 1, as they do in the app. So one of the list's own groups has to be open there, not the
  app's favourites or all channels: from those a number leads elsewhere. The remote says so when that happens.
- A channel that is in several groups may be shown in another one than you have open. On a Shield or Android TV, pick a channel
  from the list, and the remote knows by its number which group it is.
- An Apple TV has no digits, so the remote opens iMPlayer's list with Back, goes through it, a press for each channel, and
  presses OK. The app needs up to ten seconds to say where it is, and then the remote closes the list with Back. A channel that
  is off air has no name there: the list is closed after about 20 seconds, and the remote says so. While you have that list open
  at the TV yourself, the first try may come out at another channel or not work at all. Then pick the channel once more.

## Local TV

For a box with an aerial, or any other that only knows its own remote: a list of its channels, which types their numbers.

- **You have an activity for it in the original UI:** add [Activities](#activities), then **Local TV**, and pick the activity
  under **Activity**. Local TV uses the codes the box has there, so there is nothing to learn, and the activity opens with the list
  of channels. If the box lacks a digit there, Integrations says which: learn that one here, or add it in the web configurator.
  An input you made yourself with Local TV for its **Screen** is then the same as that activity: picking it starts the activity,
  which brings the TV and the receiver onto the right input. You no longer need both.
- **You have none:** add **Local TV**, and learn its keys over [infrared](#infrared), the digits first. Then open the input the
  box is on, and pick Local TV for **Screen** and for **Remote**.

**Channels** are written as a name and a number each: `TV5 5.01, RPTV 5.02, GMA 7.01`. It is easier to type on the
[remote's web page](#your-own-logos).

The channels get their [logos](#live-tv) by their names. For another country than that of the remote's time zone, pick it under
**Logos from**. A channel without one shows its number.

The box says nothing back, so the channel that is marked is the one you last picked here. **Menu** opens the box's own menu, and
the arrows are for that until you leave it with **Back**.

## Aircon

An air conditioner that is in [Home Assistant](https://www.home-assistant.io) has a tile on the [home screen](#home-screen), with
the temperature it is set to. Pick it under Integrations, Home Assistant, **Aircon**: any `climate` entity will do.

The tile opens its page: temperature, how it runs, the fan and the swing, as far as the device has them. **Up** and **Down** are
warmer and cooler, **Left** and **Right** change how it runs, and **OK** turns it on and off. Several presses go out as one.

## Lights

The lights in [Home Assistant](https://www.home-assistant.io) have a tile on the [home screen](#home-screen), which says how many are
on: Govee, Hue or any other `light` entity. There is nothing to set up beyond Home Assistant itself. To leave some out, open
Integrations, Home Assistant, **Lights**, on the remote or in the browser.

- A tap on the bulb turns a lamp on or off, a finger along its bar dims it, and its name opens its page, with its colours, its
  whites and its own effects, as far as it has them.
- **Film**, **Dinner** and **Bright** dim the lamps that are on, to 20, 45 and 100 percent. With none on they turn all of them on.
  **Off** turns all off.
- By the keys: **Up** and **Down** pick a lamp, **Left** and **Right** dim it, and **OK** turns it on and off. On a lamp's page **Up**
  and **Down** dim it.

## Infrared

For a device that knows nothing but its own remote. Add **Infrared** once for each device and give it a **Name**.

1. Open **Keys** and pick one.
2. Hold the old remote a few centimetres from your dock or blaster and press the key briefly.
3. **Try it** sends the key. **Next key** goes on with the next one, **Learn again** replaces the one you have.

You can add inputs such as "HDMI 1", which become the input list, and keys of your own, which held keys can send.

- **Learning needs something that can listen**: an Unfolded Circle dock, or a [Global Caché](https://www.globalcache.com)
  iTach, Flex or GC-100, whose address goes into the device's settings. The remote does not listen by itself.
- A dock [blinks green](https://support.unfoldedcircle.com/hc/en-us/articles/13216040791068-How-to-modify-an-infrared-IR-code)
  when it learned a key, and red when it could not. It knows the common formats; for a device with a rarer one, try a Global
  Caché blaster.
- **Send from** picks what sends, from what your remote can use: a dock or one of its outputs, the remote, or a blaster. Left
  on Automatic, a dock comes first.
- Infrared is one way: the remote does not know the volume, or whether the device is on. If the old remote has separate
  keys for on and off, learn those rather than the one power key.
- It needs firmware 2.10.2 or newer on the remote.

## Beta software

This is beta software. Things may break, and things are 100% bound to change.

What was added here was built from the makers' and the community's documentation and source code, and tested against stand-ins on a
computer. Silo has also started titles on a real Nvidia Shield, and the Jellyfin part was tried against Jellyfin's public demo
server. The rest has not yet run against the real thing. If something does not work with yours, please open an
[issue](https://github.com/LukeSkywalker68/r3ME/issues).

## Warranty

These be treacherous waters. Ye be warned!

**Installing r3cui voids your Remote 3 warranty.** The remote keeps a permanent record that a custom
screen was installed. That record stays even if you go back to the original UI.

## Getting started

### Requirements

- An [Unfolded Circle Remote 3](https://www.unfoldedcircle.com/) with firmware 2.8.4 or newer, or 2.10.2 for infrared
- A computer on the same network as the remote
- Your remote's IP address and web configurator PIN. You can find both in Unfolded Circle's UI settings

### Install

Do not use the web installer on r3cui's own site: it installs the original, without Silo.

On macOS or Linux, run this and answer its questions. It installs the newest version from this repository's
[Releases](https://github.com/LukeSkywalker68/r3ME/releases):

```sh
curl -fsSLO https://github.com/LukeSkywalker68/r3ME/releases/latest/download/install.sh && sh install.sh
```

It first offers to save a backup of the remote's settings, in a folder named `r3-backup-` and the date, where you ran it.
Leave the remote in its dock meanwhile. The backup holds access keys, such as Home Assistant's, so keep it to yourself.

On Windows, download [`install.bat`](https://github.com/LukeSkywalker68/r3ME/releases/latest/download/install.bat) and
double-click it. It makes no backup: save one in the remote's web configurator first.

<details>
<summary>Install by hand instead</summary>

Download `r3cui-<version>.tar.gz` from the [Releases](https://github.com/LukeSkywalker68/r3ME/releases) page, open a terminal in
the folder with the file and run these commands: the first saves a backup, the second installs. Put your PIN and IP address
in place of `<PIN>` and `<IP>`

```sh
curl -f -u 'web-configurator:<PIN>' -OJ 'http://<IP>/api/system/backup/export'
curl -u 'web-configurator:<PIN>' \
  'http://<IP>/api/system/install/ui?void_warranty=yes' \
  --form 'file=@r3cui-<version>.tar.gz'
```

</details>

## Backup

All you have set up in R3ME, in one file: devices and their logins, global control, inputs, pinned apps, favourite channels, your
pages, learned keys, logos, backgrounds and the switches in the menu. If R3ME is reset or removed, you have it back in minutes, and a TV
box does not have to be paired again. A server may have renewed its login since the backup: then you sign in there once more.

1. On the remote, open **Menu**, **Backup**, **Save or bring one back**, and scan the code with your phone.
2. Choose a password of at least 8 characters, and tap **Save**. The file goes to your downloads.
3. To bring it back, choose the file there and type the password. You see what is in it beside what there is now. Nothing changes until
   you tap **Bring it back**.

**Undo**, on the remote or in the browser, leads back to what was there before.

- **Keep the password.** Nobody can open the file without it. It is locked on the remote, with AES-256.
- The page is on your own network and not encrypted, as all of the web configurator: save a backup at home, and not on a Wi-Fi that
  strangers use.
- Not in it: the original UI's own settings (the installer offers a backup of those), Wi-Fi, earlier searches, and the key of the web
  configurator.

## Go back to the original UI

On the remote, hold Menu, open System, tap Uninstall, then hold OK. This removes r3cui and its settings, and the remote
restarts into the original UI

<p align="center">
  <img alt="The menu, with System selected" src="docs/images/guide/menu-system.png" width="24%">
  <img alt="System, with Uninstall at the bottom" src="docs/images/guide/system.png" width="24%">
  <img alt="Uninstall r3cui: hold OK to uninstall" src="docs/images/guide/uninstall.png" width="24%">
</p>

If r3cui fails to start many times in a row, the remote goes back to the original UI by itself

Your activities, pages and integrations stay on the remote while r3cui is installed, so they are there when you go back.
Settings you changed in r3cui, such as the language, the brightness or power saving, stay as you left them. To have the old
ones back, restore your backup in the remote's web configurator and restart the remote. Wi-Fi networks and PINs are not in
the backup.

### If you can't use the remote's screen

As a last resort, run `uninstall.sh` (macOS or Linux) or `uninstall.bat` (Windows), from the same
[release](https://github.com/LukeSkywalker68/r3ME/releases/latest). It asks whether to switch back to the original UI, which
keeps r3cui installed, or to remove r3cui completely:

```sh
curl -fsSLO https://github.com/LukeSkywalker68/r3ME/releases/latest/download/uninstall.sh && sh uninstall.sh
```

<details>
<summary>By hand</summary>

```sh
curl -u 'web-configurator:<PIN>' -X PUT 'http://<IP>/api/system/install/ui?enable=false'   # original UI
curl -u 'web-configurator:<PIN>' -X DELETE 'http://<IP>/api/system/install/ui'             # remove r3cui
```

</details>

## Credits

[r3cui](https://github.com/jackhric/r3cui) by Jack Hric, which this is made from, stands on the shoulders of the existing
Remote 3 integrations:

- [Kodi integration](https://github.com/albaintor/integration-kodi) by [@albaintor](https://github.com/albaintor)
- [Home Assistant integration](https://github.com/unfoldedcircle/integration-home-assistant) by
  [@zehnm](https://github.com/zehnm) and [Unfolded Circle](https://github.com/unfoldedcircle)

What was added here learned from:

- [Silo](https://github.com/Silo-Server) by the Silo project: its API, its apps and its brand guide
- [Jellyfin](https://jellyfin.org) and [Emby](https://emby.media): the descriptions of their APIs, and
  [Jellyfin for Android TV](https://github.com/jellyfin/jellyfin-androidtv)
- [Plex](https://developer.plex.tv/pms/): the description of its server, and
  [python-plexapi](https://github.com/pushingkarmaorg/python-plexapi) for the account and the players
- [Stremio](https://github.com/Stremio): its [add-on documentation](https://github.com/Stremio/stremio-addon-sdk) and
  [stremio-core](https://github.com/Stremio/stremio-core), and [Nuvio](https://github.com/NuvioMedia/NuvioTV) by its TV app
- [Simple Icons](https://simpleicons.org) and [Wikimedia Commons](https://commons.wikimedia.org): the logos of the TV apps, which belong
  to their owners. [Where each is from](crates/r3cui/ui/assets/apps/NOTICE.txt)
- [tv-logos](https://github.com/tv-logo/tv-logos): the logos of the TV channels, which the remote fetches from there. A few that it does not have come from [Wikimedia Commons](https://commons.wikimedia.org) and from the list of
  [iptv-org](https://github.com/iptv-org/database)
- [Denon AVR](https://github.com/unfoldedcircle/integration-denonavr), [Android TV](https://github.com/unfoldedcircle/integration-androidtv),
  [Apple TV](https://github.com/unfoldedcircle/integration-appletv) and
  [Global Caché](https://github.com/unfoldedcircle/integration-globalcache) by Unfolded Circle, and
  [denonavr](https://github.com/ol-iver/denonavr) by [@ol-iver](https://github.com/ol-iver)
- [pyatv](https://github.com/postlund/pyatv) by [@postlund](https://github.com/postlund), for typing on an Apple TV. The
  same on an Android TV learned from Unfolded Circle's integration, above
- [ADB and Fire TV](https://github.com/henrikwidlund/unfoldedcircle-adbtv) and [ratv](https://github.com/henrikwidlund/ratv), for
  the icons of an Apple TV's apps, by [@henrikwidlund](https://github.com/henrikwidlund)
- [pyremoteplay](https://github.com/ktnrg45/pyremoteplay) by [@ktnrg45](https://github.com/ktnrg45), and what
  [@JackJPowell](https://github.com/JackJPowell) made of it for his
  [PlayStation integration](https://github.com/JackJPowell/uc-intg-psn): how Remote Play speaks. The client here is written after
  them, and has their tables of keys (GPL-3.0)
- [Eversolo](https://github.com/mase1981/uc-intg-eversolo) by [@mase1981](https://github.com/mase1981), and
  [Eversolo for Home Assistant](https://github.com/hchris1/Eversolo) by [@hchris1](https://github.com/hchris1)

## AI Disclaimer

This project was built with heavy use of [Claude Code](https://claude.com/claude-code).

## License

[GPL-3.0](LICENSE)

r3cui is not made by [Unfolded Circle](https://www.unfoldedcircle.com) and is not supported by them.

Android TV is a trademark of Google LLC. Apple TV is a trademark of Apple Inc., registered in the U.S. and other
countries. r3cui is not made by, affiliated with or endorsed by Google or Apple.

Silo is a trademark of Silo Media L.L.C. This project works with Silo. It is not made by, affiliated with or endorsed by
Silo Media.

NVIDIA and SHIELD are trademarks of NVIDIA Corporation. PlayStation and PS5 are trademarks of Sony Interactive Entertainment. Denon, Marantz, Eversolo, Global Caché, Plex, Jellyfin, Emby, Stremio,
Nuvio, and the names and logos of the TV apps and channels are trademarks of their owners. This project is not made by, affiliated with or
endorsed by any of them.
