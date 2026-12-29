import assert from "node:assert/strict";
import { test } from "node:test";
globalThis.window = { unlocrI18n: { t: (key) => key } };
const { orderedImagePaths, moveImagePage, assembleImageDocument } = await import("../src/image_document.js");

test("explicit assembly preserves b,a order and duplicates and rejects mixed PDFs", () => {
  const queue = ["b.png", "a.jpg", "b.png"];
  const ordered = orderedImagePaths(queue);
  assert.deepEqual(ordered, queue);
  moveImagePage(ordered, 1, -1);
  assert.deepEqual(ordered, ["a.jpg", "b.png", "b.png"]);
  assert.deepEqual(queue, ["b.png", "a.jpg", "b.png"], "assembly must not mutate the ordinary queue");
  assert.equal(moveImagePage(ordered, 0, -1), 0);
  assert.throws(() => orderedImagePaths([]));
  assert.throws(() => orderedImagePaths(["a.png", "source.pdf"]));
});

class Element {
  children = [];
  listeners = {};
  append(...items) { this.children.push(...items); }
  replaceChildren() { this.children = []; }
  setAttribute() {}
  addEventListener(name, handler) { this.listeners[name] = handler; }
  focus() { this.focused = true; }
  showModal() { this.opened = true; }
}

test("confirmation dialog's up/down controls determine submitted order; Cancel returns no container", async () => {
  const dialog = new Element(), list = new Element();
  globalThis.document = { getElementById: (id) => id === "imageDocumentDialog" ? dialog : list,
    createElement: () => new Element() };
  const queue = ["b.png", "a.png"];
  const pending = assembleImageDocument(queue);
  assert.ok(dialog.opened);
  assert.equal(list.children[0].children[0].textContent, "b.png");
  assert.equal(list.children[0].children[1].disabled, true);
  list.children[0].children[2].listeners.click(); // Move b down.
  assert.equal(list.children[0].children[0].textContent, "a.png");
  assert.ok(list.children[1].focused);
  list.children[1].children[1].listeners.click(); // Move b up again.
  dialog.returnValue = "recognize";
  dialog.listeners.close();
  assert.deepEqual(await pending, ["b.png", "a.png"]);
  assert.deepEqual(queue, ["b.png", "a.png"]);
  const cancelled = assembleImageDocument(queue);
  dialog.listeners.close();
  assert.equal(await cancelled, null);
});
