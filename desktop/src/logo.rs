//! The OpenTorrent logo as pixels. It has no dependencies, because build.rs also uses it
//! to make the Windows program icon.

/// The OpenTorrent logo: a cyan download arrow over a tray on a dark rounded square.
/// The shapes follow OpenTorrent make_icon.py (drawn on a 192 px grid). Each pixel uses
/// 4x4 samples, so the edges stay smooth at every size.
pub fn logo_rgba(size: usize) -> Vec<u8> {
    const BG: [f32; 3] = [15.0, 17.0, 20.0];
    const CYAN: [f32; 3] = [79.0, 195.0, 247.0];
    const TRAY: [f32; 3] = [33.0, 38.0, 45.0];
    let k = 192.0 / size as f32;
    let sample = |x: f32, y: f32| -> ([f32; 3], f32) {
        let r = 42.0;
        let cx = x.clamp(r, 192.0 - r);
        let cy = y.clamp(r, 192.0 - r);
        let inside = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= r;
        if !inside {
            return ([0.0; 3], 0.0);
        }
        let mut col = BG;
        if (60.0..=104.0).contains(&y) && (88.0..=104.0).contains(&x) {
            col = CYAN;
        }
        let dy = y - 104.0;
        if (0.0..=34.0).contains(&dy) {
            let left = 88.0 - dy;
            let right = 104.0 + dy;
            if (x - left).abs() <= 8.0 || (x - right).abs() <= 8.0 {
                col = CYAN;
            }
        }
        if (138.0..=146.0).contains(&y) && (52.0..=140.0).contains(&x) {
            col = TRAY;
        }
        (col, 1.0)
    };
    let n = 4;
    let mut out = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let (mut acc, mut a) = ([0.0f32; 3], 0.0f32);
            for sy in 0..n {
                for sx in 0..n {
                    let x = (px as f32 + (sx as f32 + 0.5) / n as f32) * k;
                    let y = (py as f32 + (sy as f32 + 0.5) / n as f32) * k;
                    let (c, al) = sample(x, y);
                    for i in 0..3 {
                        acc[i] += c[i] * al;
                    }
                    a += al;
                }
            }
            let i = (py * size + px) * 4;
            if a > 0.0 {
                for c in 0..3 {
                    out[i + c] = (acc[c] / a).round() as u8;
                }
            }
            out[i + 3] = (a / (n * n) as f32 * 255.0).round() as u8;
        }
    }
    out
}
