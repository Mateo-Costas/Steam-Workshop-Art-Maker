//! Quality report after "Procesar con IA" (`quality_report.py`).
//!
//! The metrics are computed on the first frame of each file with the same
//! operations the Python code runs through OpenCV, re-implemented bit-exactly
//! where OpenCV is bit-exact for 8-bit input:
//! `cvtColor(RGB2GRAY)` and `RGB2HSV` (fixed-point tables), `Laplacian`
//! (ksize 1, reflect-101 border), `GaussianBlur((5,5), 0)` (the fixed
//! [1 4 6 4 1] kernel) and `Canny(50, 150)` (3x3 Sobel, L1 norm, replicate
//! border). `tests/quality_parity.rs` compares them with values that
//! `tests/golden/make_quality_golden.py` produced with OpenCV.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use image::RgbImage;
use serde::Serialize;

use crate::{Engine, Result};

/// Metrics of one file (`_analyze_image_quality`).
#[derive(Debug, Clone, Serialize)]
pub struct Metrics {
    pub file_size_mb: f64,
    pub frame_count: u64,
    pub fps: f64,
    pub resolution: (u32, u32),
    pub total_pixels: u64,
    pub sharpness: f64,
    pub contrast: f64,
    pub brightness: f64,
    pub saturation: f64,
    pub noise_level: f64,
    pub edge_density: f64,
    pub color_diversity: f64,
    pub color_entropy: [f64; 3],
    pub snr_db: f64,
    pub quality_index: f64,
}

/// Relative changes between original and processed (`_calculate_improvements`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Improvements {
    pub ssim: Option<f64>,
    pub resolution_increase: f64,
    pub sharpness_improvement: f64,
    pub contrast_improvement: f64,
    pub saturation_improvement: f64,
    pub noise_reduction: f64,
    pub detail_enhancement: f64,
    pub overall_quality_improvement: f64,
    pub file_size_change: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    pub kind: &'static str,
    pub title: &'static str,
    pub message: &'static str,
    pub action: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub timestamp: String,
    pub original_file: PathBuf,
    pub processed_file: PathBuf,
    pub details: serde_json::Value,
    pub original: Option<Metrics>,
    pub processed: Option<Metrics>,
    pub improvements: Improvements,
    pub overall_score: f64,
    pub recommendations: Vec<Recommendation>,
}

// ---------------------------------------------------------------------------
// OpenCV-equivalent primitives (8-bit)
// ---------------------------------------------------------------------------

/// Grayscale plane, row-major.
pub struct Gray {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Gray {
    fn at(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.width + x]
    }
}

/// `cv2.cvtColor(img, COLOR_RGB2GRAY)` of OpenCV 5: Y = (9798 R + 19235 G + 3735 B + 2^14) >> 15.
pub fn to_gray(img: &RgbImage) -> Gray {
    let data = img
        .pixels()
        .map(|p| {
            ((p[0] as u32 * 9798 + p[1] as u32 * 19235 + p[2] as u32 * 3735 + (1 << 14)) >> 15)
                as u8
        })
        .collect();
    Gray {
        width: img.width() as usize,
        height: img.height() as usize,
        data,
    }
}

/// Mean of the S channel of `cv2.cvtColor(img, COLOR_RGB2HSV)` (8-bit, S in 0..255).
pub fn mean_hsv_saturation(img: &RgbImage) -> f64 {
    // OpenCV: sdiv_table[v] = cvRound((255 << 12) / v); s = (diff * sdiv + 2^11) >> 12.
    let mut table = [0i64; 256];
    for (v, slot) in table.iter_mut().enumerate().skip(1) {
        *slot = round_half_even((255u32 << 12) as f64 / v as f64) as i64;
    }
    let mut sum = 0u64;
    for p in img.pixels() {
        let max = p[0].max(p[1]).max(p[2]) as i64;
        let min = p[0].min(p[1]).min(p[2]) as i64;
        sum += (((max - min) * table[max as usize] + (1 << 11)) >> 12) as u64;
    }
    sum as f64 / img.pixels().len().max(1) as f64
}

