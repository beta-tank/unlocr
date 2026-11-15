# Developing and Building unlocr for Windows

**Current PDF layout export validation:** see
[PDF_LAYOUT_EXPORT_VALIDATION.md](PDF_LAYOUT_EXPORT_VALIDATION.md) for the
November 15, 2026 integrated-feature checks, font-notice packaging verification,
Rust 1.99 requirement, and final artifact hashes. That report supersedes the
historical test counts and artifact hashes below for the current feature build.

Instructions for the current **v0.3.2** working tree; environment verified on
**November 12, 2026**. The version comes from `[workspace.package].version` in the
root `Cargo.toml`. Building the current changes locally does not require changing
the version, creating a tag, or running `release.sh`.

This guide covers three independent outcomes:

1. The full automated test suite on Linux/WSL, including the GUI crate and PDF fixtures.
2. Cross-compiling for Windows x64 MSVC and packaging with NSIS on Linux.
3. A native Windows build and a separate OCR check using a real model.

Successful compilation or mock tests do not verify that the Windows GUI runs or
that OCR quality is satisfactory.

## 1. What Is Already Installed in the Current WSL Environment

Selected tool versions, apt packages, SDK directories, and only the
cross-compilation variables were checked; a full environment dump is not needed
for diagnostics.

| Component | Verified state |
| --- | --- |
| OS | Debian 13 (trixie), x86_64, WSL2; kernel `6.18.33.2-microsoft-standard-WSL2` |
| Rust | rustc/cargo 1.99.1; rustfmt and clippy installed |
| Rust targets | `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` |
| Node | v26.13.0 via nvm; `npm` and `npx` available; tests require Node >=22 |
| Linux build deps | `build-essential`, `pkg-config`, `curl`, `file`, `git`, `python3`, and all GUI development packages from the next section installed |
| Windows toolchain | LLVM 19: `clang-cl`, `lld-link`, `llvm-lib`, `llvm-rc` in `/usr/lib/llvm-19/bin` |
| Microsoft headers/libs | Prepared `/opt/windows-sdk/{crt,sdk}` tree; SDK includes `10.0.26100` |
| NSIS | `makensis` 3.11 installed |
| Tauri CLI | Version 2.12.4; commands below are pinned to `@2.12.4` for reproducibility |
| PDF test coverage | `poppler-utils` (`pdftoppm`, `pdfinfo`) and `qpdf` successfully installed via apt; fixture operations executed in the final test run |
| Additional tools | `xwin`, `pandoc`, `wine` not found in PATH |

The following command has already completed successfully in the main session:

```bash
# CWD: repository root
cargo build --workspace --release --locked --target x86_64-pc-windows-msvc
```

The subsequent NSIS packaging step from section 5 also completed successfully
(exit code 0). Final checks and hashes are listed below. This verification did
not run the EXEs, Windows tests, or Wine.

### Final Results and Artifacts

Results from the main session after installing Poppler/qpdf:

| Check | Result |
| --- | --- |
| `cargo test --workspace --locked` | **PASSED: 181**; including actual Poppler/qpdf fixture operations, with none of the previous skips caused by missing tools |
| `cargo doc --workspace --no-deps --locked` | **PASSED** |
| `node --test gui/tests/*.test.mjs` | **PASSED: 7/7** |
| Windows release workspace build | **PASSED**, command above |
| NSIS, Tauri CLI 2.12.4 | **PASSED**, exit code 0; installer **2.70 MiB** |

Paths are relative to the repository root; SHA256 hashes of the final files:

| Artifact | SHA256 |
| --- | --- |
| `target/x86_64-pc-windows-msvc/release/unlocr.exe` | `aecdcc118572a0f972ac37dce5b4d4a6d831e1ef5f5bd12e7188a034a0a4a2b5` |
| `target/x86_64-pc-windows-msvc/release/unlocr-gui.exe` | `ce27c6b91f1dd120e54fea289f86af1f9f02cb6a760e605c7e1e698367587d63` |
| `target/x86_64-pc-windows-msvc/release/bundle/nsis/unlocr_0.3.2_x64-setup.exe` | `ae3bde328f8c3c570352ab0b3ed51b82a2ef19c34e75a211db31a920fdf83888` |

