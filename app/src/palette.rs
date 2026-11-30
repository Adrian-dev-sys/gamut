//! Picks the color that covers the most of a game's cover, including black, grey and cream. Docs: docs/themes.md.
use egui::{Color32, ColorImage, Rgba};

/// Sampled size: enough for areas of color, and quick (under 2 ms, on the thumbnail threads).
const W: usize = 64;
const H: usize = 96;
const COLORS: usize = 8;
/// How much colorful areas count extra. 0 = only size matters, so most covers would be grey or black.
const COLORFUL: f32 = 12.0;

/// Lightness from which page colors are darkened, and how much of the lightness above it they keep.
const BRIGHT: f32 = 0.35;
const KEEP: f32 = 0.55;
/// The lightest a page can be, so a white title is still readable (3:1). Only the brightest covers reach it.
const LIGHTEST: f32 = 0.64;

/// Perceptual color (OKLab): lightness from 0 to 1, then green–red and blue–yellow.
pub type Lab = [f32; 3];

pub fn lab(c: Color32) -> Lab {
    let c = Rgba::from(c);
    let l = (0.412_221_46 * c.r() + 0.536_332_55 * c.g() + 0.051_445_995 * c.b()).cbrt();
    let m = (0.211_903_5 * c.r() + 0.680_699_5 * c.g() + 0.107_396_96 * c.b()).cbrt();
    let s = (0.088_302_46 * c.r() + 0.281_718_85 * c.g() + 0.629_978_7 * c.b()).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub fn rgb([l, a, b]: Lab) -> Color32 {
    let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let channel = |v: f32| v.clamp(0.0, 1.0);
    Color32::from(Rgba::from_rgb(
        channel(4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z),
        channel(-1.268_438 * x + 2.609_757_4 * y - 0.341_319_38 * z),
        channel(-0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z),
    ))
}

fn chroma(c: &Lab) -> f32 {
    c[1].hypot(c[2])
}

/// The cover's main color, as it is on the cover.
pub fn main(img: &ColorImage) -> Color32 {
    let colors = clusters(&sample(img));
    let score = |(c, _): &(Lab, f32)| {
        // Very close colors, such as shades of the same background, count together.
        let area: f32 = colors.iter().map(|(o, share)| share * (-distance(c, o) / 0.006).exp()).sum();
        // Skin, wood and leather are on most covers without being their color, and white is mostly paper or sky.
        let hue = c[2].atan2(c[1]).to_degrees();
        let skin = (20.0..85.0).contains(&hue) && chroma(c) < 0.12;
        let white = c[0] > 0.85 && chroma(c) < 0.025;
        area * (1.0 + COLORFUL * if skin { 0.0 } else { chroma(c) }) * if white { 0.5 } else { 1.0 }
    };
    let best = colors.iter().max_by(|a, b| score(a).total_cmp(&score(b)));
    best.map_or(Color32::BLACK, |(c, _)| rgb(*c))
}

/// The page's version of a color: the brighter, the more it's darkened. The hue stays, and dark colors don't change.
pub fn toned_down(color: Color32) -> Color32 {
    let [l, a, b] = lab(color);
    if l <= BRIGHT {
        return color;
    }
    let dark = (BRIGHT + (l - BRIGHT) * KEEP).min(LIGHTEST);
    // Keeps more of the saturation than darkening would (a power of 1), unless the screen can't show that color.
    let shades = (0..=8).map(|i| (dark / l).powf(0.6 + 0.05 * i as f32)).map(|k| [dark, a * k, b * k]);
    let shown = |c: &Lab| distance(&lab(rgb(*c)), c) < 0.0001;
    shades.clone().find(shown).or(shades.last()).map_or(color, rgb)
}

/// Average colors of a small grid over the image.
fn sample(img: &ColorImage) -> Vec<Lab> {
    let [w, h] = img.size;
    let mut sums = vec![([0f32; 3], 0f32); W * H];
    for (i, p) in img.pixels.iter().enumerate() {
        let (x, y) = (i % w * W / w, i / w * H / h);
        let (sum, n) = &mut sums[y * W + x];
        sum.iter_mut().zip([p.r(), p.g(), p.b()]).for_each(|(s, v)| *s += v as f32);
        *n += 1.0;
    }
    let cell = |(sum, n): ([f32; 3], f32)| {
        let [r, g, b] = sum.map(|s| (s / n).round() as u8);
        lab(Color32::from_rgb(r, g, b))
    };
    sums.into_iter().filter(|s| s.1 > 0.0).map(cell).collect()
}

/// Squared. Hue and saturation matter more than lightness.
fn distance(a: &Lab, b: &Lab) -> f32 {
    (a[0] - b[0]).powi(2) * 0.5 + (a[1] - b[1]).powi(2) * 2.0 + (a[2] - b[2]).powi(2) * 2.0
}

/// Groups the pixels into a few colors (k-means), each with its share of the image.
fn clusters(pixels: &[Lab]) -> Vec<(Lab, f32)> {
    let Some(first) = pixels.get(pixels.len() / 2) else { return vec![] };
    // Starts with colors far from each other, so it's the same every time.
    let mut centers = vec![*first];
    let mut gaps = vec![f32::MAX; pixels.len()];
    while centers.len() < COLORS {
        let last = centers[centers.len() - 1];
        pixels.iter().zip(&mut gaps).for_each(|(p, gap)| *gap = gap.min(distance(p, &last)));
        let far = (0..pixels.len()).max_by(|a, b| gaps[*a].total_cmp(&gaps[*b])).unwrap_or(0);
        centers.push(pixels[far]);
    }
    let mut counts = [0f32; COLORS];
    for _ in 0..10 {
        let mut sums = [[0f32; 3]; COLORS];
        counts = [0.0; COLORS];
        for p in pixels {
            let (mut near, mut gap) = (0, f32::MAX);
            for (i, c) in centers.iter().enumerate() {
                let d = distance(p, c);
                if d < gap {
                    (near, gap) = (i, d);
                }
            }
            sums[near].iter_mut().zip(p).for_each(|(s, v)| *s += v);
            counts[near] += 1.0;
        }
        for i in (0..COLORS).filter(|&i| counts[i] > 0.0) {
            centers[i] = sums[i].map(|s| s / counts[i]);
        }
    }
    let total = pixels.len() as f32;
    centers.into_iter().zip(counts).filter(|c| c.1 > 0.0).map(|(c, n)| (c, n / total)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The color picked for an image with these colors, each with its share in percent, in blocks.
    fn pick(colors: &[([u8; 3], usize)]) -> Color32 {
        let row: Vec<_> = colors.iter().flat_map(|&([r, g, b], n)| vec![Color32::from_rgb(r, g, b); n * 2]).collect();
        main(&ColorImage::new([row.len(), 300], row.repeat(300)))
    }

    fn check(colors: &[([u8; 3], usize)], want: [u8; 3]) {
        let got = pick(colors);
        let off = distance(&lab(got), &lab(Color32::from_rgb(want[0], want[1], want[2])));
        assert!(off < 0.002, "{colors:?}: {got:?}, not {want:?}");
    }

    const BLACK: [u8; 3] = [15, 15, 15];
    const RED: [u8; 3] = [200, 30, 40];
    const CREAM: [u8; 3] = [228, 214, 193];
    const PURPLE: [u8; 3] = [149, 58, 152];

    #[test]
    fn picks_the_color_of_the_largest_area() {
        check(&[(BLACK, 94), (RED, 6)], BLACK); // A small red logo isn't the cover's color.
        check(&[(BLACK, 60), (RED, 40)], RED);
        check(&[(CREAM, 70), ([90, 63, 45], 24), (RED, 6)], CREAM);
        check(&[([27, 27, 26], 50), ([106, 105, 104], 30), ([196, 196, 197], 18), ([226, 150, 100], 2)], [27, 27, 26]);
        check(&[(PURPLE, 35), ([168, 194, 237], 25), ([182, 161, 75], 20), ([70, 58, 150], 20)], PURPLE);
        check(&[([250, 250, 250], 45), ([60, 105, 182], 25), ([227, 177, 140], 30)], [60, 105, 182]); // Not the white or the skin.
        check(&[(RED, 60), ([30, 40, 220], 35), (BLACK, 5)], RED); // Not purple.
    }

    #[test]
    fn colors_survive_the_conversion() {
        for c in [[0, 0, 0], [255, 255, 255], [200, 30, 40], [12, 200, 90], [40, 60, 230], [228, 214, 193]] {
            let c = Color32::from_rgb(c[0], c[1], c[2]);
            let back = rgb(lab(c));
            assert!(c.to_array().iter().zip(back.to_array()).all(|(a, b)| a.abs_diff(b) <= 1), "{c:?} {back:?}");
        }
        // No jumps, and brighter colors stay brighter.
        let grays: Vec<_> = (0..=255).map(|v| toned_down(Color32::from_gray(v)).r()).collect();
        assert!(grays.windows(2).all(|w| w[0] <= w[1] && w[1] - w[0] <= 2), "{grays:?}");
        assert_eq!(main(&ColorImage::new([3, 2], vec![Color32::BLACK; 6])), Color32::BLACK);
    }
}
