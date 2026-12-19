(function configureSettingsTheme() {
  "use strict";

  function normalize(value) {
    return value === "light" ? "light" : "dark";
  }

  function bindSettingsTheme({ page, select, initialTheme }) {
    const preview = () => {
      page.dataset.theme = normalize(select.value);
    };

    // Mount owns one Settings page. Do not mutate the body, global settings,
    // the overlay, or any other form field. Only explicit Save persists.
    select.value = normalize(initialTheme);
    preview();
    select.addEventListener("change", preview);
    return () => select.removeEventListener("change", preview);
  }

  const api = { bindSettingsTheme };
  if (typeof module === "object" && module.exports) module.exports = api;
  if (typeof window !== "undefined") window.NioSettingsTheme = api;
})();
