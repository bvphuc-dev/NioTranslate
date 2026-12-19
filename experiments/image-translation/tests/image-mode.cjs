"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const code = fs.readFileSync(path.join(__dirname, "../ui/image-mode.js"), "utf8");
const flush = () => new Promise(resolve => setImmediate(resolve));
const nativeCopy = x => JSON.parse(JSON.stringify(x));
function pending() {
  let resolve, reject;
  const promise = new Promise((ok, no) => { resolve = ok; reject = no; });
  return {promise, resolve, reject};
}
function boot({ocr,translate,fonts}={}) {
  const records=[], renders=[], ingests=[];
  let options, focus, active=true, cancels=0;
  class El {
    constructor(tag) {
      this.tag=tag; this.attrs={}; this.children=[]; this.handlers={};
      this.hidden=false; this.disabled=false; this.textContent=""; this.value="";
    }
    get firstChild(){return this.children[0];}
    addEventListener(k, fn){(this.handlers[k]??=[]).push(fn);}
    setAttribute(k,v){this.attrs[k]=String(v);}
    append(...nodes){this.children.push(...nodes);}
    insertBefore(node,before){
      const at=this.children.indexOf(before); assert.notEqual(at,-1);
      this.children.splice(at,0,node);
    }
    replaceChildren(...nodes){this.children=nodes;}
    focus(){focus=this;}
    click(){if(!this.disabled) this.fire("click");}
    fire(k){for(const fn of this.handlers[k]??[]) fn({target:this});}
  }
  function h(tag, attrs={}, children=[]) {
    const el=new El(tag);
    for(const [k,v] of Object.entries(attrs)){
      if(k==="text"){el.textContent=v;}
      else if(k==="onClick"){el.addEventListener("click",v);}
      else {el.setAttribute(k,v);}
    }
    el.append(...children);
    return el;
  }
  const composer=h("div"), form=h("form",{id:"translation-form"});
  const input=h("textarea");input.value="text draft to preserve";form.append(input);composer.append(form);
  const window={
    NioImageIntake:{mount(root,cfg){
      assert.equal(root,composer);options=cfg;
      return {ingest(file){ingests.push(file);},cancel(){cancels++;}};
    }},
    NioImageOverlay:{draw(value){renders.push(value); return {unresolvedIds:[]};}}
  };
  const document={createElement:tag=>h(tag),fonts:{ready:fonts??Promise.resolve()}};
  vm.runInNewContext(code,{window,document});
  const instance=window.NioImageMode.mount({composer,form,input,active:()=>active,h,invoke:(cmd,payload)=>{
    records.push({cmd,payload});
    if(cmd==="image_ocr_png")return ocr(payload);
    if(cmd==="translate_image_regions")return translate(payload);
    throw Error("unexpected mock IPC: "+cmd);
  }});
  const [group,,pane]=composer.children;
  const [,actions,picker,status,preview,overflow]=pane.children;
  const [textTab,imageTab]=group.children;
  const [choose,clear,send,viewOriginal]=actions.children;
  const image=(n)=>({bytes:Uint8Array.of(n),width:960,height:540,canvas:h("canvas")});
  return {composer,form,input,instance,pane,picker,status,preview,overflow,textTab,imageTab,choose,clear,send,viewOriginal,
    image,records,renders,ingests,focus:()=>focus,cancels:()=>cancels,feed:im=>options.onImage(im),
    intakeError:e=>options.onError(e),isActive:()=>options.isActive(),setActive:v=>{active=v;}};
}
const zones=[{id:12,text:"欢迎",x:88,y:151,width:299,height:51},{id:47,text:"Cà phê sữa đá",x:586,y:214,width:155,height:25}];
const output=[{id:12,text:"Chào mừng",preserve:false},{id:47,text:"Cà phê sữa đá",preserve:true}];

test("intake starts local OCR, waits for Dịch ảnh, sends ID/text only, then shows an overlay or its original",async()=>{
  const scan=pending(), call=pending();const b=boot({ocr:()=>scan.promise,translate:()=>call.promise});
  const im=b.image(1);b.feed(im);await flush();
  assert.deepEqual(b.records.map(r=>r.cmd),["image_ocr_png"]);
  assert.equal(b.records[0].payload,im.bytes);
  assert.equal(b.preview.firstChild,im.canvas);assert.equal(b.send.disabled,true);
  scan.resolve(zones);await flush();
  assert.equal(b.send.disabled,false);
  assert.equal(b.records.length,1);assert.equal(b.renders.length,0);
  b.send.click();await flush();
  assert.deepEqual(nativeCopy(b.records[1]),{cmd:"translate_image_regions",payload:{regions:zones.map(({id,text})=>({id,text}))}});
  call.resolve(output);await flush();
  assert.equal(b.renders.length,1);const draw=b.renders[0];
  assert.equal(draw.sourceCanvas,im.canvas);assert.equal(draw.regions,zones);assert.equal(draw.translations,output);
  assert.equal(b.preview.firstChild,draw.targetCanvas);assert.notEqual(b.preview.firstChild,im.canvas);
  b.viewOriginal.click();assert.equal(b.preview.firstChild,im.canvas);
  b.viewOriginal.click();assert.equal(b.preview.firstChild,draw.targetCanvas);
});

test("text mode remains intact; showing image mode or toggling tabs does not perform requests",()=>{
  const b=boot();
  assert.equal(b.instance.isImage(),false);assert.equal(b.form.hidden,false);assert.equal(b.pane.hidden,true);
  b.imageTab.click();assert.equal(b.focus(),b.choose);assert.equal(b.form.hidden,true);assert.equal(b.pane.hidden,false);
  b.textTab.click();assert.equal(b.focus(),b.input);assert.equal(b.form.hidden,false);assert.equal(b.pane.hidden,true);
  assert.equal(b.input.value,"text draft to preserve");assert.equal(b.records.length,0);
  b.instance.cancelInput();assert.equal(b.cancels(),1);
  b.setActive(false);assert.equal(b.isActive(),false);
});

test("new image invalidates deferred old provider result without repainting the new preview",async()=>{
  const t=pending();
  const b=boot({ocr:bytes=>bytes[0]===1?zones:[],translate:()=>t.promise});
  const old=b.image(1), current=b.image(2);
  b.feed(old);await flush();b.send.click();await flush();
  assert.equal(b.records.at(-1).cmd,"translate_image_regions");
  b.feed(current);await flush();
  assert.equal(b.preview.firstChild,current.canvas);assert.equal(b.records.at(-1).payload,current.bytes);
  t.resolve(output);await flush();
  assert.equal(b.preview.firstChild,current.canvas);assert.equal(b.renders.length,0);
  assert.equal(b.send.disabled,true);assert.equal(b.viewOriginal.hidden,true);
});

test("file picker routes through intake; rejecting a second file preserves the current image",async()=>{
  const b=boot({ocr:()=>zones});
  const im=b.image(1), file={name:"synthetic.png"};
  b.feed(im);await flush();
  b.picker.files=[file];b.picker.value="synthetic.png";b.picker.fire("change");
  assert.deepEqual(b.ingests,[file]);assert.equal(b.picker.value,"");
  b.intakeError({message:"invalid synthetic image"});
  assert.equal(b.status.textContent,"invalid synthetic image");
  assert.equal(b.preview.firstChild,im.canvas);assert.equal(b.input.value,"text draft to preserve");
  b.clear.click();assert.equal(b.preview.firstChild,undefined);assert.equal(b.send.disabled,true);
});