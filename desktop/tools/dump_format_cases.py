"""Write desktop/tests/format_cases.json: Python's own formatting of floats.

The web pages format numbers with I18n.fixed / I18n.format, which must print
what the Python app printed (str.format rounds an exact tie to the even
digit; JavaScript's toFixed does not). tests/format.test.mjs checks the
JavaScript side against these cases.

Usage:
    python desktop/tools/dump_format_cases.py
"""
import json
import random
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "tests" / "format_cases.json"


def values() -> list[float]:
    rng = random.Random(20261217)
    found = [0.0, -0.0, 0.5, 1.5, 2.5, -0.5, -1.5, -2.5, 0.125, 1.125, 1.375, 1.625, 1.875,
             12.25, -12.25, 2.675, 1.005, 0.04, -0.04, 1e-7, -1e-7, 99.95, 99.995, 123456.785,
             4.999, 5.0, 5.005, 1e15 + 0.5, 0.045, 0.055]
    found += [k / 8 for k in range(-40, 81)]
    found += [rng.randrange(0, 50 * 1024 * 1024) / 1048576 for _ in range(300)]
    found += [k * 131072 / 1048576 for k in range(0, 200)]
    found += [rng.uniform(-1000, 1000) for _ in range(300)]
    found += [rng.uniform(-1, 1) for _ in range(200)]
    return found


def main() -> None:
    cases = []
    for value in values():
        for digits in (0, 1, 2, 4):
            cases.append({
                "value": repr(value),
                "digits": digits,
                "plain": format(value, f".{digits}f"),
                "signed": format(value, f"+.{digits}f"),
            })
    OUT.write_text(json.dumps(cases, indent=0) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(cases)} casos -> {OUT}")


if __name__ == "__main__":
    main()
