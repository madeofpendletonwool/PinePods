#!/usr/bin/env python3
"""Seeds desktop translations from the web app's.

A desktop string whose English text is exactly a web string's English text takes
that string's translation in every language. Strings already translated in a
desktop file are kept; run again after adding strings to translations/en.json.

    python3 desktop/scripts/seed_translations.py
"""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / "web" / "src" / "translations"
DESKTOP = ROOT / "desktop" / "app" / "translations"


def flatten(tree, prefix=""):
    for key, value in tree.items():
        path = f"{prefix}{key}"
        if isinstance(value, dict):
            yield from flatten(value, path + ".")
        elif isinstance(value, str):
            yield path, value


def put(tree, path, value):
    *parents, leaf = path.split(".")
    for part in parents:
        tree = tree.setdefault(part, {})
    tree[leaf] = value


def main():
    web_en = dict(flatten(json.loads((WEB / "en.json").read_text())))
    by_text = {}
    for key, text in web_en.items():
        by_text.setdefault(text, key)
    desktop_en = dict(flatten(json.loads((DESKTOP / "en.json").read_text())))
    matches = {key: by_text[text] for key, text in desktop_en.items() if text in by_text}
    print(f"{len(matches)} of {len(desktop_en)} desktop strings match a web string")

    for web_file in sorted(WEB.glob("*.json")):
        lang = web_file.stem
        if lang in ("en", "test"):
            continue
        web = dict(flatten(json.loads(web_file.read_text())))
        target = DESKTOP / f"{lang}.json"
        current = json.loads(target.read_text()) if target.exists() else {}
        existing = dict(flatten(current))
        added = 0
        for desktop_key, web_key in matches.items():
            text = web.get(web_key, "")
            if text and not existing.get(desktop_key):
                put(current, desktop_key, text)
                added += 1
        if current:
            target.write_text(json.dumps(current, ensure_ascii=False, indent=2, sort_keys=True) + "\n")
        print(f"{lang}: +{added}")


if __name__ == "__main__":
    main()
