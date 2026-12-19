'use strict';
const assert = require("node:assert/strict");
const {test} = require("node:test"), vm = require("node:vm"), fs = require("node:fs"), path = require("node:path");
const ui = path.join(__dirname,"..","ui");
const html = fs.readFileSync(path.join(ui,"index.html"),"utf8");
const flush=()=>new Promise(resolve=>setImmediate(resolve));
const deferred=()=>{let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return{promise,resolve,reject};};
async function boot({provider=()=>"mock result", withMotion=false}={}){
 const records=[], listeners=new Map(), timers=new Map(), keyed=new Map(), copies=[]; let tick=0, active=null;
 class El {
  constructor(tag){this.tag=tag;this.children=[];this.attrs={};this.events={};this.dataset={};this.value="";this.textContent="";this.isConnected=true;}
  setAttribute(k,v){this.attrs[k]=String(v);if(k==="id"){this.id=v;keyed.set(v,this);}}
  addEventListener(k,v){(this.events[k]??=[]).push(v);}
  removeEventListener(k,v){this.events[k]=(this.events[k]??[]).filter(fn=>fn!==v);}
  append(...nodes){for(const node of nodes){this.children.push(node);if(this.tag==="form")node.form=this;}}
  replaceChildren(...nodes){this.children=nodes;}
  async fire(k,extra={}){const event={target:this,defaultPrevented:false,preventDefault(){this.defaultPrevented=true;},...extra};for(const f of this.events[k]??[])await f(event);return event;}
  requestSubmit(){void this.fire("submit");}
  focus(){active=this;}
 }
 const app=new El("main"), doc=new El("document");
 if(withMotion) El.prototype.getAnimations=function(){return this.effects??[];};
 Object.assign(doc,{createElement:t=>new El(t),createElementNS:(_,t)=>new El(t),createTextNode:t=>Object.assign(new El("text"),{textContent:t}),
 querySelector:id=>id==="#app"?app:keyed.get(id.slice(1))});
 const tauri={core:{invoke:async(cmd,payload)=>{
   records.push({cmd,payload});if(cmd==="get_settings")return{theme:"dark",target_lang:"vi"};if(cmd==="translate_text")return provider(payload);
 }},event:{listen:async(name,fn)=>{records.push({listen:name});listeners.set(name,fn);return()=>{};}}};
 const ctx=vm.createContext({window:{__TAURI__:tauri},document:doc,location:{search:""},URLSearchParams,Node:El,matchMedia:()=>({matches:false}),
   navigator:{clipboard:{writeText:async(text)=>{copies.push(text);}}},
   requestAnimationFrame:f=>setImmediate(f),setTimeout:f=>{timers.set(++tick,f);return tick;},clearTimeout:k=>timers.delete(k),
   getComputedStyle:()=>({opacity:"1"})});
 for(const [,src] of html.matchAll(/<script defer src="\.\/([^"]+)"><\/script>/g)) vm.runInContext(fs.readFileSync(path.join(ui,src),"utf8"),ctx);
 await flush();
 return {app,doc,records,keyed,copies,active:()=>active,frame:(view,revision,focus=false)=>listeners.get("vertical-view")({payload:{view,revision,focus}}),
   settle:async()=>{for(const [key,fn]of [...timers]){timers.delete(key);fn();}await flush();}};
}
test("actual index order subscribes before ready; hover only presents the rail",async()=>{
 const b=await boot(),[rail,composer]=b.app.children;
 assert.deepEqual(b.records.map(v=>v.listen||v.cmd),["get_settings","vertical-view","settings-updated","preview_hover"]);
 assert.equal(b.records.at(-1).payload.signal,"ready");assert.ok(rail.inert && composer.inert);
 b.frame("rail",1); assert.equal(rail.inert,false);assert.equal(composer.inert,true);
 assert.equal(b.records.filter(v=>v.cmd==="translate_text").length,0);assert.equal(b.active(),null);
 await b.settle();assert.equal(b.records.at(-1).payload.painted,1);assert.equal(b.active(),null);
});
test("cancelled animations ACK exactly the visible current revision without focusing",async()=>{
 const b=await boot({withMotion:true}),d=deferred();const [rail]=b.app.children;
 const anim={playState:"running",finished:d.promise};rail.effects=[anim];
 b.frame("rail",9);anim.playState="idle";d.reject(new Error("cancelled"));await flush();await flush();await flush();
 assert.deepEqual(b.records.filter(v=>v.payload?.painted).map(v=>v.payload.painted),[9]);
 assert.equal(b.app.dataset.settled,"true");assert.equal(b.active(),null);
});
test("superseded reveals never ACK a stale revision or steal focus",async()=>{
 const b=await boot({withMotion:true}),d=deferred();const composer=b.app.children[1];
 composer.effects=[{playState:"running",finished:d.promise}];
 b.frame("composer",5,true);b.frame("hidden",6);b.frame("composer",4,true);d.resolve();await b.settle();
 assert.equal(b.records.filter(v=>v.payload?.painted!==undefined).length,0);
 assert.equal(b.active(),null);assert.equal(b.app.dataset.view,"hidden");
});
test("Enter sends once, shows pending, then source/copy controls act only on the result",async()=>{
 const d=deferred(),b=await boot({provider:()=>d.promise}),[rail]=b.app.children,input=b.keyed.get("source");
 b.frame("rail",1);await b.settle();await rail.children[1].fire("click");
 assert.equal(b.records.at(-1).payload.signal,"compose");assert.equal(b.records.filter(v=>v.cmd==="translate_text").length,0);
 b.frame("composer",2,true);await b.settle();assert.equal(b.active(),input);input.value="draft";
 assert.equal((await input.fire("keydown",{key:"Enter",shiftKey:true})).defaultPrevented,false);
 assert.equal(b.records.filter(v=>v.cmd==="translate_text").length,0);
 assert.equal((await input.fire("keydown",{key:"Enter"})).defaultPrevented,true);
 await flush();assert.equal(b.keyed.get("translation-status").dataset.phase,"pending");
 await input.fire("keydown",{key:"Enter"});assert.equal(b.records.filter(v=>v.cmd==="translate_text").length,1);
 d.resolve("mock result");await flush();
 assert.equal(b.keyed.get("result").textContent,"mock result");
 assert.equal(b.keyed.get("submitted-source").hidden,true);
 await b.keyed.get("toggle-source").fire("click");assert.equal(b.keyed.get("submitted-source").hidden,false);
 assert.equal(b.keyed.get("submitted-source-text").textContent,"draft");
 assert.equal(b.keyed.get("result-panel").hidden,false);
 assert.equal(b.copies.length,0);await b.keyed.get("copy-result").fire("click");assert.deepEqual(b.copies,["mock result"]);
 await b.doc.fire("keydown",{key:"Escape"});assert.equal(b.records.at(-1).payload.signal,"back");
 b.frame("hidden",3);await b.keyed.get("translation-form").fire("submit");assert.equal(b.records.filter(v=>v.cmd==="translate_text").length,1);
 b.frame("composer",4,true);await b.settle();assert.equal(input.value,"draft");
});
test("provider failure hides stale output, keeps draft, and does not expose raw details",async()=>{
 const b=await boot({provider:()=>{throw new Error("token=secret");}});
 b.frame("composer",1,true);await b.settle();const input=b.keyed.get("source");input.value="giu nguyen";
 await input.fire("keydown",{key:"Enter"});await flush();
 const status=b.keyed.get("translation-status");assert.equal(status.dataset.phase,"error");
 assert.ok(status.textContent.length>0 && !status.textContent.includes("secret"));
 assert.equal(b.keyed.get("result-panel").hidden,true);assert.equal(b.keyed.get("copy-result").disabled,true);
 assert.equal(input.value,"giu nguyen");assert.equal(b.copies.length,0);
});

