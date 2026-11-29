#!/usr/bin/env python3
"""Write the native desktop app's update manifest (pinepods-desktop.json).

Usage: desktop_update_manifest.py <tag> <owner/repo> <dir with the packages' .sig files>

Each signed package (PinePods-Desktop_<version>_...) has a <package>.sig beside it on
the release. The manifest maps each platform key the app looks up
(pinepods_core::update) to the package's URL and signature.
"""
import json
import sys
from datetime import datetime, timezone
from pathlib import Path

PREFIX = "PinePods-Desktop_"
# (end of the package's name, platform key)
TARGETS = [
    ("_aarch64.app.tar.gz", "darwin-aarch64"),
    ("_x86_64.app.tar.gz", "darwin-x86_64"),
    ("_x64-setup.exe", "windows-x86_64"),
    ("_amd64.deb", "linux-x86_64-deb"),
    ("_arm64.deb", "linux-aarch64-deb"),
    ("_x86_64.AppImage", "linux-x86_64-appimage"),
    ("_aarch64.AppImage", "linux-aarch64-appimage"),
]


def manifest(tag: str, repo: str, sig_dir: Path) -> dict:
    platforms = {}
    for sig in sorted(sig_dir.rglob(f"{PREFIX}*.sig")):
        package = sig.name[: -len(".sig")]
        for suffix, key in TARGETS:
            if package.endswith(suffix):
                platforms[key] = {
                    "signature": sig.read_text().strip(),
                    "url": f"https://github.com/{repo}/releases/download/{tag}/{package}",
                }
    return {
        "version": tag.lstrip("v"),
        "notes": f"https://github.com/{repo}/releases/tag/{tag}",
        "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "platforms": platforms,
    }


if __name__ == "__main__":
    tag, repo, sig_dir = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    result = manifest(tag, repo, sig_dir)
    if not result["platforms"]:
        sys.exit("no signed desktop packages found")
    json.dump(result, sys.stdout, indent=2)
    print()
