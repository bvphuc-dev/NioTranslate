const test = require("node:test"), assert = require("node:assert/strict");
const {draw} = require("../ui/image-overlay.js");

function fixture(pixel = [219,227,237,255]){
  const calls = [];
  const sourceCanvas = {width:400,height:300,getContext:()=>({
    getImageData(x,y,w,h){
      assert.ok(x>=0 && x<400 && y>=0 && y<300);
      assert.deepEqual([w,h],[1,1]);
      calls.push(["sample",x,y]);
      return {data:pixel};
    }
  })};
  const targetCtx = {
    font:"10px Arial", fillStyle:"", measureText(text){
      const size=Number(this.font.match(/\d+px/)[0].slice(0,-2));
      return {width:[...text].filter(c=>!/\p{Mark}/u.test(c)).length*size*.56,actualBoundingBoxAscent:size*.77,actualBoundingBoxDescent:size*.18};
    },
    drawImage(...args){calls.push(["copy",...args]);},
    save(){calls.push(["save"]);},
    restore(){calls.push(["restore"]);},
    beginPath(){calls.push(["begin"]);},
    rect(...args){calls.push(["rect",...args]);},
    clip(){calls.push(["clip"]);},
    fillRect(...args){calls.push(["matte",this.fillStyle,...args]);},
    fillText(...args){calls.push(["text",this.fillStyle,...args]);}
  };
  const targetCanvas={width:21,height:40,getContext:()=>targetCtx};
  return {sourceCanvas,targetCanvas,calls};
}

test("copies original at decoded dimensions, clips a multiline Vietnamese result to its actual box",()=>{
  const f=fixture();
  const regions=[{id:7,x:2,y:10,width:160,height:78}];
  const value="Tie\u0302\u0301ng Việt rất rõ: Nguyễn, Thắng, Đường";
  const unresolved=draw({...f,regions,translations:[{id:7,text:value,preserve:false}]});
  assert.deepEqual(unresolved,[]);
  assert.deepEqual([f.targetCanvas.width,f.targetCanvas.height],[400,300]);
  assert.deepEqual(f.calls[0],["copy",f.sourceCanvas,0,0]);
  const rect=f.calls.find(x=>x[0]==="rect"), matte=f.calls.find(x=>x[0]==="matte");
  assert.deepEqual(rect,["rect",2,10,160,78]);
  assert.deepEqual(matte.slice(2),[2,10,160,78]);
  assert.ok(f.calls.findIndex(x=>x[0]==="clip")<f.calls.indexOf(matte));
  const lines=f.calls.filter(x=>x[0]==="text");
  assert.ok(lines.length>=2);
  assert.equal(lines.map(x=>x[2]).join(" "),value.normalize("NFC"));
  assert.ok(lines.every(x=>x[1]==="#000" && x[3]>=2 && x[3]<162 && x[4]>=10 && x[4]<88));
});

test("missing, duplicated, invalid, overlapped and unreadably short boxes remain original",()=>{
  const f=fixture();
  const regions=[
    {id:1,x:0,y:0,width:80,height:25},
    {id:2,x:399,y:20,width:4,height:55},
    {id:3,x:1,y:30,width:8,height:9},
    {id:4,x:100,y:30,width:50,height:50},
    {id:5,x:130,y:30,width:90,height:50},
    {id:6,x:160,y:10,width:20,height:10},
    {id:6,x:185,y:10,width:20,height:10},
    {id:7,x:1,y:160,width:100,height:100}
  ];
  const translations=[
    {id:1,text:"Giữ",preserve:true},
    {id:2,text:"Tràn vùng"},
    {id:3,text:"Không thể đủ chỗ ở cỡ chữ đọc được"},
    {id:4,text:"Chồng vùng"},
    {id:5,text:"Giữ vùng thứ hai",preserve:true},
    {id:6,text:"Lặp vùng"},
    {id:7,text:"Trùng bản dịch"},
    {id:7,text:"Hai bản dịch"}
  ];
  assert.deepEqual(draw({...f,regions,translations}),[2,3,4,6,7]);
  assert.equal(f.calls.filter(x=>x[0]==="matte"||x[0]==="text").length,0);
});

test("does not erase or truncate long translations that cannot fit",()=>{
  const f=fixture();
  const regions=[{id:0,x:10,y:10,width:55,height:21},{id:1,x:99,y:74,width:200,height:100}];
  const translations=[{id:0,text:"Đây là bản dịch dài. ".repeat(40)},{id:1,text:"Thực tế"}];
  assert.deepEqual(draw({...f,regions,translations}),[0]);
  assert.deepEqual(f.calls.filter(x=>x[0]==="rect"),[["rect",99,74,200,100]]);
  assert.deepEqual(f.calls.filter(x=>x[0]==="text").map(x=>x[2]),["Thực tế"]);
});

test("safe dark fallback when no neighboring pixels exist or the ring is transparent",()=>{
  const f=fixture([255,255,255,0]);
  assert.deepEqual(draw({...f,regions:[{id:3,x:0,y:0,width:400,height:300}],translations:[{id:3,text:"Tiếng Việt"}]}),[]);
  assert.deepEqual(f.calls.filter(x=>x[0]==="sample"),[]);
  assert.equal(f.calls.find(x=>x[0]==="text")[1],"#fff");
});

test("touching boxes do not overlap; result is unaffected by CSS viewport dimensions",()=>{
  const f=fixture([16,24,33,255]);
  f.sourceCanvas.clientWidth=21; f.targetCanvas.clientWidth=10;
  const regions=[{id:4,x:0,y:205,width:150,height:48},{id:9,x:150,y:205,width:150,height:48}];
  const translations=[{id:4,text:"Một"},{id:9,text:"Hai"}];
  assert.deepEqual(draw({...f,regions,translations}),[]);
  assert.deepEqual(f.calls.filter(x=>x[0]==="rect"),[["rect",0,205,150,48],["rect",150,205,150,48]]);
  assert.equal(f.calls.find(x=>x[0]==="text")[1],"#fff");
  assert.throws(()=>draw({...f,targetCanvas:f.sourceCanvas,regions,translations}), /Separate/);
});
test("common 16-pixel OCR line has enough room for a readable one-line replacement",()=>{
  const f=fixture();
  const regions=[{id:2,x:20,y:12,width:110,height:16}];
  assert.deepEqual(draw({...f,regions,translations:[{id:2,text:"Tiếng Việt"}]}),[]);
  assert.deepEqual(f.calls.find(x=>x[0]==="rect"),["rect",20,12,110,16]);
  assert.equal(f.calls.find(x=>x[0]==="text")[2],"Tiếng Việt");
});