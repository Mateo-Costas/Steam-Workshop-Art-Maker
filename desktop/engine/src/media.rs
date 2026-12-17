//! What kind of file the user opened and how big it is (`video_utils.py`).
//!
//! The Python version probed videos with OpenCV; here ffmpeg (already
//! required) prints the same facts in its banner, so no extra library is
//! linked.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::tool::{self, Args};
use crate::{gif, Error, Result};

/// Extensions the app treats as video (file picker, drag & drop, converters).
pub const VIDEO_EXTS: &[&str] = &["mp4", "avi", "mov", "mkv", "webm", "m4v", "flv"];
/// Static image formats accepted as input.
pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "bmp", "webp"];

fn ext_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn is_video(path: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(path).as_str())
}

pub fn is_image(path: &Path) -> bool {
    IMAGE_EXTS.contains(&ext_of(path).as_str())
}

pub fn is_gif(path: &Path) -> bool {
    ext_of(path) == "gif"
}

/// Everything the app can open.
pub fn is_media(path: &Path) -> bool {
    is_video(path) || is_image(path) || is_gif(path)
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frames: u64,
}

impl VideoInfo {
    /// Duration in seconds (0 when the container doesn't report it).
    pub fn duration(&self) -> f64 {
        if self.fps > 0.0 {
            self.frames as f64 / self.fps
        } else {
            0.0
        }
    }
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

/// Parse the banner `ffmpeg -i <file>` prints on stderr.
pub fn parse_ffmpeg_banner(text: &str) -> Option<VideoInfo> {
    static STREAM: OnceLock<Regex> = OnceLock::new();
    static SIZE: OnceLock<Regex> = OnceLock::new();
    static FPS: OnceLock<Regex> = OnceLock::new();
    static TBR: OnceLock<Regex> = OnceLock::new();
    static DURATION: OnceLock<Regex> = OnceLock::new();
    static ROTATION: OnceLock<Regex> = OnceLock::new();
    let stream = regex(&STREAM, r"(?m)^\s*Stream #\d+:\d+.*?: Video: (.*)$");
    let line = stream.captures(text)?.get(1)?.as_str();
    let size = regex(&SIZE, r"\s(\d+)x(\d+)(?:[\s,\[]|$)").captures(line)?;
    let mut width: u32 = size[1].parse().ok()?;
    let mut height: u32 = size[2].parse().ok()?;
    let parse_rate = |re: &Regex| -> Option<f64> {
        let caps = re.captures(line)?;
        let value: f64 = caps[1].parse().ok()?;
        Some(if caps.get(2).is_some() {
            value * 1000.0
        } else {
            value
        })
    };
    let fps = parse_rate(regex(&FPS, r"([\d.]+)(k)? fps"))
        .or_else(|| parse_rate(regex(&TBR, r"([\d.]+)(k)? tbr")))
        .unwrap_or(0.0);
    let duration = regex(&DURATION, r"Duration: (\d+):(\d+):(\d+(?:\.\d+)?)")
        .captures(text)
        .and_then(|c| {
            let h: f64 = c[1].parse().ok()?;
            let m: f64 = c[2].parse().ok()?;
            let s: f64 = c[3].parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        })
        .unwrap_or(0.0);
    // ffmpeg applies the rotation of phone videos when it decodes them.
    if let Some(c) = regex(&ROTATION, r"rotation of (-?[\d.]+) degrees").captures(text) {
        let degrees: f64 = c[1].parse().unwrap_or(0.0);
        if (degrees.abs() - 90.0).abs() < 1.0 || (degrees.abs() - 270.0).abs() < 1.0 {
            std::mem::swap(&mut width, &mut height);
        }
    }
    let frames = if fps > 0.0 {
        (duration * fps).round() as u64
    } else {
        0
    };
    Some(VideoInfo {
        width,
        height,
        fps,
        frames,
    })
}

/// Size, frame rate and frame count of a video (read from ffmpeg's banner).
pub fn probe_video(ffmpeg: &Path, path: &Path) -> Result<VideoInfo> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out = tool::run(
        ffmpeg,
        &Args::new().arg("-hide_banner").arg("-i").arg(path),
        Duration::from_secs(60),
        None,
        None,
    );
    let info = parse_ffmpeg_banner(&out.stderr)
        .ok_or_else(|| Error::msg(format!("No se pudo abrir el video: {name}")))?;
    if info.width == 0 || info.height == 0 {
        return Err(Error::msg(format!(
            "Video sin dimensiones legibles: {name}"
        )));
    }
    Ok(info)
}

