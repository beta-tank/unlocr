//! Versioned, geometry-preserving interchange document for OCR output.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) mod framing;
mod parser;
pub use parser::parse_layout;
mod convert;
pub use convert::{
    format_layout_document, format_layout_document_with_progress, write_layout_text_output,
};
mod logical;
pub use logical::{format_logical_document, LogicalExport, LogicalSourceSpan};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutDocument {
    pub version: u32,
    pub pages: Vec<LayoutPage>,
    #[serde(default)]
    pub diagnostics: Vec<LayoutDiagnostic>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutPage {
    pub number: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub raw: String,
    pub blocks: Vec<LayoutBlock>,
    #[serde(default)]
    pub source_image: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutBlock {
    pub id: usize,
    pub kind: String,
    pub level: Option<u8>,
    pub bbox: Option<BoundingBox>,
    pub content: String,
    #[serde(default)]
    pub continuation_of: Option<usize>,
    #[serde(default)]
    pub resource: Option<PathBuf>,
}

/// Coordinates normalized to 0..=1000, with a top-left origin.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutDiagnostic {
    pub page: Option<usize>,
    pub block: Option<usize>,
    pub code: String,
    pub message: String,
}

impl Default for LayoutDocument {
    fn default() -> Self {
        Self {
            version: 1,
            pages: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}
