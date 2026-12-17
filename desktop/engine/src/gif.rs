//! GIF helpers that also work on Steam-patched files (`gif_utils.py`).
//!
//! Finished fragments get their last byte changed from the GIF trailer (0x3B)
//! to 0x21 so Steam renders them at full width. Decoders stop at that byte, so
//! code that reads a fragment back goes through [`read_gif_bytes`], which
//! restores the trailer in memory.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const GIF_TRAILER: u8 = 0x3B;
pub const STEAM_TRAILER: u8 = 0x21;
/// Browsers (and Steam) play delays below 20 ms at 100 ms, so 50 fps is the
/// fastest rate a GIF can really have. ffmpeg's GIF demuxer applies the same rule.
pub const MIN_DELAY_MS: u32 = 20;
pub const MAX_GIF_FPS: f64 = 1000.0 / MIN_DELAY_MS as f64;
pub const DEFAULT_DELAY_MS: u32 = 100;

/// Canvas size and per-frame delays (ms) of a GIF.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GifTiming {
    pub width: u32,
    pub height: u32,
    pub delays: Vec<u32>,
}

impl GifTiming {
    pub fn frames(&self) -> usize {
        self.delays.len()
    }

    /// Delays as players show them (sub-20 ms delays play at 100 ms).
    pub fn effective_delays(&self) -> Vec<u32> {
        self.delays.iter().map(|&d| effective_delay(d)).collect()
    }

    pub fn duration_ms(&self) -> u64 {
        self.delays.iter().map(|&d| effective_delay(d) as u64).sum()
    }
}

pub fn effective_delay(delay: u32) -> u32 {
    if delay >= MIN_DELAY_MS {
        delay
    } else {
        DEFAULT_DELAY_MS
    }
}

/// File bytes with a Steam-patched trailer restored to 0x3B.
pub fn read_gif_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut data = std::fs::read(path)?;
    if data.starts_with(b"GIF") && data.last() == Some(&STEAM_TRAILER) {
        let last = data.len() - 1;
        data[last] = GIF_TRAILER;
    }
    Ok(data)
}

/// Parse the block structure of a GIF without decoding any pixel data.
/// Tolerates the Steam-patched trailer.
pub fn parse_timing(data: &[u8]) -> Result<GifTiming, String> {
    if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return Err("No es un GIF".into());
    }
    let width = u16::from_le_bytes([data[6], data[7]]) as u32;
    let height = u16::from_le_bytes([data[8], data[9]]) as u32;
    let flags = data[10];
    let mut pos = 13usize;
    if flags & 0x80 != 0 {
        pos += 3 * (2usize << (flags & 0x07));
    }
    let mut timing = GifTiming {
        width,
        height,
        delays: Vec::new(),
    };
    let mut pending_delay = 0u32;
    let size = data.len();
    while pos < size {
        let block = data[pos];
        if block == GIF_TRAILER {
            break;
        }
        if block == STEAM_TRAILER {
            // Extension (or the patched trailer at EOF).
            if pos + 1 >= size {
                break;
            }
            let label = data[pos + 1];
            pos += 2;
            let mut first = true;
            while pos < size {
                let length = data[pos] as usize;
                pos += 1;
                if length == 0 {
                    break;
                }
                if first && label == 0xF9 && length >= 4 && pos + 3 <= size {
                    pending_delay = u16::from_le_bytes([data[pos + 1], data[pos + 2]]) as u32 * 10;
                }
                first = false;
                pos += length;
            }
        } else if block == 0x2C {
            // Image descriptor.
            if pos + 9 >= size {
                break;
            }
            let local_flags = data[pos + 9];
            pos += 10;
            if local_flags & 0x80 != 0 {
                pos += 3 * (2usize << (local_flags & 0x07));
            }
            pos += 1; // LZW minimum code size
            while pos < size {
                let length = data[pos] as usize;
                pos += 1;
                if length == 0 {
                    break;
                }
                pos += length;
            }
            timing.delays.push(pending_delay);
            pending_delay = 0;
        } else {
            break; // unknown block: stop, keep what was parsed
        }
    }
    Ok(timing)
}

