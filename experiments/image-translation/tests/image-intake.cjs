"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { dimensions, mount, MAX_BYTES } = require("../ui/image-intake.js");
const delay = () => new Promise(resolve => setImmediate(resolve));
const file = (buffer, type) => new Blob([buffer], {type});

function png(width = 12, height = 9) {
  const data = Buffer.alloc(33);
  data.set([137,80,78,71,13,10,26,10]);
  data.writeUInt32BE(13,8);
  data.write("IHDR",12);
  data.writeUInt32BE(width,16);
  data.writeUInt32BE(height,20);
  return data;
}
function jpeg(width = 12, height = 9) {
  const data = Buffer.from([0xff,0xd8,0xff,0xe1,0,4,1,2,0xff,0xc0,0,8,8,0,0,0,0,1]);
  data.writeUInt16BE(height,13);
  data.writeUInt16BE(width,15);
  return data;
}
function webp(width = 12, height = 9, animated = false) {
  const data = Buffer.alloc(30);
  data.write("RIFF");
  data.writeUInt32LE(data.length - 8,4);
  data.write("WEBP",8);
  data.write("VP8X",12);
  data.writeUInt32LE(10,16);
  data[20] = animated ? 2 : 0;
  data.writeUIntLE(width - 1,24,3);
  data.writeUIntLE(height - 1,27,3);
  return data;
}

function mock() {
  const handlers = new Map();
  const root = {
    addEventListener(name, handler, capture) { assert.equal(capture, true); handlers.set(name, handler); },
    removeEventListener(name, handler, capture) { assert.equal(capture, true); assert.equal(handlers.get(name), handler); handlers.delete(name); }
  };
  const emit = (name, init = {}) => {
    const event = {prevented:false, preventDefault(){this.prevented=true;}, ...init};
    handlers.get(name)?.(event);
    return event;
  };
  return { root, emit, handlers };
}

function browser(t, decode) {
  const originalDocument = globalThis.document, originalBitmap = globalThis.createImageBitmap;
  const stats = { drawn:0, closed:0, decoded:0 };
  globalThis.createImageBitmap = decode ?? (async (input, options) => {
    assert.equal(options.imageOrientation, "from-image");
    ++stats.decoded;
    const {width,height} = dimensions(await input.arrayBuffer());
    return {width, height, close(){++stats.closed;}};
  });
  globalThis.document = {createElement(tag) {
    assert.equal(tag,"canvas");
    return {
      getContext(type, options) {
        assert.equal(type,"2d"); assert.equal(options.alpha,false);
        return {fillRect(x,y,w,h){assert.deepEqual([x,y,w,h],[0,0,12,9]);},
          drawImage(){++stats.drawn;}};
      },
      toBlob(callback,type) {assert.equal(type,"image/png"); callback(file(png(this.width,this.height),"image/png"));}
    };
  }};
  t.after(() => {
    if (originalDocument === undefined) delete globalThis.document; else globalThis.document = originalDocument;
    if (originalBitmap === undefined) delete globalThis.createImageBitmap; else globalThis.createImageBitmap = originalBitmap;
  });
  return stats;
}

test("detects PNG, JPEG and WebP by headers, not extension or clipboard MIME", () => {
  for (const [bytes,mime] of [[png(),"image/png"],[jpeg(),"image/jpeg"],[webp(),"image/webp"]])
    assert.deepEqual(dimensions(bytes),{width:12,height:9,mime});
});

test("rejects disguised vector, corrupt, oversized and animated WebP before browser decode", () => {
  assert.throws(() => dimensions(Buffer.from("<svg width='1' height='1'/>")),/không|Chỉ/i);
  assert.throws(() => dimensions(jpeg().subarray(0,16)),/hợp lệ/);
  assert.throws(() => dimensions(png(4097,1)),/quá lớn/);
  assert.throws(() => dimensions(png(4096,4096)),/quá lớn/);
  assert.throws(() => dimensions(webp(12,9,true)),/WebP động/);
  assert.throws(() => dimensions(webp().subarray(0,29)),/hợp lệ/);
});

