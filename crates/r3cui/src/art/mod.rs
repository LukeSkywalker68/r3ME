//! Artwork: fetching it, and turning it into the poster, backdrop and grain the screen shows.

pub(crate) mod cover;
mod logo;
pub(crate) mod vibrant;

use std::time::Duration;

const FETCH_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_IMAGE_BYTES: u64 = 24 << 20;
/// What plays can be as wide as the screen, a poster as well as the cover of an album.
const POSTER_SIZE: (u32, u32) = (480, 720);
const COVER_SIDE: u32 = POSTER_SIZE.0;
/// A wide one is kept as high as that: it goes off the screen to both sides.
const STILL_SIZE: (u32, u32) = (1280, 720);
const WALL_POSTER_SIZE: (u32, u32) = (136, 204);
const WALL_STILL_SIZE: (u32, u32) = (136, 77);
const CARD_SIZE: (u32, u32) = (210, 118);
const SCENE_SIZE: (u32, u32) = (480, 372);
const BACKDROP_SIZE: (u32, u32) = (120, 200);
/// Twice what it is drawn at.
const APP_ICON_SIDE: u32 = 224;
/// How much of a wide one's width goes on each side.
const APP_ICON_SIDES: f32 = 0.09;
/// How much of an icon a logo takes that comes with nothing behind it.
const APP_LOGO: f32 = 0.68;
const APP_GROUND: image::Rgba<u8> = image::Rgba([38, 40, 44, 255]);

/// An address without the login it may carry (`http://name:password@host/...`), and that login as the header that
/// sends it. The login never goes out in the address, and never into a log.
fn login(url: &str) -> (String, Option<String>) {
    use base64::Engine;
    let Some((scheme, rest)) = url.split_once("://") else { return (url.to_string(), None) };
    let host_ends = rest.find('/').unwrap_or(rest.len());
    let Some(at) = rest[..host_ends].rfind('@') else { return (url.to_string(), None) };
    let plain = |part: &str| String::from_utf8_lossy(&unescape(part)).into_owned();
    let (name, password) = rest[..at].split_once(':').unwrap_or((&rest[..at], ""));
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", plain(name), plain(password)));
    (format!("{scheme}://{}", &rest[at + 1..]), Some(format!("Basic {basic}")))
}

/// `%xx` escapes undone.
fn unescape(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    out
}

/// How an image handed over whole is addressed, in place of somewhere to fetch it: `data:<type>;base64,<bytes>`.
const DATA_SCHEME: &str = "data:";
const DATA_ENCODING: &str = ";base64,";

/// The address as a log may show it: without its login, without what comes after a `?`, where some servers have a token,
/// and without the image if it is one.
pub(crate) fn shown(url: &str) -> String {
    if url.starts_with(DATA_SCHEME) {
        return format!("{DATA_SCHEME}({} characters)", url.len());
    }
    let url = login(url).0;
    url.split_once('?').map_or_else(|| url.clone(), |(address, _)| format!("{address}?…"))
}

fn embedded(url: &str) -> Option<anyhow::Result<Vec<u8>>> {
    use base64::Engine;
    let (_, encoded) = url.strip_prefix(DATA_SCHEME)?.split_once(DATA_ENCODING)?;
    Some(base64::engine::general_purpose::STANDARD.decode(encoded).map_err(Into::into))
}

/// The connections pictures come over, kept open from one to the next: a wall is dozens of them from one server.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().max_idle_connections_per_host(4).build())
}

/// Over HTTP or HTTPS, or the image itself in a `data:` address.
pub(crate) fn fetch_image(url: &str) -> anyhow::Result<image::DynamicImage> {
    use std::io::Read;
    if let Some(bytes) = embedded(url) {
        return Ok(image::load_from_memory(&bytes?)?);
    }
    let (url, login) = login(url);
    let mut request = agent().get(&url).timeout(FETCH_TIMEOUT);
    if let Some(login) = &login {
        request = request.set("Authorization", login);
    }
    let mut bytes = Vec::new();
    request.call()?.into_reader().take(MAX_IMAGE_BYTES).read_to_end(&mut bytes)?;
    Ok(image::load_from_memory(&bytes)?)
}

