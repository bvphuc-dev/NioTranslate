const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;
const app = document.querySelector("#app");
let settings = null;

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

const railIcon = (code) => {
  const paths = {
    translate: ["M3 5h10M8 3v2M5 8c1.2 3.7 3.8 6.2 7 7M12 5c-.4 4.3-3.6 8.3-8 10","m13 20 4-11 4 11m-6.7-3.4h5.3"],
    settings: ["M4 7h8m4 0h4M4 17h2m4 0h10","M12 4v6M7 14v6"],
    close: ["m6 6 12 12M18 6 6 18"],
    back: ["m13.5 5-7 7 7 7M7 12h13"],
  };
  const ns = "http://www.w3.org/2000/svg", svg = document.createElementNS(ns, "svg");
  for (const [k,v] of Object.entries({viewBox:"0 0 24 24",width:18,height:18,fill:"none",stroke:"currentColor","stroke-width":1.65,"stroke-linecap":"round","stroke-linejoin":"round","aria-hidden":"true",focusable:"false"})) svg.setAttribute(k,v);
  for (const d of paths[code]) {
    const halo=document.createElementNS(ns,"path"); halo.setAttribute("d",d);halo.setAttribute("stroke-width","3.5");halo.setAttribute("class","rail-icon-halo");svg.append(halo);
    const p=document.createElementNS(ns,"path");p.setAttribute("d",d);svg.append(p);
  }
  return svg;
};
const nioMark = () => {
  const ns="http://www.w3.org/2000/svg",svg=document.createElementNS(ns,"svg");
  for(const [key,value] of Object.entries({class:"nio-signature",viewBox:"0 0 20 20",fill:"none","stroke-linecap":"round","stroke-linejoin":"round","aria-hidden":"true",focusable:"false"})) svg.setAttribute(key,value);
  for(const [width,stroke] of [[4.5,"none"],[2.15,"currentColor"]]){
    const path=document.createElementNS(ns,"path");
    if(width===4.5) path.setAttribute("class","nio-keyline");
    path.setAttribute("d","M4.75 15.75V4.25l10.5 11.5V4.25");
    path.setAttribute("stroke",stroke);path.setAttribute("stroke-width",width);svg.append(path);
  }
  return svg;
};

