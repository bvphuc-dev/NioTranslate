(function (window) {
  "use strict";
  function mount({composer, form, input, active, invoke, h}) {
    if (!window.NioImageIntake || !window.NioImageOverlay || window.__NIO_SHOT__) return null;
    const makeButton=(text,onClick)=>h("button",{type:"button",class:"result-control",text,onClick});
    const group=h("div",{class:"image-mode-switch","aria-label":"Chế độ dịch"});
    const textTab=makeButton("Văn bản",()=>setMode(false,true));
    const imageTab=makeButton("Ảnh",()=>setMode(true,true));
    textTab.setAttribute("aria-controls","translation-form");
    imageTab.setAttribute("aria-controls","image-translation");
    group.append(textTab,imageTab);
    const pane=h("section",{class:"translation-form image-mode",id:"image-translation","aria-label":"Dịch ảnh sang tiếng Việt"});
    const hint=h("p",{class:"editor-hint",text:"Dán (Ctrl+V), kéo thả hoặc chọn ảnh. Ảnh được quét trên máy; chỉ chữ nhận dạng được gửi khi bạn bấm Dịch ảnh."});
    const picker=h("input",{type:"file",accept:"image/png,image/jpeg,image/webp","aria-label":"Chọn ảnh"});
    picker.hidden=true;
    const choose=makeButton("Chọn ảnh",()=>picker.click());
    const clear=makeButton("Bỏ ảnh",()=>reset());
    const translate=makeButton("Dịch ảnh",()=>{void runTranslation();});
    const original=makeButton("Xem ảnh gốc",()=>{showOriginal=!showOriginal;refresh();});
    const status=h("p",{class:"image-mode-status",role:"status","aria-live":"polite"});
    const currentPreview=h("div",{class:"image-mode-preview"});
    const overflow=h("div",{class:"image-mode-overflow"});
    pane.append(hint,h("div",{class:"image-mode-actions"},[choose,clear,translate,original]),picker,status,currentPreview,overflow);
    composer.insertBefore(group,form);
    composer.append(pane);
    let imageMode=false, loaded=null, regions=[], canvas=null, translated=false, showOriginal=false, running=false;
    let generation=0, ocrQueue=Promise.resolve(), translationQueue=Promise.resolve();
    const setStatus=(text)=>{status.textContent=text;};
    function setMode(toImage, focus=false) {
      imageMode=toImage;
      textTab.setAttribute("aria-pressed",String(!toImage));
      imageTab.setAttribute("aria-pressed",String(toImage));
      form.hidden=toImage;
      pane.hidden=!toImage;
      if(focus) (toImage?choose:input).focus({preventScroll:true});
    }
    function refresh() {
      clear.disabled=!loaded; translate.disabled=!loaded||!regions.length||running;
      original.hidden=!translated; original.textContent=showOriginal?"Xem bản dịch":"Xem ảnh gốc";
      if(!loaded) currentPreview.replaceChildren();
      else {
        const next=translated&&!showOriginal?canvas:loaded.canvas;
        next.setAttribute("role","img");
        next.setAttribute("aria-label",translated&&!showOriginal?"Ảnh có bản dịch tiếng Việt":"Ảnh gốc");
        if(currentPreview.firstChild!==next) currentPreview.replaceChildren(next);
      }
    }
    function reset() {
      generation++;
      intake.cancel();
      loaded=null; regions=[]; canvas=null; translated=false; showOriginal=false; running=false;
      overflow.replaceChildren(); setStatus(""); refresh();
    }
    async function readImage(image) {
      const id=++generation;
      setMode(true);
      loaded=image; regions=[]; canvas=null; translated=false; showOriginal=false; running=false;
      overflow.replaceChildren(); setStatus("Đang quét chữ trên máy…"); refresh();
      const scan=ocrQueue.then(()=>id===generation?invoke("image_ocr_png",image.bytes):null);
      ocrQueue=scan.catch(()=>{});
      try {
        const value=await scan;
        if(id!==generation) return;
        regions=Array.isArray(value)?value:[];
        setStatus(regions.length?"Đã quét chữ. Bấm Dịch ảnh để phủ bản dịch tiếng Việt lên ảnh.":"Không thấy chữ đủ rõ trong ảnh.");
      } catch (error) {
        if(id!==generation) return;
        setStatus(typeof error==="string"?error:"Không quét được ảnh. Thử ảnh rõ hơn.");
      }
      refresh();
    }
    async function runTranslation() {
      if(!active()||!imageMode||!loaded||!regions.length||running) return;
      const id=generation, image=loaded, recognized=regions;
      running=true; setStatus("Đang dịch chữ trong ảnh…"); refresh();
      const job=translationQueue.then(()=>id===generation?invoke("translate_image_regions",{regions:recognized.map(({id,text})=>({id,text}))}):null);
      translationQueue=job.catch(()=>{});
      try {
        const value=await job;
        if(id!==generation) return;
        if(document.fonts?.ready) await document.fonts.ready;
        if(id!==generation) return;
        const targetCanvas=document.createElement("canvas");
        const report=window.NioImageOverlay.draw({sourceCanvas:image.canvas,targetCanvas,regions:recognized,translations:value});
        const unresolved=new Set(Array.isArray(report)?report:report?.unresolved??report?.unresolvedIds??[]);
        const supplements=(Array.isArray(value)?value:[]).filter(r=>!r.preserve&&unresolved.has(r.id));
        overflow.replaceChildren();
        if(supplements.length) overflow.append(h("p",{text:"Các vùng quá nhỏ để chèn chữ rõ:"}),h("ul",{},supplements.map(r=>h("li",{text:r.text}))));
        canvas=targetCanvas; translated=true; showOriginal=false;
        setStatus(Array.isArray(value)&&value.every(r=>r.preserve)?"Không có đoạn cần thay; ảnh gốc giữ nguyên.":supplements.length?"Đã dịch. Các vùng quá nhỏ được ghi bên dưới ảnh.":"Đã phủ bản dịch lên ảnh.");
      } catch (error) {
        if(id!==generation) return;
        setStatus(typeof error==="string"?error:"Không dịch được ảnh. Hãy thử lại.");
      } finally {
        if(id===generation){running=false;refresh();}
      }
    }
    const intake=window.NioImageIntake.mount(composer,{onImage:image=>{void readImage(image);},onError:error=>{setMode(true);setStatus(error?.message||"Không đọc được ảnh.");},isActive:active});
    picker.addEventListener("change",()=>{const file=picker.files?.[0];picker.value="";if(file)void intake.ingest(file);});
    setMode(false);refresh();
    return {focus(){(imageMode?choose:input).focus({preventScroll:true});},isImage:()=>imageMode,cancelInput:()=>intake.cancel()};
  }
  window.NioImageMode={mount};
})(window);