/// Whether a picture that could not be fetched may well be there another time: there was no net, or its server had enough to do.
pub(crate) fn may_come(e: &anyhow::Error) -> bool {
    match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::Status(status, _)) => *status == 429 || *status >= 500,
        Some(ureq::Error::Transport(_)) => true,
        None => e.is::<std::io::Error>(),
    }
}

/// The one at `or`, if there is such an address, where `url` leads to none.
pub(crate) fn fetch_image_or(url: &str, or: &str) -> anyhow::Result<image::DynamicImage> {
    match fetch_image(url) {
        Err(e) if !or.is_empty() => {
            tracing::debug!("picture {}: {e:#}", shown(url));
            fetch_image(or)
        }
        fetched => fetched,
    }
}

pub(crate) type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;
pub(crate) fn pixels(img: image::RgbaImage) -> Pixels {
    Pixels::clone_from_slice(img.as_raw(), img.width(), img.height())
}
/// The picture of what plays, in its own shape: a poster, the square cover of an album, or a wide still.
pub(crate) fn poster_pixels(img: &image::DynamicImage) -> Pixels {
    let filter = image::imageops::FilterType::Triangle;
    let (w, h) = POSTER_SIZE;
    let cut = match img.width() as f32 / img.height().max(1) as f32 {
        ..0.85 => img.resize_to_fill(w, h, filter),
        ..1.2 => img.resize_to_fill(COVER_SIDE, COVER_SIDE, filter),
        // No larger than it is: the screen goes by that.
        ..2.0 => img.resize(STILL_SIZE.0.min(img.width()), STILL_SIZE.1.min(img.height()), filter),
        _ => {
            let high = img.height().min(STILL_SIZE.0 / 2);
            img.resize_to_fill(2 * high, high, filter)
        }
    };
    pixels(cut.to_rgba8())
}
/// Whether a picture is a still of a video and not the cover of an album.
pub(crate) fn is_still(img: &image::DynamicImage) -> bool {
    img.width() * 2 > img.height() * 3
}
/// A picture of the library, at the size it is drawn. There are many, so only a logo has an alpha channel.
#[derive(Debug, Clone)]
pub(crate) enum LibraryPicture {
    Whole(slint::SharedPixelBuffer<slint::Rgb8Pixel>),
    Clear(Pixels),
}

impl LibraryPicture {
    fn whole(img: &image::RgbImage) -> Self {
        Self::Whole(slint::SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
    }

    /// Of one colour, a pixel large.
    pub(crate) fn plain(colour: [u8; 3]) -> Self {
        Self::whole(&image::RgbImage::from_pixel(1, 1, image::Rgb(colour)))
    }

    /// How much memory it takes.
    pub(crate) fn bytes(&self) -> usize {
        match self {
            Self::Whole(p) => p.as_bytes().len(),
            Self::Clear(p) => p.as_bytes().len(),
        }
    }

    pub(crate) fn image(self) -> slint::Image {
        match self {
            Self::Whole(p) => slint::Image::from_rgb8(p),
            Self::Clear(p) => slint::Image::from_rgba8(p),
        }
    }

    #[cfg(test)]
    pub(crate) fn new(width: u32, height: u32) -> Self {
        Self::Whole(slint::SharedPixelBuffer::new(width, height))
    }

    #[cfg(test)]
    pub(crate) fn width(&self) -> u32 {
        match self {
            Self::Whole(p) => p.width(),
            Self::Clear(p) => p.width(),
        }
    }

    #[cfg(test)]
    pub(crate) fn height(&self) -> u32 {
        match self {
            Self::Whole(p) => p.height(),
            Self::Clear(p) => p.height(),
        }
    }
}

/// Where in the library a picture goes, which decides its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Cut {
    /// On the wall: a poster, or a wide picture as wide as one.
    Wall,
    /// On a card, whole.
    Card,
    /// Big, over the cards.
    Scene,
    /// Whole, with nothing around it: the logo of a channel.
    Logo,
    /// The same, with no more around it than it is: for a tile that gives each logo its size.
    Bare,
}