const action = (icon,label,cb) => h("button",{type:"button",class:"surface-action",title:label,"aria-label":label,onClick:cb},[railIcon(icon)]);
const notify = (kind) => invoke("preview_hover",{signal:kind}).catch(()=>{});
function makeRail() {
  const shelf = h("nav",{class:"glass-surface edge-rail","aria-label":"NioTranslate"});
  const mark = nioMark();
  const compose = action("translate","Dịch",()=>notify("compose"));
  const prefs = action("settings","Cài đặt",async()=>{ try { await invoke("open_settings"); await notify("close"); } catch {} });
  shelf.append(mark,compose,prefs,action("close","Thu menu",()=>notify("close")));
  return shelf;
}
function mountOverlay() {
  let revision = -1, current = "hidden", timer = 0;
  app.className = "vertical-host";
  app.dataset.theme = settings.theme;
  const shelf = makeRail();
  const composer = h("section",{class:"glass-surface edge-composer","aria-label":"Dịch văn bản"});
  const back = action("back","Quay lại menu",()=>notify("back"));
  const openPrefs = async()=>{try{await invoke("open_settings");await notify("close");}catch{}};
  const input = h("textarea",{id:"source",placeholder:"Nhập hoặc dán văn bản…",spellcheck:"false",rows:3,"aria-describedby":"compose-shortcuts"});
  const target = h("input",{id:"target",value:settings.target_lang,required:"",placeholder:"vi",autocomplete:"off"});
  const submit = h("button",{type:"submit",class:"send-translation",text:"Dịch"});
  const result = h("output",{id:"result",class:"translation-result","aria-label":"Bản dịch"});
  const status = h("div",{id:"translation-status",class:"translation-status",role:"status","aria-live":"polite","aria-atomic":"true"});
  const copyStatus = h("span",{class:"copy-status",id:"copy-status"});
  const toggleButton = h("button",{id:"toggle-source",type:"button",class:"result-control","aria-controls":"submitted-source"});
  const copyButton = h("button",{id:"copy-result",type:"button",class:"result-control",text:"Sao chép"});
  const sourceContent = h("p",{id:"submitted-source-text",class:"source-context-text"});
  const sourcePanel = h("section",{id:"submitted-source",class:"source-context","aria-label":"Văn bản đã gửi"},[
    h("span",{class:"result-label",text:"Bản gốc"}),sourceContent
  ]);
  const resultPanel = h("section",{class:"result-panel",id:"result-panel","aria-label":"Bản dịch"},[
    h("span",{class:"result-label",text:"Bản dịch"}), result,
    h("div",{class:"result-actions"},[toggleButton,copyButton]),copyStatus,sourcePanel
  ]);
  const form = h("form",{class:"translation-form",id:"translation-form"},[h("label",{for:"source",text:"Văn bản"}),input,
    h("p",{class:"editor-hint",id:"compose-shortcuts",text:"Enter để dịch · Shift+Enter xuống dòng"}),
    h("div",{class:"target-row"},[h("div",{},[h("label",{for:"target",text:"Dịch sang"}),target]),submit]),
    status,resultPanel]);
  const translation=window.NioTranslation.createTranslationController({translate:args=>invoke("translate_text",args)});
  const controls=window.NioResult.mountResultControls({sourcePanel,sourceContent,resultPanel,resultText:result,toggleButton,copyButton,status:copyStatus,clipboard:{
    writeText(value){return navigator.clipboard.writeText(value);}
  }});
  const isBusy=()=>translation.getState().phase==="pending";
  const live=()=>current==="composer";
  let imageMode=null;
  input.addEventListener("input",()=>translation.setDraft(input.value));
  window.NioComposerKeys.bindComposerEnter({textarea:input,form,isActive:()=>live()&&!imageMode?.isImage(),isBusy});
  let shown=null;
  translation.subscribe(state=>{
    submit.disabled=state.phase==="pending";
    resultPanel.setAttribute("aria-busy",String(state.phase==="pending"));
    status.dataset.phase=state.phase;
    if(state.phase==="success"){
      if(shown!==state.requestId) controls.setResult({text:state.result,sourceText:state.sourceText});
      shown=state.requestId;
      if(status.textContent!=="Đã dịch.") status.textContent="Đã dịch.";
    }else{
      if(shown!==null) controls.reset();
      shown=null;
      if(state.phase==="pending"){if(status.textContent!=="Đang dịch…") status.textContent="Đang dịch…";}
      else if(state.phase==="error") status.textContent=state.error;
      else status.textContent="";
    }
  });
  form.addEventListener("submit",event=>{
    event.preventDefault();
    if(!live() || imageMode?.isImage() || isBusy() || !input.value.trim()) return;
    translation.setDraft(input.value);
    return translation.submit(target.value);
  });
  composer.append(h("header",{class:"composer-heading"},[back,h("h1",{},[h("span",{text:"NioTranslate"})]),action("settings","Cài đặt",openPrefs),action("close","Đóng",()=>notify("close"))]),form);

  imageMode=window.NioImageMode?.mount({composer,form,input,active:live,invoke,h})||null;
  shelf.inert = composer.inert = true;
  shelf.setAttribute("aria-hidden","true"); composer.setAttribute("aria-hidden","true");
  app.replaceChildren(shelf,composer);
  app.dataset.view=current;
  window.NioWindowControls.bindOverlayEscape({keyRoot:document,getView:()=>current,notify});
  function setFrame(frame) {
    if(!frame || !Number.isSafeInteger(frame.revision) || frame.revision<=revision ||
      !["hidden","rail","composer"].includes(frame.view)) return;
    clearTimeout(timer);
    revision=frame.revision; current=frame.view;
    if(current!=="composer") imageMode?.cancelInput();
    app.dataset.settled="false";
    app.dataset.view=current;
    for (const [el,view] of [[shelf,"rail"],[composer,"composer"]]) {
      el.inert = current!==view;
      el.setAttribute("aria-hidden", String(el.inert));
    }
    if(current==="hidden") return;
    // Explicit receipt only after the shown surface has settled. Old receipts
    // cannot enable clicks or take focus after a later leave/close event.
    const rev=revision, surface=current==="rail"?shelf:composer;
    let acked=false;
    const sameView=()=>rev===revision && app.dataset.view===frame.view;
    const settle=()=>{
      if(acked || !sameView()) return;
      acked=true;
      clearTimeout(timer);
      if(window.__NIO_SHOT__) return;
      void invoke("preview_hover",{signal:"ready",painted:rev}).then(()=>{
        if(sameView() && frame.focus && current==="composer"){if(imageMode) imageMode.focus();else input.focus({preventScroll:true});}
      }).catch(()=>{});
    };
    // Resolve transitions before asking; ACK always belongs to the current revision.
    void getComputedStyle(surface).opacity;
    const afterFrame=()=>{
      if(!sameView()) return;
      if(document.visibilityState==="hidden" || typeof requestAnimationFrame!=="function") {settle();return;}
      requestAnimationFrame(()=>requestAnimationFrame(settle));
    };
    if(typeof surface.getAnimations==="function"){
      const effects=surface.getAnimations().filter(effect=>effect.playState!=="finished");
      void Promise.allSettled(effects.map(effect=>effect.finished)).then(()=>{
        if(!sameView()) return;
        // Cancelled transitions may leave an intermediate paint; finish at
        // the final styled bounds before allowing native input again.
        if(effects.some(effect=>effect.playState!=="finished")){
          app.dataset.settled="true";
          void getComputedStyle(surface).opacity;
        }
        afterFrame();
      });
    }
    timer=setTimeout(()=>{
      if(!sameView()) return;
      app.dataset.settled="true";
      void getComputedStyle(surface).opacity;
      // A throttled or hidden WebView may never produce another animation frame.
      settle();
    },matchMedia("(prefers-reduced-motion: reduce)").matches?30:240);
  }

  return {setFrame,preferences(next){
    if(target.value===settings.target_lang) target.value=next.target_lang;
    settings={theme:next.theme,target_lang:next.target_lang};
    app.dataset.theme=settings.theme;
  }};
}