fn round_half_even(value: f64) -> f64 {
    let rounded = value.round();
    if (value - value.trunc()).abs() == 0.5 && rounded % 2.0 != 0.0 {
        rounded - value.signum()
    } else {
        rounded
    }
}

/// Index with OpenCV's BORDER_REFLECT_101 (`gfedcb|abcdefgh|gfedcba`).
fn reflect101(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let n = n as isize;
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i } else { 2 * n - 2 - i };
    }
    i as usize
}

fn clamp_index(i: isize, n: usize) -> usize {
    i.clamp(0, n as isize - 1) as usize
}

/// Population mean and variance (`np.mean`, `np.var`).
fn mean_var(values: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut n, mut mean, mut m2) = (0f64, 0f64, 0f64);
    for v in values {
        n += 1.0;
        let delta = v - mean;
        mean += delta / n;
        m2 += delta * (v - mean);
    }
    if n == 0.0 {
        (f64::NAN, f64::NAN)
    } else {
        (mean, m2 / n)
    }
}

/// `np.var(cv2.Laplacian(gray, cv2.CV_64F))` (ksize 1: 4-neighbour kernel).
pub fn laplacian_variance(gray: &Gray) -> f64 {
    let (w, h) = (gray.width, gray.height);
    let values = (0..h).flat_map(move |y| {
        (0..w).map(move |x| {
            let (xi, yi) = (x as isize, y as isize);
            let up = gray.at(x, reflect101(yi - 1, h)) as f64;
            let down = gray.at(x, reflect101(yi + 1, h)) as f64;
            let left = gray.at(reflect101(xi - 1, w), y) as f64;
            let right = gray.at(reflect101(xi + 1, w), y) as f64;
            up + down + left + right - 4.0 * gray.at(x, y) as f64
        })
    });
    mean_var(values).1
}

/// `cv2.GaussianBlur(gray, (5, 5), 0)`: kernel [1 4 6 4 1]/16 per axis, reflect-101.
pub fn gaussian_blur_5(gray: &Gray) -> Gray {
    const K: [u32; 5] = [1, 4, 6, 4, 1];
    let (w, h) = (gray.width, gray.height);
    let mut horizontal = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            horizontal[y * w + x] = (0..5)
                .map(|k| K[k] * gray.at(reflect101(x as isize + k as isize - 2, w), y) as u32)
                .sum();
        }
    }
    let mut data = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let sum: u32 = (0..5)
                .map(|k| K[k] * horizontal[reflect101(y as isize + k as isize - 2, h) * w + x])
                .sum();
            data[y * w + x] = ((sum + 128) >> 8) as u8;
        }
    }
    Gray {
        width: w,
        height: h,
        data,
    }
}