Hashes were updated after the Enhanced repetition protection fix: a negative
DRY window is no longer sent over HTTP. After the fix, the workspace suite of
**184 tests** (111 core + 13 CLI + 60 GUI), Clippy, and 7 Node tests all passed.

Tauri modifies the GUI EXE during bundle patching: its final hash above differs
from the hash produced by `cargo build` alone. Verify files **after packaging
has finished**. The installer is **unsigned**; Tauri issued a warning during
cross-packaging. Native Windows execution and a real OCR smoke test have not yet
been verified.

## 2. What to Install for the Full Linux/WSL Test Suite

The following installation has already completed successfully in **this prepared
environment** and does not need to be repeated. For an environment that is still
missing the PDF tools:

```bash
sudo apt-get update
sudo apt-get install -y poppler-utils qpdf
```

For a new Debian/WSL environment, the full set of system dependencies is:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential pkg-config curl file git python3 ca-certificates \
  libdbus-1-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev \
  poppler-utils qpdf
```

Linux GUI libraries are required for host builds and tests of `unlocr-gui`, even
when no application window is opened. Automated unit/stub tests do not require
a model or a running `llama-server`.

Install Rust stable via [rustup](https://rustup.rs/) if it is not already
installed; open a new shell afterward. Then run:

```bash
rustup toolchain install stable
rustup default stable
rustup component add rustfmt clippy
rustup target add x86_64-pc-windows-msvc
rustc --version
cargo --version
```

Node **version 22 or later** is required, along with npm/npx. The current
environment already has a suitable Node version. On a new machine, you can use
[nvm](https://github.com/nvm-sh/nvm) and run `nvm install 22` and `nvm use 22`
after installing it. Do not rely on the `nodejs` version in an arbitrary old
Debian repository: check `node --version`.

The frontend is static (`gui/src`), with no bundler or project `package.json`:
**running `npm install` in the project is not required**. The `npx` commands below
are used only for the Tauri CLI.

Check prerequisites before running tests:

```bash
node --version
python3 --version
pdftoppm -v
pdfinfo -v
qpdf --version
pkg-config --modversion dbus-1 gtk+-3.0 webkit2gtk-4.1 \
  ayatana-appindicator3-0.1 librsvg-2.0
```

**Poppler and qpdf are required to fully execute the existing PDF tests.**
Some tests return early if a tool is missing: Cargo reports `ok` rather than
`ignored`, even though rasterization or encrypted PDFs were not tested.
`--nocapture` reveals the `skipping` messages; an “all tests passed” summary
alone does not prove that no such skips occurred.

`pandoc` is an optional runtime dependency used only for exporting Markdown
from the GUI to DOCX/ODT/RTF/HTML/TXT (`sudo apt-get install pandoc`). It is not
required for OCR, compilation, or the main automated test suite.

## 3. Automated Checks for the Current Working Tree

Run all commands in this section **from the repository root**, for example
`/home/beta/dev/repos/unlocr`. Run them sequentially and check each command's
exit code. `--workspace` includes the GUI; plain `cargo test` at the root tests
only the root package. `--locked` prevents updates to `Cargo.lock` but allows
downloading dependencies that are already locked.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked -- --nocapture
cargo doc --workspace --no-deps --locked
cargo build --workspace --locked
node --test gui/tests/*.test.mjs
```

If formatting needs fixing, run `cargo fmt --all`, review the diff, and repeat
the check. The JS suite uses DOM/invoke mocks, not a Windows webview.

Check the syntax of **all first-party ES modules**, test `.mjs` files, and the
first-party classic i18n script (excluding vendored third-party libraries):

