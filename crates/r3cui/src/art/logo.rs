//! Cutting the logo of an app out of the picture its store has, so that it stands on the remote's own ground.

/// What stands behind a logo in its picture, as a surface of one colour or an even change of it: for each channel what goes with
/// 1, x, y, x², xy and y², where x and y go from -1 to 1.
struct Ground([[f64; 6]; 3]);

fn terms(x: u32, y: u32, (w, h): (u32, u32)) -> [f64; 6] {
    let of = |at: u32, all: u32| f64::from(at) / f64::from(all.max(2) - 1) * 2.0 - 1.0;
    let (x, y) = (of(x, w), of(y, h));
    [1.0, x, y, x * x, x * y, y * y]
}

impl Ground {
    /// The one that goes best through these points.
    fn through(points: impl Iterator<Item = ([f64; 6], [u8; 4])>) -> Option<Self> {
        // Least squares: six equations, with what they are to give for each channel.
        let mut all = [[0.0; 9]; 6];
        for (t, colour) in points {
            for (row, at) in all.iter_mut().zip(t) {
                (0..6).for_each(|i| row[i] += at * t[i]);
                (0..3).for_each(|c| row[6 + c] += at * f64::from(colour[c]));
            }
        }
        for i in 0..6 {
            let best = (i..6).max_by(|a, b| all[*a][i].abs().total_cmp(&all[*b][i].abs()))?;
            all.swap(i, best);
            let own = all[i];
            if own[i].abs() < 1e-9 {
                return None;
            }
            for (_, row) in all.iter_mut().enumerate().filter(|(at, _)| *at != i) {
                let share = row[i] / own[i];
                row.iter_mut().zip(own).for_each(|(a, b)| *a -= b * share);
            }
        }
        Some(Self([0, 1, 2].map(|c| std::array::from_fn(|i| all[i][6 + c] / all[i][i]))))
    }

    fn at(&self, t: [f64; 6]) -> [f64; 3] {
        self.0.map(|of| of.iter().zip(t).map(|(a, b)| a * b).sum::<f64>().clamp(0.0, 255.0))
    }
}

fn apart(a: [u8; 4], b: [f64; 3]) -> f64 {
    (0..3).map(|c| (f64::from(a[c]) - b[c]).abs()).fold(0.0, f64::max)
}

/// Cuts the logo out of a picture that has it on a plain ground, as the ones Apple's store has for its TV do. `None` where what is
/// behind it is no such ground.
pub(crate) fn logo_of(img: &image::DynamicImage) -> Option<image::RgbaImage> {
    // Within so much a pixel is ground, and from this share of what stands out most it is all logo.
    const SAME: f64 = 14.0;
    const WHOLE: f64 = 0.55;
    let img = img.to_rgba8();
    let size = img.dimensions();
    let edge = size.1 / 12;
    let is_edge = |x: u32, y: u32| x < edge || y < edge || x >= size.0 - edge || y >= size.1 - edge;
    let points = || img.enumerate_pixels().map(|(x, y, p)| (x, y, terms(x, y, size), p.0));
    let mut ground = Ground::through(points().filter(|(x, y, ..)| is_edge(*x, *y)).map(|(_, _, t, p)| (t, p)))?;
    for _ in 0..3 {
        ground = Ground::through(points().filter(|(x, y, t, p)| is_edge(*x, *y) || apart(*p, ground.at(*t)) < SAME * 1.5).map(|(_, _, t, p)| (t, p)))?;
    }
    let (all, off) = points().filter(|(x, y, ..)| is_edge(*x, *y)).fold((0, 0), |(all, off), (_, _, t, p)| (all + 1, off + u32::from(apart(p, ground.at(t)) > SAME * 2.0)));
    if off * 25 > all {
        return None;
    }
    let mut out: Vec<f64> = points().map(|(_, _, t, p)| apart(p, ground.at(t))).filter(|d| *d > SAME * 2.0).collect();
    if out.len() * 100 < img.len() / 4 {
        return None;
    }
    let most = out.len() * 3 / 4;
    let whole = (*out.select_nth_unstable_by(most, f64::total_cmp).1 * WHOLE).max(SAME * 2.0);
    let mut logo = image::RgbaImage::new(size.0, size.1);
    for (x, y, t, p) in points() {
        let behind = ground.at(t);
        let part = ((apart(p, behind) - SAME) / (whole - SAME)).clamp(0.0, 1.0);
        if part > 0.0 {
            // What shone through of the ground is taken out.
            let own = |c: usize| (behind[c] + (f64::from(p[c]) - behind[c]) / part.max(0.15)).clamp(0.0, 255.0) as u8;
            logo.put_pixel(x, y, image::Rgba([own(0), own(1), own(2), (part * 255.0) as u8]));
        }
    }
    let seen = |x: u32, y: u32| logo.get_pixel(x, y).0[3] > 90;
    let across: Vec<u32> = (0..size.0).filter(|x| (0..size.1).any(|y| seen(*x, y))).collect();
    let down: Vec<u32> = (0..size.1).filter(|y| (0..size.0).any(|x| seen(x, *y))).collect();
    let (left, right, top, bottom) = (*across.first()?, *across.last()?, *down.first()?, *down.last()?);
    for_the_dark(&mut logo);
    Some(image::imageops::crop_imm(&logo, left, top, right - left + 1, bottom - top + 1).to_image())
}

