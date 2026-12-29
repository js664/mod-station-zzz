"""Build the static download page from the public GitHub releases JSON on stdin."""

from html import escape
import json
from pathlib import Path
import re
from shutil import copyfile
import sys

repo = "https://github.com/js664/mod-station-zzz"
source = Path(__file__).resolve().parents[1] / "website"
output = Path(sys.argv[1])
output.mkdir(parents=True, exist_ok=True)

# The latest endpoint skips betas. Ignore drafts and releases without a finished installer.
releases = sorted(json.load(sys.stdin), key=lambda r: r["published_at"] or "", reverse=True)
for release in releases:
    tag = release["tag_name"]
    if release["draft"] or not re.fullmatch(r"v?\d+\.\d+\.\d+[A-Za-z0-9.+-]*", tag):
        continue
    url = f"{repo}/releases/download/{tag}/ModStation-Setup.exe"
    installer = next((a for a in release["assets"] if a["browser_download_url"] == url
                      and a["state"] == "uploaded" and a["size"] > 0), None)
    if installer:
        break
else:
    sys.exit("No published ModStation-Setup.exe found. Keeping the last successful deployment.")

html = (source / "index.html").read_text(encoding="utf-8")
# Unbuilt HTML links to the releases list. Bake in direct links for offline API fallback.
for marker, link in (("data-installer", url), ("data-notes", f"{repo}/releases/tag/{tag}")):
    html = html.replace(f'{marker} href="{repo}/releases"', f'{marker} href="{link}"')
label = escape(release["name"] or tag)
html = re.sub(r'(<a class="version" [^>]+>)[^<]+', lambda m: m[1] + label, html)
html = re.sub(r'(<span class="size">)[^<]*', rf"\g<1>{installer['size'] / 1_000_000:.1f} MB", html)
if html.count(f'href="{url}"') != 2 or f'href="{repo}/releases/tag/{tag}"' not in html:
    sys.exit("The download or release links are missing.")
(output / "index.html").write_text(html, encoding="utf-8")
for file in ("site.js", "style.css", "font.css", "OFL.txt", "assets/mod-station.svg",
             "assets/bangboo-peek.svg", "assets/Poppins-BlackItalic.woff2", "assets/OFL.txt"):
    (output / file).parent.mkdir(exist_ok=True)
    copyfile(source / file, output / file)
print(f"Built download page for {tag} ({installer['size']} bytes)")
