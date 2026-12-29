import { IMAGE_EXTENSIONS } from "./formats.js";

const tr = (key, args) => window.unlocrI18n?.t(key, args) || key;

/** Copy the explicit queue without filtering, sorting, or deduplicating pages. */
export function orderedImagePaths(paths) {
  if (!paths.length || paths.some((path) => typeof path !== "string" ||
    !IMAGE_EXTENSIONS.some((ext) => path.toLowerCase().endsWith("." + ext)))) {
    throw new Error(tr("images.onlyImages"));
  }
  return [...paths];
}

export function moveImagePage(paths, index, delta) {
  const next = index + delta;
  if (index < 0 || index >= paths.length || next < 0 || next >= paths.length) return index;
  [paths[index], paths[next]] = [paths[next], paths[index]];
  return next;
}

/** Returns a new ordered list on confirmation; closing never changes the queue. */
export function assembleImageDocument(paths) {
  const ordered = orderedImagePaths(paths);
  const dialog = document.getElementById("imageDocumentDialog");
  const list = document.getElementById("imageDocumentPages");
  let focusAfterMove = null;
  function render() {
    list.replaceChildren();
    ordered.forEach((path, index) => {
      const row = document.createElement("li");
      const label = document.createElement("span");
      label.textContent = path;
      row.append(label);
      for (const [delta, key] of [[-1, "images.up"], [1, "images.down"]]) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "btn";
        button.textContent = tr(key);
        button.setAttribute("aria-label", tr(key) + ": " + path);
        button.disabled = index + delta < 0 || index + delta >= ordered.length;
        button.addEventListener("click", () => {
          focusAfterMove = moveImagePage(ordered, index, delta);
          render();
        });
        row.append(button);
      }
      // A focusable row preserves the moved page's keyboard position at either end.
      row.tabIndex = -1;
      list.append(row);
    });
    if (focusAfterMove !== null) list.children[focusAfterMove]?.focus();
  }
  render();
  dialog.returnValue = "cancel";
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => {
      resolve(dialog.returnValue === "recognize" ? ordered : null);
    }, { once: true });
    dialog.showModal();
  });
}
