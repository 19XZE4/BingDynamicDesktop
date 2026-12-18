//! Image processing that doesn't need AI: the colour-grade "basic" tier, and putting the
//! original's full-resolution detail back onto an AI result.

use image::{imageops::FilterType, RgbImage};

use crate::phases::Phase;

/// Make a time-of-day look by colour grading. Works on any PC in a second or two.
pub fn grade(img: &RgbImage, phase: &Phase) -> RgbImage {
    let (w, h) = img.dimensions();
    let mut out = RgbImage::new(w, h);
    let exposure = phase.exposure;
    let pivot = 0.5 * exposure;
    let glow = phase.sky_glow;
    for y in 0..h {
        let fy = y as f32 / h.max(1) as f32;
        // Soft band of colour peaking a third of the way down (a typical horizon).
        let band = glow.map(|g| (-(fy - 0.33).powi(2) / 0.06).exp() * g[3]).unwrap_or(0.0);
        let dy = (y as f32 - h as f32 / 2.0) / (h as f32 / 2.0);
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            let mut c = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0];
            let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            // Keep bright points (lamps, lit windows) bright at night.
            let keep = if phase.lights && exposure < 1.0 {
                let hl = ((lum - 0.75) / 0.25).clamp(0.0, 1.0);
                hl * hl * (1.0 - exposure) * 0.8
            } else {
                0.0
            };
            for i in 0..3 {
                let mut v = lum + (c[i] - lum) * phase.saturation;
                v = v * exposure + v * keep;
                v *= phase.tint[i];
                v = (v - pivot) * phase.contrast + pivot;
                if let Some(g) = glow {
                    v = 1.0 - (1.0 - v.clamp(0.0, 1.0)) * (1.0 - band * g[i]);
                }
                c[i] = v;
            }
            if phase.vignette > 0.0 {
                let dx = (x as f32 - w as f32 / 2.0) / (w as f32 / 2.0);
                let d2 = (dx * dx + dy * dy) / 2.0;
                for v in c.iter_mut() {
                    *v *= 1.0 - phase.vignette * d2;
                }
            }
            out.put_pixel(x, y, image::Rgb(c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)));
        }
    }
    out
}

/// Three passes of a box blur approximate a Gaussian. O(pixels), independent of radius.
pub fn blur(img: &RgbImage, radius: u32) -> RgbImage {
    if radius == 0 {
        return img.clone();
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut a: Vec<u8> = img.as_raw().clone();
    let mut b = vec![0u8; a.len()];
    for _ in 0..3 {
        box_pass(&a, &mut b, w, h, radius as usize, true);
        box_pass(&b, &mut a, w, h, radius as usize, false);
    }
    RgbImage::from_raw(w as u32, h as u32, a).unwrap()
}

fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| -> usize {
        if horizontal { (line * w + i) * 3 } else { (i * w + line) * 3 }
    };
    let win = (2 * r + 1) as u32;
    for line in 0..lines {
        for ch in 0..3 {
            let at = |i: isize| -> u32 { src[idx(line, i.clamp(0, len as isize - 1) as usize) + ch] as u32 };
            let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for i in 0..len {
                dst[idx(line, i) + ch] = ((sum + win / 2) / win) as u8;
                sum += at(i as isize + r as isize + 1);
                sum -= at(i as isize - r as isize);
            }
        }
    }
}

/// Scale the AI result up to the original's size, then add back the original's fine detail.
///
/// The models work at about 1 megapixel while Bing's images are up to 4K. Lighting and colour
/// live in the low frequencies, so those come from the AI result, and the fine texture (edges,
/// foliage, ripples) comes from the full-resolution original. Detail is toned down in dark
/// results so night images don't look harsh or noisy.
pub fn restore_detail(original: &RgbImage, generated: &RgbImage, amount: f32) -> RgbImage {
    let (w, h) = original.dimensions();
    let up = image::imageops::resize(generated, w, h, FilterType::Lanczos3);
    let ratio = w as f32 / generated.width().max(1) as f32;
    let radius = (ratio * 0.8).round().max(1.0) as u32;
    let orig_blur = blur(original, radius);
    let up_blur = blur(&up, radius);

    let mean = |img: &RgbImage| -> f32 {
        let raw = img.as_raw();
        let step = (raw.len() / 200_000).max(1);
        let (s, n) = raw.iter().step_by(step).fold((0u64, 0u64), |(s, n), &v| (s + v as u64, n + 1));
        s as f32 / n.max(1) as f32
    };
    let k = ((mean(&up) + 1.0) / (mean(original) + 1.0)).clamp(0.35, 1.0) * amount;

    let mut out = RgbImage::new(w, h);
    let (o, ob, ub) = (original.as_raw(), orig_blur.as_raw(), up_blur.as_raw());
    let dst: &mut [u8] = &mut out;
    for i in 0..dst.len() {
        let detail = o[i] as f32 - ob[i] as f32;
        dst[i] = (ub[i] as f32 + detail * k).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Resize so the image has about `area` pixels, with sides a multiple of 16 (what the models need).
pub fn work_size(w: u32, h: u32, area: u32) -> (u32, u32) {
    let scale = (area as f64 / (w as f64 * h as f64)).sqrt();
    let round16 = |v: f64| ((v / 16.0).round() as u32).max(4) * 16;
    (round16(w as f64 * scale), round16(h as f64 * scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phases;

    fn test_image(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let sky = y < h / 3;
            let checker = ((x / 4 + y / 4) % 2) as u8 * 40;
            if sky {
                image::Rgb([120, 170, 230])
            } else {
                image::Rgb([60 + checker, 120 + checker, 50])
            }
        })
    }

    #[test]
    fn night_is_darker_and_bluer_than_noon() {
        let img = test_image(64, 36);
        let night = grade(&img, phases::by_key("night").unwrap());
        let noon = grade(&img, phases::by_key("noon").unwrap());
        let avg = |i: &RgbImage, c: usize| i.pixels().map(|p| p.0[c] as f64).sum::<f64>() / (64.0 * 36.0);
        assert!(avg(&night, 1) < avg(&noon, 1) * 0.5);
        assert!(avg(&night, 2) / avg(&night, 0).max(1.0) > avg(&noon, 2) / avg(&noon, 0).max(1.0));
    }

    #[test]
    fn blur_keeps_flat_colour() {
        let img = RgbImage::from_pixel(20, 10, image::Rgb([10, 200, 90]));
        assert_eq!(blur(&img, 3), img);
    }

    #[test]
    fn restore_detail_brings_back_texture() {
        let orig = test_image(256, 144);
        let small = image::imageops::resize(&orig, 64, 36, FilterType::Triangle);
        let plain = image::imageops::resize(&small, 256, 144, FilterType::Lanczos3);
        let restored = restore_detail(&orig, &small, 1.0);
        let err = |a: &RgbImage| {
            a.as_raw().iter().zip(orig.as_raw()).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>()
        };
        assert!(err(&restored) < err(&plain) * 0.8, "{} vs {}", err(&restored), err(&plain));
    }

    #[test]
    fn work_size_is_multiple_of_16_and_near_area() {
        let (w, h) = work_size(3840, 2160, 1024 * 1024);
        assert_eq!(w % 16, 0);
        assert_eq!(h % 16, 0);
        let area = (w * h) as f64;
        assert!((area / (1024.0 * 1024.0) - 1.0).abs() < 0.05);
    }
}
