//! "Match this picture": read a reference image, measure its look, and tune the
//! camera's picture settings so the live image looks like it.
//!
//! This is deliberately separate from the camera's own AI tracking: nothing here
//! pans, tilts or zooms. Only image settings move — brightness, contrast,
//! saturation, sharpness and (optionally) colour balance via R/B gain.
//!
//! The controller is closed-loop: the reference gives target statistics, the
//! live preview gives current statistics, and each pass nudges the camera a
//! little toward the target. That copes with different lighting and firmware
//! gamma, where a one-shot absolute mapping would miss.

/// What an image looks like, all in 0..1 (warmth is -1..1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Mean luma: the overall brightness.
    pub luma: f32,
    /// Luma standard deviation: contrast.
    pub contrast: f32,
    /// Mean chroma: saturation.
    pub saturation: f32,
    /// Mean neighbour gradient: how much fine detail (sharpness) is visible.
    pub detail: f32,
    /// Red-vs-blue balance: > 0 is warm, < 0 is cool.
    pub warmth: f32,
}

/// Camera picture values this feature drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub brightness: u8,
    pub contrast: u8,
    pub saturation: u8,
    pub aperture: u8,
}

fn aspect_size(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    let scale = (max_w as f32 / w.max(1) as f32).min(1.0);
    (
        ((w.max(1) as f32 * scale).round() as u32).max(1),
        ((h.max(1) as f32 * scale).round() as u32).max(1),
    )
}

/// Measure one decoded image. Shared by the reference picture and live frames.
pub fn analyze(img: &image::DynamicImage) -> Stats {
    let (w, h) = aspect_size(img.width(), img.height(), 160);
    let rgb = img
        .resize_exact(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let (w, h) = (w as usize, h as usize);
    let px = rgb.as_raw();

    let mut luma_sum = 0.0f32;
    let mut luma_sq = 0.0f32;
    let mut sat_sum = 0.0f32;
    let mut r_sum = 0.0f32;
    let mut b_sum = 0.0f32;
    let mut rows: Vec<Vec<f32>> = Vec::with_capacity(h);
    for y in 0..h {
        let mut row = Vec::with_capacity(w);
        for x in 0..w {
            let i = (y * w + x) * 3;
            let (r, g, b) = (px[i] as f32 / 255.0, px[i + 1] as f32 / 255.0, px[i + 2] as f32 / 255.0);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let hi = r.max(g).max(b);
            let lo = r.min(g).min(b);
            sat_sum += if hi > 1e-4 { (hi - lo) / hi } else { 0.0 };
            luma_sum += luma;
            luma_sq += luma * luma;
            r_sum += r;
            b_sum += b;
            row.push(luma);
        }
        rows.push(row);
    }

    let n = (w * h).max(1) as f32;
    let luma = luma_sum / n;
    let contrast = (luma_sq / n - luma * luma).max(0.0).sqrt();

    // Neighbour differences, skipping flat edges, as a detail/sharpness proxy.
    let mut grad_sum = 0.0f32;
    let mut grad_n = 0.0f32;
    for y in 0..h {
        for x in 0..w {
            if x + 1 < w {
                grad_sum += (rows[y][x + 1] - rows[y][x]).abs();
                grad_n += 1.0;
            }
            if y + 1 < h {
                grad_sum += (rows[y + 1][x] - rows[y][x]).abs();
                grad_n += 1.0;
            }
        }
    }

    let (r_mean, b_mean) = (r_sum / n, b_sum / n);
    Stats {
        luma,
        contrast,
        saturation: (sat_sum / n).clamp(0.0, 1.0),
        detail: if grad_n > 0.0 { grad_sum / grad_n } else { 0.0 },
        warmth: ((r_mean - b_mean) / (r_mean + b_mean + 1e-3)).clamp(-1.0, 1.0),
    }
}

/// Refuse absurd pictures before decoding them. A reference photo is read from a
/// LAN file or the relay, so it must not be able to allocate gigabytes on the
/// booth PC (decompression bombs, a 100 MP phone panorama).
const MAX_LOOK_BYTES: usize = 32 * 1024 * 1024;
const MAX_LOOK_PIXELS: u64 = 40_000_000;

pub fn analyze_bytes(bytes: &[u8]) -> Result<Stats, String> {
    analyze_bytes_within(bytes, MAX_LOOK_BYTES, MAX_LOOK_PIXELS)
}

fn analyze_bytes_within(bytes: &[u8], max_bytes: usize, max_pixels: u64) -> Result<Stats, String> {
    if bytes.len() > max_bytes {
        return Err(format!(
            "picture is {:.1} MB — larger than the {} MB the app will read",
            bytes.len() as f64 / 1_048_576.0,
            max_bytes / 1_048_576
        ));
    }
    // Read the header first: the pixel count is known before the bitmap is
    // allocated, so an oversized image is rejected without decoding it.
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("picture: {e}"))?
        .into_dimensions()
        .map_err(|e| format!("picture: {e}"))?;
    let pixels = u64::from(w) * u64::from(h);
    if pixels > max_pixels {
        return Err(format!(
            "picture is {w}x{h} ({:.0} MP) — larger than the {:.0} MP the app will read",
            pixels as f64 / 1_000_000.0,
            max_pixels as f64 / 1_000_000.0
        ));
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("picture: {e}"))?;
    Ok(analyze(&img))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file(path: &str) -> Result<Stats, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    analyze_bytes(&bytes)
}