function field(label, key, type = "text", placeholder = "") {
  const id = `field-${key}`;
  const input = h("input", { id, type, value: settings[key] ?? "", placeholder });
  return h("div", {}, [h("label", { for: id, text: label }), input]);
}

function renderSettings() {
  const drag=h("div",{class:"settings-title-drag"},[h("h1",{id:"settings-heading",text:"Cài đặt"})]);
  const min=h("button",{type:"button",class:"settings-caption-button",title:"Thu nhỏ","aria-label":"Thu nhỏ cửa sổ Cài đặt",text:"−"});
  const close=h("button",{type:"button",class:"settings-caption-button",title:"Đóng","aria-label":"Đóng cửa sổ Cài đặt",text:"×"});
  const captionStatus=h("span",{class:"settings-caption-status",role:"status","aria-live":"polite"});
  const caption=h("header",{class:"settings-caption"},[drag,min,close]);
  const exitNs="http://www.w3.org/2000/svg", exitIcon=document.createElementNS(exitNs,"svg");
  for (const [key,value] of Object.entries({viewBox:"0 0 24 24",width:18,height:18,fill:"none",stroke:"currentColor","stroke-width":"1.7","stroke-linecap":"round","stroke-linejoin":"round","aria-hidden":"true",focusable:"false"})) exitIcon.setAttribute(key,value);
  const exitPath=document.createElementNS(exitNs,"path");
  exitPath.setAttribute("d","M13 20H5V4h8v4m0 8v4m-4-8h12m-4-4 4 4-4 4");
  exitIcon.append(exitPath);
  const quit=h("button",{type:"button",class:"button",style:"display:inline-flex;align-items:center;gap:7px","aria-expanded":"false","aria-controls":"settings-quit-options"},[exitIcon,"Thoát NioTranslate"]);
  const quitWarning=h("p",{id:"settings-quit-warning",text:"Ứng dụng sẽ dừng hẳn. Bản nháp và công việc đang xử lý có thể bị mất."});
  const cancelQuit=h("button",{type:"button",class:"button",text:"Hủy"});
  const confirmQuit=h("button",{type:"button",class:"button",text:"Thoát hẳn"});
  const quitStatus=h("span",{class:"status",role:"status","aria-live":"polite"});
  const quitOptions=h("div",{id:"settings-quit-options",role:"group","aria-label":"Xác nhận thoát NioTranslate","aria-describedby":"settings-quit-warning"},[
    quitWarning,h("div",{class:"row"},[cancelQuit,confirmQuit]),quitStatus
  ]);
  quitOptions.hidden=true;
  const quitSection=h("div",{style:"margin-top:18px"},[quit,quitOptions]);
  let quitting=false;
  function hideQuitOptions() {
    if (quitting) return;
    quitOptions.hidden=true;
    quit.setAttribute("aria-expanded","false");
    quitStatus.textContent="";
    quit.focus();
  }
  quit.addEventListener("click",()=>{
    if (quitting) return;
    if (!quitOptions.hidden) return hideQuitOptions();
    quitOptions.hidden=false;
    quit.setAttribute("aria-expanded","true");
    cancelQuit.focus();
  });
  cancelQuit.addEventListener("click",hideQuitOptions);
  quitOptions.addEventListener("keydown",event=>{
    if (event.key!=="Escape" || event.defaultPrevented || event.isComposing || quitting) return;
    event.preventDefault();
    hideQuitOptions();
  });
  confirmQuit.addEventListener("click",async()=>{
    if (quitOptions.hidden || quitting) return;
    quitting=true;
    quitStatus.textContent="";
    quit.disabled=cancelQuit.disabled=confirmQuit.disabled=true;
    try {
      await invoke("plugin:settings-chrome|window_action",{action:"quit"});
    } catch {
      quitting=false;
      quit.disabled=cancelQuit.disabled=confirmQuit.disabled=false;
      quitStatus.textContent="Không thể thoát NioTranslate. Hãy thử lại.";
      confirmQuit.focus();
    }
  });
  app.replaceChildren();
  app.append(h("section", { class: "settings-page" }, [h("div", { class: "settings-card" }, [
    caption,captionStatus,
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
          const state=document.querySelector("#save-state");state.dataset.phase="success";state.textContent="Đã lưu";
        } catch (error) {const state=document.querySelector("#save-state");state.dataset.phase="error";state.textContent=String(error);}
      } }),
      h("span", { id: "save-state", class: "status settings-save-state",role:"status","aria-live":"polite","aria-atomic":"true" }),
    ]),
    quitSection,
    h("p", { class: "muted", text: "Gợi ý: phím tắt Alt+K mở bảng nhanh, Alt+Shift+D mở vùng dịch. Có thể dùng cùng một endpoint tương thích OpenAI." }),
  ])]));
  const page=app.querySelector(".settings-page"), theme=document.querySelector("#theme");
  window.NioSettingsTheme.bindSettingsTheme({page,select:theme,initialTheme:settings.theme});
  const onThemeChange=()=>{const state=document.querySelector("#save-state");delete state.dataset.phase;state.textContent="";};
  theme.addEventListener("change",onThemeChange);
  const applyNative=()=>{page.dataset.nativeGlass=String(window.__NIO_NATIVE_SETTINGS__===true);};
  applyNative();
  if(window.__NIO_NATIVE_SETTINGS__===true && !window.__NIO_SHOT__){
    const dispose=window.NioWindowControls.bindSettingsChrome({dragRegion:drag,minimizeButton:min,closeButton:close,status:captionStatus,invoke});
    window.addEventListener("nio-settings-fallback",()=>{applyNative();dispose();},{once:true});
  }
  document.querySelector("#locale").value = settings.locale;
  document.querySelector("#field-api_model").value = settings.api_model;
}

