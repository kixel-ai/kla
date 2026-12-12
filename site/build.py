"""Stage the public files for klaw.kixel.me, using the vector logo in assets/klaw.svg."""

import shutil
from pathlib import Path
from xml.etree import ElementTree as ET

site = Path(__file__).resolve().parent
root = site.parent
out = root / ".tmp/klaw-site"
if out.exists():
	shutil.rmtree(out)
out.mkdir(parents=True)

# Only publish the assets we ship, even when the checkout has local files.
for name in ("index.html", "site.js", "style.css", "night.png", "og.png"):
	shutil.copyfile(site / name, out / name)
(out / "fonts").mkdir()
for family in ("JetBrainsMono", "SpaceGrotesk"):
	for suffix in (".woff2", "-OFL.txt"):
		name = Path("fonts") / (family + suffix)
		shutil.copyfile(site / name, out / name)

logo = root / "assets/klaw.svg"
shutil.copyfile(logo, out / "klaw.svg")

# Draw only the crab from the lockup. The sticker outline stays on the wordmark.
svg = "http://www.w3.org/2000/svg"
xlink = "http://www.w3.org/1999/xlink"
ET.register_namespace("", svg)
ET.register_namespace("xlink", xlink)
defs = ET.parse(logo).find(f"{{{svg}}}defs")
if defs is None or defs.find(".//*[@id='crab']") is None:
	raise ValueError(f"Missing #crab in {logo}")
icon = ET.Element(f"{{{svg}}}svg", width="258", height="220", viewBox="-5 -7 258 220")
icon.append(defs)
ET.SubElement(icon, f"{{{svg}}}use", {f"{{{xlink}}}href": "#crab"})
ET.ElementTree(icon).write(out / "crab.svg", encoding="utf-8")
