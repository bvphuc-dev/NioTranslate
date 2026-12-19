const assert = require("node:assert/strict");
const { test } = require("node:test");
const fs = require("node:fs");
const path = require("node:path");
const { bindSettingsTheme } = require("../ui/settings-theme.js");

function setup(initialTheme) {
  const page = { dataset: {} };
  const select = Object.assign(new EventTarget(), { value: "", mockFocused: true });
  const overlay = { dataset: { theme: "light" } };
  const profile = Object.freeze({ theme: initialTheme, unsavedDraft: "local draft" });
  const dispose = bindSettingsTheme({ page, select, initialTheme: profile.theme });
  const choose = value => {
    select.value = value;
    select.dispatchEvent(new Event("change"));
  };
  return { page, select, choose, overlay, profile, dispose };
}

test("saved dark and light both initialize matching page and select", () => {
  for (const theme of ["dark", "light"]) {
    const c = setup(theme);
    assert.equal(c.page.dataset.theme, theme);
    assert.equal(c.select.value, theme);
  }
});

test("unknown preference defaults to dark; no invalid state is applied", () => {
  for (const value of [undefined, "", "system", null]) {
    const c = setup(value);
    assert.equal(c.page.dataset.theme, "dark");
    assert.equal(c.select.value, "dark");
  }
});

test("repeat preview changes replace only the single page attribute", () => {
  const c = setup("dark");
  for (const setting of ["light", "dark", "light", "dark"]) {
    c.choose(setting);
    assert.deepEqual(c.page.dataset, { theme: setting });
  }
  assert.deepEqual(c.overlay.dataset, { theme: "light" });
  assert.deepEqual(c.profile, { theme: "dark", unsavedDraft: "local draft" });
  assert.equal(c.select.mockFocused, true);
});

test("remount/dispose leaves neither stale listeners nor cross-window state", () => {
  const first = setup("dark");
  const second = setup("light");
  first.dispose();
  first.choose("light");
  assert.equal(first.page.dataset.theme, "dark");
  second.choose("dark");
  assert.equal(second.page.dataset.theme, "dark");
  assert.equal(second.profile.theme, "light");
});

const css = fs.readFileSync(path.join(__dirname, "../ui/settings-theme.css"), "utf8");
function tokens(selector) {
  const start = css.indexOf(selector + " {");
  assert.ok(start >= 0, selector);
  const block = css.slice(start, css.indexOf("}", start));
  return Object.fromEntries(Array.from(block.matchAll(/--prefs-([\w-]+): (#[a-f\d]{6});/gi),
    ([, key, color]) => [key, color]));
}
function luminance(hex) {
  const rgb = hex.slice(1).match(/.{2}/g).map(pair => {
    const s = parseInt(pair, 16) / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
}
function contrast(a, b) {
  const x = luminance(a), y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

for (const theme of ["light", "dark"]) {
  test(theme + " palette keeps text, form outlines and buttons readable", () => {
    const shared = tokens("#app .settings-page[data-theme]");
    const palette = theme === "dark" ? {
      ...shared, ...tokens('#app .settings-page[data-theme="dark"]'),
    } : shared;
    for (const [fg, bg, minimum] of [
      ["ink", "page", 4.5], ["ink", "card", 4.5], ["muted", "card", 4.5],
      ["ink", "control", 4.5], ["muted", "control", 4.5],
      ["note-text", "note-bg", 4.5], ["error", "card", 4.5],
      ["action-text", "action", 4.5], ["focus", "card", 3],
      ["line", "control", 3], ["focus", "page", 3],
    ]) {
      assert.ok(contrast(palette[fg], palette[bg]) >= minimum,
        `${fg}/${bg} below ${minimum}:1 (${contrast(palette[fg], palette[bg]).toFixed(2)})`);
    }
  });
}
