(function (root) {
  "use strict";

  const safeError = "Không dịch được. Hãy thử lại.";

  function createTranslationController({ translate }) {
    if (typeof translate !== "function") throw new TypeError("A translation adapter is required.");
    const listeners = new Set();
    let revision = 0;
    let active = null;
    let state = Object.freeze({
      phase: "idle", draft: "", sourceText: null, targetLang: null,
      result: null, error: null, requestId: null,
    });

    function publish(next) {
      const snapshot = Object.freeze(next);
      state = snapshot;
      for (const listener of Array.from(listeners)) {
        if (state !== snapshot) break; // A re-entrant update already published a newer snapshot.
        if (!listeners.has(listener)) continue;
        try { listener(snapshot); } catch { /* A UI observer cannot break request state. */ }
      }
    }

    function setDraft(draft) {
      if (typeof draft !== "string") throw new TypeError("Draft must be a string.");
      if (draft === state.draft) return;
      if (active) {
        // The in-flight text is not the live editor buffer.
        publish({ ...state, draft });
        return;
      }
      publish({
        phase: draft.trim() ? "draft" : "idle", draft, sourceText: null,
        targetLang: null, result: null, error: null, requestId: null,
      });
    }

    function submit(targetLang = "") {
      if (typeof targetLang !== "string") throw new TypeError("Target language must be a string.");
      const text = state.draft.trim();
      const target = targetLang.trim();
      if (!text) return Promise.resolve("empty");
      if (active && active.text === text && active.target === target) return active.promise;

      const request = { text, target, id: ++revision, promise: null };
      request.promise = Promise.resolve().then(async () => {
        if (active !== request) return "stale";

        let result;
        try {
          result = await translate({ text, targetLang: target });
          if (typeof result !== "string" || !result.trim()) throw new Error("Missing result");
        } catch {
          if (active !== request) return "stale";
          active = null;
          publish({ ...state, phase: "error", result: null, error: safeError });
          return "error";
        }

        if (active !== request) return "stale";
        active = null;
        publish({ ...state, phase: "success", result, error: null });
        return "success";
      });
      active = request;
      publish({
        phase: "pending", draft: state.draft, sourceText: text, targetLang: target,
        result: null, error: null, requestId: request.id,
      });
      return request.promise;
    }

    function subscribe(listener) {
      if (typeof listener !== "function") throw new TypeError("Listener must be a function.");
      listeners.add(listener);
      return () => listeners.delete(listener);
    }

    return Object.freeze({ getState: () => state, setDraft, submit, subscribe });
  }

  const api = Object.freeze({ createTranslationController });
  if (typeof module === "object" && module.exports) module.exports = api;
  else if (root) root.NioTranslation = api;
})(typeof window === "undefined" ? undefined : window);
