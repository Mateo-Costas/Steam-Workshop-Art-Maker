//! The colour adjustments must give the same pixels as the Python version.
//!
//! Golden files come from `golden/make_color_golden.py` (Pillow + numpy).

use std::path::PathBuf;

use wkart_engine::color::{apply, Adjustments};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/color")
}

#[test]
fn every_case_matches_pillow_exactly() {
    let dir = golden_dir();
    let cases: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let input = image::open(dir.join(case["input"].as_str().unwrap()))
            .unwrap()
            .to_rgb8();
        let expected = image::open(dir.join(case["output"].as_str().unwrap()))
            .unwrap()
            .to_rgb8();
        let v: Vec<f64> = case["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect();
        let adj = Adjustments {
            contrast: v[0],
            saturation: v[1],
            vibrance: v[2],
            sharpness: v[3],
            temperature: v[4],
        };
        let got = apply(&input, &adj);
        let worst = got
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap_or(0);
        let differing = got
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .filter(|(a, b)| a != b)
            .count();
        if worst > 0 {
            failures.push(format!(
                "{}: {differing} canales distintos, diferencia maxima {worst}",
                case["output"]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
