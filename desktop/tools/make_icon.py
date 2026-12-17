"""WorkshopArt app icon: a white W on a blue rounded square, cut in five
vertical slices like a Steam showcase."""
import sys
from PIL import Image, ImageDraw, ImageChops

S = 4096  # supersampled canvas, downscaled to 1024
out = sys.argv[1]

# Background: diagonal gradient #1f6feb -> #58a6ff in a rounded square.
grad = Image.new("RGB", (S, S))
px = grad.load()
c0, c1 = (0x1f, 0x6f, 0xeb), (0x58, 0xa6, 0xff)
row = []
for i in range(2 * S):
    t = i / (2 * S - 1)
    row.append(tuple(round(a + (b - a) * t) for a, b in zip(c0, c1)))
for y in range(S):
    for x in range(0, S, 1):
        px[x, y] = row[x + (S - 1 - y)]
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle((0, 0, S - 1, S - 1), radius=int(S * 0.22), fill=255)
icon = Image.new("RGBA", (S, S), (0, 0, 0, 0))
icon.paste(grad, (0, 0), mask)

# The W: one thick polyline.
w = Image.new("L", (S, S), 0)
d = ImageDraw.Draw(w)
m = S * 0.20
top, bottom = S * 0.27, S * 0.73
pts = [(m, top), (S * 0.355, bottom), (S * 0.5, S * 0.40), (S * 0.645, bottom), (S - m, top)]
d.line(pts, fill=255, width=int(S * 0.095), joint="curve")
# Round the two top ends.
r = S * 0.095 / 2
for x, y in (pts[0], pts[-1]):
    d.ellipse((x - r, y - r, x + r, y + r), fill=255)

# Five slices: four thin vertical gaps across the W.
gaps = Image.new("L", (S, S), 255)
gd = ImageDraw.Draw(gaps)
span0, span1 = m - r, S - m + r
gw = S * 0.022
for k in range(1, 5):
    cx = span0 + (span1 - span0) * k / 5
    gd.rectangle((cx - gw / 2, 0, cx + gw / 2, S), fill=0)
w = ImageChops.multiply(w, gaps)

white = Image.new("RGBA", (S, S), (255, 255, 255, 255))
icon.paste(white, (0, 0), w)
icon.resize((1024, 1024), Image.LANCZOS).save(out)
print("ok", out)
