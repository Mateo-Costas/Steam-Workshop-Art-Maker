//! Colour adjustments: contrast, saturation, vibrance, sharpness and
//! temperature (`processing/enhance.py`).
//!
//! The per-pixel maths reproduces what the Python version got from Pillow
//! (ImageEnhance, UnsharpMask, Image.blend) and numpy, integer for integer,
//! so an enhanced GIF looks the same in both versions. The parity test in
//! `tests/color_parity.rs` compares against outputs made with Pillow.

use std::path::{Path, PathBuf};

use image::{ImageEncoder, RgbImage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::encode::encode_frames_to_gif;
use crate::gif::{self, effective_delay};
use crate::workspace::{self, name_of, stem_of};
use crate::{file_size, mb, Engine, Error, Result, Task};

/// Slider values. Contrast and saturation are factors (1 = unchanged, applied
/// only in 0.5..=3); vibrance and sharpness 0..1; temperature -1..1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Adjustments {
    pub contrast: f64,
    pub saturation: f64,
    pub vibrance: f64,
    pub sharpness: f64,
    pub temperature: f64,
}

impl Default for Adjustments {
    fn default() -> Self {
        Adjustments {
            contrast: 1.5,
            saturation: 1.3,
            vibrance: 0.0,
            sharpness: 0.0,
            temperature: 0.0,
        }
    }
}

/// Apply every adjustment to one RGB frame, in the application's fixed order.
pub fn apply(frame: &RgbImage, adj: &Adjustments) -> RgbImage {
    let mut img = frame.clone();
    if (0.5..=3.0).contains(&adj.contrast) {
        img = contrast(&img, adj.contrast as f32);
    }
    if (0.5..=3.0).contains(&adj.saturation) {
        img = saturation(&img, adj.saturation as f32);
    }
    if adj.vibrance > 0.01 {
        img = vibrance(&img, adj.vibrance as f32);
    }
    if adj.sharpness > 0.01 {
        img = unsharp_mask(&img, 1.2, (adj.sharpness * 200.0) as i32, 2);
    }
    if adj.temperature.abs() > 0.01 {
        img = temperature(&img, adj.temperature);
    }
    img
}

/// ITU-R 601-2 luma, exactly as Pillow's RGB -> L conversion.
fn luma(p: &[u8]) -> u8 {
    ((p[0] as u32 * 19595 + p[1] as u32 * 38470 + p[2] as u32 * 7471 + 0x8000) >> 16) as u8
}

/// Pillow's Image.blend(degenerate, image, factor), channel by channel.
fn blend(degenerate: u8, value: u8, factor: f32) -> u8 {
    let temp = degenerate as i32 as f32 + factor * (value as i32 - degenerate as i32) as f32;
    if temp <= 0.0 {
        0
    } else if temp >= 255.0 {
        255
    } else {
        temp as u8
    }
}

/// ImageEnhance.Contrast: blend with a flat grey of the mean luma.
pub fn contrast(img: &RgbImage, factor: f32) -> RgbImage {
    let mut histogram = [0u64; 256];
    for p in img.pixels() {
        histogram[luma(&p.0) as usize] += 1;
    }
    let count: u64 = histogram.iter().sum();
    let total: u64 = histogram
        .iter()
        .enumerate()
        .map(|(i, n)| i as u64 * n)
        .sum();
    let mean = if count == 0 {
        0.0
    } else {
        total as f64 / count as f64
    };
    let grey = (mean + 0.5) as i64 as u8;
    let mut out = img.clone();
    for p in out.pixels_mut() {
        for c in &mut p.0 {
            *c = blend(grey, *c, factor);
        }
    }
    out
}

/// ImageEnhance.Color: blend with the pixel's own grey.
pub fn saturation(img: &RgbImage, factor: f32) -> RgbImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let grey = luma(&p.0);
        for c in &mut p.0 {
            *c = blend(grey, *c, factor);
        }
    }
    out
}

