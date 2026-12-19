const edge = document.querySelector("#edge");
const signal = (kind) => { void window.__TAURI__.core.invoke("preview_hover", { signal: kind }).catch(() => {}); };
edge.addEventListener("pointerenter", () => signal("anchor-enter"));
edge.addEventListener("pointerleave", () => signal("anchor-leave"));