test("finishing an explicit request while hidden keeps its result but never reopens or refocuses",async()=>{
 const d=deferred(),b=await boot({provider:()=>d.promise}),input=b.keyed.get("source");
 b.frame("composer",1,true);await b.settle();input.value="requested content";await input.fire("keydown",{key:"Enter"});
 b.frame("hidden",2);await b.settle();const commands=b.records.length;
 d.resolve("completed while hidden");await flush();
 assert.equal(b.app.dataset.view,"hidden");assert.ok(b.app.children[1].inert);
 assert.equal(b.records.length,commands);assert.equal(b.copies.length,0);
 b.frame("composer",3,true);await b.settle();
 assert.equal(input.value,"requested content");assert.equal(b.keyed.get("result").textContent,"completed while hidden");
});



test("the rail N is decorative; real composer open/back/close controls never submit",async()=>{
 const b=await boot(), [rail,composer]=b.app.children;
 b.frame("rail",1);await b.settle();
 assert.equal(rail.children[0].tag,"svg");
 assert.equal(rail.children[0].attrs["aria-hidden"],"true");
 const before=b.records.length;await rail.children[0].fire("click");
 assert.equal(b.records.length,before);assert.equal(b.app.dataset.view,"rail");
 await rail.children[1].fire("click");assert.equal(b.records.at(-1).payload.signal,"compose");
 b.frame("composer",2,true);await b.settle();
 const draft=b.keyed.get("source");draft.value="không xóa";
 const buttons=composer.children[0].children;
 assert.equal(buttons.at(-1).attrs["aria-label"],"Đóng");
 await buttons.at(-1).fire("click");assert.equal(b.records.at(-1).payload.signal,"close");
 assert.equal(b.records.some(v=>v.cmd==="translate_text"),false);assert.equal(draft.value,"không xóa");
});
