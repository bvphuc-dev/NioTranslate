(()=>{const stage=document.querySelector('#demo'),b=document.querySelector('#bat-demo'),panel=document.querySelector('#khung-dich');let pinned=false;function show(on){panel.hidden=!on;b.setAttribute('aria-expanded',String(on));b.textContent=on?(pinned?'↔ Close demo':'↔ Keep open'):'↔ Open demo'}b.addEventListener('pointerenter',e=>{if(e.pointerType==='mouse')show(true)});stage.addEventListener('pointerleave',e=>{if(e.pointerType==='mouse'&&!pinned)show(false)});b.addEventListener('click',()=>{pinned=!pinned;show(pinned)});stage.addEventListener('keydown',e=>{if(e.key==='Escape'){pinned=false;show(false);b.focus()}})})();


/* Pointer artwork is local, temporary, decorative, and never intercepts input. */
(() => {
  const motion = matchMedia('(prefers-reduced-motion: reduce)');
  const mouse = matchMedia('(hover: hover) and (pointer: fine)');
  const highContrast = matchMedia('(forced-colors: active)');
  let layer = null, frame = 0, lastAt = -Infinity, lastX = NaN, lastY = NaN, nextPoint = null;
  const enabled = () => mouse.matches && !motion.matches && !highContrast.matches && !document.hidden;
  function reset(){
    if (frame) cancelAnimationFrame(frame);
    frame = 0; nextPoint = null; lastAt = -Infinity; lastX = lastY = NaN;
    if (layer) { layer.remove(); layer = null; }
  }
  function draw(now){
    frame = 0;
    const point = nextPoint;
    nextPoint = null;
    if (!point || !enabled() || now - lastAt < 105) return;
    const [x,y] = point;
    if (Number.isFinite(lastX) && Math.hypot(x - lastX, y - lastY) < 35) return;
    if (!layer) {
      layer = document.createElement('div');
      layer.className = 'pointer-ripples';
      layer.setAttribute('aria-hidden','true');
      document.body.append(layer);
    }
    if (layer.childElementCount >= 3) return;
    const mark = document.createElement('i');
    mark.className = 'pointer-ripple'; mark.style.left = x + 'px'; mark.style.top = y + 'px';
    layer.append(mark);
    lastX = x; lastY = y; lastAt = now;
    setTimeout(() => mark.remove(), 545);
  }
  document.addEventListener('pointermove', e => {
    if (!enabled() || e.pointerType !== 'mouse' || e.buttons) return;
    nextPoint = [e.clientX,e.clientY];
    if (!frame) frame = requestAnimationFrame(draw);
  }, {passive:true});
  for (const mq of [motion,mouse,highContrast]) mq.addEventListener('change',reset);
  document.addEventListener('visibilitychange',reset);
  window.addEventListener('pagehide',reset);
})();
