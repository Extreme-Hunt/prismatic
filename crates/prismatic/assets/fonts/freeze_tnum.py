"""Make a small 'Inter Tabular' font: Inter's digits and numeric punctuation
with the OpenType tnum substitutions applied to the cmap, subset to those
characters. egui cannot select OpenType features, so the app uses this font
first and falls back to Inter for everything else."""
import sys
from fontTools.ttLib import TTFont
from fontTools import subset

src, dst = sys.argv[1], sys.argv[2]
font = TTFont(src)
gsub = font["GSUB"].table
subst = {}
for fr in gsub.FeatureList.FeatureRecord:
    if fr.FeatureTag != "tnum":
        continue
    for li in fr.Feature.LookupListIndex:
        lookup = gsub.LookupList.Lookup[li]
        for st in lookup.SubTable:
            if lookup.LookupType == 7:
                st = st.ExtSubTable
            if hasattr(st, "mapping"):
                subst.update(st.mapping)
chars = "0123456789.,:-+%/$ \u2212"
cmap = font.getBestCmap()
changed = 0
for table in font["cmap"].tables:
    if not table.isUnicode():
        continue
    for cp, g in list(table.cmap.items()):
        if g in subst and chr(cp) in chars:
            table.cmap[cp] = subst[g]
            changed += 1
print("remapped", changed, "cmap entries")
opts = subset.Options()
opts.layout_features = []
opts.name_IDs = ["*"]
opts.notdef_outline = True
s = subset.Subsetter(opts)
s.populate(unicodes=[ord(c) for c in chars])
s.subset(font)
name = font["name"]
for rec in name.names:
    if rec.nameID in (1, 4, 16):
        rec.string = str(rec.toUnicode()).replace("Inter", "Inter Tabular")
    if rec.nameID == 6:
        rec.string = str(rec.toUnicode()).replace("Inter", "InterTabular")
font.save(dst)
