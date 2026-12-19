(function configureWindowControls() {
  "use strict";

  const nativeAction = "plugin:settings-chrome|window_action";
  const noDrag = "button, a, input, select, textarea, [contenteditable], [tabindex], [data-no-drag]";
  const ownEscape = "select, [role='combobox'], [data-own-escape], dialog[open]";

  function bindSettingsChrome({ dragRegion, minimizeButton, closeButton, status, invoke }) {
    let pending = false;
    let disposed = false;
    const errors = {
      minimize: "Không thể thu nhỏ cửa sổ.",
      close: "Không thể đóng cửa sổ.",
      drag: "Không thể di chuyển cửa sổ.",
    };
    async function request(action) {
      if (disposed || pending) return;
      pending = true;
      try {
        status.textContent = "";
        await invoke(nativeAction, { action });
      } catch {
        if (!disposed) status.textContent = errors[action];
      } finally {
        pending = false;
      }
    }
    const minimize = () => void request("minimize");
    const close = () => void request("close");
    function beginDrag(event) {
      if (pending || event.defaultPrevented || event.button !== 0 ||
          event.isPrimary !== true || event.pointerType !== "mouse" ||
          event.target?.closest?.(noDrag)) return;
      event.preventDefault();
      void request("drag");
    }

    minimizeButton.addEventListener("click", minimize);
    closeButton.addEventListener("click", close);
    dragRegion.addEventListener("pointerdown", beginDrag);
    return () => {
      disposed = true;
      minimizeButton.removeEventListener("click", minimize);
      closeButton.removeEventListener("click", close);
      dragRegion.removeEventListener("pointerdown", beginDrag);
    };
  }

  function bindOverlayEscape({ keyRoot, getView, notify }) {
    let composing = false;
    const begin = () => { composing = true; };
    const end = () => { composing = false; };
    function onKeydown(event) {
      if (event.key !== "Escape" || event.defaultPrevented || event.repeat ||
          event.altKey || event.ctrlKey || event.shiftKey || event.metaKey ||
          event.isComposing || composing || event.keyCode === 229 ||
          event.target?.closest?.(ownEscape)) return;
      const view = getView();
      if (view !== "composer" && view !== "rail") return;
      event.preventDefault();
      // View-only action: must never touch form state or the translation controller.
      void notify(view === "composer" ? "back" : "close");
    }
    keyRoot.addEventListener("compositionstart", begin, true);
    keyRoot.addEventListener("compositionend", end, true);
    keyRoot.addEventListener("blur", end, true);
    keyRoot.addEventListener("keydown", onKeydown);
    return () => {
      keyRoot.removeEventListener("compositionstart", begin, true);
      keyRoot.removeEventListener("compositionend", end, true);
      keyRoot.removeEventListener("blur", end, true);
      keyRoot.removeEventListener("keydown", onKeydown);
    };
  }

  const api = { bindSettingsChrome, bindOverlayEscape };
  if (typeof module === "object" && module.exports) module.exports = api;
  if (typeof window !== "undefined") window.NioWindowControls = api;
})();
