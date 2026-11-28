"""The frame around a terminal piece on the stream: python3 frame_card.py OUT W H X Y RW RH LABEL COLOUR CHIPTEXT.
A sharp coloured border with a soft glow around the
rectangle (X, Y, RW, RH) of a W x H transparent picture, plus a small label chip on the top edge. Art Lab writes
this file to its state folder and runs it; the picture is moved over OUT so OBS never reads half of it."""
import os
import subprocess
import sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont

out, label, colour, chip_c = sys.argv[1], sys.argv[8], sys.argv[9], sys.argv[10]
w, h, x, y, rw, rh = (int(v) for v in sys.argv[2:8])
hexc = lambda c: tuple(int(c[i:i + 2], 16) for i in (1, 3, 5))
c, cc = hexc(colour), hexc(chip_c)
glow = Image.new('RGBA', (w, h), (0, 0, 0, 0))
top = Image.new('RGBA', (w, h), (0, 0, 0, 0))
box = (x + 1, y, x + rw - 2, y + rh - 1)
ImageDraw.Draw(glow).rectangle(box, outline=c + (200,), width=7)
ImageDraw.Draw(top).rectangle(box, outline=c + (255,), width=3)
img = Image.alpha_composite(glow.filter(ImageFilter.GaussianBlur(5)), top)
d = ImageDraw.Draw(img)
try:
    font = ImageFont.truetype(subprocess.run(['fc-match', '-f', '%{file}', 'Bebas Neue'], capture_output=True, text=True).stdout, 18)
except OSError:
    font = ImageFont.load_default()
tw = d.textlength(label, font=font)
cx0, cy0 = x + 18, max(y - 3, 0)
d.rectangle((cx0, cy0, cx0 + tw + 20, cy0 + 22), fill=(6, 5, 2, 255), outline=c + (255,), width=2)
d.text((cx0 + 10, cy0 + 2), label, font=font, fill=cc + (255,))
tmp = out + '.tmp.png'
img.save(tmp)
os.replace(tmp, out)
print('ok', out)