/// Boost under-saturated pixels more than already-vivid ones (amount 0..1),
/// so vivid colours are protected from clipping. float32 maths, like numpy.
pub fn vibrance(img: &RgbImage, amount: f32) -> RgbImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let [r, g, b] = p.0.map(|c| c as f32 / 255.0);
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let sat = (mx - mn) / mx.max(1e-6);
        let boost = 1.0 + amount * (1.0 - sat);
        for (c, v) in p.0.iter_mut().zip([r, g, b]) {
            let shifted = v + (v - mx) * (boost - 1.0);
            *c = (shifted.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    out
}

/// Warm (+) / cool (-) shift: red up and blue down by up to 30 levels.
pub fn temperature(img: &RgbImage, amount: f64) -> RgbImage {
    let delta = (amount * 30.0) as i32;
    let mut out = img.clone();
    for p in out.pixels_mut() {
        p.0[0] = (p.0[0] as i32 + delta).clamp(0, 255) as u8;
        p.0[2] = (p.0[2] as i32 - delta).clamp(0, 255) as u8;
    }
    out
}

/// ImageFilter.UnsharpMask(radius, percent, threshold).
pub fn unsharp_mask(img: &RgbImage, radius: f32, percent: i32, threshold: i32) -> RgbImage {
    let blurred = gaussian_blur(img, radius, 3);
    let mut out = img.clone();
    for (o, b) in out.pixels_mut().zip(blurred.pixels()) {
        for (c, &blur) in o.0.iter_mut().zip(&b.0) {
            let diff = *c as i32 - blur as i32;
            if diff.abs() > threshold {
                *c = (*c as i32 + diff * percent / 100).clamp(0, 255) as u8;
            }
        }
    }
    out
}

/// Box radius equivalent to a gaussian of `radius` over `passes` box passes
/// (Gwosdek et al., as in Pillow's `_gaussian_blur_radius`).
fn gaussian_box_radius(radius: f32, passes: i32) -> f32 {
    let sigma2 = radius * radius / passes as f32;
    let big_l = (12.0 * sigma2 as f64 + 1.0).sqrt() as f32;
    let l = ((big_l as f64 - 1.0) / 2.0).floor() as f32;
    let mut a = (2.0 * l + 1.0) * (l * (l + 1.0) - 3.0 * sigma2);
    a /= 6.0 * (sigma2 - (l + 1.0) * (l + 1.0));
    l + a
}

/// Pillow's ImagingGaussianBlur: `passes` box blurs per axis.
pub fn gaussian_blur(img: &RgbImage, radius: f32, passes: i32) -> RgbImage {
    let box_radius = gaussian_box_radius(radius, passes);
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || box_radius == 0.0 {
        return img.clone();
    }
    let mut rows: Vec<[u8; 3]> = img.pixels().map(|p| p.0).collect();
    for _ in 0..passes {
        horizontal_box_blur(&mut rows, w as usize, h as usize, box_radius);
    }
    let mut columns = transpose(&rows, w as usize, h as usize);
    for _ in 0..passes {
        horizontal_box_blur(&mut columns, h as usize, w as usize, box_radius);
    }
    let rows = transpose(&columns, h as usize, w as usize);
    RgbImage::from_raw(w, h, rows.into_iter().flatten().collect()).expect("same dimensions")
}

fn transpose(pixels: &[[u8; 3]], width: usize, height: usize) -> Vec<[u8; 3]> {
    let mut out = vec![[0u8; 3]; pixels.len()];
    for y in 0..height {
        for x in 0..width {
            out[x * height + y] = pixels[y * width + x];
        }
    }
    out
}

fn horizontal_box_blur(pixels: &mut [[u8; 3]], width: usize, height: usize, float_radius: f32) {
    let radius = float_radius as i64;
    let ww = ((1u32 << 24) as f32 / (float_radius * 2.0 + 1.0)) as u32;
    let fw = ((1u32 << 24).wrapping_sub(((radius * 2 + 1) as u32).wrapping_mul(ww))) / 2;
    let edge_a = (radius + 1).min(width as i64);
    let edge_b = (width as i64 - radius - 1).max(0);
    let mut line_out = vec![[0u8; 3]; width];
    for y in 0..height {
        let line = &mut pixels[y * width..(y + 1) * width];
        box_blur_line(&mut line_out, line, radius, edge_a, edge_b, ww, fw);
        line.copy_from_slice(&line_out);
    }
}

/// One line of Pillow's ImagingLineBoxBlur32, with the same unsigned wrap-around.
#[allow(clippy::needless_range_loop)] // channel loops kept as in Pillow's C
fn box_blur_line(
    out: &mut [[u8; 3]],
    input: &[[u8; 3]],
    radius: i64,
    edge_a: i64,
    edge_b: i64,
    ww: u32,
    fw: u32,
) {
    let lastx = input.len() as i64 - 1;
    let px = |i: i64, c: usize| input[i as usize][c] as u32;
    let mut acc = [0u32; 3];
    for c in 0..3 {
        acc[c] = px(0, c).wrapping_mul((radius + 1) as u32);
        for x in 0..edge_a - 1 {
            acc[c] = acc[c].wrapping_add(px(x, c));
        }
        acc[c] = acc[c].wrapping_add(px(lastx, c).wrapping_mul((radius - edge_a + 1) as u32));
    }
    let mut step = |x: i64, subtract: i64, add: i64, left: i64, right: i64| {
        for c in 0..3 {
            acc[c] = acc[c]
                .wrapping_add(px(add, c))
                .wrapping_sub(px(subtract, c));
            let bulk = acc[c]
                .wrapping_mul(ww)
                .wrapping_add((px(left, c) + px(right, c)).wrapping_mul(fw));
            out[x as usize][c] = (bulk.wrapping_add(1 << 23) >> 24) as u8;
        }
    };
    if edge_a <= edge_b {
        for x in 0..edge_a {
            step(x, 0, x + radius, 0, x + radius + 1);
        }
        for x in edge_a..edge_b {
            step(
                x,
                x - radius - 1,
                x + radius,
                x - radius - 1,
                x + radius + 1,
            );
        }
        for x in edge_b..=lastx {
            step(x, x - radius - 1, lastx, x - radius - 1, lastx);
        }
    } else {
        for x in 0..edge_b {
            step(x, 0, x + radius, 0, x + radius + 1);
        }
        for x in edge_b..edge_a {
            step(x, 0, lastx, 0, lastx);
        }
        for x in edge_a..=lastx {
            step(x, x - radius - 1, lastx, x - radius - 1, lastx);
        }
    }
}

/// Save an RGB frame as a fast-compressed PNG (intermediate frames).
pub fn save_png_fast(img: &RgbImage, path: &Path) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::png::PngEncoder::new_with_quality(
        file,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(())
}

/// Apply the adjustments to an image or an animated GIF.
///
/// GIFs keep the exact delay of every frame. The result is written to the
/// workspace `mejorado` folder; if anything fails the reason is logged and
/// the original path is returned. Only a cancellation is an `Err`.
pub fn enhance_colors(
    engine: &Engine,
    image_path: &Path,
    adj: &Adjustments,
    task: &Task,
) -> Result<PathBuf> {
    let out_dir = workspace::workspace_dir(image_path, "mejorado")?;
    let suffix = image_path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let out_name = format!("{}_enhanced{suffix}", stem_of(image_path));
    workspace::archive_before_overwrite(
        &out_dir,
        std::slice::from_ref(&out_name),
        Some(image_path),
    );
    let output = out_dir.join(&out_name);
    log::info!(
        "Mejorando colores de {}: {{'contrast': {}, 'saturation': {}, 'vibrance': {}, 'sharpness': {}, 'temperature': {}}}",
        name_of(image_path),
        adj.contrast,
        adj.saturation,
        adj.vibrance,
        adj.sharpness,
        adj.temperature
    );
    let result = enhance_file(engine, image_path, &output, adj, task).and_then(|_| {
        if file_size(&output) == 0 {
            Err(Error::msg("no se genero el archivo mejorado"))
        } else {
            Ok(())
        }
    });
    match result {
        Ok(()) => {}
        Err(Error::Cancelled) => {
            let _ = std::fs::remove_file(&output);
            return Err(Error::Cancelled);
        }
        Err(e) => {
            log::error!("Error mejorando colores: {e}");
            let _ = std::fs::remove_file(&output);
            return Ok(image_path.to_path_buf());
        }
    }
    workspace::write_manifest(
        &out_dir,
        "mejorar_colores",
        json!({
            "contrast": adj.contrast,
            "saturation": adj.saturation,
            "vibrance": adj.vibrance,
            "sharpness": adj.sharpness,
            "temperature": adj.temperature,
        }),
        std::slice::from_ref(&output),
        Some(image_path),
    );
    log::info!("Colores mejorados: {:.2} MB", mb(file_size(&output)));
    Ok(output)
}

fn enhance_file(
    engine: &Engine,
    source: &Path,
    output: &Path,
    adj: &Adjustments,
    task: &Task,
) -> Result<()> {
    let is_gif = crate::media::is_gif(source);
    if is_gif
        && gif::read_timing(source)
            .map(|t| t.frames() > 1)
            .unwrap_or(false)
    {
        return enhance_animation(engine, source, output, adj, task);
    }
    let frame = apply(&gif::open_image(source)?.to_rgb8(), adj);
    if is_gif {
        // A one-frame GIF still needs a palette: same encoder as the animations.
        let work = engine.paths().make_temp_dir("wkart_enh_")?;
        let png = work.path().join("f000000.png");
        save_png_fast(&frame, &png)?;
        return encode_frames_to_gif(engine, &[png], output, None, Some(&[100.0]), None, task);
    }
    match output
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => {
            let file = std::io::BufWriter::new(std::fs::File::create(output)?);
            image::codecs::jpeg::JpegEncoder::new_with_quality(file, 95).encode_image(&frame)?;
        }
        _ => frame.save(output)?,
    }
    Ok(())
}