async function start() {
  if (window.__NIO_SHOT__) {
    const mode=window.__NIO_SHOT__;
    document.body.classList.add("nio-shot","shot-"+mode);
    settings={theme:"dark",locale:"vi",target_lang:"vi",hotkey_expand:"Alt+K",hotkey_translate:"Alt+Shift+D",api_model:"gpt-6.2-sol",api_base_url:"",api_key:"",auto_launch:false};
    if (mode==="settings") { window.__NIO_NATIVE_SETTINGS__=true;renderSettings();app.inert=true;return; }
    if (mode==="composer") { const overlay=mountOverlay(); overlay.setFrame({view:"composer",revision:0,focus:false}); app.inert=true; return; }
    const panes=[["dark","Nền tối"],["light","Nền sáng"]].map(([backdrop,label])=>{
      const rail=makeRail();
      const host=h("div",{class:"vertical-host","data-theme":"dark","data-view":"rail",inert:""},[rail]);
      return h("div",{class:"shot-pane "+backdrop},[h("span",{text:label}),host]);
    });
    app.replaceChildren(h("section",{class:"shot-stage"},[
      h("h1",{text:"NioTranslate"}),h("p",{text:"Xem trước · Cùng menu trên hai nền mẫu"}),h("div",{class:"shot-grid"},panes),
    ]));
    return;
  }
  await loadSettings();
  if (window.__AIDO_MODE__ === "settings") { renderSettings(); void invoke("plugin:settings-chrome|window_action",{action:"ready"}).catch(()=>{}); return; }
  settings = {theme:settings.theme,target_lang:settings.target_lang};
  const overlay = mountOverlay();
  await listen("vertical-view",event=>overlay.setFrame(event.payload));
  await listen("settings-updated",event=>overlay.preferences(event.payload));
  await invoke("preview_hover",{signal:"ready"});
}
start().catch(()=>{ if(window.__AIDO_MODE__==="settings") app.replaceChildren(h("p",{class:"settings-caption-status",role:"alert",text:"Không mở được Cài đặt. Hãy đóng cửa sổ rồi thử lại."})); });