/// Size and per-frame delays of a GIF file, parsed without decoding.
pub fn read_timing(path: &Path) -> Result<GifTiming, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_timing(&data).map_err(|e| format!("{e}: {}", path.display()))
}

/// Python's `round()` (banker's rounding) to `digits` decimals.
pub fn py_round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    let scaled = value * factor;
    let rounded = scaled.round();
    let result = if (scaled - scaled.trunc()).abs() == 0.5 {
        // Exactly half-way: round to even, like Python.
        2.0 * (scaled / 2.0).round()
    } else {
        rounded
    };
    result / factor
}

/// Frame rate to resample a GIF at without changing its speed or motion.
///
/// GIF delays are whole centiseconds, so a 24 fps clip is stored as a mix of
/// 40 and 50 ms: for near-uniform delays the true rate is frames/duration.
/// When delays vary a lot the shortest delay is the real frame period.
/// Capped at the 50 fps GIF maximum.
pub fn playback_fps(path: &Path) -> f64 {
    let delays = read_timing(path)
        .map(|t| t.effective_delays())
        .unwrap_or_default();
    playback_fps_from_delays(&delays)
}

pub fn playback_fps_from_delays(delays: &[u32]) -> f64 {
    if delays.is_empty() {
        return 1000.0 / DEFAULT_DELAY_MS as f64;
    }
    let shortest = *delays.iter().min().unwrap() as f64;
    let longest = *delays.iter().max().unwrap() as f64;
    let fps = if longest <= shortest * 1.5 {
        delays.len() as f64 * 1000.0 / delays.iter().map(|&d| d as f64).sum::<f64>()
    } else {
        1000.0 / shortest
    };
    py_round(fps.min(MAX_GIF_FPS), 3)
}

/// Render an fps value for command lines ("25", "33.333").
pub fn format_fps(fps: f64) -> String {
    let text = format!("{fps:.3}");
    let text = text.trim_end_matches('0');
    text.trim_end_matches('.').to_string()
}

/// Replace the final 0x3B trailer with 0x21 so Steam shows the GIF full size.
/// Only final fragments are patched. Returns true when the byte was changed.
pub fn patch_trailer(path: &Path) -> bool {
    let result = (|| -> std::io::Result<bool> {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        if last[0] != GIF_TRAILER {
            return Ok(false);
        }
        file.seek(SeekFrom::End(-1))?;
        file.write_all(&[STEAM_TRAILER])?;
        Ok(true)
    })();
    match result {
        Ok(changed) => changed,
        Err(e) => {
            log::warn!("No se pudo parchear {}: {e}", path.display());
            false
        }
    }
}

/// One decoded, fully composited frame.
pub struct Frame {
    pub image: image::RgbaImage,
    pub delay_ms: u32,
}

/// Decode the frames of a GIF (patched or not) one at a time, composited like
/// a player shows them. `visit` returns `false` to stop early. Frames are
/// streamed so long animations never sit in memory all at once.
pub fn visit_frames(
    path: &Path,
    mut visit: impl FnMut(usize, Frame) -> crate::Result<bool>,
) -> crate::Result<()> {
    use image::AnimationDecoder;
    let data = read_gif_bytes(path)?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(data))?;
    for (index, frame) in decoder.into_frames().enumerate() {
        let frame = frame?;
        let (num, den) = frame.delay().numer_denom_ms();
        let delay_ms = num.checked_div(den).unwrap_or(0);
        if !visit(
            index,
            Frame {
                image: frame.into_buffer(),
                delay_ms,
            },
        )? {
            break;
        }
    }
    Ok(())
}

