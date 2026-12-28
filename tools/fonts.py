"""Build Spotlight's faces from Inter 4.1 (OFL).

  py tools/fonts.py <uiui/fonts dir> <Inter-4.1 extras/ttf dir>

GPUI has no letter spacing, so it is baked into the advances. Values (em) were
solved from text widths in 2x macOS Spotlight captures. Like SF, there is a text
cut for small sizes and a display cut from 17pt. Hints are removed: they snap
stems to whole pixels and make letters uneven.
"""
import sys
from fontTools import subset
from fontTools.ttLib import TTFont

text, display = sys.argv[1:]
FACES = [
    ("Glass Text", "Regular", f"{text}/Inter-Regular.ttf", -0.020),
    ("Glass Text", "Medium", f"{text}/Inter-Medium.ttf", -0.022),
    ("Glass Text", "SemiBold", f"{text}/Inter-SemiBold.ttf", -0.022),
    ("Glass Display", "Light", f"{display}/InterDisplay-Light.ttf", 0.0),
    ("Glass Display", "Regular", f"{display}/InterDisplay-Regular.ttf", 0.011),
    ("Glass Display", "Medium", f"{display}/InterDisplay-Medium.ttf", 0.0),
    ("Glass Display", "SemiBold", f"{display}/InterDisplay-SemiBold.ttf", 0.0),
]
for family, style, source, tracking in FACES:
    font = TTFont(source)
    if style == "Light":  # only for the temperature of the weather widget
        cut = subset.Subsetter()
        cut.populate(unicodes=map(ord, "0123456789-\u2212\u2013\u00b0"))
        cut.subset(font)
    for tag in ("fpgm", "prep", "cvt ", "DSIG", "STAT"):
        if tag in font:
            del font[tag]
    for name in font["glyf"].keys():
        font["glyf"][name].removeHinting()
    font["gasp"].gaspRange = {0xFFFF: 0x0A}  # smooth both ways, no grid fitting
    gap = round(tracking * font["head"].unitsPerEm)
    metrics = font["hmtx"].metrics
    for glyph, (advance, bearing) in metrics.items():
        if advance:
            metrics[glyph] = (max(advance + gap, 0), bearing)
    names = font["name"]
    for id in (16, 17, 21, 22, 25):
        names.removeNames(nameID=id)
    full = f"{family} {style}"
    for id, value in {1: family, 2: style, 3: full, 4: full, 6: full.replace(" ", "")}.items():
        names.removeNames(nameID=id)
        names.setName(value, id, 3, 1, 0x409)
    font.save(f"assets/fonts/{full.replace(' ', '', 1).replace(' ', '-')}.ttf")
