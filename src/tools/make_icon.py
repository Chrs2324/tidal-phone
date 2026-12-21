"""Draws the phone tile icon (128 x 128 PNG): the four TIDAL diamonds in white on a black circle,
round like the game's own phone icons (which fill their tile as a circle)."""
import sys
from PIL import Image, ImageDraw

S = 512  # drawn big, then scaled down for smooth edges
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(img)
d.ellipse([0, 0, S - 1, S - 1], fill=(58, 58, 62, 255))       # thin grey rim, like the stock camera icon
d.ellipse([7, 7, S - 8, S - 8], fill=(0, 0, 0, 255))

r = 45          # half-diagonal of a diamond
gap = 5         # space between neighbours
step = 2 * r + gap
cx, cy = S // 2, S // 2 - step // 2   # centre the logo (three on top, one below)


def diamond(x, y):
    d.polygon([(x, y - r), (x + r, y), (x, y + r), (x - r, y)], fill=(255, 255, 255, 255))


for dx in (-step, 0, step):
    diamond(cx + dx, cy)
diamond(cx, cy + step)

img.resize((128, 128), Image.LANCZOS).save(sys.argv[1])
print("wrote", sys.argv[1])
