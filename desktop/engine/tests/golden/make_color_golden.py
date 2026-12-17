"""Regenerate the colour-parity golden files with the Python version (Pillow + numpy).

Run from the repository root with the project's virtualenv:
    .venv\Scripts\python.exe desktop\engine\tests\golden\make_color_golden.py
"""
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "src"))
from processing.enhance import EnhanceMixin  # noqa: E402

OUT = Path(__file__).resolve().parent / "color"
CASES = {
    "default": (1.5, 1.3, 0.0, 0.0, 0.0),
    "soft": (0.6, 0.7, 0.0, 0.0, 0.0),
    "vibrance": (1.0, 1.0, 0.8, 0.0, 0.0),
    "sharp_half": (1.0, 1.0, 0.0, 0.5, 0.0),
    "sharp_full": (1.0, 1.0, 0.0, 1.0, 0.0),
    "warm": (1.0, 1.0, 0.0, 0.0, 0.7),
    "cool": (1.0, 1.0, 0.0, 0.0, -0.4),
    "everything": (2.2, 2.5, 0.6, 0.9, 0.33),
    "max": (3.0, 3.0, 1.0, 1.0, 1.0),
}


def inputs():
    rng = np.random.default_rng(20261217)
    y, x = np.mgrid[0:61, 0:97]
    base = np.stack([x * 255 / 96, y * 255 / 60, (x + y) * 255 / 156], axis=-1)
    noise = rng.integers(-40, 41, size=base.shape)
    yield "photo", Image.fromarray(np.clip(base + noise, 0, 255).astype(np.uint8))
    yield "tiny", Image.fromarray(rng.integers(0, 256, size=(3, 2, 3)).astype(np.uint8))
    yield "column", Image.fromarray(rng.integers(0, 256, size=(5, 1, 3)).astype(np.uint8))


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    mixin = EnhanceMixin()
    index = []
    for name, image in inputs():
        image.save(OUT / f"{name}.png")
        for case, values in CASES.items():
            result = mixin.apply_color_adjustments(image, *values)
            result.save(OUT / f"{name}__{case}.png")
            index.append({"input": f"{name}.png", "output": f"{name}__{case}.png",
                          "values": values})
    (OUT / "cases.json").write_text(json.dumps(index, indent=1), encoding="utf-8")
    print(f"{len(index)} casos en {OUT}")


if __name__ == "__main__":
    main()