impl Cut {
    pub(crate) fn pixels(self, img: &image::DynamicImage) -> LibraryPicture {
        let fill = |(w, h): (u32, u32)| img.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgb8();
        let cut = match self {
            Self::Wall if img.width() > img.height() => fill(WALL_STILL_SIZE),
            Self::Wall => fill(WALL_POSTER_SIZE),
            Self::Card => whole_on_card(img, fill(CARD_SIZE)),
            Self::Scene => fill(SCENE_SIZE),
            Self::Logo => return LibraryPicture::Clear(pixels(logo_alone(img, LOGO_TILE, LOGO_ROOM))),
            Self::Bare => return LibraryPicture::Clear(pixels(trimmed(&logo_alone(img, LOGO_BARE, LOGO_BARE)))),
        };
        LibraryPicture::whole(&cut)
    }
}

/// The picture a channel's logo is in, and the room it has there.
const LOGO_TILE: (u32, u32) = (240, 180);
const LOGO_ROOM: (u32, u32) = (232, 164);
const LOGO_BARE: (u32, u32) = (360, 150);
/// The same where it stands for what plays.
const LOGO_SCREEN: (u32, u32) = (816, 460);
const LOGO_SCREEN_ROOM: (u32, u32) = (750, 390);
/// A small logo is not drawn larger than so many times what it is.
const LOGO_GROWS: u32 = 3;

/// A channel's logo as the picture of what plays.
pub(crate) fn logo_on_screen(img: &image::DynamicImage) -> image::DynamicImage {
    logo_alone(img, LOGO_SCREEN, LOGO_SCREEN_ROOM).into()
}

/// A picture in small, for a line of text beside it: a logo in a square, or as it is.
pub(crate) fn beside_a_line(img: &image::DynamicImage, is_logo: bool) -> Pixels {
    const SIDE: u32 = 132;
    if is_logo {
        return pixels(logo_alone(img, (SIDE, SIDE), (SIDE * 5 / 6, SIDE * 5 / 6)));
    }
    pixels(img.resize(SIDE, SIDE, image::imageops::FilterType::Triangle).to_rgba8())
}

/// A logo in the middle, with nothing behind it. One that would not be seen on the dark screen is on a light plate, no larger
/// than it takes; one that is a picture of its own has its corners rounded.
fn logo_alone(img: &image::DynamicImage, (w, h): (u32, u32), room: (u32, u32)) -> image::RgbaImage {
    let bare = bare_logo(img);
    let logo = bare.as_ref().unwrap_or(img);
    let fitted = |clear: u32| {
        let (w, h) = (room.0 - 2 * clear, room.1 - 2 * clear);
        logo.resize(w.min(logo.width() * LOGO_GROWS), h.min(logo.height() * LOGO_GROWS), image::imageops::FilterType::Triangle).to_rgba8()
    };
    let mut fit = fitted(0);
    let seen: Vec<_> = fit.pixels().filter(|p| p.0[3] > 127).collect();
    let light = |p: &image::Rgba<u8>| p.0[..3].iter().copied().max().unwrap_or_default();
    let is_dark = bare.is_some() && seen.iter().filter(|p| light(p) < 90).count() * 2 > seen.len();
    let mut all = image::RgbaImage::new(w, h);
    let put = |all: &mut image::RgbaImage, img: &image::RgbaImage| image::imageops::overlay(all, img, ((w - img.width()) / 2).into(), ((h - img.height()) / 2).into());
    let clear = room.1 / 12;
    if is_dark {
        fit = fitted(clear);
        let mut plate = image::RgbaImage::from_pixel(fit.width() + 2 * clear, fit.height() + 2 * clear, image::Rgba([0xE4, 0xE6, 0xE8, 255]));
        round(&mut plate, clear);
        put(&mut all, &plate);
    } else if bare.is_none() {
        round(&mut fit, clear);
    }
    put(&mut all, &fit);
    all
}

/// Rounds the corners of a picture.
fn round(img: &mut image::RgbaImage, radius: u32) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = (radius as f32).min(w / 2.0).min(h / 2.0);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (dx, dy) = ((r - x).max(x - (w - r)).max(0.0), (r - y).max(y - (h - r)).max(0.0));
        let inside = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
        p.0[3] = (f32::from(p.0[3]) * inside) as u8;
    }
}