test("leaves plain text, IME, untrusted and inactive clipboard actions alone", t => {
  const stats = browser(t);
  const m = mock();
  let active = true;
  const x = mount(m.root,{onImage:()=>assert.fail(),onError:()=>assert.fail(),isActive:()=>active});
  const clipboardData = {items:[{kind:"file",type:"image/png",getAsFile:()=>file(png(),"image/png")}]};
  assert.equal(m.emit("paste",{clipboardData:{types:["text/plain"],items:[{kind:"string",type:"text/plain"}]}}).prevented,false);
  assert.equal(m.emit("paste",{clipboardData,isComposing:true}).prevented,false);
  assert.equal(m.emit("paste",{clipboardData,isTrusted:false}).prevented,false);
  active=false;
  assert.equal(m.emit("paste",{clipboardData}).prevented,false);
  assert.equal(stats.decoded,0);
  x.dispose();
  assert.equal(m.handlers.size,0);
});

test("trusted image paste, file drop and file picker produce normalized in-memory PNG", async t => {
  const stats = browser(t);
  const m = mock(), outcomes=[];
  const x = mount(m.root,{onImage:i=>outcomes.push(i),onError:assert.fail});
  const clipboardData={items:[{kind:"file",type:"image/jpeg",getAsFile:()=>file(jpeg(),"image/jpeg")}]};
  assert.equal(m.emit("paste",{clipboardData,isTrusted:true}).prevented,true);
  await delay();
  const dataTransfer={types:["Files"],files:[file(webp(),"application/octet-stream")]};
  assert.equal(m.emit("dragover",{dataTransfer}).prevented,true);
  assert.equal(dataTransfer.dropEffect,"copy");
  assert.equal(m.emit("drop",{dataTransfer}).prevented,true);
  await delay();
  assert.equal(await x.ingest(file(png(),"image/png")),true);
  assert.equal(outcomes.length,3);
  assert.deepEqual(stats,{drawn:3,closed:3,decoded:3});
  for(const image of outcomes) {
    assert.ok(image.bytes instanceof Uint8Array);
    assert.deepEqual(dimensions(image.bytes),{width:12,height:9,mime:"image/png"});
    assert.equal(image.canvas.width,image.width);
    assert.equal(image.canvas.height,image.height);
  }
});

test("reports multiple files and oversized blobs without decoding; blocks drop navigation for links", async t => {
  const stats = browser(t);
  const m = mock(), errors=[];
  const x = mount(m.root,{onImage:()=>assert.fail(),onError:e=>errors.push(e)});
  const f = file(png(),"image/png");
  assert.equal(m.emit("drop",{dataTransfer:{types:["Files"],files:[f,f]}}).prevented,true);
  await delay();
  assert.equal(await x.ingest({size:MAX_BYTES+1,arrayBuffer(){assert.fail("read oversized source");}}),false);
  assert.equal(m.emit("drop",{dataTransfer:{types:["text/uri-list"],files:[]}}).prevented,true);
  assert.match(errors[0].message,/một ảnh/);
  assert.match(errors[1].message,/quá lớn/);
  assert.match(errors[2].message,/đường dẫn/);
  assert.equal(stats.decoded,0);
});

test("serializes decodes and discards older work without reporting false errors", async t => {
  const waits = [], stats = browser(t, () => new Promise(resolve => waits.push(resolve)));
  const m = mock(), outcomes = [];
  const x = mount(m.root,{onImage:i=>outcomes.push(i),onError:assert.fail});
  const f = file(png(),"image/png");
  const bitmap = () => ({width:12,height:9,close(){++stats.closed;}});
  const outdated = x.ingest(f);
  await delay();
  const superseded = x.ingest(f);
  const current = x.ingest(f);
  assert.equal(waits.length,1);
  waits.shift()(bitmap());
  await delay();
  assert.equal(waits.length,1);
  waits.shift()(bitmap());
  assert.equal(await outdated,false);
  assert.equal(await superseded,false);
  assert.equal(await current,true);
  assert.equal(outcomes.length,1);
  assert.equal(stats.closed,2);
  const canceled = x.ingest(f);
  await delay();
  x.cancel();
  waits.shift()(bitmap());
  assert.equal(await canceled,false);
  assert.equal(outcomes.length,1);
});
