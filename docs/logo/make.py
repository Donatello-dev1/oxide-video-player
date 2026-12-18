"""Draws the Oxide Video Player logo, a play sign that sharpens from coarse pixels on the left to a clean edge, as SVG.
python make.py OUT.svg"""
import sys

def half(x):
    """Half the height of the play sign at x: it runs from x=40 (full height) to its tip at x=224."""
    return 92 * (1 - (x - 40) / 184)

parts, x = [], 40.0
# Each column is a pixel of the picture before upscaling: wide on the left, ever finer towards the clean edge.
for s in (26, 26, 20, 16, 12, 9, 7):
    h = round(half(x + s / 2) / (s / 2)) * (s / 2)       # its height snaps to its own pixel size
    parts.append(f'<rect x="{x:g}" y="{128 - h:g}" width="{s + 0.6:g}" height="{2 * h:g}"/>')
    x += s
edge = x
tip = 224
# The clean part, with the tip softly rounded as everywhere in the player's interface.
r = 7
clean = (f'M{edge - 0.5:g} {128 - half(edge):.2f} L{tip - r * 1.15:.2f} {128 - r * 0.55:.2f} '
         f'Q{tip:g} 128 {tip - r * 1.15:.2f} {128 + r * 0.55:.2f} L{edge - 0.5:g} {128 + half(edge):.2f} Z')
svg = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">
  <defs>
    <linearGradient id="fill" gradientUnits="userSpaceOnUse" x1="40" y1="60" x2="224" y2="196">
      <stop offset="0" stop-color="#ffb24a"/>
      <stop offset="0.55" stop-color="#ff8800"/>
      <stop offset="1" stop-color="#e56a00"/>
    </linearGradient>
  </defs>
  <g fill="url(#fill)">
    {chr(10).join("    " + p for p in parts).strip()}
    <path d="{clean}"/>
  </g>
</svg>
'''
open(sys.argv[1], 'w', encoding='utf-8').write(svg)
print('edge at', edge)