/// How much narrower or wider than a card a picture may be to simply fill it: what that cuts off does not show.
const NEARLY: std::ops::RangeInclusive<f32> = 0.92..=1.08;

/// A picture of another shape than the card, such as an upright poster, stands whole in the middle of it. The rest is
/// the picture `filled`, soft and dark.
fn whole_on_card(img: &image::DynamicImage, filled: image::RgbImage) -> image::RgbImage {
    let (w, h) = CARD_SIZE;
    let shape = (img.width() * h) as f32 / (img.height() * w).max(1) as f32;
    if NEARLY.contains(&shape) {
        return filled;
    }
    let mut card = image::imageops::blur(&filled, 6.0);
    for p in card.pixels_mut() {
        p.0 = p.0.map(|c| (c as f32 * 0.45) as u8);
    }
    let whole = img.resize(w, h, image::imageops::FilterType::Triangle).to_rgb8();
    image::imageops::overlay(&mut card, &whole, ((w - whole.width()) / 2).into(), ((h - whole.height()) / 2).into());
    card
}
/// A logo with nothing behind it, cut to what can be seen of it: such a picture is mostly empty, where an icon with rounded
/// corners, or a round one, is mostly full.
fn bare_logo(img: &image::DynamicImage) -> Option<image::DynamicImage> {
    let img = img.to_rgba8();
    let full = img.pixels().filter(|p| p.0[3] > 127).count();
    if full == 0 || full as f32 / (img.width() * img.height()) as f32 > 0.75 {
        return None;
    }
    Some(trimmed(&img).into())
}

/// Without what can be seen through at its edges. One that is nothing else stays as it is.
fn trimmed(img: &image::RgbaImage) -> image::RgbaImage {
    let seen = img.enumerate_pixels().filter(|(.., p)| p.0[3] > 8);
    let (left, top, right, bottom) = seen.fold((u32::MAX, u32::MAX, 0, 0), |(l, t, r, b), (x, y, _)| (l.min(x), t.min(y), r.max(x), b.max(y)));
    if left > right {
        return img.clone();
    }
    image::imageops::crop_imm(img, left, top, right - left + 1, bottom - top + 1).to_image()
}

/// An app's icon as the remote keeps it: square. One that is wider, as those of an Apple TV are, stands in the middle,
/// with what is at its edges carried on over the rest. Its sides are only ground, and give way for the rest to be larger.
/// A logo with nothing behind it gets a ground, and keeps clear of its edges: so all icons are of one size.
pub(crate) fn app_icon(img: &image::DynamicImage) -> image::RgbaImage {
    let (side, filter) = (APP_ICON_SIDE, image::imageops::FilterType::Triangle);
    if let Some(logo) = bare_logo(img) {
        let room = (side as f32 * APP_LOGO) as u32;
        let logo = logo.resize(room, room, filter).to_rgba8();
        let mut icon = image::RgbaImage::from_pixel(side, side, APP_GROUND);
        image::imageops::overlay(&mut icon, &logo, ((side - logo.width()) / 2).into(), ((side - logo.height()) / 2).into());
        return icon;
    }
    let shape = img.width() as f32 / img.height().max(1) as f32;
    if NEARLY.contains(&shape) {
        return img.resize_to_fill(side, side, filter).to_rgba8();
    }
    let sides = if shape > 1.0 { (img.width() as f32 * APP_ICON_SIDES) as u32 } else { 0 };
    let whole = img.crop_imm(sides, 0, img.width() - 2 * sides, img.height()).resize(side, side, filter).to_rgba8();
    let (left, top) = ((side - whole.width()) / 2, (side - whole.height()) / 2);
    // A single line drawn on and on shows as streaks, so what is carried on is softened along the edge.
    let edge = image::imageops::blur(&whole, 6.0);
    image::RgbaImage::from_fn(side, side, |x, y| {
        let (at_x, at_y) = (x.checked_sub(left).filter(|x| *x < whole.width()), y.checked_sub(top).filter(|y| *y < whole.height()));
        match (at_x, at_y) {
            (Some(x), Some(y)) => *whole.get_pixel(x, y),
            _ => *edge.get_pixel(x.saturating_sub(left).min(whole.width() - 1), y.saturating_sub(top).min(whole.height() - 1)),
        }
    })
}

