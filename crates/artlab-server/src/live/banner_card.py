"""The AI and BREAK cards on the stream: python3 banner_card.py OUT TEXT [ai|break].
Long words shrink to fit the card, and the picture is written next to OUT and then moved over it, so OBS (which
reloads a changed file) never reads half a picture. Art Lab writes this file to its state folder and runs it.
The font is Bebas Neue (SIL Open Font License) when fontconfig has it, else its closest match."""
import os, subprocess
import math, random, sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont, ImageChops
S = 3                                   # supersample
W, H = 1180, 250
w, h = W*S, H*S
out = sys.argv[1]
text = sys.argv[2] if len(sys.argv)>2 else 'ON A BREAK'
MODE = sys.argv[3] if len(sys.argv)>3 else 'break'
FONT = subprocess.run(['fc-match', '-f', '%{file}', 'Bebas Neue'], capture_output=True, text=True).stdout  # the font fontconfig picks
size = (196 if MODE=='break' else 164)*S
font = ImageFont.truetype(FONT, size)
track = 18*S
# long words shrink: the letters take at most 86 % of the card (64 % for AI, whose lines need the sides)
probe = ImageDraw.Draw(Image.new('L', (1, 1)))
total = sum(probe.textlength(c, font=font) for c in text) + track*(len(text)-1)
room = w*(0.86 if MODE=='break' else 0.64)
if total > room:
    size = int(size*room/total); track = int(track*room/total)
    font = ImageFont.truetype(FONT, size)

def text_mask(size):
    m = Image.new('L', size, 0)
    d = ImageDraw.Draw(m)
    widths = [d.textlength(c, font=font) for c in text]
    total = sum(widths) + track*(len(text)-1)
    x = (size[0]-total)/2
    asc, desc = font.getmetrics()
    y = (size[1]-asc)/2 + 6*S
    for c, cw in zip(text, widths):
        d.text((x, y), c, font=font, fill=255)
        x += cw + track
    bb = m.getbbox(); return ImageChops.offset(m, 0, int((size[1]-(bb[1]+bb[3]))/2))

def gradient(size, stops):          # horizontal gradient
    g = Image.new('RGB', size)
    px = g.load()
    for x in range(size[0]):
        t = x/(size[0]-1)
        for i in range(len(stops)-1):
            if stops[i][0] <= t <= stops[i+1][0]:
                a, ca = stops[i]; b, cb = stops[i+1]
                f = (t-a)/(b-a); break
        col = tuple(int(ca[k]+(cb[k]-ca[k])*f) for k in range(3))
        for y in range(size[1]):
            px[x, y] = col
    return g

img = Image.new('RGBA', (w, h), (0, 0, 0, 0))
r = 42*S
# card with soft vertical shading
card = Image.new('RGBA', (w, h), (0, 0, 0, 0))
shade = Image.new('RGB', (1, h))
for y in range(h):
    t = y/h
    shade.putpixel((0, y), (int(14+8*(1-t)), int(12+6*(1-t)), int(24+14*(1-t))))
shade = shade.resize((w, h))
cm = Image.new('L', (w, h), 0)
ImageDraw.Draw(cm).rounded_rectangle((0, 0, w-1, h-1), r, fill=236)
card.paste(shade, (0, 0), cm)
img = Image.alpha_composite(img, card)

stops = [(0, (255, 84, 160)), (0.5, (255, 184, 64)), (1, (160, 112, 255))] if MODE=='break' else [(0, (64, 224, 255)), (0.5, (120, 140, 255)), (1, (220, 90, 255))]
grad = gradient((w, 1), stops).resize((w, h))

# glow behind letters
tm = text_mask((w, h))
glow = Image.new('RGBA', (w, h), (0, 0, 0, 0))
glow.paste(grad, (0, 0), tm.filter(ImageFilter.GaussianBlur(26*S)).point(lambda v: int(v*0.85)))
gm = Image.new('L', (w, h), 0); ImageDraw.Draw(gm).rounded_rectangle((0, 0, w-1, h-1), r, fill=255)
glow.putalpha(ImageChops.multiply(glow.getchannel('A'), gm))
img = Image.alpha_composite(img, glow)

# letters: gradient fill
letters = Image.new('RGBA', (w, h), (0, 0, 0, 0))
letters.paste(grad, (0, 0), tm)
img = Image.alpha_composite(img, letters)

# thin gradient border
bm = Image.new('L', (w, h), 0)
bd = ImageDraw.Draw(bm)
bd.rounded_rectangle((2*S, 2*S, w-1-2*S, h-1-2*S), r-2*S, outline=200, width=3*S)
border = Image.new('RGBA', (w, h), (0, 0, 0, 0)); border.paste(grad, (0, 0), bm)
img = Image.alpha_composite(img, border)

# little equalizer bars, bottom left and bottom right (music is on)
random.seed(7)
eq = Image.new('L', (w, h), 0); ed = ImageDraw.Draw(eq)
for side in ((0, 1) if MODE=='break' else ()):
    for i in range(7):
        bh = (14 + 44*abs(math.sin(i*1.3+side*2)))*S
        x0 = (44 + i*14)*S if side == 0 else w - (44 + (6-i)*14 + 8)*S
        ed.rounded_rectangle((x0, h-30*S-bh, x0+8*S, h-30*S), 4*S, fill=235)
if MODE!='break':
    cy=h//2; gap=tm.getbbox()[0]//S-46
    for side in (0,1):
        sx=lambda x: x if side==0 else w-x
        for k,(dy,ln) in enumerate(((-34,gap-34),(0,gap),(34,gap-34))):
            y=cy+dy*S; x0,x1=sx(30*S),sx((30+ln)*S)
            ed.line((min(x0,x1),y,max(x0,x1),y),fill=210,width=3*S)
            ed.ellipse((x1-7*S,y-7*S,x1+7*S,y+7*S),fill=245)
            ed.ellipse((x0-4*S,y-4*S,x0+4*S,y+4*S),fill=150)
bars = Image.new('RGBA', (w, h), (0, 0, 0, 0)); bars.paste(grad, (0, 0), eq)
img = Image.alpha_composite(img, bars)

tmp = out + '.new.png'
img.resize((W, H), Image.LANCZOS).save(tmp)
os.replace(tmp, out)
print('ok', out)