```bash
# CWD: repository root
python3 - <<'PY'
from pathlib import Path
import subprocess

modules = sorted(Path('gui/src').glob('*.js'))
modules += sorted(Path('gui/tests').rglob('*.mjs'))
assert modules, 'No JS modules found: check CWD'
for path in modules:
    with path.open('rb') as source:
        subprocess.run(['node', '--input-type=module', '--check'],
                       stdin=source, check=True)
    print('syntax OK:', path)
subprocess.run(['node', '--check', 'gui/src/assets/i18n.js'], check=True)
PY
```

First-party frontend ES modules currently reside directly in `gui/src/*.js`;
`gui/src/assets` also contains third-party classic scripts. Extend the list above
when adding a new directory of first-party modules.

Check localization JSON files for syntax, duplicate keys, string values,
matching keys with `en.json`, and the file format used by the GUI:

```bash
# CWD: repository root
python3 - <<'PY'
import json
from pathlib import Path

def unique(pairs):
    result = {}
    for key, value in pairs:
        assert key not in result, f'Duplicate key: {key}'
        result[key] = value
    return result

root = Path('gui/src/locales')
reference = json.loads((root / 'en.json').read_text(encoding='utf-8'),
                       object_pairs_hook=unique)
for path in sorted(root.glob('*.json')):
    text = path.read_text(encoding='utf-8')
    data = json.loads(text, object_pairs_hook=unique)
    assert isinstance(data, dict), path
    assert all(isinstance(v, str) for v in data.values()), path
    assert data.keys() == reference.keys(), f'Key mismatch: {path}'
    assert text == json.dumps(data, ensure_ascii=False, indent=2,
                              sort_keys=True) + '\n', f'Format: {path}'
    print('locale OK:', path)
PY
```

## 4. Reproducing the Windows MSVC Toolchain on Linux

### LLVM 19 and Microsoft SDK

PATH and target-specific variables are already configured in the current shell.
For a fresh Debian 13 environment:

```bash
sudo apt-get install -y clang-19 lld-19 llvm-19 nsis
export PATH="/usr/lib/llvm-19/bin:$PATH"
clang-cl --version
lld-link --version
command -v llvm-lib llvm-rc makensis
```