/// Fraction of pixels marked by `cv2.Canny(gray, 50, 150)`.
pub fn canny_edge_density(gray: &Gray, low: i32, high: i32) -> f64 {
    let (w, h) = (gray.width, gray.height);
    let px = |x: isize, y: isize| gray.at(clamp_index(x, w), clamp_index(y, h)) as i32;
    let mut dx = vec![0i32; w * h];
    let mut dy = vec![0i32; w * h];
    let mut mag = vec![0i32; w * h];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let gx = -px(x - 1, y - 1) + px(x + 1, y - 1) - 2 * px(x - 1, y) + 2 * px(x + 1, y)
                - px(x - 1, y + 1)
                + px(x + 1, y + 1);
            let gy = -px(x - 1, y - 1) - 2 * px(x, y - 1) - px(x + 1, y - 1)
                + px(x - 1, y + 1)
                + 2 * px(x, y + 1)
                + px(x + 1, y + 1);
            let i = y as usize * w + x as usize;
            dx[i] = gx;
            dy[i] = gy;
            mag[i] = gx.abs() + gy.abs();
        }
    }
    let m = |x: isize, y: isize| -> i32 {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            0
        } else {
            mag[y as usize * w + x as usize]
        }
    };
    // 0 = weak candidate, 1 = not an edge, 2 = edge (OpenCV's map values).
    let mut map = vec![1u8; w * h];
    let mut stack = VecDeque::new();
    const TG22: i64 = 13573; // tan(22.5°) * 2^15
    for y in 0..h as isize {
        for x in 0..w as isize {
            let i = y as usize * w + x as usize;
            let value = mag[i];
            if value <= low {
                continue;
            }
            let (gx, gy) = (dx[i] as i64, dy[i] as i64);
            let ax = gx.abs();
            let ay = gy.abs() << 15;
            let tg22x = ax * TG22;
            let is_max = if ay < tg22x {
                value > m(x - 1, y) && value >= m(x + 1, y)
            } else {
                let tg67x = tg22x + (ax << 16);
                if ay > tg67x {
                    value > m(x, y - 1) && value >= m(x, y + 1)
                } else {
                    let s: isize = if (gx ^ gy) < 0 { -1 } else { 1 };
                    value > m(x - s, y - 1) && value > m(x + s, y + 1)
                }
            };
            if is_max {
                if value > high {
                    map[i] = 2;
                    stack.push_back(i);
                } else {
                    map[i] = 0;
                }
            }
        }
    }
    while let Some(i) = stack.pop_back() {
        let (x, y) = ((i % w) as isize, (i / w) as isize);
        for ny in y - 1..=y + 1 {
            for nx in x - 1..=x + 1 {
                if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if map[j] == 0 {
                    map[j] = 2;
                    stack.push_back(j);
                }
            }
        }
    }
    map.iter().filter(|&&v| v == 2).count() as f64 / (w * h).max(1) as f64
}

/// Shannon entropy (bits) of a 256-bin histogram.
fn entropy(hist: &[u64; 256]) -> f64 {
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return f64::NAN;
    }
    -hist
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / total as f64;
            p * p.log2()
        })
        .sum::<f64>()
}

/// Simplified global SSIM between two gray planes, cropped to the common top-left area.
pub fn ssim(a: &Gray, b: &Gray) -> f64 {
    let (w, h) = (a.width.min(b.width), a.height.min(b.height));
    let crop = |g: &Gray| -> Vec<f64> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (y, x)))
            .map(|(y, x)| g.at(x, y) as f64)
            .collect()
    };
    let (va, vb) = (crop(a), crop(b));
    let (mu1, var1) = mean_var(va.iter().copied());
    let (mu2, var2) = mean_var(vb.iter().copied());
    let n = va.len().max(1) as f64;
    let s12 = va
        .iter()
        .zip(&vb)
        .map(|(x, y)| (x - mu1) * (y - mu2))
        .sum::<f64>()
        / n;
    const C1: f64 = 6.5025;
    const C2: f64 = 58.5225;
    let value = ((2.0 * mu1 * mu2 + C1) * (2.0 * s12 + C2))
        / ((mu1 * mu1 + mu2 * mu2 + C1) * (var1 + var2 + C2));
    value.clamp(-1.0, 1.0)
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

/// First frame of a GIF, video or image, as RGB (`_first_frame_rgb`).
pub fn first_frame_rgb(engine: &Engine, path: &Path) -> Result<RgbImage> {
    if crate::media::is_video(path) {
        let ffmpeg = engine.require_ffmpeg()?;
        let temp = engine.paths().make_temp_dir("quality_")?;
        let png = crate::media::first_frame(&ffmpeg, path, &temp.path().join("frame.png"), None)?;
        return Ok(image::open(png)?.to_rgb8());
    }
    Ok(crate::gif::open_image(path)?.to_rgb8())
}

