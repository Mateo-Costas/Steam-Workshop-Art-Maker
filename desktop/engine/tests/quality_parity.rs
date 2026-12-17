//! The quality metrics must match the Python version (OpenCV + numpy).
//!
//! Golden values come from `golden/make_quality_golden.py`. Everything is
//! exact except the colour entropy: numpy computes it in float32 (the
//! histograms of `cv2.calcHist` are float32), the engine in f64, so it is
//! compared to 1e-6. The entropy is not shown in the window nor exported.

use std::path::PathBuf;

use wkart_engine::quality::{analyze_frame, ssim, to_gray};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/quality")
}

fn close(got: f64, want: f64) -> bool {
    (got - want).abs() <= 1e-9 * want.abs().max(1.0)
}

#[test]
fn metrics_match_opencv() {
    let dir = golden_dir();
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    let mut failures = Vec::new();
    for case in golden["metrics"].as_array().unwrap() {
        let name = case["input"].as_str().unwrap();
        let frame = image::open(dir.join(name)).unwrap().to_rgb8();
        let (m, _) = analyze_frame(&frame, 0.0, 1, 0.0);
        let values = [
            ("sharpness", m.sharpness),
            ("contrast", m.contrast),
            ("brightness", m.brightness),
            ("saturation", m.saturation),
            ("noise_level", m.noise_level),
            ("edge_density", m.edge_density),
            ("color_diversity", m.color_diversity),
            ("snr_db", m.snr_db),
            ("quality_index", m.quality_index),
        ];
        for (key, got) in values {
            let want = case[key].as_f64().unwrap();
            if !close(got, want) {
                failures.push(format!("{name} {key}: rust {got} python {want}"));
            }
        }
        for (c, got) in m.color_entropy.iter().enumerate() {
            let want = case["color_entropy"][c].as_f64().unwrap();
            if (got - want).abs() > 1e-6 * want.abs().max(1.0) {
                failures.push(format!("{name} entropy[{c}]: rust {got} python {want}"));
            }
        }
    }
    for pair in golden["ssim"].as_array().unwrap() {
        let a = to_gray(
            &image::open(dir.join(pair["a"].as_str().unwrap()))
                .unwrap()
                .to_rgb8(),
        );
        let b = to_gray(
            &image::open(dir.join(pair["b"].as_str().unwrap()))
                .unwrap()
                .to_rgb8(),
        );
        let (got, want) = (ssim(&a, &b), pair["ssim"].as_f64().unwrap());
        if !close(got, want) {
            failures.push(format!(
                "ssim {} {}: rust {got} python {want}",
                pair["a"], pair["b"]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
