"""Prepare offline help for the MSI and both portable archives."""
from pathlib import Path
import re

root = Path(__file__).resolve().parents[2]
out = root / "release"
out.mkdir(exist_ok=True)
guides = ("README.md", "docs/USAGE.md", "docs/CONFIGURATION.md", "docs/SIGNING.md")
included = {Path(src).name for src in guides} | {"CHANGELOG.md", "LICENSE"}
for src in guides:
    data = (root / src).read_text(encoding="utf-8")
    # Repository artwork is for the web. Package the actual instructions
    # together at the top level so their links also work without a network.
    data = re.sub(r"<picture>.*?</picture>\s*", "", data, flags=re.S)
    data = data.replace("](docs/", "](")
    for link in re.findall(r"\]\(([^)]+)\)", data):
        path = link.split("#", 1)[0]
        if path and not path.startswith("https://") and path not in included:
            raise SystemExit(f"[x] {src} links to a missing file: {path}")
    dest = out / Path(src).name
    dest.write_text(data, encoding="utf-8")
    print(f"[ok] {dest.name}")
