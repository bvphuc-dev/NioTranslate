const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;
const app = document.querySelector("#app");
let settings = null;
let expanded = false;

const h = (tag, attrs = {}, children = []) => {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === "class") node.className = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2).toLowerCase(), value);
    else if (key === "text") node.textContent = value;
    else if (key === "checked") node.checked = Boolean(value);
    else if (key === "value" && "value" in node) node.value = value;
    else node.setAttribute(key, value);
  }
  for (const child of children) node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  return node;
};

async function loadSettings() { settings = await invoke("get_settings"); }
async function updateSettings(patch) { settings = await invoke("save_settings", { settings: { ...settings, ...patch } }); }

function renderOverlay() {
  app.className = settings.theme === "light" ? "light" : "";
  app.replaceChildren();
  const shell = h("section", { class: `island ${expanded ? "" : "collapsed"}` });
  const header = h("header", { class: "island-header" }, [
    h("span", { class: "mark", text: "N" }),
    h("span", { class: "brand", text: "NioTranslate" }),
    h("button", { class: "icon-button", title: "Mở cài đặt", text: "⚙", onClick: () => invoke("open_settings") }),
    h("button", { class: "icon-button", title: "Thu gọn", text: expanded ? "–" : "+", onClick: async () => { expanded = await invoke("toggle_expanded"); renderOverlay(); } }),
  ]);
  shell.append(header);
  if (expanded) {
    const input = h("textarea", { id: "source", placeholder: "Nhập hoặc dán đoạn văn cần dịch…" });
    const target = h("input", { id: "target", value: settings.target_lang, placeholder: "Ngôn ngữ đích, ví dụ vi" });
    const result = h("div", { id: "result", class: "result muted", text: "Bản dịch sẽ hiện ở đây." });
    const status = h("div", { id: "status", class: "status" });
    const translate = h("button", { class: "primary", text: "Dịch", onClick: async () => {
      status.textContent = "Đang dịch…";
      try { result.textContent = await invoke("translate_text", { text: input.value, targetLang: target.value }); status.textContent = "Hoàn tất"; }
      catch (error) { status.textContent = String(error); }
    } });
    const openSettings = h("button", { class: "button", text: "Cài đặt", onClick: () => invoke("open_settings") });
    shell.append(h("div", { class: "body" }, [
      h("div", { class: "welcome" }, [h("h1", { text: "Dịch nhanh" }), h("p", { text: "Overlay neo ở cạnh phải màn hình. Dán văn bản hoặc mở bằng phím tắt." })]),
      h("label", { for: "source", text: "Văn bản" }), input,
      h("div", { class: "row" }, [h("div", {}, [h("label", { for: "target", text: "Dịch sang" }), target]), translate]),
      result, status, h("div", { class: "row", style: "margin-top:10px" }, [openSettings]),
    ]));
  }
  header.addEventListener("dblclick", () => { expanded = !expanded; renderOverlay(); });
  app.append(shell);
}

function field(label, key, type = "text", placeholder = "") {
  const id = `field-${key}`;
  const input = h("input", { id, type, value: settings[key] ?? "", placeholder });
  return h("div", {}, [h("label", { for: id, text: label }), input]);
}

function renderSettings() {
  app.replaceChildren();
  app.append(h("section", { class: "settings-page" }, [h("div", { class: "settings-card" }, [
    h("h1", { text: "Cài đặt NioTranslate" }),
    h("p", { text: "Giao diện overlay đặt cố định ở cạnh phải. Tùy chỉnh phím tắt, giao diện và nhà cung cấp dịch." }),
    h("div", { class: "note", text: "Bản nền Rust: dịch sử dụng API tương thích OpenAI do bạn cấu hình. API key được Windows DPAPI bảo vệ trước khi lưu." }),
    h("div", { class: "grid" }, [
      h("div", {}, [h("label", { for: "theme", text: "Giao diện" }), h("select", { id: "theme" }, [h("option", { value: "dark", text: "Tối" }), h("option", { value: "light", text: "Sáng" })])]),
      h("div", {}, [h("label", { for: "locale", text: "Ngôn ngữ giao diện" }), h("select", { id: "locale" }, [h("option", { value: "vi", text: "Tiếng Việt" }), h("option", { value: "en", text: "English" })])]),
      field("Ngôn ngữ đích", "target_lang", "text", "vi"),
      field("Phím mở/thu gọn", "hotkey_expand", "text", "Alt+K"),
      field("Phím mở dịch", "hotkey_translate", "text", "Alt+Shift+D"),
      field("API Base URL", "api_base_url", "url", "https://codex.fosta.app/v1"),
      h("div", {}, [h("label", { for: "field-api_model", text: "Model Fosta" }), h("select", { id: "field-api_model" }, [
        h("option", { value: "gpt-6.2-sol", text: "gpt-6.2-sol · x1" }),
        h("option", { value: "gpt-6.2-astra", text: "gpt-6.2-astra · x2" }),
      ])]),
      field("API key", "api_key", "password", "sk-…"),
      h("div", { class: "row", style: "align-items:end;padding-bottom:7px" }, [h("input", { id: "auto-launch", type: "checkbox", checked: settings.auto_launch ? "checked" : "" }), h("label", { for: "auto-launch", text: "Khởi động cùng Windows" })]),
    ]),
    h("div", { class: "row", style: "margin-top:18px" }, [
      h("button", { class: "primary", text: "Lưu cài đặt", onClick: async () => {
        const value = (key) => document.querySelector(`#field-${key}`)?.value ?? settings[key];
        try {
          await updateSettings({ theme: document.querySelector("#theme").value, locale: document.querySelector("#locale").value, target_lang: value("target_lang"), hotkey_expand: value("hotkey_expand"), hotkey_translate: value("hotkey_translate"), api_base_url: value("api_base_url"), api_model: value("api_model"), api_key: value("api_key"), auto_launch: document.querySelector("#auto-launch").checked });
          document.querySelector("#save-state").textContent = "Đã lưu";
        } catch (error) { document.querySelector("#save-state").textContent = String(error); }
      } }),
      h("span", { id: "save-state", class: "status" }),
    ]),
    h("p", { class: "muted", text: "Gợi ý: phím tắt Alt+K mở bảng nhanh, Alt+Shift+D mở vùng dịch. Có thể dùng cùng một endpoint tương thích OpenAI." }),
  ])]));
  document.querySelector("#theme").value = settings.theme;
  document.querySelector("#locale").value = settings.locale;
  document.querySelector("#field-api_model").value = settings.api_model;
}

async function start() {
  await loadSettings();
  if (window.__AIDO_MODE__ === "settings" || new URLSearchParams(location.search).get("mode") === "settings") renderSettings();
  else {
    renderOverlay();
    await listen("open-command-palette", async () => { expanded = true; renderOverlay(); });
    await listen("open-translator", async () => { expanded = true; renderOverlay(); setTimeout(() => document.querySelector("#source")?.focus(), 0); });
    await listen("overlay-expanded", (event) => { expanded = event.payload; renderOverlay(); });
    await listen("settings-updated", (event) => { settings = event.payload; renderOverlay(); });
  }
}

start().catch((error) => { app.textContent = `Không khởi động được: ${error}`; });

