#!/usr/bin/env python3
"""Draws desktop/icons/<size>.png from web/icon.svg. Still pictures: no
motion, the bubbles shown faint; up to 32 px the glass edge is drawn bolder so the flask still reads.
Chrome draws the SVG as the browser does (ImageMagick lost the white rim and lip), at 1024 px; Pillow scales it.
Run anywhere with Chrome and Pillow: python3 desktop/icons/render.py"""
import pathlib, re, shutil, subprocess, tempfile
from PIL import Image
here = pathlib.Path(__file__).resolve().parent
svg = (here.parent.parent / 'crates/artlab-server/web/icon.svg').read_text()
still = re.sub(r'<style>.*?</style>', '<style>.b{opacity:.5}</style>', svg, flags=re.S)
bold = still.replace('stroke-width="8"', 'stroke-width="15"').replace('stroke-width="12"', 'stroke-width="20"')
chrome = shutil.which('google-chrome-stable') or shutil.which('chromium')
big = {}
with tempfile.TemporaryDirectory() as d:
    for name, s in (('still', still), ('bold', bold)):
        page = pathlib.Path(d, name + '.html')
        page.write_text('<html><body style="margin:0;background:transparent">' + s.replace('width="256" height="256"', 'width="1024" height="1024"') + '</body></html>')
        out = pathlib.Path(d, name + '.png')
        subprocess.run([chrome, '--headless=new', '--hide-scrollbars', '--no-first-run', f'--user-data-dir={d}/prof',
                        '--default-background-color=00000000', '--window-size=1024,1024', f'--screenshot={out}', page.as_uri()],
                       check=True, capture_output=True, timeout=60)
        big[name] = Image.open(out).convert('RGBA')
for n in (16, 22, 24, 32, 48, 64, 128, 256, 512):
    big['bold' if n <= 32 else 'still'].resize((n, n), Image.LANCZOS).save(here / f'{n}.png')
print('icons drawn')
