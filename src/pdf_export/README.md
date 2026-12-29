# Layout PDF renderer

Entry points: `export_pdf` and `validate_document` in `mod.rs`. The renderer
accepts the version-1 contracts from `crate::layout` and does not invoke external
tools or load OS fonts. Renderer dependencies are in the root `Cargo.toml`;
`latex-rust` 3.0.3 raises the minimum Rust version to 1.99.

* Page sizes are points; boxes use top-left normalized 0–1000 coordinates.
  Raw-only pages (nonempty `raw`, empty `blocks`) are parsed before rendering,
  retaining physical dimensions, page number, and source image. Parsed IDs and
  diagnostics are remapped document-wide. Raw content describing multiple pages
  inside one physical page is rejected explicitly.
  Physical page order and the input block order are preserved; continuation
  links never move a block to a different page.
* Text is shaped with the same rustybuzz version as krilla. Word wrapping and
  grapheme-safe long-word breaks fit a box via a bounded font-size search.
  `text_overflow` reports when fitting requires less than 4 pt; text is shrunk
  further rather than silently clipped. A box too small to fit even then is an
  error. Missing boxes use evenly divided page insets with `missing_bbox`.
* Noto Sans covers Cyrillic/Greek/Latin, with bundled Arabic, symbol and Noto Sans
  CJK JP fallbacks. Japanese kana, kanji and punctuation use Japanese glyph forms;
  only used glyphs are embedded. Horizontal writing is supported; vertical writing
  and ruby positioning are not implemented.
  Unsupported glyphs become visible replacement characters plus `missing_glyph`.
  Mixed-direction ordering is approximate
  and flagged by `bidi_approximation` (single font runs are shaped correctly).
* HTML tables are parsed with an HTML5 parser, including entity decoding,
  omitted end tags, `rowspan`, `colspan`, and `rowspan=0` row-group semantics.
  Cell geometry is inferred uniformly and diagnosed. HTML/CSS styling, nested
  tables, and more than 256 rows/columns are unsupported. Invalid or overlapping
  spans fail export instead of dropping cells. Text inside cells remains
  searchable. Markdown styling inside ordinary text is not interpreted.
* For media blocks, an explicit PNG/JPEG resource takes precedence, followed by
  a bounding-box crop from `source_image`. Source images are decoded lazily once
  per page. Images retain their aspect ratio and are centered within the box.
  Missing/unreadable required media fail export; they are never silently omitted.
* Equations prefer those same resources/crops. Without a source, math-only LaTeX
  is parsed and typeset by latex-rust with bundled STIX Two Math, then embedded as
  a transparent PNG (`equation_rasterized`). Math is therefore not searchable;
  unsupported commands fail export. Formula delimiters `$`, `$$`, `\(`, `\[` are
  accepted. There is no plain-LaTeX text substitute. Inline formulas in ordinary
  text blocks are not separately typeset. Canvas size and nesting are bounded.
* Input diagnostics are carried into the result. Invalid versions, duplicate
  page/block identifiers, nonfinite/out-of-range geometry, and excessive input
  sizes fail before rendering. Resource paths are explicit document references;
  callers importing untrusted documents must apply their own path access policy.
* Progress is completed pages/total pages, starting at zero. The last page's
  progress event precedes serialization and persistence: only a successful return
  means the file is saved. Cancellation is cooperative between blocks, throughout
  text fitting, and before serialization/persistence; a single image decoder or
  math-render call cannot be interrupted midway.
* Output is written and synced to a same-directory temporary file, then committed
  with `persist_noclobber`. Existing destinations, including race winners, remain
  untouched. Parent directories must exist.

Tests: `cargo test -p unlocr --lib pdf_export`. Consumer tests use Poppler
`pdfinfo`, `pdftotext -bbox`, and `pdftoppm` to verify pages, Unicode extraction,
two-column coordinates, merged table dividers, source crops, standalone formula
ink, image resources, and blank pages. Those consumer checks explicitly print a
skip message on hosts without Poppler; pure Rust tests still run there.
