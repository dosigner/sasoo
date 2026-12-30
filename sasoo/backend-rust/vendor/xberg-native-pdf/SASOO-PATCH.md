# Sasoo text-layer-v4 patch

This is the published MIT xberg-native-pdf 1.3.10 source, not a new engine.
SASOO-PROVENANCE.json records the crates.io archive checksum, base Git revision,
and every copied original file hash. LICENSE and ATTRIBUTIONS.md are retained.
Only src/document/spans_text.rs, src/document/columns.rs, src/document/images.rs,
src/extractors/images.rs, src/content/parser.rs, and src/fonts/font_dict.rs differ from those
original files.
SASOO-reading-order.patch is the exact text-layer change. SASOO-mask-flag.patch adds
PdfImageHandle::is_referenced_mask, so figure extraction can skip /Mask and /SMask images
without guessing from their placement. SASOO-sequential-stream.patch reads every content stream
in order. Upstream jumps between text regions in streams over 256 KB and rebuilds the graphics
state around each one. In 18 papers (307 pages) this lost 11,262 characters on 5 pages. A synthetic
page in src/pdf/figures.rs reproduces the loss. SASOO-check-glyph.patch adds the glyph name "check"
of the font MSAM10. Upstream reads this check mark as the letter X, which a reader takes for the
opposite. The Cargo patch uses this directory;
the Cargo registry source/cache has not been modified.

The glyph-walk assembly groups spans with up to 1.2 em baseline distance and then
sorts a group by X. The old stacked-line guard needs two spans on each line.
Indented adjacent lines with one span per line can therefore be reversed.
The v2 patch stops grouping equal-size, horizontally overlapping spans when their
baselines differ by more than half an em. Font sizes within 0.1 native units count
as equal; overlap must exceed half an em. Mixed-size superscripts retain the
upstream path. These are explicit layout heuristics, not a proof of reading order.

The public regression in tests/pdf_native.rs exercises a real two-line PDF through
the same extract_document API as imports. Its pre-fix output is saved in the
20261116 PDF integration validation directory. The fixed-corpus comparison keeps
all three original PDFs and old extraction versions. No filename, hash, page
number, expected passage, alternate API, or alternate engine selects this patch.

EngineIdentity.revision identifies the upstream base. NATIVE_SETTINGS separately
includes the text patches' SHA-256 and the Sasoo v4 adapter identity; PdfOptions hashes
those exact settings bytes. Old stored artifacts are historical data, not new v4
extractions. The v3 patch also uses row-aware order within a topological text block.
Tiny baseline differences in a superscript no longer move the first symbol of a
visual line behind later words. A synthetic two-column PDF in tests/pdf_native.rs
reproduces the old order and verifies the new order.

Upstream tests and all deployment targets have not been certified.
