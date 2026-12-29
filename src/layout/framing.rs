//! Exact DeepSeek framing spellings, not a general angle-tag filter.
//!
//! The pinned local captures in tests/fixtures/ocr2/runtime-local/cpu-base273/
//! probe establish EOS in document-stream/model-output.txt and BOS (token 0)
//! in tokenize-prompt/response.body. Only response/page edges are framing;
//! occurrences inside ordinary content remain literal.
pub(crate) const BOS: &str = "<｜begin▁of▁sentence｜>";
pub(crate) const EOS: &str = "<｜end▁of▁sentence｜>";

pub(crate) fn strip_start(text: &str) -> &str {
    text.trim_start()
        .strip_prefix(BOS)
        .map_or(text, str::trim_start)
}

pub(crate) fn strip_end(text: &str) -> &str {
    text.trim_end()
        .strip_suffix(EOS)
        .map_or(text, str::trim_end)
}

pub(crate) fn strip(text: &str) -> &str {
    strip_end(strip_start(text))
}