/// Metrics of a decoded first frame plus the file facts.
pub fn analyze_frame(
    frame: &RgbImage,
    file_size_mb: f64,
    frame_count: u64,
    fps: f64,
) -> (Metrics, Gray) {
    let (w, h) = frame.dimensions();
    let total_pixels = w as u64 * h as u64;
    let gray = to_gray(frame);
    let sharpness = laplacian_variance(&gray);
    let (brightness, gray_var) = mean_var(gray.data.iter().map(|&v| v as f64));
    let contrast = gray_var.sqrt();
    let saturation = mean_hsv_saturation(frame);
    let blurred = gaussian_blur_5(&gray);
    let noise = gray
        .data
        .iter()
        .zip(&blurred.data)
        .map(|(&a, &b)| (a as f64 - b as f64).abs())
        .sum::<f64>()
        / gray.data.len().max(1) as f64;
    let edge_density = canny_edge_density(&gray, 50, 150);

    let mut seen = vec![0u64; (1 << 24) / 64];
    let mut unique = 0u64;
    let mut hist = [[0u64; 256]; 3];
    for p in frame.pixels() {
        let key = (p[0] as usize) << 16 | (p[1] as usize) << 8 | p[2] as usize;
        let (word, bit) = (key / 64, 1u64 << (key % 64));
        if seen[word] & bit == 0 {
            seen[word] |= bit;
            unique += 1;
        }
        for c in 0..3 {
            hist[c][p[c] as usize] += 1;
        }
    }
    // `np.mean(gray ** 2)` on a uint8 array wraps modulo 256 in the Python
    // code; kept as is so both versions report the same SNR.
    let signal_power = gray
        .data
        .iter()
        .map(|&v| ((v as u32 * v as u32) & 0xFF) as f64)
        .sum::<f64>()
        / gray.data.len().max(1) as f64;
    let snr = 10.0 * (signal_power / (noise * noise + 1e-10)).log10();
    let quality_index = (sharpness / 1000.0) * 0.3
        + (contrast / 128.0) * 0.2
        + (edge_density * 10.0) * 0.2
        + (saturation / 255.0) * 0.15
        + (snr.min(30.0) / 30.0) * 0.15;
    let metrics = Metrics {
        file_size_mb,
        frame_count,
        fps,
        resolution: (w, h),
        total_pixels,
        sharpness,
        contrast,
        brightness,
        saturation,
        noise_level: noise,
        edge_density,
        color_diversity: unique as f64 / total_pixels.max(1) as f64,
        color_entropy: [entropy(&hist[0]), entropy(&hist[1]), entropy(&hist[2])],
        snr_db: snr,
        quality_index: quality_index.min(1.0),
    };
    (metrics, gray)
}

/// Metrics of a file (None when it cannot be read, like the Python `{}`).
pub fn analyze(engine: &Engine, path: &Path) -> Option<(Metrics, Gray)> {
    let frame = match first_frame_rgb(engine, path) {
        Ok(frame) => frame,
        Err(e) => {
            log::warn!("Error analizando calidad: {e}");
            return None;
        }
    };
    let (frame_count, fps) = if crate::media::is_gif(path) {
        let timing = crate::gif::read_timing(path).ok()?;
        let frames = timing.frames() as u64;
        (
            frames,
            frames as f64 * 1000.0 / timing.duration_ms().max(1) as f64,
        )
    } else if crate::media::is_video(path) {
        let info = crate::media::probe_video(&engine.require_ffmpeg().ok()?, path).ok()?;
        (info.frames, info.fps)
    } else {
        (1, 0.0)
    };
    Some(analyze_frame(
        &frame,
        crate::mb(crate::file_size(path)),
        frame_count,
        fps,
    ))
}

