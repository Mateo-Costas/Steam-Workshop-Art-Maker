//! Steam showcase layouts (`SHOWCASE_PRESETS` in `splitting.py`).
//!
//! Each preset cuts one canvas into columns: `(name, width, left)`. The
//! Workshop 5-part and Artwork main+side layouts take their sizes from
//! config.json, exactly like the Python version.

use serde::Serialize;

use crate::{Config, Error, Result};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Part {
    pub name: String,
    pub width: u32,
    pub left: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Preset {
    pub key: &'static str,
    pub parts: Vec<Part>,
    pub total_w: u32,
    /// Canvas height; `None` keeps the source aspect ratio.
    pub fixed_h: Option<u32>,
    /// Upload mode for the console snippet: "workshop", "artwork" or "screenshot".
    pub upload_hint: &'static str,
    /// The wide panorama fakes the image size so Steam accepts it.
    pub spoof_dims: bool,
    pub desc: &'static str,
}

/// Preset keys in the order the Python table declares them.
pub const PRESET_KEYS: &[&str] = &[
    "workshop_5part",
    "featured_630",
    "artwork_single_630",
    "screenshot_638",
    "artwork_2part",
    "artwork_4grid",
    "screenshot_4grid",
    "workshop_5slot_150",
    "workshop_5slot_119",
    "panorama_5_630",
];

fn columns(prefix: &str, count: u32, width: u32) -> Vec<Part> {
    (0..count)
        .map(|i| Part {
            name: format!("{prefix}{}", i + 1),
            width,
            left: width * i,
        })
        .collect()
}

fn single(name: &str, width: u32) -> Vec<Part> {
    vec![Part {
        name: name.to_string(),
        width,
        left: 0,
    }]
}

/// The built-in layout of `key`, before config overrides.
pub fn builtin(key: &str) -> Option<Preset> {
    let p = |key, parts, total_w, fixed_h, upload_hint, spoof_dims, desc| Preset {
        key,
        parts,
        total_w,
        fixed_h,
        upload_hint,
        spoof_dims,
        desc,
    };
    Some(match key {
        "workshop_5part" => p(
            "workshop_5part",
            columns("part_", 5, 127),
            638,
            Some(354),
            "workshop",
            false,
            "Workshop Showcase 5 partes (638x354)",
        ),
        "featured_630" => p(
            "featured_630",
            single("featured", 630),
            630,
            None,
            "artwork",
            false,
            "Featured Artwork 630xH (1 slot grande)",
        ),
        "artwork_single_630" => p(
            "artwork_single_630",
            single("single", 630),
            630,
            Some(354),
            "artwork",
            false,
            "Artwork single 630x354 (16:9)",
        ),
        "screenshot_638" => p(
            "screenshot_638",
            single("screenshot", 638),
            638,
            Some(354),
            "screenshot",
            false,
            "Screenshot Showcase 638x354 (1 slot)",
        ),
        "artwork_2part" => p(
            "artwork_2part",
            vec![
                Part {
                    name: "artwork_main".into(),
                    width: 506,
                    left: 0,
                },
                Part {
                    name: "artwork_side".into(),
                    width: 100,
                    left: 506,
                },
            ],
            606,
            None,
            "artwork",
            false,
            "Artwork 506+100 (main+side, alto libre)",
        ),
        "artwork_4grid" => p(
            "artwork_4grid",
            columns("artwork_g", 4, 245),
            980,
            Some(245),
            "artwork",
            false,
            "Artwork 4-grid 4x245 cuadrados",
        ),
        "screenshot_4grid" => p(
            "screenshot_4grid",
            columns("ss_g", 4, 638),
            2552,
            Some(354),
            "screenshot",
            false,
            "Screenshot 4-grid 4x638x354",
        ),
        "workshop_5slot_150" => p(
            "workshop_5slot_150",
            columns("ws_s", 5, 150),
            750,
            Some(150),
            "workshop",
            false,
            "Workshop Showcase 5x150x150",
        ),
        "workshop_5slot_119" => p(
            "workshop_5slot_119",
            columns("ws_s", 5, 119),
            595,
            Some(119),
            "workshop",
            false,
            "Workshop Showcase 5x119x119 (tamano nativo)",
        ),
        "panorama_5_630" => p(
            "panorama_5_630",
            columns("pano_", 5, 630),
            3150,
            Some(360),
            "artwork",
            true,
            "Panorama artwork 5x630x360 (banner horizontal)",
        ),
        _ => return None,
    })
}

/// The layout of a preset with the user's config overrides applied.
pub fn preset_config(key: &str, config: &Config) -> Result<Preset> {
    let mut preset =
        builtin(key).ok_or_else(|| Error::msg(format!("Preset desconocido: {key}")))?;
    if key == "workshop_5part" {
        let width = config.get_i64("steam_profile.width", 638).max(1) as u32;
        let height = config.get_i64("steam_profile.height", 354).max(1) as u32;
        let count = config.get_i64("steam_profile.parts", 5).max(1) as u32;
        let section = width / count;
        preset.total_w = width;
        preset.fixed_h = Some(height);
        preset.parts = columns("part_", count, section);
    } else if key == "artwork_2part" {
        let main = config.get_i64("artwork_showcase.main_width", 506).max(1) as u32;
        let side = config.get_i64("artwork_showcase.side_width", 100).max(1) as u32;
        let height = config.get_i64("artwork_showcase.height", 0).max(0) as u32;
        preset.total_w = main + side;
        preset.fixed_h = if height > 0 { Some(height) } else { None };
        preset.parts = vec![
            Part {
                name: "artwork_main".into(),
                width: main,
                left: 0,
            },
            Part {
                name: "artwork_side".into(),
                width: side,
                left: main,
            },
        ];
    }
    Ok(preset)
}

/// Python's `round()` for a float to an integer (ties to even).
fn round_half_even(value: f64) -> i64 {
    crate::gif::py_round(value, 0) as i64
}

/// (canvas height, ffmpeg filters) that bring a `width`x`height` source to the preset canvas.
pub fn canvas_filter(preset: &Preset, width: u32, height: u32) -> (u32, String) {
    let total_w = preset.total_w;
    if let Some(canvas_h) = preset.fixed_h {
        return (
            canvas_h,
            format!("scale={total_w}:{canvas_h}:force_original_aspect_ratio=increase:flags=lanczos,crop={total_w}:{canvas_h}"),
        );
    }
    let ratio_h = height as f64 * total_w as f64 / width.max(1) as f64 / 2.0;
    let canvas_h = (2 * round_half_even(ratio_h)).max(2) as u32;
    (
        canvas_h,
        format!("scale={total_w}:{canvas_h}:flags=lanczos"),
    )
}

/// Upload page that the "Open Steam" button opens.
pub const STEAM_UPLOAD_URL: &str = "https://steamcommunity.com/sharedfiles/edititem/767/3/";

const JS_SPOOF_DIMS: &str =
    "$J('#image_width').val(1000).attr('id', '');\n$J('#image_height').val(1).attr('id', '');\n";

/// Browser-console snippet for a preset's upload mode.
pub fn steam_js_snippet(upload_hint: &str, spoof_dims: bool) -> String {
    let snippet = match upload_hint {
        "workshop" => "$J('[name=consumer_app_id]').val(480);\n$J('[name=file_type]').val(0);\n$J('[name=visibility]').val(0);",
        "screenshot" => "$J('[name=consumer_app_id]').val(767);\n$J('[name=file_type]').val(5);\n$J('[name=visibility]').val(0);",
        _ => "$J('[name=consumer_app_id]').val(767);\n$J('[name=file_type]').val(3);\n$J('[name=visibility]').val(0);",
    };
    if spoof_dims {
        format!("{JS_SPOOF_DIMS}{snippet}")
    } else {
        snippet.to_string()
    }
}

/// Preset that best fits an image of `w`x`h` (shown in the file info panel).
pub fn format_suggestion(w: u32, h: u32) -> Option<&'static str> {
    if w == 0 || h == 0 {
        return None;
    }
    let ratio = w as f64 / h as f64;
    Some(if ratio >= 6.0 {
        "panorama_5_630"
    } else if ratio >= 3.5 {
        "artwork_4grid"
    } else if ratio >= 1.5 {
        "workshop_5part"
    } else if ratio >= 0.8 {
        "artwork_2part"
    } else {
        "featured_630"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(&dir.path().join("config.json"));
        (dir, config)
    }

    #[test]
    fn every_key_has_a_layout_that_fits_its_canvas() {
        let (_dir, config) = config();
        for key in PRESET_KEYS {
            let preset = preset_config(key, &config).unwrap();
            let right = preset.parts.iter().map(|p| p.left + p.width).max().unwrap();
            assert!(right <= preset.total_w, "{key}");
        }
        assert!(preset_config("nope", &config).is_err());
    }

    #[test]
    fn config_overrides_workshop_and_artwork() {
        let (_dir, config) = config();
        config.set("steam_profile.parts", serde_json::json!(4));
        let preset = preset_config("workshop_5part", &config).unwrap();
        assert_eq!(preset.parts.len(), 4);
        assert_eq!(
            preset.parts[1],
            Part {
                name: "part_2".into(),
                width: 159,
                left: 159
            }
        );
        config.set("artwork_showcase.height", serde_json::json!(300));
        assert_eq!(
            preset_config("artwork_2part", &config).unwrap().fixed_h,
            Some(300)
        );
    }

    #[test]
    fn free_height_canvas_keeps_aspect_and_is_even() {
        let preset = builtin("artwork_2part").unwrap();
        let (h, filter) = canvas_filter(&preset, 320, 180);
        assert_eq!(h, 340); // 180 * 606 / 320 = 340.875 -> 2*round(170.4375)
        assert_eq!(filter, "scale=606:340:flags=lanczos");
        let fixed = builtin("workshop_5part").unwrap();
        assert_eq!(canvas_filter(&fixed, 10, 10).0, 354);
    }

    #[test]
    fn snippets_and_suggestions() {
        assert!(steam_js_snippet("workshop", false)
            .starts_with("$J('[name=consumer_app_id]').val(480);"));
        assert!(steam_js_snippet("artwork", true).starts_with("$J('#image_width')"));
        assert!(steam_js_snippet("unknown", false).contains("val(767)"));
        assert_eq!(format_suggestion(3150, 360), Some("panorama_5_630"));
        assert_eq!(format_suggestion(638, 354), Some("workshop_5part"));
        assert_eq!(format_suggestion(100, 200), Some("featured_630"));
    }
}