/// Adjust every frame, keep each frame's delay, re-encode with a global palette.
fn enhance_animation(
    engine: &Engine,
    source: &Path,
    output: &Path,
    adj: &Adjustments,
    task: &Task,
) -> Result<()> {
    let work = engine.paths().make_temp_dir("wkart_enh_")?;
    let mut frames = Vec::new();
    let mut durations = Vec::new();
    gif::visit_frames(source, |index, frame| {
        task.check()?;
        durations.push(effective_delay(frame.delay_ms) as f64);
        let path = work.path().join(format!("f{index:06}.png"));
        let rgb = image::DynamicImage::ImageRgba8(frame.image).to_rgb8();
        save_png_fast(&apply(&rgb, adj), &path)?;
        frames.push(path);
        Ok(true)
    })?;
    encode_frames_to_gif(engine, &frames, output, None, Some(&durations), None, task)
}

/// Downscaled, colour-adjusted frames for the live preview, plus the delay
/// between them. GIFs are sampled down to at most `max_frames` frames spread
/// over the real duration.
pub struct PreviewSource {
    pub frames: Vec<RgbImage>,
    pub delay_ms: u32,
}

pub fn load_preview_source(
    path: &Path,
    max_w: u32,
    max_h: u32,
    max_frames: usize,
) -> Result<PreviewSource> {
    // Like Pillow's thumbnail(): shrink to fit, never enlarge.
    let thumb = |img: image::DynamicImage| {
        if img.width() <= max_w && img.height() <= max_h {
            img.to_rgb8()
        } else {
            img.resize(max_w, max_h, image::imageops::FilterType::Lanczos3)
                .to_rgb8()
        }
    };
    if !crate::media::is_gif(path) {
        return Ok(PreviewSource {
            frames: vec![thumb(gif::open_image(path)?)],
            delay_ms: 100,
        });
    }
    let timing = gif::read_timing(path).map_err(Error::msg)?;
    let total = timing.frames().max(1);
    let step = total.div_ceil(max_frames).max(1);
    let sampled = total.div_ceil(step).max(1);
    let delay_ms = ((timing.duration_ms() / sampled as u64) as u32).max(20);
    let mut frames = Vec::new();
    gif::visit_frames(path, |index, frame| {
        if index % step == 0 {
            frames.push(thumb(image::DynamicImage::ImageRgba8(frame.image)));
        }
        Ok(frames.len() < max_frames)
    })?;
    Ok(PreviewSource { frames, delay_ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaussian_radius_matches_pillow_for_unsharp_default() {
        // Pillow: _gaussian_blur_radius(1.2, 3) == 0.46153846...
        assert!((gaussian_box_radius(1.2, 3) - 0.461_538_46).abs() < 1e-6);
    }

    #[test]
    fn neutral_values_leave_the_frame_alone() {
        let img = RgbImage::from_fn(8, 4, |x, y| image::Rgb([x as u8 * 30, y as u8 * 60, 77]));
        let adj = Adjustments {
            contrast: 1.0,
            saturation: 1.0,
            vibrance: 0.0,
            sharpness: 0.0,
            temperature: 0.0,
        };
        assert_eq!(apply(&img, &adj), img);
    }

    #[test]
    fn preview_shrinks_but_never_enlarges() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.png");
        let big = dir.path().join("big.png");
        RgbImage::new(40, 20).save(&small).unwrap();
        RgbImage::new(600, 340).save(&big).unwrap();
        let s = load_preview_source(&small, 300, 170, 20).unwrap();
        assert_eq!(s.frames[0].dimensions(), (40, 20));
        let b = load_preview_source(&big, 300, 170, 20).unwrap();
        assert_eq!(b.frames[0].dimensions(), (300, 170));
    }

    #[test]
    fn temperature_clamps() {
        let img = RgbImage::from_pixel(1, 1, image::Rgb([250, 10, 5]));
        assert_eq!(temperature(&img, 1.0).get_pixel(0, 0).0, [255, 10, 0]);
        assert_eq!(temperature(&img, -0.5).get_pixel(0, 0).0, [235, 10, 20]);
    }
}
