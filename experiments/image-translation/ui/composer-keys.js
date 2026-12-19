(function configureComposerKeys() {
  "use strict";

  function bindComposerEnter({ textarea, form, isActive, isBusy }) {
    let composing = false;

    const beginComposition = () => { composing = true; };
    const endComposition = () => { composing = false; };

    function onKeyDown(event) {
      if (event.defaultPrevented || event.target !== textarea ||
          event.key !== "Enter" || event.shiftKey || event.ctrlKey ||
          event.altKey || event.metaKey || event.isComposing || composing ||
          event.keyCode === 229 || !form.isConnected || textarea.form !== form ||
          textarea.disabled || textarea.readOnly || !isActive()) {
        return;
      }

      // A newline is always explicit (Shift+Enter). Holding Enter, an empty
      // composer, or an in-flight request should not disturb the draft.
      event.preventDefault();
      if (event.repeat || isBusy() || textarea.value.trim().length === 0) {
        return;
      }

      // Use the same submit route as the translate button. The form's submit
      // handler owns the busy guard and prevents network navigation.
      form.requestSubmit();
    }

    textarea.addEventListener("compositionstart", beginComposition);
    textarea.addEventListener("compositionend", endComposition);
    textarea.addEventListener("blur", endComposition);
    textarea.addEventListener("keydown", onKeyDown);

    return () => {
      textarea.removeEventListener("compositionstart", beginComposition);
      textarea.removeEventListener("compositionend", endComposition);
      textarea.removeEventListener("blur", endComposition);
      textarea.removeEventListener("keydown", onKeyDown);
    };
  }

  const api = { bindComposerEnter };
  if (typeof module === "object" && module.exports) module.exports = api;
  if (typeof window !== "undefined") window.NioComposerKeys = api;
})();