/// Write the first frame of a video as a PNG (thumbnails, colour preview).
pub fn first_frame(
    ffmpeg: &Path,
    video: &Path,
    out_png: &Path,
    max_width: Option<u32>,
) -> Result<PathBuf> {
    let mut args = Args::new()
        .arg("-hide_banner")
        .arg("-y")
        .arg("-i")
        .arg(video)
        .arg("-frames:v")
        .arg("1");
    if let Some(w) = max_width {
        args = args
            .arg("-vf")
            .arg(format!("scale='min(iw,{w})':-2:flags=lanczos"));
    }
    let out = tool::run(
        ffmpeg,
        &args.arg(out_png),
        Duration::from_secs(60),
        None,
        None,
    );
    if !out.ok() || !out_png.exists() {
        return Err(Error::msg(format!(
            "No se pudo leer el video: {}",
            video
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        )));
    }
    Ok(out_png.to_path_buf())
}

/// Sampling step and frame delay (ms) for an animated preview of at most
/// `max_frames` frames covering the whole video (video_utils.sample_frames:
/// every `step`-th frame, shown for as long as `step` frames last).
pub fn sample_plan(info: &VideoInfo, max_frames: u32) -> (u64, u64) {
    let step = if info.frames > 0 {
        info.frames.div_ceil(u64::from(max_frames.max(1))).max(1)
    } else {
        1
    };
    let fps = if info.fps > 0.0 { info.fps } else { 25.0 };
    // Python's round() sends exact halves to the even integer.
    let delay_ms = ((1000.0 * step as f64 / fps).round_ties_even() as u64).max(20);
    (step, delay_ms)
}

/// Write an animated preview of `video` to `out_webp`: the frames of
/// [`sample_plan`], shrunk to fit `max_side` x `max_side` (never enlarged),
/// as a looping WebP the web view plays like a GIF.
pub fn sample_animation(
    ffmpeg: &Path,
    video: &Path,
    out_webp: &Path,
    max_frames: u32,
    max_side: u32,
) -> Result<PathBuf> {
    let info = probe_video(ffmpeg, video)?;
    let (step, delay_ms) = sample_plan(&info, max_frames);
    let filter = format!(
        "select='not(mod(n\\,{step}))',\
         scale='min(iw,{max_side})':'min(ih,{max_side})':force_original_aspect_ratio=decrease:flags=lanczos,\
         settb=1/1000,setpts=N*{delay_ms}"
    );
    let args = Args::new()
        .arg("-hide_banner")
        .arg("-y")
        .arg("-i")
        .arg(video)
        .arg("-vf")
        .arg(filter)
        .arg("-fps_mode")
        .arg("passthrough")
        // Millisecond clock, or the delays are rounded to the source's rate.
        .arg("-enc_time_base")
        .arg("1:1000")
        .arg("-frames:v")
        .arg(max_frames.to_string())
        .arg("-an")
        .arg("-c:v")
        .arg("libwebp_anim")
        .arg("-lossless")
        .arg("0")
        .arg("-quality")
        .arg("80")
        .arg("-loop")
        .arg("0")
        .arg(out_webp);
    let out = tool::run(ffmpeg, &args, Duration::from_secs(600), None, None);
    if !out.ok() || !out_webp.exists() {
        return Err(Error::msg(format!(
            "No se pudo leer el video: {}",
            video
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        )));
    }
    Ok(out_webp.to_path_buf())
}

/// Facts shown in the file panel.
#[derive(Debug, Clone, Serialize, Default)]
pub struct MediaInfo {
    pub kind: &'static str,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub duration_s: f64,
    pub fps: f64,
}