/// Open any image as RGBA; GIFs go through the patched-trailer path (first frame).
pub fn open_image(path: &Path) -> crate::Result<image::DynamicImage> {
    if path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
    {
        let data = read_gif_bytes(path)?;
        return Ok(image::load_from_memory_with_format(
            &data,
            image::ImageFormat::Gif,
        )?);
    }
    Ok(image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_formatting_matches_python() {
        assert_eq!(format_fps(25.0), "25");
        assert_eq!(format_fps(100.0 / 3.0), "33.333");
        assert_eq!(format_fps(12.5), "12.5");
        assert_eq!(format_fps(50.0), "50");
    }

    #[test]
    fn playback_fps_rules() {
        // 24 fps stored as 40/50 ms mix: frames / duration.
        let delays: Vec<u32> = (0..24).map(|i| if i % 6 == 0 { 50 } else { 40 }).collect();
        assert_eq!(delays.iter().sum::<u32>(), 1000);
        assert_eq!(playback_fps_from_delays(&delays), 24.0);
        // Varied delays: shortest wins.
        assert_eq!(playback_fps_from_delays(&[40, 40, 200, 40]), 25.0);
        // Sub-20 ms delays play at 100 ms (handled by effective_delays) and the cap is 50.
        assert_eq!(playback_fps_from_delays(&[20, 20, 20]), 50.0);
        assert_eq!(playback_fps_from_delays(&[]), 10.0);
    }

    /// A real 25-frame GIF (40 ms per frame), encoded like any other GIF.
    fn sample_gif() -> Vec<u8> {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame, Rgba, RgbaImage};
        let mut data = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut data);
            for i in 0..25u8 {
                let picture = RgbaImage::from_fn(16, 8, |x, y| {
                    Rgba([i * 10, (x * 16) as u8, (y * 32) as u8, 255])
                });
                let delay = Delay::from_numer_denom_ms(40, 1);
                encoder
                    .encode_frame(Frame::from_parts(picture, 0, 0, delay))
                    .unwrap();
            }
        }
        data
    }

    #[test]
    fn truncated_gifs_do_not_crash_the_parser() {
        let data = sample_gif();
        let full = parse_timing(&data).unwrap();
        assert_eq!(full.delays.len(), 25);
        assert_eq!(playback_fps_from_delays(&full.effective_delays()), 25.0);
        // Every cut the Python test makes, and every other one too.
        for cut in 13..data.len() {
            let timing = parse_timing(&data[..cut]).unwrap();
            assert!(timing.delays.len() <= full.delays.len(), "cut {cut}");
            assert!(playback_fps_from_delays(&timing.effective_delays()) > 0.0);
        }
        assert!(parse_timing(b"GIF89a\x01").is_err());
        assert!(parse_timing(b"\x89PNG\r\n\x1a\n and some more bytes").is_err());
    }

    /// A valid 1x1 greyscale TIFF (uncompressed, one strip).
    fn tiny_tiff() -> Vec<u8> {
        let entries: [(u16, u16, u32); 8] = [
            (256, 3, 1),   // ImageWidth
            (257, 3, 1),   // ImageLength
            (258, 3, 8),   // BitsPerSample
            (259, 3, 1),   // Compression: none
            (262, 3, 1),   // Photometric: black is zero
            (273, 4, 110), // StripOffsets: right after the IFD
            (278, 3, 1),   // RowsPerStrip
            (279, 4, 1),   // StripByteCounts
        ];
        let mut tiff = b"II*\0".to_vec();
        tiff.extend(8u32.to_le_bytes());
        tiff.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend(0u32.to_le_bytes());
        assert_eq!(tiff.len(), 110);
        tiff.push(0x80);
        tiff
    }

    #[test]
    fn disguised_image_formats_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let disguised = dir.path().join("art.png");
        std::fs::write(&disguised, tiny_tiff()).unwrap();
        assert_eq!(
            image::guess_format(&tiny_tiff()).unwrap(),
            image::ImageFormat::Tiff
        );
        assert!(
            open_image(&disguised).is_err(),
            "a TIFF named .png is refused"
        );

        let real = dir.path().join("real.png");
        image::RgbImage::new(8, 8).save(&real).unwrap();
        let opened = open_image(&real).unwrap();
        assert_eq!((opened.width(), opened.height()), (8, 8));

        let webp = dir.path().join("art.webp");
        image::RgbaImage::new(8, 8).save(&webp).unwrap();
        assert_eq!(open_image(&webp).unwrap().width(), 8);
    }

    #[test]
    fn python_rounding() {
        assert_eq!(py_round(2.5, 0), 2.0);
        assert_eq!(py_round(3.5, 0), 4.0);
        assert_eq!(py_round(33.33333, 3), 33.333);
    }
}