MinGW is not a substitute for this MSVC configuration. Microsoft CRT/SDK headers
and import libraries are required. The existing `/opt/windows-sdk` does not need
to be downloaded again. On a new machine, use
[xwin](https://github.com/Jake-Shadle/xwin):

```bash
# CWD: any directory outside the repository, such as $HOME
cargo install xwin --locked
sudo install -d -o "$(id -un)" -g "$(id -gn)" /opt/windows-sdk
xwin --accept-license splat --output /opt/windows-sdk
```

**`--accept-license` explicitly accepts Microsoft's licenses for the downloaded
components.** Read the applicable terms before running it. `splat` downloads and
extracts the components and applies filename case fixes for case-sensitive Linux
filesystems. The command follows the upstream CLI; xwin is not installed here
and was not rerun. Instead of `cargo install`, you can use a suitable prebuilt
Linux binary from xwin Releases.

By default, xwin uses x86_64 desktop and the current CRT/SDK from the manifest.
To reproduce specific SDK versions, record the xwin version, manifest, and
the `--manifest`, `--sdk-version`, and `--crt-version` options from `xwin --help`.
`Cargo.lock` does not pin these external components. The directory tree shown
uses the standard xwin layout, without `--use-winsysroot-style` or
`--preserve-ms-arch-notation`.

### Exact Exports from the Working Shell

Run these in the same Bash shell that will run Cargo/Tauri. This is the actual
configuration used for the successful build; the target-specific names do not
override the Linux host compiler:

```bash
export PATH="/usr/lib/llvm-19/bin:$PATH"
export CC_x86_64_pc_windows_msvc=clang-cl
export CXX_x86_64_pc_windows_msvc=clang-cl
export AR_x86_64_pc_windows_msvc=llvm-lib
export CFLAGS_x86_64_pc_windows_msvc='--target=x86_64-pc-windows-msvc -Wno-unused-command-line-argument /vctoolsdir /opt/windows-sdk/crt /winsdkdir /opt/windows-sdk/sdk'
export CXXFLAGS_x86_64_pc_windows_msvc="$CFLAGS_x86_64_pc_windows_msvc"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=lld-link
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS='-Lnative=/opt/windows-sdk/crt/lib/x86_64 -Lnative=/opt/windows-sdk/sdk/lib/um/x86_64 -Lnative=/opt/windows-sdk/sdk/lib/ucrt/x86_64'
```

Global `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` are unset in the verified
environment. If they are set in another shell, inspect them: they may override
target-specific Rust flags. Do not export global `CC=clang-cl`/`CXX=clang-cl`
for host builds.

Verify the directory tree and cross-compile:

```bash
test -d /opt/windows-sdk/crt/include
test -d /opt/windows-sdk/sdk/include/um
test -d /opt/windows-sdk/crt/lib/x86_64
test -d /opt/windows-sdk/sdk/lib/um/x86_64
test -d /opt/windows-sdk/sdk/lib/ucrt/x86_64
rustup target list --installed
# CWD: repository root
cargo build --workspace --release --locked --target x86_64-pc-windows-msvc
file target/x86_64-pc-windows-msvc/release/unlocr.exe \
     target/x86_64-pc-windows-msvc/release/unlocr-gui.exe
sha256sum target/x86_64-pc-windows-msvc/release/unlocr.exe \
          target/x86_64-pc-windows-msvc/release/unlocr-gui.exe
```

## 5. Building an NSIS Installer from Linux/WSL

Use the exports from section 4. `makensis` must be a Linux executable in PATH.
Tauri may additionally download its bundler tools; this does not install frontend
npm dependencies. The CLI is pinned to version 2.12.4, which was used for the
successful build.

```bash
# CWD: <repository root>/gui/src-tauri
npx --yes --package @tauri-apps/cli@2.12.4 tauri --version
npx --yes --package @tauri-apps/cli@2.12.4 tauri build \
  --target x86_64-pc-windows-msvc --bundles nsis
```

Request only NSIS here: build MSI/WiX natively on Windows.
`cargo build` creates the EXEs, while the Tauri CLI also packages the installer.
Successful packaging means exit code 0 and a generated setup EXE, not just a
message that Rust compilation has finished.

Artifacts are placed in the **shared root `target`**, not `gui/src-tauri/target`
(unless you explicitly set `CARGO_TARGET_DIR`):

- CLI: `target/x86_64-pc-windows-msvc/release/unlocr.exe`;
- GUI: `target/x86_64-pc-windows-msvc/release/unlocr-gui.exe`;
- NSIS: `target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe`.

```bash
# CWD: repository root, after successful packaging
file target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe
sha256sum target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe
```

Save the hashes alongside the build results. A local installer's hash serves
as a transfer checksum, not a publisher signature.

## 6. Native Build on Windows x64

Install:

- Git and Rust stable **MSVC** via rustup;
- Visual Studio 2022 / Build Tools 2022 with the **Desktop development with C++**
  workload, MSVC x64/x86 tools, and the Windows 10 or Windows 11 SDK;
- Microsoft Edge **WebView2 Runtime** to run the Tauri GUI;
- Node.js >=22 with npm/npx; Python 3 for the checks in section 3;
- Tauri CLI v2. The CLI downloads NSIS/WiX bundler tools as needed;
  building an MSI with WiX requires the native Windows workflow.

In a new PowerShell session (use Developer PowerShell for VS 2022 if MSVC cannot
be found):

```powershell
# CWD: repository root
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup default stable-x86_64-pc-windows-msvc
rustup component add rustfmt clippy
cargo install tauri-cli --version '^2' --locked
cargo tauri --version
node --version
cargo build --workspace --release --locked

Set-Location gui/src-tauri
cargo tauri build --bundles nsis,msi -- --locked
```

Without an explicit `--target`, native artifacts are placed under the root in
`target/release/unlocr.exe`, `target/release/unlocr-gui.exe`,
`target/release/bundle/nsis/*-setup.exe`, and `target/release/bundle/msi/*.msi`.
Passing `--target x86_64-pc-windows-msvc` adds a target-triple directory, as in
the Linux cross-build.

```powershell
# CWD: repository root
Get-FileHash target/release/unlocr.exe -Algorithm SHA256
Get-FileHash target/release/unlocr-gui.exe -Algorithm SHA256
Get-ChildItem target/release/bundle/nsis/*.exe, target/release/bundle/msi/*.msi |
  Get-FileHash -Algorithm SHA256
```

The automated Rust/Node checks from section 3 should also be repeated natively:
`cfg(windows)` is tested on Windows itself. For full PDF coverage, install
Windows Poppler (`pdftoppm.exe`, `pdfinfo.exe`) and qpdf in PATH. The Linux
GTK/WebKit apt libraries are not needed here. Run the Bash heredoc blocks from
section 3 in Bash, or copy their Python contents into a local script; in
PowerShell, you can pass the Node glob as follows:
`node --test (Get-ChildItem gui/tests/*.test.mjs).FullName`.

## 7. Separate Real-Model Windows Q8_0 Smoke Test

This check requires a Windows desktop session with WebView2, a built GUI,
a writable model/managed-tools directory, and sufficient RAM and disk space.
Wine is not a compilation prerequisite; Wine is absent from the current WSL
environment, and native Windows execution has not been verified here.

For the **current Unlimited-OCR-2 code**, the source of truth is `src/model/mod.rs`
and `src/tools/mod.rs`, rather than the old Unlimited-OCR/R-SWA instructions:

- GGUF repo: `AtomicChat/Unlimited-OCR-2-GGUF`, revision
  `b2cda9bb25ad9dd5585194a528d66a8f2d068c54`;
- weights `Unlimited-OCR-2-Q8_0.gguf` and projector `mmproj-Unlimited-OCR-2-F16.gguf`;
- managed Windows server from pinned release `llama-ocr2-b11913-20261109`,
  asset `llama-ocr2-b11913-20261109-win-x64.zip`;
- SHA256 of this server archive in the current pin:
  `c66251d4ae7955a77391af17dad1c6836708a621b348423b01f14399e7a61791`;
- Poppler for PDFs; pandoc only when testing exports.

Prefer the built-in model and managed-server downloads, which verify the pinned
SHA256 hashes. An arbitrary `llama-server` from PATH does not prove architecture
support. For manually transferred files, compare `Get-FileHash` against the
current pins/digests in the source, separately for the server archive, weights,
and projector. Downloading multi-gigabyte weights is not part of the unit suite.

Prepare a small reference corpus of PDFs and PNG/JPEG images: regular and small
text, a table, a formula, legitimate repetitions, and a multipage document with
text/table continuations. Save the input SHA256 hashes and expected
transcriptions. Minimum checks:

1. Local / Q8_0 / Auto → Load: successful health check and correct applied snapshot.
2. OCR a PDF with the current defaults, then a page range, an image, and a mixed
   batch; compare Markdown/Text/Raw against the reference.
3. Base/Gundam → explicit Reload; pending/applied states match the actual load.
4. Stop before tokens arrive and during streaming → Run again; then Unload/exit,
   child server termination, and restart.
5. Settings and history persist after restarting; separately test NSIS
   installation/uninstallation.

Record the version/commit and working-tree state, Windows build, installer,
server, and model hashes, selected/applied/effective configuration without API
keys, logs, output, elapsed time, and peak RAM usage. The full W1–W11 matrix,
the separate conditional M1–M6 multi-image document smoke test, and the
DPI/repetition benchmark are described in
[MODEL_CONFIGURATION_V2_VALIDATION.md](MODEL_CONFIGURATION_V2_VALIDATION.md).
These checks cannot be replaced by a successful `cargo test` or installer build.
