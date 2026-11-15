# Bundled PDF fonts

The PDF exporter embeds these fonts; it never searches system font directories.

* `NotoSans-Regular.ttf`: Noto Sans (Latin, Greek, Cyrillic), from
  https://github.com/notofonts/noto-fonts/tree/main/hinted/ttf/NotoSans
* `NotoSansArabic-Regular.ttf`: Arabic fallback, from
  https://github.com/notofonts/noto-fonts/tree/main/hinted/ttf/NotoSansArabic
* `NotoSansSymbols2-Regular.ttf`: symbol fallback, from
  https://github.com/notofonts/noto-fonts/tree/main/hinted/ttf/NotoSansSymbols2

* `NotoSansCJKjp-Regular.otf`: Noto Sans CJK JP, Japanese-region fallback,
  version 2.004, unmodified from the pinned release:
  https://github.com/notofonts/noto-cjk/blob/Sans2.004/Sans/OTF/Japanese/NotoSansCJKjp-Regular.otf
  SHA256: `68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5`.

All four are redistributed unmodified under SIL OFL 1.1; see `OFL.txt`.
The JP fallback covers kana, kanji and Japanese punctuation, using Japanese glyph
forms. The renderer embeds only the used glyph subset in output PDFs. Horizontal
Japanese text is supported; vertical writing and ruby layout are not implemented.
Uncovered characters are reported explicitly; this is not universal script coverage.

Standalone formulas use latex-rust's bundled STIX Two Math font and pure-Rust
PNG renderer. Its font license is also reproduced in `STIX-OFL.txt`.
