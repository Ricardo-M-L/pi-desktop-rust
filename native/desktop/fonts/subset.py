"""Rebuild the two Linux toolbar fallbacks from Debian fonts-noto-core 20201225-2."""
from pathlib import Path
from fontTools import subset
from fontTools.ttLib import TTFont

OUT = Path(__file__).resolve().parent
SOURCE = Path("/usr/share/fonts/truetype/noto")
for upstream, chars, name in [
    ("NotoSansSymbols-Regular.ttf", "←↑→↓↗⌄⌕⚙", "Pi Toolbar Technical"),
    ("NotoSansSymbols2-Regular.ttf", "⑂■▣▤▲▸▼▾◈○◎●◫★☆☰☷✓✕🖼", "Pi Toolbar Symbols"),
]:
    font = TTFont(SOURCE / upstream, recalcTimestamp=False)
    options = subset.Options()
    options.hinting = False
    options.layout_features = []
    # Retain the original copyright and font-license notices alongside the private family name.
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    keep = subset.Subsetter(options=options)
    keep.populate(text=chars)
    keep.subset(font)
    for record in font["name"].names:
        replacement = {1: name, 3: name.replace(" ", "") + "-1", 4: name, 6: name.replace(" ", "")}.get(record.nameID)
        if replacement:
            record.string = replacement.encode(record.getEncoding())
    font.save(OUT / (name.lower().replace(" ", "-") + ".ttf"))
