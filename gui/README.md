# unlocr GUI

The [desktop app in this fork](../README.md#what-changed-in-this-fork) runs
Unlimited-OCR-2 and can save a searchable PDF alongside the recognized text.

## Workspace and PDF export

1. Import a PDF or image in **Workspace**. Model cache and system checks run in
   the background at startup. Choose a quantization under **Processing → Quant**
   and click **Load model**.
2. Select **Result format**. To keep the detected page layout, enable
   **Also save a PDF with restored layout** and click **Run OCR**.
3. Open **Markdown review → OCR results → Open layout PDF**. Check the warnings
   for any approximations in the PDF.

Already have layout JSON or raw OCR markup? Open **Create PDF** in the sidebar
to export it without loading a model. See the [PDF guide](../docs/PDF_LAYOUT_EXPORT.md)
for source images, tables, formulas and re-export.

### Stopping a run and managing notifications

- During recognition, **Run OCR** changes to **Stop**. You can also stop from
  the progress window. This cancels the current request and stops the batch.
  The model stays loaded for the next run. Choose **Unload** to free memory.
- Click a popup or focus it and press **Enter** or **Space** to dismiss it.
  Progress updates won't reopen it. Disable popups under **Settings → Toast
  notifications**. The change applies immediately and persists across restarts.

## Keyboard Shortcuts (Accessibility & Productivity)

To make the app accessible to blind, visually impaired, and keyboard-only users, the following global keyboard shortcuts are supported throughout the application.

### Cross-Platform Keys Mapping
The app automatically adapts keyboard shortcuts to match standard operating system conventions:
*   **Command vs. Control**: Shortcuts using **`Cmd`** (Command key `⌘`) on macOS automatically translate to **`Ctrl`** (Control key) on Windows and Linux.
*   **Option vs. Alt**: Shortcuts using **`Alt`** on Windows and Linux map to the **`Option`** (⌥) key on macOS.

### View Navigation

Press these shortcuts (using **`Alt`** / **`Option`**) to switch between views instantly:

| Shortcut | Action | Description |
| :--- | :--- | :--- |
| **`Alt + W`** | Switch to **Workspace** | Focuses the main file input and control dashboard. |
| **`Alt + L`** | Switch to **Library** | Views past OCR jobs and history. |
| **`Alt + B`** | Switch to **Workflow Board** | Views active/completed runs in Kanban columns. |
| **`Alt + R`** | Switch to **Markdown Review** | Opens the markdown editor to edit completed runs. |
| **`Alt + S`** | Switch to **Settings** | Modifies model cache folders, custom configurations, and limits. |

### Document & Model Operations

These shortcuts execute actions directly. Note that native menu bar shortcuts use the standard platform modifier (`Ctrl` on Windows/Linux, `Cmd ⌘` on macOS).

| Shortcut | Menu Location | Action | Description |
| :--- | :--- | :--- | :--- |
| **`Cmd/Ctrl + O`** | `File > Load PDF...` | **Load PDF / Image** | Opens the native OS file picker to select a PDF/image. *(Note: **`Alt + I`** also works on Workspace/Board views).* |
| **`Cmd/Ctrl + M`** | `File > Load Model` | **Load Model** | Warm-loads the selected OCR GGUF/model. |
| **`Cmd/Ctrl + Shift + U`** | `File > Unload Model` | **Unload Model** | Unloads the model from memory to free system RAM. |
| **`Cmd/Ctrl + Enter`** | *N/A* | **Run OCR / Stop** | Activates the run button in Workspace or Board. **`Alt + Enter`** also works outside text fields. |
| **`Alt + M`** | *N/A* | **Focus Editor** | Shifts focus directly inside the Markdown text area (Markdown Review view). |
| **`Alt + N`** | *N/A* | **Toggle Notifications** | Opens/closes the notification panel dropdown in the top bar. |

While editing text, **Alt** shortcuts are disabled. **Cmd/Ctrl + Enter** still
activates the run button in Workspace or Board.

---

## Build & Run

Install the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/)
and the CLI (`cargo install tauri-cli --version "^2" --locked`). Run the following
commands from `gui/`. The frontend uses plain HTML and JavaScript.

### Development Mode
Runs the application with hot-reloading for frontend modifications:
```bash
cargo tauri dev
```

### Production Build
Bundles the application into native installers for your host OS (DMG/App on macOS, MSI/EXE on Windows, DEB/RPM on Linux):
```bash
cargo tauri build
```

### Syntax Validation
A fast syntax check for frontend JavaScript scripts:
```bash
node --check src/main.js
```