#[cfg(target_arch = "wasm32")]
pub fn analyze_file(_path: &str) -> Result<Stats, String> {
    Err("the browser build can't read local files — use the desktop app".into())
}

/// Reference pictures dropped into `dir` (the app's `looks` folder), ready to tap.
#[cfg(not(target_arch = "wasm32"))]
pub fn list_pictures(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp") {
                if let Some(s) = path.to_str() {
                    out.push(s.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(target_arch = "wasm32")]
pub fn list_pictures(_dir: &str) -> Vec<String> {
    Vec::new()
}

/// Folders searched for reference pictures, in order: `$FOMAKO_LOOKS_DIR`,
/// the working directory's `looks/`, then a `looks/` beside the executable.
#[cfg(not(target_arch = "wasm32"))]
pub fn look_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(extra) = std::env::var_os("FOMAKO_LOOKS_DIR") {
        dirs.push(std::path::PathBuf::from(extra));
    }
    dirs.push(std::path::PathBuf::from("looks"));
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("looks")))
    {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Every reference picture the app can see, sorted.
#[cfg(not(target_arch = "wasm32"))]
pub fn all_pictures() -> Vec<String> {
    // `looks` and `<exe>/looks` are the same folder when the app runs from its
    // own directory, so dedupe by canonical path instead of by the string.
    let mut seen: std::collections::BTreeSet<std::path::PathBuf> = std::collections::BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    for dir in look_dirs() {
        for path in list_pictures(dir.to_str().unwrap_or("looks")) {
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| std::path::PathBuf::from(&path));
            if seen.insert(key) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// The browser has no local files: pictures come from the relay's `looks/`
/// folder over HTTP (see `actions::refresh_look_files`).
#[cfg(target_arch = "wasm32")]
pub fn all_pictures() -> Vec<String> {
    Vec::new()
}

/// Browser-only: what a background fetch of a picture (or the looks list)
/// produced. Desktop reads files directly and never uses this.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Debug)]
pub enum LookFetch {
    Listed(Vec<String>),
    Loaded { label: String, bytes: Vec<u8> },
    Failed(String),
}

/// The camera values that should reproduce `target` in one shot, with no live
/// frame to compare against. Used as the first step of a match, when the preview
/// is off, and by the Android app (which has no frame grabber).
///
/// Each stat is scaled so the camera's neutral value lands on a typical picture:
/// luma 0.50 → Brightness 7, contrast 0.20 → Contrast 7, saturation 0.40 →
/// Saturation 4 (100%), detail 0.03 → Sharpness 8.
pub fn estimate(target: &Stats) -> Settings {
    let scale = |v: f32, neutral_in: f32, neutral_out: f32, max: u8| -> u8 {
        let scaled = v / neutral_in.max(1e-3) * neutral_out as f32;
        scaled.round().clamp(0.0, max as f32) as u8
    };
    Settings {
        brightness: scale(target.luma, 0.50, 7.0, 14),
        contrast: scale(target.contrast, 0.20, 7.0, 14),
        saturation: scale(target.saturation, 0.40, 4.0, 14),
        aperture: scale(target.detail, 0.03, 8.0, 15),
    }
}

/// Colour gains for `target`'s warmth, around the camera's neutral 32/32.
/// Warmth is red-vs-blue balance, so a warm picture raises R and lowers B.
pub fn estimate_gains(target: &Stats) -> (u8, u8) {
    let d = (target.warmth * 120.0).round().clamp(-60.0, 60.0) as i32;
    (u8::try_from((32 + d).clamp(0, 255)).unwrap_or(32), u8::try_from((32 - d).clamp(0, 255)).unwrap_or(32))
}

/// One closed-loop step: move the camera a little toward the reference look.
/// Returns the new values and whether anything changed.
pub fn nudge(target: &Stats, live: &Stats, cur: Settings) -> (Settings, bool) {
    let step = |err: f32, cur: u8, max: u8, gain: f32, deadband: f32| -> u8 {
        if err.abs() <= deadband {
            return cur;
        }
        let d = (err * gain).round() as i32;
        (cur as i32 + d.clamp(-2, 2)).clamp(0, max as i32) as u8
    };
    let next = Settings {
        brightness: step(target.luma - live.luma, cur.brightness, 14, 30.0, 0.02),
        contrast: step(target.contrast - live.contrast, cur.contrast, 14, 55.0, 0.015),
        saturation: step(target.saturation - live.saturation, cur.saturation, 14, 45.0, 0.02),
        aperture: step(target.detail - live.detail, cur.aperture, 15, 180.0, 0.004),
    };
    (next, next != cur)
}

/// One colour step: warmer needs more R gain and less B gain, cooler the reverse.
pub fn nudge_color(target_warmth: f32, live_warmth: f32, r_gain: u8, b_gain: u8) -> (u8, u8, bool) {
    let err = target_warmth - live_warmth;
    if err.abs() <= 0.02 {
        return (r_gain, b_gain, false);
    }
    let d = (err * 90.0).round() as i32;
    let d = d.clamp(-6, 6);
    let r = (r_gain as i32 + d).clamp(0, 255) as u8;
    let b = (b_gain as i32 - d).clamp(0, 255) as u8;
    (r, b, r != r_gain || b != b_gain)
}

/// Human-readable summary for the status line.
pub fn describe(s: &Stats) -> String {
    format!(
        "brightness {:.0}% · contrast {:.0}% · saturation {:.0}% · detail {:.0}% · warmth {:+.0}%",
        s.luma * 100.0,
        s.contrast * 100.0,
        s.saturation * 100.0,
        s.detail * 100.0,
        s.warmth * 100.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> Stats {
        let img = image::RgbImage::from_fn(32, 32, |_, _| image::Rgb([r, g, b]));
        analyze(&image::DynamicImage::ImageRgb8(img))
    }

    #[test]
    fn black_and_white_reflect_brightness() {
        let dark = solid(10, 10, 10);
        let light = solid(240, 240, 240);
        assert!(dark.luma < 0.1);
        assert!(light.luma > 0.9);
        assert!(dark.contrast < 0.02 && light.contrast < 0.02);
    }

    #[test]
    fn saturated_red_is_more_saturated_than_gray() {
        let red = solid(220, 20, 20);
        let gray = solid(120, 120, 120);
        assert!(red.saturation > 0.5, "{}", red.saturation);
        assert!(gray.saturation < 0.02);
        assert!(red.warmth > 0.5);
        assert!(gray.warmth.abs() < 0.02);
    }

    #[test]
    fn checkerboard_has_more_detail_than_flat() {
        let checker = image::RgbImage::from_fn(32, 32, |x, y| {
            if (x / 4 + y / 4) % 2 == 0 {
                image::Rgb([230, 230, 230])
            } else {
                image::Rgb([20, 20, 20])
            }
        });
        let flat = image::RgbImage::from_fn(32, 32, |_, _| image::Rgb([120, 120, 120]));
        let a = analyze(&image::DynamicImage::ImageRgb8(checker));
        let b = analyze(&image::DynamicImage::ImageRgb8(flat));
        assert!(a.detail > b.detail * 10.0);
    }

    #[test]
    fn nudge_moves_toward_target_and_settles() {
        let target = Stats { luma: 0.6, contrast: 0.25, saturation: 0.4, detail: 0.05, warmth: 0.2 };
        let cur = Settings { brightness: 7, contrast: 7, saturation: 4, aperture: 8 };
        let live = Stats { luma: 0.4, ..target };
        let (next, changed) = nudge(&target, &live, cur);
        assert!(changed);
        assert!(next.brightness > cur.brightness, "{} -> {}", cur.brightness, next.brightness);

        let settled = nudge(&target, &target, cur);
        assert!(!settled.1, "identical looks need no change");
        assert_eq!(settled.0, cur);
    }

    #[test]
    fn lists_and_reads_pictures_from_a_folder() {
        let dir = std::env::temp_dir().join(format!("fomako-looks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbImage::from_fn(16, 16, |_, _| image::Rgb([200, 100, 50]))
            .save(&png)
            .unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a picture").unwrap();
        let found = list_pictures(dir.to_str().unwrap());
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("a.png"));
        let stats = analyze_file(&found[0]).expect("analyze file");
        assert!(stats.luma > 0.2, "{}", stats.luma);
        assert!(stats.warmth > 0.0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn estimate_lands_on_neutral_values_for_a_typical_picture() {
        let typical = Stats { luma: 0.50, contrast: 0.20, saturation: 0.40, detail: 0.03, warmth: 0.0 };
        assert_eq!(
            estimate(&typical),
            Settings { brightness: 7, contrast: 7, saturation: 4, aperture: 8 }
        );
        assert_eq!(estimate_gains(&typical), (32, 32));
    }

    #[test]
    fn estimate_follows_a_dark_flat_picture() {
        let dark = Stats { luma: 0.12, contrast: 0.04, saturation: 0.05, detail: 0.004, warmth: -0.2 };
        let got = estimate(&dark);
        assert!(got.brightness < 3, "{:?}", got);
        assert!(got.contrast < 3, "{:?}", got);
        assert!(got.saturation < 2, "{:?}", got);
        assert!(got.aperture < 3, "{:?}", got);
        let (r, b) = estimate_gains(&dark);
        assert!(r < 32 && b > 32, "cool picture should lower R and raise B ({r},{b})");
    }

    #[test]
    fn estimate_follows_a_bright_busy_picture() {
        let bright = Stats { luma: 0.88, contrast: 0.42, saturation: 0.85, detail: 0.09, warmth: 0.25 };
        let got = estimate(&bright);
        assert!(got.brightness > 11, "{:?}", got);
        assert!(got.contrast > 11, "{:?}", got);
        assert!(got.saturation > 7, "{:?}", got);
        assert!(got.aperture > 12, "{:?}", got);
        let (r, b) = estimate_gains(&bright);
        assert!(r > 32 && b < 32, "warm picture should raise R and lower B ({r},{b})");
    }

    #[test]
    fn oversized_and_oversized_pixel_pictures_are_refused_before_decoding() {
        let big = vec![0u8; 2048];
        let err = analyze_bytes_within(&big, 1024, u64::MAX).expect_err("byte limit");
        assert!(err.contains("larger than"), "{err}");

        // A real, tiny picture still decodes when the limits allow it…
        let img = image::RgbImage::from_fn(8, 8, |_, _| image::Rgb([200, 100, 50]));
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("encode png");
        let bytes = png.into_inner();
        assert!(analyze_bytes_within(&bytes, 1_000_000, 1_000_000).is_ok());
        // …but a pixel-count limit rejects it from the header alone.
        let err = analyze_bytes_within(&bytes, 1_000_000, 10).expect_err("pixel limit");
        assert!(err.contains("MP"), "{err}");
    }

    #[test]
    fn colour_step_goes_warm_and_cool() {
        let (r, b, changed) = nudge_color(0.3, 0.0, 32, 32);
        assert!(changed);
        assert!(r > 32 && b < 32);
        let (r2, b2, _) = nudge_color(-0.3, 0.0, 32, 32);
        assert!(r2 < 32 && b2 > 32);
        assert_eq!(nudge_color(0.0, 0.0, 32, 32), (32, 32, false));
    }
}
