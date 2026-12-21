#!/usr/bin/env python3
"""Pack the plugin folder into an unsigned .oiplugin archive.

This mirrors what `openidea-plugin pack` writes (see OpenIDEA's
crates/ide-extension/src/package.rs):

  * a Deflate-compressed zip whose entries are package-relative, sorted by
    path, with plugin.toml at the archive root;
  * the manifest, the component (`wasm`), every file its declarations
    reference (settings schema, icons, web view directory, locales) and
    README / LICENSE when present;
  * no SIGNATURE.json (unsigned packages install from disk with a warning).

Usage:
    python scripts/pack.py                 # -> dist/<id>-<version>.oiplugin
    python scripts/pack.py --out dist/foo.oiplugin

Requires Python 3.11+ (tomllib). Run `cargo build --release --target
wasm32-wasip2` (or `openidea-plugin build`) first so dist/plugin.wasm is current.
"""

from __future__ import annotations

import argparse
import sys
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXTRA_FILES = ["LICENSE", "LICENSE.md", "LICENSE.txt", "NOTICE", "NOTICE.md", "COPYING", "README.md"]


def collect_files(manifest: dict) -> list[str]:
    """Returns every package-relative file the manifest references."""
    files: set[str] = {"plugin.toml"}
    missing: list[str] = []

    def add(path: str | None, what: str) -> None:
        if not path:
            return
        rel = Path(path).as_posix()
        if (ROOT / rel).is_file():
            files.add(rel)
        else:
            missing.append(f"{what}: {path}")

    add(manifest.get("wasm"), "wasm")
    add(manifest.get("icon"), "icon")
    add(manifest.get("iconDark"), "icon-dark")
    add(manifest.get("description-file"), "description-file")
    add(manifest.get("change-notes-file"), "change-notes-file")

    contributes = manifest.get("contributes", {})
    settings = contributes.get("settings")
    if settings:
        add(settings.get("schema"), "contributes.settings.schema")
        for page in settings.get("pages", []) or []:
            add(page.get("schema"), "contributes.settings.pages.schema")

    def add_web(web: str | None, what: str) -> None:
        if not web:
            return
        entry = ROOT / web
        add(web, what)
        web_dir = entry.parent
        if entry.is_file() and web_dir != ROOT and web_dir.is_dir():
            # The web entry's directory is the page root: every file under it ships.
            for child in sorted(p for p in web_dir.rglob("*") if p.is_file()):
                files.add(child.relative_to(ROOT).as_posix())

    for view in contributes.get("views", []) or []:
        add(view.get("icon"), f"view {view.get('id')} icon")
        add_web(view.get("web"), f"view {view.get('id')} web")

    for rct in contributes.get("runConfigTypes", []) or []:
        add(rct.get("icon"), f"runConfigTypes {rct.get('id')} icon")
        add(rct.get("iconDark"), f"runConfigTypes {rct.get('id')} iconDark")
        add_web(rct.get("web"), f"runConfigTypes {rct.get('id')} web")

    for command in contributes.get("commands", []) or []:
        icon = command.get("icon")
        if icon and icon.endswith(".svg"):
            add(icon, f"command {command.get('id')} icon")

    for item in contributes.get("statusBar", []) or []:
        for key in ("icon", "iconDark"):
            icon = item.get(key)
            if icon and icon.endswith(".svg"):
                add(icon, f"statusBar {item.get('id')} {key}")

    locales_dir = ROOT / "locales"
    if locales_dir.is_dir():
        for child in sorted(locales_dir.glob("*.json")):
            files.add(child.relative_to(ROOT).as_posix())

    for extra in EXTRA_FILES:
        if (ROOT / extra).is_file():
            files.add(extra)

    if missing:
        raise SystemExit("missing referenced files:\n  " + "\n  ".join(missing))
    return sorted(files)


def main() -> int:
    parser = argparse.ArgumentParser(description="Pack Easy Deploy as an unsigned .oiplugin")
    parser.add_argument("--out", help="output file (default: dist/<id>-<version>.oiplugin)")
    args = parser.parse_args()

    manifest = tomllib.loads((ROOT / "plugin.toml").read_text(encoding="utf-8"))
    plugin_id, version = manifest["id"], manifest["version"]
    out = Path(args.out) if args.out else ROOT / "dist" / f"{plugin_id}-{version}.oiplugin"
    if not out.is_absolute():
        out = ROOT / out
    out.parent.mkdir(parents=True, exist_ok=True)

    files = collect_files(manifest)
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for rel in files:
            zf.write(ROOT / rel, rel)

    total = sum((ROOT / rel).stat().st_size for rel in files)
    print(f"packed {plugin_id} {version} (unsigned)")
    print(f"  files: {len(files)} ({total} bytes before compression)")
    print(f"  -> {out} ({out.stat().st_size} bytes)")
    for rel in files:
        print(f"     {rel}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
