const assert = require("node:assert/strict");
const { test } = require("node:test");
const fs = require("node:fs");
const path = require("node:path");
const { bindSettingsChrome, bindOverlayEscape } = require("../ui/window-controls.js");

const action = (type, node, fields = {}) => {
  const event = Object.assign(new Event(type, { cancelable: true }), fields);
  node.dispatchEvent(event);
  return event;
};
const next = () => new Promise(setImmediate);
function settings(invoke) {
  const [dragRegion, minimizeButton, closeButton] = Array.from({ length: 3 },
    () => new EventTarget());
  const status = { textContent: "" };
  const calls = [];
  const dispose = bindSettingsChrome({
    dragRegion, minimizeButton, closeButton, status,
    invoke(command, arg) { calls.push([command, arg]); return invoke?.(arg); },
  });
  return { dragRegion, minimizeButton, closeButton, status, calls, dispose };
}
const mouse = { button: 0, isPrimary: true, pointerType: "mouse" };

test("native button click invokes only its scoped action; pending guard and dispose", async () => {
  const c = settings();
  action("click", c.minimizeButton);
  action("click", c.closeButton);
  await next();
  action("click", c.closeButton);
  await next();
  c.dispose();
  action("click", c.minimizeButton);
  assert.deepEqual(c.calls, [
    ["plugin:settings-chrome|window_action", { action: "minimize" }],
    ["plugin:settings-chrome|window_action", { action: "close" }],
  ]);
});

test("drag starts only from primary left mouse in the dedicated noninteractive slot", () => {
  const c = settings();
  for (const bad of [{ button: 2 }, { pointerType: "touch" }, { isPrimary: false }]) {
    assert.equal(action("pointerdown", c.dragRegion, { ...mouse, ...bad }).defaultPrevented, false);
  }
  c.dragRegion.closest = () => ({}); // Model a descendant carrying a no-drag marker.
  assert.equal(action("pointerdown", c.dragRegion, mouse).defaultPrevented, false);
  c.dragRegion.closest = () => null;
  assert.equal(action("pointerdown", c.minimizeButton, mouse).defaultPrevented, false);
  assert.equal(action("pointerdown", c.dragRegion, mouse).defaultPrevented, true);
  assert.deepEqual(c.calls, [["plugin:settings-chrome|window_action", { action: "drag" }]]);
});

test("command denial reports an accessible message without another window action", async () => {
  const c = settings(() => Promise.reject(new Error("Injected denial")));
  action("click", c.closeButton);
  await next();
  assert.match(c.status.textContent, /đóng/i);
  assert.equal(c.calls.length, 1);
});

function overlay(view = "composer") {
  const keyRoot = new EventTarget();
  const calls = [];
  const state = Object.freeze({ draft: "draft", requestPending: true });
  const dispose = bindOverlayEscape({ keyRoot, getView: () => view, notify: s => calls.push(s) });
  const key = (fields = {}, cancelled = false) => {
    const ev = Object.assign(new Event("keydown", { cancelable: true }), {
      key: "Escape", ...fields,
    });
    if (cancelled) ev.preventDefault();
    keyRoot.dispatchEvent(ev);
    return ev;
  };
  return { keyRoot, key, calls, state, dispose };
}

test("Escape goes back in composer, closes rail, ignores hidden; controller is unchanged", () => {
  const composer = overlay();
  assert.equal(composer.key().defaultPrevented, true);
  assert.deepEqual(composer.calls, ["back"]);
  assert.deepEqual(composer.state, { draft: "draft", requestPending: true });
  const rail = overlay("rail");
  assert.equal(rail.key().defaultPrevented, true);
  assert.deepEqual(rail.calls, ["close"]);
  const hidden = overlay("hidden");
  assert.equal(hidden.key().defaultPrevented, false);
  assert.deepEqual(hidden.calls, []);
});

test("Escape respects IME, native controls, repeats, modifiers, and active handlers", () => {
  const c = overlay();
  for (const bad of [{ key: "Enter" }, { repeat: true }, { isComposing: true }, { keyCode: 229 },
      { shiftKey: true }, { ctrlKey: true }, { altKey: true }, { metaKey: true }]) {
    assert.equal(c.key(bad).defaultPrevented, false);
  }
  c.key({}, true);
  c.keyRoot.closest = () => ({});
  assert.equal(c.key().defaultPrevented, false);
  c.keyRoot.closest = () => null;
  action("compositionstart", c.keyRoot);
  assert.equal(c.key().defaultPrevented, false);
  action("compositionend", c.keyRoot);
  c.dispose();
  assert.equal(c.key().defaultPrevented, false);
  assert.deepEqual(c.calls, []);
});

test("capability grants only local Settings access to the fixed command", () => {
  const get = file => fs.readFileSync(path.join(__dirname, "../", file), "utf8");
  const cap = JSON.parse(get("capabilities/settings-caption.json"));
  assert.deepEqual(cap.windows, ["settings"]);
  assert.equal(cap.local, true);
  assert.equal(cap.remote, undefined);
  assert.deepEqual(cap.permissions, ["settings-chrome:allow-window-action"]);
  assert.match(get("src/settings_chrome.rs"), /window\.label\(\) != "settings"/);
});