/// `_calculate_improvements`, with the Python `dict.get` defaults for a failed analysis.
pub fn improvements(
    original: Option<&Metrics>,
    processed: Option<&Metrics>,
    ssim_value: Option<f64>,
) -> Improvements {
    let get =
        |m: Option<&Metrics>, f: fn(&Metrics) -> f64, default: f64| m.map(f).unwrap_or(default);
    let (o, p) = (original, processed);
    Improvements {
        ssim: ssim_value,
        resolution_increase: get(p, |m| m.total_pixels as f64, 1.0)
            / get(o, |m| m.total_pixels as f64, 1.0),
        sharpness_improvement: (get(p, |m| m.sharpness, 0.0) - get(o, |m| m.sharpness, 0.0))
            / (get(o, |m| m.sharpness, 0.0) + 1.0),
        contrast_improvement: (get(p, |m| m.contrast, 1.0) - get(o, |m| m.contrast, 1.0))
            / get(o, |m| m.contrast, 1.0),
        saturation_improvement: (get(p, |m| m.saturation, 1.0) - get(o, |m| m.saturation, 1.0))
            / get(o, |m| m.saturation, 1.0),
        noise_reduction: (get(o, |m| m.noise_level, 1.0) - get(p, |m| m.noise_level, 1.0))
            / get(o, |m| m.noise_level, 1.0),
        detail_enhancement: (get(p, |m| m.edge_density, 0.0) - get(o, |m| m.edge_density, 0.0))
            / (get(o, |m| m.edge_density, 0.0) + 0.01),
        overall_quality_improvement: (get(p, |m| m.quality_index, 0.0)
            - get(o, |m| m.quality_index, 0.0))
            / (get(o, |m| m.quality_index, 0.0) + 0.01),
        file_size_change: (get(p, |m| m.file_size_mb, 1.0) - get(o, |m| m.file_size_mb, 1.0))
            / get(o, |m| m.file_size_mb, 1.0),
    }
}

/// Weighted 0..100 score (`_calculate_overall_score`); NaN counts as 0, like Python's max().
pub fn overall_score(imp: &Improvements) -> f64 {
    let weighted = [
        (imp.resolution_increase, 0.25),
        (imp.sharpness_improvement, 0.20),
        (imp.contrast_improvement, 0.15),
        (imp.saturation_improvement, 0.10),
        (imp.noise_reduction, 0.15),
        (imp.detail_enhancement, 0.15),
    ];
    let (mut score, mut total) = (0.0, 0.0);
    for (value, weight) in weighted {
        // Not clamp(): Python's min(1, max(0, nan)) is 0, clamp would keep NaN.
        #[allow(clippy::manual_clamp)]
        let normalized = (value + 0.5).max(0.0).min(1.0);
        score += normalized * weight;
        total += weight;
    }
    (score / total * 100.0).clamp(0.0, 100.0)
}

/// `_generate_recommendations` (texts as in the Python version).
pub fn recommendations(imp: &Improvements) -> Vec<Recommendation> {
    let mut out = Vec::new();
    if imp.sharpness_improvement < 0.1 {
        out.push(Recommendation {
            kind: "warning",
            title: "Nitidez limitada",
            message: "La nitidez podría mejorarse usando un modelo de IA más potente.",
            action: "Prueba con realesrgan-x4plus-anime para mayor detalle",
        });
    }
    if imp.contrast_improvement < 0.05 {
        out.push(Recommendation {
            kind: "info",
            title: "Contraste conservativo",
            message: "El contraste se mantuvo similar al original.",
            action: "Ajusta los sliders de contraste si deseas más dramatismo",
        });
    }
    if imp.file_size_change > 2.0 {
        out.push(Recommendation {
            kind: "warning",
            title: "Archivo muy grande",
            message: "El archivo creció significativamente.",
            action: "Considera optimizar para Steam Workshop (4.8MB máx por fragmento)",
        });
    }
    if imp.noise_reduction > 0.3 {
        out.push(Recommendation {
            kind: "success",
            title: "Excelente reducción de ruido",
            message: "El procesamiento eliminó mucho ruido del original.",
            action: "¡Perfecto para contenido vintage como One Piece!",
        });
    }
    if imp.resolution_increase > 2.0 {
        out.push(Recommendation {
            kind: "success",
            title: "Resolución mejorada",
            message: "La resolución se incrementó significativamente.",
            action: "Ideal para pantallas de alta resolución",
        });
    }
    if out.is_empty() {
        out.push(if overall_score(imp) > 70.0 {
            Recommendation {
                kind: "success",
                title: "Procesamiento exitoso",
                message: "El archivo ha sido mejorado satisfactoriamente.",
                action: "Listo para fragmentar y subir a Steam Workshop",
            }
        } else {
            Recommendation {
                kind: "info",
                title: "Mejoras moderadas",
                message: "El procesamiento mantuvo la calidad original.",
                action: "Considera ajustar configuraciones para mayor mejora",
            }
        });
    }
    out
}