pub fn media_info(ffmpeg: Option<&Path>, path: &Path) -> Result<MediaInfo> {
    let size_bytes = crate::file_size(path);
    if is_gif(path) {
        let timing = gif::read_timing(path).map_err(Error::msg)?;
        let duration_s = timing.duration_ms() as f64 / 1000.0;
        return Ok(MediaInfo {
            kind: "gif",
            size_bytes,
            width: timing.width,
            height: timing.height,
            frames: timing.frames() as u64,
            duration_s,
            fps: gif::playback_fps_from_delays(&timing.effective_delays()),
        });
    }
    if is_video(path) {
        let ffmpeg = ffmpeg.ok_or_else(|| Error::msg("FFmpeg no esta disponible"))?;
        let info = probe_video(ffmpeg, path)?;
        return Ok(MediaInfo {
            kind: "video",
            size_bytes,
            width: info.width,
            height: info.height,
            frames: info.frames,
            duration_s: info.duration(),
            fps: info.fps,
        });
    }
    let (width, height) = image::image_dimensions(path)?;
    Ok(MediaInfo {
        kind: "image",
        size_bytes,
        width,
        height,
        frames: 1,
        duration_s: 0.0,
        fps: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BANNER: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'clip.mp4':\n  Duration: 00:00:03.00, start: 0.000000, bitrate: 50 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 640x360 [SAR 1:1 DAR 16:9], 46 kb/s, 24 fps, 24 tbr, 12288 tbn (default)\n";

    #[test]
    fn parses_size_rate_and_frames() {
        let info = parse_ffmpeg_banner(BANNER).unwrap();
        assert_eq!((info.width, info.height), (640, 360));
        assert_eq!(info.fps, 24.0);
        assert_eq!(info.frames, 72);
        assert!((info.duration() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn rotated_phone_video_swaps_dimensions() {
        let text =
            format!("{BANNER}    Side data:\n      displaymatrix: rotation of -90.00 degrees\n");
        let info = parse_ffmpeg_banner(&text).unwrap();
        assert_eq!((info.width, info.height), (360, 640));
    }

    fn video(frames: u64, fps: f64) -> VideoInfo {
        VideoInfo {
            width: 640,
            height: 360,
            fps,
            frames,
        }
    }

    #[test]
    fn sample_plan_matches_python_sample_frames() {
        // step = ceil(frames / max), delay = max(20, int(round(1000 * step / fps)))
        assert_eq!(sample_plan(&video(120, 30.0), 60), (2, 67));
        assert_eq!(sample_plan(&video(60, 30.0), 60), (1, 33));
        assert_eq!(sample_plan(&video(3000, 60.0), 60), (50, 833));
        // Unknown length or rate: every frame, 25 fps.
        assert_eq!(sample_plan(&video(0, 0.0), 60), (1, 40));
        // Never faster than 20 ms a frame.
        assert_eq!(sample_plan(&video(30, 120.0), 60), (1, 20));
        // 62.5 rounds to the even 62, as Python's round() does.
        assert_eq!(sample_plan(&video(10, 16.0), 60), (1, 62));
        assert_eq!(sample_plan(&video(122, 16.0), 60), (3, 188));
    }

    /// Runs when ffmpeg can be found (WKART_HOME, the app folder or PATH).
    #[test]
    fn sample_animation_writes_a_looping_webp() {
        let Some(ffmpeg) = crate::paths::get().find_tool("ffmpeg") else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let made = tool::run(
            &ffmpeg,
            &Args::new()
                .arg("-y")
                .arg("-f")
                .arg("lavfi")
                .arg("-i")
                .arg("testsrc2=size=1280x720:rate=30:duration=4")
                .arg("-pix_fmt")
                .arg("yuv420p")
                .arg(&clip),
            Duration::from_secs(60),
            None,
            None,
        );
        assert!(made.ok(), "{}", made.stderr);
        let webp = sample_animation(&ffmpeg, &clip, &dir.path().join("a.webp"), 60, 1000).unwrap();
        let bytes = std::fs::read(webp).unwrap();
        // RIFF chunks: the loop count in ANIM, one ANMF per frame with its delay.
        let (mut frames, mut delays, mut size, mut loops) = (0, Vec::new(), (0, 0), None);
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &bytes[at + 8..at + 8 + len];
            let u24 = |b: &[u8]| u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16;
            match &bytes[at..at + 4] {
                b"VP8X" => size = (u24(&body[4..7]) + 1, u24(&body[7..10]) + 1),
                b"ANIM" => loops = Some(u16::from_le_bytes([body[4], body[5]])),
                b"ANMF" => {
                    frames += 1;
                    delays.push(u24(&body[12..15]));
                }
                _ => {}
            }
            at += 8 + len + (len & 1);
        }
        assert_eq!(loops, Some(0), "loops forever");
        assert_eq!(frames, 60, "120 frames sampled every 2nd");
        assert!(delays.iter().all(|&d| d == 67), "{delays:?}");
        assert!(
            size.0 == 1000 && (562..=563).contains(&size.1),
            "shrunk to fit 1000x1000: {size:?}"
        );
    }

    #[test]
    fn extensions() {
        assert!(is_video(Path::new("a.MP4")));
        assert!(is_image(Path::new("a.webp")));
        assert!(is_gif(Path::new("a.GIF")));
        assert!(!is_media(Path::new("a.txt")));
    }
}
