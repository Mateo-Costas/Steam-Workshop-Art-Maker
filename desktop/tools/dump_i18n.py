"""Generate desktop/web/i18n.json from the Python sources (single source of truth).

Three inputs, all read without running the app:
  1. src/i18n.py ``_STRINGS``: key -> (ES, EN, PT).
  2. Every ``t("key", fallback="...")`` call in src/ whose key is not in
     ``_STRINGS``: the Python app shows the fallback in every language, so the
     JSON carries it three times (same behaviour).
  3. ``DESKTOP_ONLY`` below: texts of behaviour the Python app did not have.

Usage:
    python desktop/tools/dump_i18n.py          # write the JSON
    python desktop/tools/dump_i18n.py --check  # exit 1 if the JSON is stale
"""
import ast
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "src"
OUT = ROOT / "desktop" / "web" / "i18n.json"

# The desktop app runs one job at a time; the Python app had no such message.
DESKTOP_ONLY = {
    "job_busy": [
        "Ya hay un proceso en marcha: espera a que termine o cancélalo.",
        "A task is already running: wait for it to finish or cancel it.",
        "Já há um processo em andamento: espere terminar ou cancele-o.",
    ],
}


def load_strings() -> dict:
    sys.path.insert(0, str(SRC))
    import i18n  # noqa: E402  (src/ is not a package)

    return {key: list(value) for key, value in i18n._STRINGS.items()}


def fallback_calls() -> dict:
    """key -> fallback text for every t("key", fallback="...") in src/."""
    found = {}
    for path in sorted(SRC.rglob("*.py")):
        tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        for node in ast.walk(tree):
            if not (isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "t"):
                continue
            if not node.args or not isinstance(node.args[0], ast.Constant) or not isinstance(node.args[0].value, str):
                continue
            for keyword in node.keywords:
                if keyword.arg == "fallback" and isinstance(keyword.value, ast.Constant) \
                        and isinstance(keyword.value.value, str):
                    found.setdefault(node.args[0].value, keyword.value.value)
    return found


def build() -> dict:
    strings = load_strings()
    for key, text in sorted(fallback_calls().items()):
        if key not in strings:
            strings[key] = [text, text, text]
    for key, texts in DESKTOP_ONLY.items():
        assert key not in strings, f"{key} ya existe en src/"
        strings[key] = texts
    return {"langs": ["ES", "EN", "PT"], "strings": dict(sorted(strings.items()))}


def render(data: dict) -> str:
    return json.dumps(data, ensure_ascii=False, indent=1) + "\n"


def main() -> int:
    text = render(build())
    if "--check" in sys.argv:
        current = OUT.read_text(encoding="utf-8") if OUT.exists() else ""
        if current != text:
            print(f"{OUT} desactualizado: ejecuta python desktop/tools/dump_i18n.py")
            return 1
        print("i18n.json al dia")
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"{OUT}: {len(json.loads(text)['strings'])} textos")
    return 0


if __name__ == "__main__":
    sys.exit(main())