/// Full report (`create_quality_report`).
pub fn create_report(
    engine: &Engine,
    original: &Path,
    processed: &Path,
    details: serde_json::Value,
) -> Report {
    log::info!("Generando reporte de calidad...");
    let a = analyze(engine, original);
    let b = analyze(engine, processed);
    let ssim_value = match (&a, &b) {
        (Some((_, ga)), Some((_, gb))) => Some(ssim(ga, gb)),
        _ => None,
    };
    let (ma, mb) = (a.map(|x| x.0), b.map(|x| x.0));
    let imp = improvements(ma.as_ref(), mb.as_ref(), ssim_value);
    let report = Report {
        timestamp: chrono::Local::now().format("%d/%m/%Y %H:%M:%S").to_string(),
        original_file: original.to_path_buf(),
        processed_file: processed.to_path_buf(),
        details,
        overall_score: overall_score(&imp),
        recommendations: recommendations(&imp),
        original: ma,
        processed: mb,
        improvements: imp,
    };
    log::info!("Reporte de calidad generado");
    report
}

/// `{x:15}` of Python for a string: left-aligned, padded to 15 characters.
fn pad15(text: &str) -> String {
    format!("{text:<15}")
}

/// Text written by "Exportar Reporte" (`_export_report`).
pub fn report_text(report: &Report) -> String {
    let name = |p: &Path| crate::workspace::name_of(p);
    let res = |m: &Option<Metrics>| {
        let (w, h) = m.as_ref().map(|m| m.resolution).unwrap_or((0, 0));
        format!("({w}, {h})")
    };
    let num = |m: &Option<Metrics>, f: fn(&Metrics) -> f64, digits: usize| {
        format!("{:.*}", digits, m.as_ref().map(f).unwrap_or(0.0))
    };
    let (o, p) = (&report.original, &report.processed);
    let mut out = String::new();
    out.push_str("WORKSHOPART - REPORTE DE CALIDAD\n");
    out.push_str(&"=".repeat(50));
    out.push_str("\n\n");
    out.push_str(&format!("📅 Fecha: {}\n", report.timestamp));
    out.push_str(&format!(
        "📁 Archivo original: {}\n",
        name(&report.original_file)
    ));
    out.push_str(&format!(
        "✨ Archivo procesado: {}\n",
        name(&report.processed_file)
    ));
    out.push_str(&format!(
        "🎯 Puntuación general: {:.1}/100\n\n",
        report.overall_score
    ));
    out.push_str("📊 MÉTRICAS DETALLADAS\n");
    out.push_str(&"-".repeat(30));
    out.push('\n');
    let rows = [
        ("Resolución", res(o), res(p)),
        (
            "Tamaño (MB)",
            num(o, |m| m.file_size_mb, 2),
            num(p, |m| m.file_size_mb, 2),
        ),
        (
            "Nitidez",
            num(o, |m| m.sharpness, 0),
            num(p, |m| m.sharpness, 0),
        ),
        (
            "Contraste",
            num(o, |m| m.contrast, 1),
            num(p, |m| m.contrast, 1),
        ),
    ];
    for (metric, a, b) in rows {
        out.push_str(&format!(
            "{} | {} | {}\n",
            pad15(metric),
            pad15(&a),
            pad15(&b)
        ));
    }
    out.push_str("\n💡 RECOMENDACIONES\n");
    out.push_str(&"-".repeat(30));
    out.push('\n');
    for rec in &report.recommendations {
        out.push_str(&format!("• {}: {}\n", rec.title, rec.message));
        if !rec.action.is_empty() {
            out.push_str(&format!("  Acción: {}\n", rec.action));
        }
        out.push('\n');
    }
    out
}