/// Words in black are white on a dark ground, as the brands themselves have them there. All other colours stay, unless they are too
/// dark to be seen.
fn for_the_dark(logo: &mut image::RgbaImage) {
    for p in logo.pixels_mut() {
        let [r, g, b, _] = p.0;
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        if most < 110 && most - least < 48 {
            (0..3).for_each(|c| p.0[c] = 255 - p.0[c] / 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// A picture with this behind, and a ring and a bar on it in these colours.
    fn picture(behind: impl Fn(u32, u32) -> [u8; 3], ring: [u8; 3], bar: [u8; 3]) -> image::DynamicImage {
        RgbaImage::from_fn(480, 288, |x, y| {
            let far = (f64::from(x) - 180.0).hypot(f64::from(y) - 144.0);
            let [r, g, b] = if (30.0..50.0).contains(&far) { ring } else if (250..350).contains(&x) && (134..154).contains(&y) { bar } else { behind(x, y) };
            Rgba([r, g, b, 255])
        })
        .into()
    }

    #[test]
    fn a_logo_stands_alone_whatever_plain_ground_it_was_on() {
        let even = |x: u32, y: u32| [(x / 4) as u8, 20, (y / 2) as u8];
        for (behind, name) in [(&(|_, _| [255_u8, 255, 255]) as &dyn Fn(u32, u32) -> [u8; 3], "white"), (&|_, _| [0, 0, 0], "black"), (&even, "an even change")] {
            let logo = logo_of(&picture(behind, [230, 20, 30], [40, 200, 90])).expect(name);
            assert!((218..=220).contains(&logo.width()) && (98..=100).contains(&logo.height()), "{name}: no more than it is, not {:?}", logo.dimensions());
            let at = |x, y| logo.get_pixel(x, y).0;
            assert_eq!((at(50, 49)[3], at(135, 5)[3]), (0, 0), "{name}: nothing in the ring, or beside it");
            let ring = at(50, 5);
            assert!(ring[3] == 255 && ring[0] > 215 && ring[1] < 35, "{name}: {ring:?}");
        }
        // Black words are white here; the colour beside them stays.
        let logo = logo_of(&picture(|_, _| [255, 255, 255], [20, 20, 22], [230, 20, 30])).unwrap();
        assert!(logo.get_pixel(50, 5).0[0] > 240 && logo.get_pixel(160, 49).0[1] < 35);
    }

    #[test]
    fn what_is_on_no_plain_ground_is_left_whole() {
        let stripes = picture(|x, y| if (x / 40 + y / 40) % 2 == 0 { [200, 40, 40] } else { [30, 60, 200] }, [255; 3], [255; 3]);
        assert!(logo_of(&stripes).is_none());
        assert!(logo_of(&picture(|_, _| [9, 9, 9], [9; 3], [9; 3])).is_none(), "there is none");
        assert!(logo_of(&image::DynamicImage::new_rgba8(1, 1)).is_none());
    }
}
