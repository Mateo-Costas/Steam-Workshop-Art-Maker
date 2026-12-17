"""Regenerate the quality-metric golden values with the Python version (OpenCV + numpy).

Run from the repository root with the project's virtualenv:
    .venv\Scripts\python.exe desktop\engine\tests\golden\make_quality_golden.py

Each input PNG is analysed by quality_report.QualityReportSystem; the metrics
that do not depend on the file (size, frame count) are stored in cases.json.
"""
import json
import sys
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "src"))
from quality_report import QualityReportSystem  # noqa: E402

OUT = Path(__file__).resolve().parent / "quality"
KEYS = ("sharpness", "contrast", "brightness", "saturation", "noise_level", "edge_density",
        "color_diversity", "snr_db", "quality_index")


def inputs():
    rng = np.random.default_rng(20261217)
    y, x = np.mgrid[0:90, 0:160]
    base = np.stack([x * 255 / 159, y * 255 / 89, (x + y) * 255 / 248], axis=-1)
    yield "gradient_noise", np.clip(base + rng.integers(-40, 41, size=base.shape), 0, 255)
    shapes = np.zeros((120, 200, 3))
    shapes[20:100, 30:90] = (230, 40, 40)
    shapes[40:110, 110:180] = (40, 200, 90)
    yy, xx = np.mgrid[0:120, 0:200]
    shapes[(yy - 60) ** 2 + (xx - 100) ** 2 < 30 ** 2] = (250, 250, 60)
    yield "shapes", shapes
    yield "random", rng.integers(0, 256, size=(37, 53, 3))
    yield "smooth", np.clip(base * 0.5 + 60, 0, 255)
    yield "tiny", rng.integers(0, 256, size=(3, 4, 3))


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    system = QualityReportSystem({})
    cases = []
    for name, array in inputs():
        path = OUT / f"{name}.png"
        Image.fromarray(array.astype(np.uint8)).save(path)
        metrics = system._analyze_image_quality(path)
        case = {"input": path.name}
        for key in KEYS:
            case[key] = float(metrics[key])
        case["color_entropy"] = [float(metrics["color_entropy"][c]) for c in ("red", "green", "blue")]
        cases.append(case)
    pairs = [("gradient_noise", "smooth"), ("shapes", "shapes"), ("random", "gradient_noise")]
    ssim = []
    for a, b in pairs:
        ga = cv2.cvtColor(np.array(Image.open(OUT / f"{a}.png").convert("RGB")), cv2.COLOR_RGB2GRAY)
        gb = cv2.cvtColor(np.array(Image.open(OUT / f"{b}.png").convert("RGB")), cv2.COLOR_RGB2GRAY)
        ssim.append({"a": f"{a}.png", "b": f"{b}.png", "ssim": system._compute_ssim(ga, gb)})
    (OUT / "cases.json").write_text(json.dumps({"metrics": cases, "ssim": ssim}, indent=1), encoding="utf-8")
    print(f"{len(cases)} casos y {len(ssim)} pares SSIM en {OUT}")


if __name__ == "__main__":
    main()
