# Packaging unlocr

`unlocr` ships a Rust CLI and a Tauri desktop GUI. OCR tools and weights are
resolved at runtime rather than bundled in the application:

| Dep | Binary | Debian/Ubuntu | Fedora/RHEL | macOS | Windows |
|-----|--------|---------------|-------------|-------|---------|
| poppler | `pdftoppm` | `poppler-utils` | `poppler-utils` | `brew install poppler` | scoop `poppler` |
| patched llama.cpp b11913 + OCR2 patch | `llama-server` | managed x64 download | managed x64 download | managed x64; arm64 unavailable | managed x64 download |
| pandoc (optional GUI export) | `pandoc` | recommended package | recommended package | cask dependency / download | GUI download |

`poppler-utils` is a declared package dependency in the .deb and .rpm.
`llama-server` is not a distro dependency. The current source is llama.cpp b11913
(`7aca0d2ea8d92b56911233b822db01f9fbb1ae50`) plus
[`llama/unlimited-ocr2.patch`](../llama/unlimited-ocr2.patch), built by
[`build-llama-ocr2.yml`](../.github/workflows/build-llama-ocr2.yml). Stock
Homebrew/scoop/apt builds and the historical OCR1 PR #24975/R-SWA build are not
substitutes. Older installer/post-install hints may mention generic llama.cpp;
use the pinned OCR2 build instructions instead. Packaging scripts are separate
from runtime compatibility checks.

Pins and identity metadata live in `src/tools/pins.rs`, currently selecting
`llama-ocr2-b11913-20261109` from `beta-tank/unlocr`. Published Linux/Windows/macOS
x64 builds are CPU builds. **macOS arm64's asset is unpublished and its digest is
a zero placeholder**: it is not downloadable or supported managed inference.
Application packages targeting arm64 do not change that limitation. A compatible
external build can be supplied as an unverified override; see [build notes](../llama/README.md).

Managed caches are versioned by release/patch/archive digest and verify the
manifest, retained pinned ZIP and extracted executable. Never copy an old OCR1
executable into the new cache or treat a bare binary's version as compatibility
evidence. Model weights are `AtomicChat/Unlimited-OCR-2-GGUF` at the revision in
`src/model/mod.rs`; full remote weights are `baidu/Unlimited-OCR-2`.

Models/tools default to the executable directory (which must be writable), with
`--model-dir` providing an override. Installation in a read-only system path may
therefore require a writable override. Settings/history/previews remain per-user.

**Inference acceptance is still blocked** for all profiles; Auto uses Pages.
Explicit Document/Windowed are experimental. Publishing or launching a package is
not OCR2 inference validation; see [protocol evidence](../docs/OCR2_PROTOCOL_VALIDATION.md).

## Build targets (Makefile, repo root)

```bash
make build      # cargo release build
make test       # cargo test
make install    # install to $PREFIX/bin (default /usr/local, honors DESTDIR)
make uninstall
make deb        # -> dist/unlocr_<version>_<arch>.deb   (needs dpkg-deb)
make rpm        # -> dist/unlocr-<version>-1.<arch>.rpm  (needs rpmbuild)
make dist       # -> dist/unlocr-<version>-<os>-<arch>.tar.gz
make release    # tag v<version> + push -> triggers the release workflow
make clean
```

## Per-OS install

- macOS / Linux: `./install.sh` (builds, installs to `/usr/local/bin`, checks deps).
  Override target: `PREFIX=$HOME/.local ./install.sh`.
- Windows: `powershell -ExecutionPolicy Bypass -File packaging\windows\install.ps1`
  (builds, installs to `%LOCALAPPDATA%\Programs\unlocr`, adds to PATH, pulls deps via scoop).

## Uninstall

- macOS / Linux: `./uninstall.sh` removes the binary **and** the model cache
  (`PREFIX=...` to match a non-default install).
- Windows: `packaging\windows\uninstall.ps1` removes the binary, strips PATH, and
  deletes the cache.
- `make uninstall` and removing a `.deb`/`.rpm` delete the **binary only** by
  design: package removal must never destroy user data (the multi-GB model cache).

## Releasing

`./release.sh` (or `make release`) tags `v<version>` from `Cargo.toml` and
pushes it. The push triggers `.github/workflows/release.yml`, which builds a
native binary on each runner and attaches them to the GitHub Release:

| Target | Runner | Artifact |
|--------|--------|----------|
| aarch64-apple-darwin | macos-14 | `unlocr-<ver>-aarch64-apple-darwin.tar.gz` |
| x86_64-apple-darwin | macos-15-intel | `unlocr-<ver>-x86_64-apple-darwin.tar.gz` |
| x86_64-unknown-linux-musl | ubuntu-latest | `unlocr-<ver>-x86_64-unknown-linux-musl.tar.gz` |
| x86_64-pc-windows-msvc | windows-latest | `unlocr-<ver>-x86_64-pc-windows-msvc.zip` |

The CLI Linux build uses musl (rustls, no system OpenSSL). External rasterizer and
engine binaries still have their own OS/runtime requirements. Follow
[the release gates](../docs/RELEASE.md) before bumping the single workspace version
and tagging; that checklist also governs immutable engine pins and inference claims.

## apt/yum repo distribution

The `.deb` and `.rpm` are standalone; users install with `apt install ./x.deb`
or `dnf install ./x.rpm`. To serve from a repo:

- deb: drop into a `reprepro`/`aptly` repo.
- rpm: `createrepo_c` over a dir, ship a `.repo` file pointing at it.

Building each native package needs its native toolchain (`dpkg-deb` on Debian,
`rpmbuild` on Fedora/RHEL). Cross-arch packages need the binary built for that
arch (cross-compile or build on that arch); the scripts just wrap whatever
binary `make build` produced.

## Desktop installers

`release-gui.yml` builds Tauri desktop bundles, including Windows MSI, macOS DMG,
and Linux AppImage/deb/rpm. The PowerShell script is a separate CLI installation
path. Packaging/signing and OCR2 inference support are distinct release concerns;
macOS bundles are currently unsigned/unnotarized. Consult `docs/RELEASE.md` for
current distribution limits.
