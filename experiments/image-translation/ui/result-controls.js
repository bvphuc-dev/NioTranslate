/* Local UI state only. Clipboard writes require the explicit Copy click. */
(function (publish) {
  const controls = publish();
  if (typeof module !== "undefined" && module.exports) module.exports = controls;
  if (typeof window !== "undefined") window.NioResult = controls;
})(function () {
  "use strict";

  const defaults = {
    showSource: "Hiện bản gốc",
    hideSource: "Ẩn bản gốc",
    copied: "Đã sao chép",
    copyError: "Không sao chép được. Hãy thử lại.",
  };

  function mountResultControls({
    sourcePanel, sourceContent = sourcePanel, resultPanel, resultText,
    toggleButton, copyButton, status, clipboard, labels = {},
  }) {
    const copy = { ...defaults, ...labels };
    let text = "";
    let original = "";
    let sourceVisible = false;
    let writing = false;
    let disposed = false;
    let revision = 0;

    if (sourcePanel.id) toggleButton.setAttribute("aria-controls", sourcePanel.id);
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    status.setAttribute("aria-atomic", "true");

    function update() {
      const hasResult = Boolean(text.trim());
      const hasSource = hasResult && Boolean(original.trim());
      const expanded = hasSource && sourceVisible;
      sourcePanel.hidden = !expanded;
      resultPanel.hidden = !hasResult;
      toggleButton.disabled = !hasSource;
      toggleButton.textContent = expanded ? copy.hideSource : copy.showSource;
      toggleButton.setAttribute("aria-expanded", String(expanded));
      copyButton.disabled = !hasResult || writing || disposed;
    }

    function setResult(input) {
      if (disposed) return;
      revision += 1;
      text = typeof input?.text === "string" ? input.text : "";
      if (!text.trim()) text = "";
      original = text && typeof input?.sourceText === "string" ? input.sourceText : "";
      sourceVisible = false;
      sourceContent.textContent = original;
      resultText.textContent = text;
      status.textContent = "";
      update();
    }

    function setSourceVisible(visible) {
      if (disposed) return;
      sourceVisible = Boolean(visible && text.trim() && original.trim());
      update();
    }

    function toggleSource() {
      setSourceVisible(!sourceVisible);
    }

    async function copyResult() {
      if (disposed || writing || !text.trim()) return;
      const current = revision;
      const value = text;
      writing = true;
      status.textContent = "";
      update();
      try {
        if (typeof clipboard?.writeText !== "function") throw new Error("Clipboard unavailable");
        await clipboard.writeText(value);
        if (!disposed && revision === current) status.textContent = copy.copied;
      } catch {
        if (!disposed && revision === current) status.textContent = copy.copyError;
      } finally {
        writing = false;
        if (!disposed) update();
      }
    }

    function reset() {
      setResult(null);
    }

    function dispose() {
      if (disposed) return;
      reset();
      disposed = true;
      toggleButton.removeEventListener("click", toggleSource);
      copyButton.removeEventListener("click", copyResult);
      update();
    }

    toggleButton.addEventListener("click", toggleSource);
    copyButton.addEventListener("click", copyResult);
    reset();
    return { setResult, setSourceVisible, reset, dispose };
  }

  return { mountResultControls };
});