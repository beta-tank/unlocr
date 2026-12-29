//! Real release pins are compiled during tests too. Test downloads use explicit
//! fixture pins rather than replacing this table and hiding platform mistakes.
use super::{managed::BuildIdentity, ToolPin};

const OCR2: Option<BuildIdentity> = Some(BuildIdentity {
    release_tag: "llama-ocr2-b11913-20261109",
    llama_revision: "7aca0d2ea8d92b56911233b822db01f9fbb1ae50",
    // Git blob of llama/unlimited-ocr2.patch in published build source commit
    // 779b33be3a3ca85f0e51e5f5d9c28c30c6ad5838 (release metadata).
    patch_revision: "cee548f491bcc0c968f2da645cf257ef95a5906c",
});

// All four declarations compile on every host, including the unpublished arm64
// pin. Never replace a placeholder with an invented digest or a mutable asset.
pub(super) const LLAMA_PINS: [ToolPin; 4] = [
    ToolPin {
        name: "llama-server",
        url: "https://github.com/beta-tank/unlocr/releases/download/llama-ocr2-b11913-20261109/llama-ocr2-b11913-20261109-win-x64.zip",
        sha256: "c66251d4ae7955a77391af17dad1c6836708a621b348423b01f14399e7a61791",
        exe: "llama-server.exe",
        managed: OCR2,
    },
    ToolPin {
        name: "llama-server",
        url: "https://github.com/beta-tank/unlocr/releases/download/llama-ocr2-b11913-20261109/llama-ocr2-b11913-20261109-macos-arm64.zip",
        // TODO(ocr2-arm64): unpublished. Not offered by downloadable(), and
        // ensure_tool refuses this before network IO or trusting any old cache.
        sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        exe: "llama-server",
        managed: OCR2,
    },
    ToolPin {
        name: "llama-server",
        url: "https://github.com/beta-tank/unlocr/releases/download/llama-ocr2-b11913-20261109/llama-ocr2-b11913-20261109-macos-x64.zip",
        sha256: "215afab3c0aadcb35fdb523095f2769b7e9a1408b7148e8cfce2663d248035e2",
        exe: "llama-server",
        managed: OCR2,
    },
    ToolPin {
        name: "llama-server",
        url: "https://github.com/beta-tank/unlocr/releases/download/llama-ocr2-b11913-20261109/llama-ocr2-b11913-20261109-linux-x64.zip",
        sha256: "8c8386785f04effdec71bdb9c096104e7253a2204dfb6037681125557c3a93bf",
        exe: "llama-server",
        managed: OCR2,
    },
];

const WINDOWS_X64: &[ToolPin] = &[
    ToolPin {
        name: "pandoc",
        url: "https://github.com/jgm/pandoc/releases/download/3.10/pandoc-3.10-windows-x86_64.zip",
        sha256: "bb808d00fd58762299d64582a9b4c3e4b106cd929e62c5f19bcdcb496f1e54ae",
        exe: "pandoc.exe",
        managed: None,
    },
    ToolPin {
        name: "pdftoppm",
        url: "https://github.com/oschwartz10612/poppler-windows/releases/download/v26.02.0-0/Release-26.02.0-0.zip",
        sha256: "993e4a94376ed712fafc7058d724ea0b943d118bbd2305cd9ed55174eb85cda5",
        exe: "pdftoppm.exe",
        managed: None,
    },
    LLAMA_PINS[0],
];

const MACOS_ARM64: &[ToolPin] = &[
    ToolPin {
        name: "pandoc",
        url: "https://github.com/jgm/pandoc/releases/download/3.10/pandoc-3.10-arm64-macOS.zip",
        sha256: "d9cad01d96ae774a0dc8c8c45bb1ad3e4c5ff2cc2e24f45958f5f9b7974aee34",
        exe: "pandoc",
        managed: None,
    },
    LLAMA_PINS[1],
];

const MACOS_X64: &[ToolPin] = &[
    ToolPin {
        name: "pandoc",
        url: "https://github.com/jgm/pandoc/releases/download/3.10/pandoc-3.10-x86_64-macOS.zip",
        sha256: "6334f4d9af7c9e37e761dfad56fa5507685f6d29724ebf31c4be6d5c654a3161",
        exe: "pandoc",
        managed: None,
    },
    LLAMA_PINS[2],
];

// Compile-time target selection, but every initializer is type-checked on every
// host (including under cfg(test)). Do not offer x64 binaries to Windows ARM.
pub(super) const PINS: &[ToolPin] = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    WINDOWS_X64
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    MACOS_ARM64
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    MACOS_X64
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    &[LLAMA_PINS[3]]
} else {
    &[]
};
