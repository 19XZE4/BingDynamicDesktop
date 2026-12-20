//! The tray's sun icon for Linux and macOS, drawn at any size (the Windows tray's shapes,
//! which sit on a 32-px grid).

pub fn sun_rgba(size: u32) -> Vec<u8> {
    let scale = size as f32 / 32.0;
    let c = (size as f32 - 1.0) / 2.0;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt() / scale;
            let ray = (dy.atan2(dx) * 8.0).cos() > 0.6 && d > 10.0 && d < 15.5;
            let color = if d < 8.5 {
                [255, 190, 40, 255]
            } else if d < 9.5 {
                [240, 140, 20, 255]
            } else if ray {
                [255, 170, 30, 255]
            } else {
                continue;
            };
            let i = ((y * size + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::sun_rgba;

    #[test]
    fn draws_the_sun_at_64_px() {
        let px = |rgba: &[u8], x: usize, y: usize| -> [u8; 4] {
            let i = (y * 64 + x) * 4;
            rgba[i..i + 4].try_into().unwrap()
        };
        let rgba = sun_rgba(64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert_eq!(px(&rgba, 32, 32), [255, 190, 40, 255]); // core
        assert_eq!(px(&rgba, 50, 31), [240, 140, 20, 255]); // rim, 18.5 px out
        assert_eq!(px(&rgba, 56, 31), [255, 170, 30, 255]); // ray, 24.5 px out
        assert_eq!(px(&rgba, 0, 0), [0, 0, 0, 0]); // corner stays clear
    }
}