/// Write the report next to the processed file as `quality_report_{YYYYmmdd_HHMMSS}.txt`.
pub fn export_report(report: &Report) -> Result<PathBuf> {
    let stamp = chrono::NaiveDateTime::parse_from_str(&report.timestamp, "%d/%m/%Y %H:%M:%S")
        .map(|t| t.format("%Y%m%d_%H%M%S").to_string())
        .unwrap_or_else(|_| chrono::Local::now().format("%Y%m%d_%H%M%S").to_string());
    let dir = report.processed_file.parent().unwrap_or(Path::new("."));
    let path = dir.join(format!("quality_report_{stamp}.txt"));
    std::fs::write(&path, report_text(report))?;
    log::info!("Reporte exportado: {}", path.display());
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(width: usize, height: usize, f: impl Fn(usize, usize) -> u8) -> Gray {
        let data = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| f(x, y))
            .collect();
        Gray {
            width,
            height,
            data,
        }
    }

    #[test]
    fn reflect101_matches_opencv() {
        let idx: Vec<usize> = (-3..8).map(|i| reflect101(i, 5)).collect();
        assert_eq!(idx, [3, 2, 1, 0, 1, 2, 3, 4, 3, 2, 1]);
    }

    #[test]
    fn flat_image_has_no_edges_noise_or_sharpness() {
        let g = gray(16, 9, |_, _| 77);
        assert_eq!(laplacian_variance(&g), 0.0);
        assert_eq!(gaussian_blur_5(&g).data, g.data);
        assert_eq!(canny_edge_density(&g, 50, 150), 0.0);
        assert!((ssim(&g, &g) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_vertical_step_gives_one_edge_column() {
        let g = gray(20, 10, |x, _| if x < 10 { 0 } else { 255 });
        let density = canny_edge_density(&g, 50, 150);
        // One column of 10 rows marked out of 200 pixels.
        assert!((density - 10.0 / 200.0).abs() < 1e-12, "{density}");
    }

    #[test]
    fn score_and_recommendations_follow_the_python_rules() {
        let imp = Improvements {
            resolution_increase: 4.0,
            sharpness_improvement: 1.0,
            contrast_improvement: 0.1,
            ..Default::default()
        };
        // resolution 1*0.25 + sharp 1*0.2 + contrast .6*.15 + sat .5*.1 + noise .5*.15 + detail .5*.15
        let expected = (0.25 + 0.2 + 0.09 + 0.05 + 0.075 + 0.075) * 100.0;
        assert!((overall_score(&imp) - expected).abs() < 1e-9);
        let titles: Vec<&str> = recommendations(&imp).iter().map(|r| r.title).collect();
        assert_eq!(titles, ["Resolución mejorada"]);
        let nan = Improvements {
            contrast_improvement: f64::NAN,
            ..imp.clone()
        };
        assert!((overall_score(&nan) - (expected - 9.0)).abs() < 1e-9);
        let flat = improvements(None, None, None);
        assert_eq!(flat.resolution_increase, 1.0);
        assert_eq!(flat.contrast_improvement, 0.0);
    }

    #[test]
    fn report_text_has_the_python_layout() {
        let imp = improvements(None, None, None);
        let report = Report {
            timestamp: "17/12/2026 05:00:00".into(),
            original_file: "C:/a/orig.gif".into(),
            processed_file: "C:/a/ai/orig_AI.gif".into(),
            details: serde_json::Value::Null,
            original: None,
            processed: None,
            overall_score: overall_score(&imp),
            recommendations: recommendations(&imp),
            improvements: imp,
        };
        let text = report_text(&report);
        assert!(
            text.contains("Resolución      | (0, 0)          | (0, 0)         \n"),
            "{text}"
        );
        assert!(text.contains("🎯 Puntuación general: 62.5/100"));
        assert!(text.contains("• Nitidez limitada: La nitidez podría mejorarse usando un modelo de IA más potente.\n  Acción: Prueba"));
    }
}