/// The logo of an app alone, out of the picture or icon its store has; `None` where it cannot be told from what is behind it.
pub(crate) fn app_logo(img: &image::DynamicImage) -> Option<image::RgbaImage> {
    bare_logo(img).map(|logo| logo.to_rgba8()).or_else(|| logo::logo_of(img))
}

/// Monochrome film grain to lay over the backdrop: white and black specks, mostly transparent.
/// Drawn once, a speck to a pixel of the screen; a fixed seed keeps it the same from run to run.
pub(crate) fn grain() -> slint::Image {
    let (w, h) = crate::remote::model::get().screen();
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let mut x: u32 = 0x9E37_79B9;
    for p in buf.make_mut_slice() {
        // xorshift32
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let v = (x & 0xFF) as u8;
        let a = ((x >> 8) & 0x1F) as u8;
        *p = slint::Rgba8Pixel { r: v, g: v, b: v, a };
    }
    slint::Image::from_rgba8(buf)
}
/// Small, blurred, darker and a little greyer, so it sits behind the controls. The window scales
/// it up smoothly, which softens it further.
pub(crate) fn backdrop_pixels(img: &image::DynamicImage) -> Pixels {
    let small = img.resize_to_fill(BACKDROP_SIZE.0, BACKDROP_SIZE.1, image::imageops::FilterType::Triangle).to_rgba8();
    let mut soft = image::imageops::blur(&small, 3.2);
    for p in soft.pixels_mut() {
        let [r, g, b, _] = p.0;
        let grey = 0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32;
        let mix = |c: u8| ((c as f32 * 0.5 + grey * 0.5) * 0.62) as u8;
        p.0 = [mix(r), mix(g), mix(b), 255];
    }
    pixels(soft)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_in_an_address_becomes_a_header_and_leaves_the_address() {
        let (url, header) = login("http://kodi:p%40ss%3aword@10.0.0.5:8080/image/image%3a%2f%2fa%40b");
        assert_eq!(url, "http://10.0.0.5:8080/image/image%3a%2f%2fa%40b", "an @ further on is the picture's own");
        // kodi:p@ss:word
        assert_eq!(header.as_deref(), Some("Basic a29kaTpwQHNzOndvcmQ="));
        assert_eq!(login("http://10.0.0.5:8080/image/x"), ("http://10.0.0.5:8080/image/x".to_string(), None));
        assert_eq!(shown("http://kodi:secret@host/x"), "http://host/x");
        assert_eq!(shown("http://host/photo?width=5&X-Plex-Token=secret"), "http://host/photo?…");
        assert_eq!(shown("data:image;base64,AAAA"), "data:(22 characters)");
    }

    #[test]
    fn webp_is_read_as_silo_serves_all_its_pictures() {
        let mut webp = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(20, 30, image::Rgb([200, 30, 40])).write_to(&mut webp, image::ImageFormat::WebP).unwrap();
        let img = image::load_from_memory(webp.get_ref()).unwrap();
        assert_eq!((img.width(), img.height(), img.to_rgb8().get_pixel(3, 3).0), (20, 30, [200, 30, 40]));
        assert_eq!(Cut::Wall.pixels(&img).height(), 204);
        assert_eq!(Cut::Wall.pixels(&image::DynamicImage::new_rgb8(320, 180)).height(), 77, "a still stays wide");
    }

    #[test]
    fn a_wide_icon_stands_whole_on_its_own_ground() {
        let icon = app_icon(&edged(500, 300));
        assert_eq!((icon.width(), icon.height()), (224, 224));
        // It is 164 high: from 30 to 194.
        let at = |y: u32| icon.get_pixel(112, y).0;
        assert_eq!((at(112), at(34), at(190)), ([255, 0, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]));
        assert!([2, 25, 199, 221].iter().all(|y| at(*y)[2] > 200), "the edge goes on over the rest");
        let upright = app_icon(&edged(300, 500));
        assert_eq!((upright.get_pixel(112, 3).0, upright.get_pixel(112, 112).0), ([0, 0, 255, 255], [255, 0, 0, 255]), "nothing is taken off that");
        assert_eq!(app_icon(&edged(512, 512)).get_pixel(112, 3).0, [0, 0, 255, 255], "a square one fills it");
    }

    #[test]
    fn a_logo_with_nothing_behind_it_gets_a_ground_and_keeps_clear_of_its_edges() {
        // A tilted square that reaches the edges, and a round one.
        let of = |inside: &dyn Fn(f32, f32) -> bool| {
            let at = |v: u32| (v as f32 - 127.5) / 128.0;
            image::DynamicImage::from(image::RgbaImage::from_fn(256, 256, |x, y| image::Rgba(if inside(at(x), at(y)) { [82, 181, 75, 255] } else { [0; 4] })))
        };
        let (logo, round) = (app_icon(&of(&|x, y| x.abs() + y.abs() < 1.0)), app_icon(&of(&|x, y| x.hypot(y) < 1.0)));
        let side = logo.width();
        let seen = |icon: &image::RgbaImage| (0..side).filter(|x| icon.get_pixel(*x, side / 2).0 == [82, 181, 75, 255]).count() as f32 / side as f32;
        assert!((0.62..0.72).contains(&seen(&logo)) && seen(&round) > 0.97, "{} {}", seen(&logo), seen(&round));
        assert_eq!((logo.get_pixel(side / 2, side / 2).0, logo.get_pixel(2, 2).0[3]), ([82, 181, 75, 255], 255));
    }

    #[test]
    fn what_plays_keeps_its_shape() {
        let size = |w, h| {
            let p = poster_pixels(&image::DynamicImage::new_rgb8(w, h));
            (p.width(), p.height())
        };
        assert_eq!((size(400, 600), size(300, 400)), (POSTER_SIZE, POSTER_SIZE));
        assert_eq!((size(500, 500), size(640, 600)), ((480, 480), (480, 480)), "the cover of an album is not cut to a poster");
        assert_eq!((size(1920, 1080), size(480, 360), size(1920, 600)), ((1280, 720), (480, 360), (1200, 600)), "a small one is no larger than it is");
        let is_still = |w, h| is_still(&image::DynamicImage::new_rgb8(w, h));
        assert_eq!((is_still(1280, 720), is_still(600, 600), is_still(700, 500)), (true, false, false));
    }

    /// A red picture with a blue edge of a tenth all round.
    fn edged(w: u32, h: u32) -> image::DynamicImage {
        let edge = |at: u32, of: u32| at < of / 10 || at >= of - of / 10;
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb(if edge(x, w) || edge(y, h) { [0, 0, 255] } else { [255, 0, 0] })).into()
    }

    #[test]
    fn a_librarys_picture_stands_whole_on_its_card_whatever_its_shape() {
        let at = |p: &LibraryPicture, x: u32, y: u32| {
            let LibraryPicture::Whole(p) = p else { panic!("it has nothing to see through") };
            let p = p.as_slice()[(y * p.width() + x) as usize];
            (p.r, p.g, p.b)
        };
        let (left, middle, right) = ((3, 59), (105, 59), (206, 59));
        // A channel's logo is whole, with nothing around it, or on a light plate where it would not be seen on the dark.
        let logo = |light: u8| {
            let mut img = image::RgbaImage::new(400, 100);
            (0..400).for_each(|x| (30..70).for_each(|y| img.put_pixel(x, y, image::Rgba([light, light, light, 255]))));
            let LibraryPicture::Clear(all) = Cut::Logo.pixels(&img.into()) else { panic!("a logo can be seen through") };
            assert_eq!((all.width(), all.height()), LOGO_TILE);
            let at = |x: u32, y: u32| Some(all.as_slice()[(y * all.width() + x) as usize]).filter(|p| p.a > 0).map(|p| p.r);
            let (left, middle) = ((LOGO_TILE.0 - LOGO_ROOM.0) / 2, LOGO_TILE.1 / 2);
            // In the corner, in the middle, at its left end, and just over it.
            [at(1, 1), at(LOGO_TILE.0 / 2, middle), at(left + 4, middle), at(LOGO_TILE.0 / 2, middle - 18)]
        };
        assert_eq!(logo(250), [None, Some(250), Some(250), None]);
        assert_eq!(logo(10), [None, Some(10), Some(0xE4), Some(0xE4)]);
        // One that fills its picture has round corners.
        // For a tile it is no larger than it is.
        let bar = image::DynamicImage::from(image::RgbaImage::from_fn(400, 300, |x, y| image::Rgba([250, 250, 250, if (50..350).contains(&x) && (140..160).contains(&y) { 255 } else { 0 }])));
        let LibraryPicture::Clear(bar) = Cut::Bare.pixels(&bar) else { panic!("a logo can be seen through") };
        assert!(bar.width() > 350 && bar.height() < 30, "{} by {}", bar.width(), bar.height());
        let LibraryPicture::Clear(full) = Cut::Logo.pixels(&edged(512, 288)) else { panic!("a logo can be seen through") };
        let alpha = |x: u32, y: u32| full.as_slice()[(y * full.width() + x) as usize].a;
        let first = (0..LOGO_TILE.1).find(|y| alpha(120, *y) == 255).unwrap();
        assert_eq!((alpha(4, first), alpha(4, 90), alpha(120, 90)), (0, 255, 255));
        // As the picture of what plays it is whole too, however wide, and a small one is not blown up.
        let on_screen = |w: u32, h: u32| {
            let mut img = image::RgbaImage::from_pixel(w + 120, h + 120, image::Rgba([0, 0, 0, 0]));
            (60..60 + w).for_each(|x| (60..60 + h).for_each(|y| img.put_pixel(x, y, image::Rgba([250, 250, 250, 255]))));
            let screen = logo_on_screen(&img.into()).to_rgb8();
            assert_eq!(screen.dimensions(), LOGO_SCREEN);
            let lit = |along: &mut dyn Iterator<Item = (u32, u32)>| along.filter(|(x, y)| screen.get_pixel(*x, *y).0[0] > 200).count() as u32;
            (lit(&mut (0..LOGO_SCREEN.0).map(|x| (x, LOGO_SCREEN.1 / 2))), lit(&mut (0..LOGO_SCREEN.1).map(|y| (LOGO_SCREEN.0 / 2, y))))
        };
        assert_eq!((on_screen(1000, 100), on_screen(400, 400), on_screen(50, 20)), ((750, 75), (390, 390), (150, 60)));
        let wide = Cut::Card.pixels(&edged(1920, 1080));
        assert_eq!((wide.width(), wide.height()), CARD_SIZE);
        assert_eq!([left, middle, right].map(|(x, y)| at(&wide, x, y)), [(0, 0, 255), (255, 0, 0), (0, 0, 255)], "it fills the card, with its edges");
        let upright = Cut::Card.pixels(&edged(400, 600));
        // 78 wide, in the middle.
        assert_eq!([(68, 59), middle, (141, 59), (105, 3), (105, 114)].map(|(x, y)| at(&upright, x, y)), [(0, 0, 255), (255, 0, 0), (0, 0, 255), (0, 0, 255), (0, 0, 255)], "all four edges are there");
        let (r, _, b) = at(&upright, left.0, left.1);
        assert!(r.max(b) < 130, "beside it, it is dark");
        let banner = Cut::Card.pixels(&edged(1000, 185));
        assert_eq!([(105, 41), middle, (105, 77)].map(|(x, y)| at(&banner, x, y)), [(0, 0, 255), (255, 0, 0), (0, 0, 255)]);
        assert_eq!((Cut::Scene.pixels(&edged(1280, 720)).width(), Cut::Scene.pixels(&edged(1280, 720)).height()), SCENE_SIZE);
    }

    #[test]
    fn an_image_handed_over_whole_is_read_without_fetching() {
        use base64::Engine;
        let jpeg = include_bytes!("../../ui/assets/onboarding/matrix-poster.jpg");
        let address = format!("data:image;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg));
        let direct = image::load_from_memory(jpeg).unwrap();
        let read = fetch_image(&address).unwrap();
        assert_eq!((read.width(), read.height()), (direct.width(), direct.height()));
        assert!(fetch_image("data:image;base64,not base64!").is_err());
        assert!(fetch_image("data:image;base64,AAAA").is_err(), "bytes that are no image");
    }
}
