const assert = require("node:assert/strict");
const { test } = require("node:test");
const { bindComposerEnter } = require("../ui/composer-keys.js");

function setup(options = {}) {
  const flags = { active: true, busy: false, ...options };
  const calls = [];
  const form = {
    isConnected: true,
    requestSubmit() {
      calls.push(textarea.value);
      // Mirror the production handler: lock synchronously before awaiting.
      flags.busy = true;
    },
  };
  const textarea = Object.assign(new EventTarget(), {
    value: "  first line\nsecond line  ", disabled: false, readOnly: false, form,
  });
  const dispose = bindComposerEnter({
    textarea, form, isActive: () => flags.active, isBusy: () => flags.busy,
  });
  const signal = type => textarea.dispatchEvent(new Event(type));
  const key = (fields = {}, cancelFirst = false) => {
    const event = Object.assign(new Event("keydown", { cancelable: true }), {
      key: "Enter", ...fields,
    });
    if (cancelFirst) event.preventDefault();
    textarea.dispatchEvent(event);
    return event;
  };
  return { calls, textarea, form, flags, dispose, signal, key };
}

test("plain Enter requests one form submission with draft and whitespace intact", () => {
  const c = setup();
  const draft = c.textarea.value;
  assert.equal(c.key().defaultPrevented, true);
  assert.deepEqual(c.calls, [draft]);
  assert.equal(c.textarea.value, draft);
  assert.equal(c.key().defaultPrevented, true);
  assert.deepEqual(c.calls, [draft]);
});

test("Shift+Enter and modified Enter retain native handling", () => {
  const c = setup();
  for (const modifier of ["shiftKey", "ctrlKey", "altKey", "metaKey"]) {
    assert.equal(c.key({ [modifier]: true }).defaultPrevented, false);
  }
  assert.equal(c.key({ key: "ArrowDown" }).defaultPrevented, false);
  assert.deepEqual(c.calls, []);
});

test("IME event flag, legacy keyCode and composition state all block Enter", () => {
  const c = setup();
  assert.equal(c.key({ isComposing: true }).defaultPrevented, false);
  assert.equal(c.key({ keyCode: 229 }).defaultPrevented, false);
  c.signal("compositionstart");
  assert.equal(c.key().defaultPrevented, false);
  assert.deepEqual(c.calls, []);
  c.signal("compositionend");
  assert.equal(c.key().defaultPrevented, true);
  assert.equal(c.calls.length, 1);
});

test("blur clears stale IME state and disposer removes handlers", () => {
  const c = setup();
  c.signal("compositionstart");
  c.signal("blur");
  assert.equal(c.key().defaultPrevented, true);
  assert.equal(c.calls.length, 1);
  c.dispose();
  c.flags.busy = false;
  assert.equal(c.key().defaultPrevented, false);
  assert.equal(c.calls.length, 1);
});

test("inactive, readonly, disabled, already-cancelled or detached composers stay inert", () => {
  const c = setup({ active: false });
  assert.equal(c.key().defaultPrevented, false);
  c.flags.active = true;
  assert.equal(c.key({}, true).defaultPrevented, true);
  for (const field of ["disabled", "readOnly"]) {
    c.textarea[field] = true;
    assert.equal(c.key().defaultPrevented, false);
    c.textarea[field] = false;
  }
  c.form.isConnected = false;
  assert.equal(c.key().defaultPrevented, false);
  c.form.isConnected = true;
  c.textarea.form = null;
  assert.equal(c.key().defaultPrevented, false);
  assert.deepEqual(c.calls, []);
});

test("blank, in-flight or repeat Enter cannot submit or insert a stray newline", () => {
  const c = setup();
  c.textarea.value = "  \t\n ";
  assert.equal(c.key().defaultPrevented, true);
  assert.equal(c.textarea.value, "  \t\n ");
  c.textarea.value = "content";
  c.flags.busy = true;
  assert.equal(c.key().defaultPrevented, true);
  c.flags.busy = false;
  assert.equal(c.key({ repeat: true }).defaultPrevented, true);
  assert.deepEqual(c.calls, []);
  assert.equal(c.textarea.value, "content");
});
