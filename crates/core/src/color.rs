//! Colours taken from covers. Red, green, blue, hue and so on are all 0 to 1.
use md5::{Digest, Md5};

pub type Rgb = (f64, f64, f64);

pub fn to_hsv((r, g, b): Rgb) -> (f64, f64, f64) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max == min {
        return (0.0, 0.0, max);
    }
    (hue((r, g, b), max, min), (max - min) / max, max)
}

fn hue((r, g, b): Rgb, max: f64, min: f64) -> f64 {
    let c = |v: f64| (max - v) / (max - min);
    let h = if r == max {
        c(b) - c(g)
    } else if g == max {
        2.0 + c(r) - c(b)
    } else {
        4.0 + c(g) - c(r)
    };
    (h / 6.0).rem_euclid(1.0)
}

/// Hue, lightness, saturation.
pub fn to_hls(c: Rgb) -> (f64, f64, f64) {
    let (max, min) = (c.0.max(c.1).max(c.2), c.0.min(c.1).min(c.2));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, l, 0.0);
    }
    let s = (max - min) / if l <= 0.5 { max + min } else { 2.0 - max - min };
    (hue(c, max, min), l, s)
}

pub fn from_hls(h: f64, l: f64, s: f64) -> Rgb {
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let v = |h: f64| {
        let h = h.rem_euclid(1.0);
        if h < 1.0 / 6.0 {
            m1 + (m2 - m1) * h * 6.0
        } else if h < 0.5 {
            m2
        } else if h < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - h) * 6.0
        } else {
            m1
        }
    };
    (v(h + 1.0 / 3.0), v(h), v(h - 1.0 / 3.0))
}

/// One calm colour per book, always the same for the same title.
pub fn placeholder(title: &str, author: &str) -> Rgb {
    let d = Md5::digest(format!("{title}|{author}"));
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
    from_hls(f64::from(n % 360) / 360.0, 0.32, 0.42)
}

/// A background made from a cover's colour that text can be read on.
pub fn tint(c: Rgb, dark: bool) -> Rgb {
    let (h, l, s) = to_hls(c);
    if dark { from_hls(h, l.min(0.22), s.min(0.55)) } else { from_hls(h, l.max(0.82), s.min(0.45)) }
}

/// The most present colourful tone of a picture, else its average.
pub fn dominant(pixels: impl Iterator<Item = Rgb>) -> Option<Rgb> {
    let (mut buckets, mut total) = ([[0.0f64; 4]; 12], [0.0f64; 4]);
    let add = |sum: &mut [f64; 4], c: Rgb, w: f64| {
        for (s, v) in sum.iter_mut().zip([c.0 * w, c.1 * w, c.2 * w, w]) {
            *s += v;
        }
    };
    for c in pixels {
        let (h, s, v) = to_hsv(c);
        add(&mut total, c, 1.0);
        let weight = s * s * (1.0 - (v - 0.6).abs());
        if weight > 0.02 {
            add(&mut buckets[(h * 12.0) as usize % 12], c, weight);
        }
    }
    let best = buckets.into_iter().max_by(|a, b| a[3].total_cmp(&b[3])).filter(|b| b[3] > 1.5).unwrap_or(total);
    (best[3] > 0.0).then(|| (best[0] / best[3], best[1] / best[3], best[2] / best[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Rgb, b: Rgb) {
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && (a.2 - b.2).abs() < 1e-9, "{a:?} {b:?}");
    }

    #[test]
    fn same_colours_as_python() {
        // colorsys.rgb_to_hls, rgb_to_hsv, hls_to_rgb
        near(to_hls((0.2, 0.4, 0.8)), (0.611_111_111_111_111_2, 0.5, 0.6));
        near(to_hsv((0.8, 0.4, 0.2)), (0.055_555_555_555_555_54, 0.75, 0.8));
        near(from_hls(0.611_111_111_111_111_2, 0.5, 0.6), (0.2, 0.4, 0.8));
        near(placeholder("Dune", "Frank Herbert"), PLACEHOLDER);
    }

    #[test]
    fn colourful_part_wins_over_grey() {
        let grey = std::iter::repeat_n((0.5, 0.5, 0.5), 500);
        let red = std::iter::repeat_n((0.7, 0.1, 0.1), 40);
        near(dominant(grey.chain(red)).unwrap(), (0.7, 0.1, 0.1));
        near(dominant(std::iter::repeat_n((0.5, 0.5, 0.5), 5)).unwrap(), (0.5, 0.5, 0.5));
        assert!(dominant(std::iter::empty()).is_none());
    }

    const PLACEHOLDER: Rgb = (0.45439999999999997, 0.18560000000000004, 0.19007999999999986);
}
