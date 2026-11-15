# Stage 1 layout parser fixtures

These are hand-authored syntax fixtures, not captured model output. They follow
the official parser and README pinned to Baidu Unlimited-OCR commit
`64e6f066023b305ab03860603a9cf358a8b70148`:

- https://github.com/baidu/Unlimited-OCR/blob/64e6f066023b305ab03860603a9cf358a8b70148/utils/process_unlimitedOCR2.py
- https://github.com/baidu/Unlimited-OCR/blob/64e6f066023b305ab03860603a9cf358a8b70148/utils/README.md

`official.txt` covers Cyrillic, two columns, MERGE, a table with rowspan/colspan,
an empty middle page, text/table continuations, image/caption, equation, footer,
and page number. Table fragments and repeated headers remain on their pages.

`compatibility.txt` covers suppressed BLOCK tokens, FORK boundaries, fullwidth
commas, legacy ref/det tokens, multiple legacy regions, and an empty image block.

`damaged.txt` covers unstructured text, unknown labels, clipped/reversed/empty/
non-numeric/unterminated bounding boxes, invalid heading levels, missing geometry,
and an interrupted final token. Tests require surviving text and diagnostics.

## Intentional stage 1 representation choices

- IDs are unique across the document and start at 1. Page numbers also start at 1,
  regardless of numeric suffixes in PAGE tags.
- Page `raw` retains the original segment, excluding its PAGE marker. Content is
  edge-trimmed; recognized structural tokens are removed, HTML stays unchanged.
- Original kind names (including cross_/append_) are retained in lowercase.
  Links target prior physical blocks; consumers can follow links transitively.
- Reversed/zero-area/non-finite boxes become `None`; out-of-range boxes are clipped
  to 0..1000. Diagnostic codes explain each repair or rejection. Legacy multiple
  regions use an enclosing box with a diagnostic because the contract has one box.
- Bare declarations are recognized for known labels at line starts or immediately
  after FORK. As upstream, literal prose with the same shape is ambiguous.
- No table-row merging, image filename invention, formula rendering, Markdown
  conversion or heading-tree rewriting occurs in this parser.
