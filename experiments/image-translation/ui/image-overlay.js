/* Raster output only. All coordinates are in decoded source-image pixels. */
(function (root) {
  "use strict";
  const MAX_REGIONS = 512;
  const MAX_TEXT = 4096;
  const MIN_SIZE = 9;
  const FAMILY = '"Segoe UI", Arial, sans-serif';
  const segments = typeof Intl.Segmenter === "function" ? new Intl.Segmenter("vi", { granularity: "grapheme" }) : null;
  const graphemes = text => segments ? [...segments.segment(text)].map(g => g.segment) : Array.from(text);

  function metrics(ctx, text) {
    const m = ctx.measureText(text);
    const left = Math.max(0, m.actualBoundingBoxLeft || 0);
    return {
      left, width: left + Math.max(m.width, m.actualBoundingBoxRight || 0),
      ascent: m.actualBoundingBoxAscent || 0, descent: m.actualBoundingBoxDescent || 0
    };
  }
  function wrapped(ctx, text, size, width, height) {
    ctx.font = "600 " + size + "px " + FAMILY;
    ctx.textAlign = "left";
    ctx.textBaseline = "alphabetic";
    const lineHeight = Math.ceil(size * 1.22);
    const maxLines = Math.floor(height / lineHeight);
    const lines = [];
    function push(line) {
      if (lines.length === maxLines || metrics(ctx, line).width > width) return false;
      lines.push(line);
      return true;
    }
    if (maxLines < 1) return null;
    for (const paragraph of text.split("\n")) {
      let line = "";
      for (const word of paragraph.trim().split(/\s+/u).filter(Boolean)) {
        const candidate = line ? line + " " + word : word;
        if (metrics(ctx, candidate).width <= width) { line = candidate; continue; }
        if (line && !push(line)) return null;
        if (metrics(ctx, word).width <= width) { line = word; continue; }
        line = "";
        for (const glyph of graphemes(word)) {
          if (metrics(ctx, line + glyph).width <= width) { line += glyph; continue; }
          if (!line || !push(line) || metrics(ctx, glyph).width > width) return null;
          line = glyph;
        }
      }
      if (!push(line)) return null;
    }
    const outlines = lines.map(line => metrics(ctx, line));
    // Font probe includes Vietnamese capitals, stacked diacritics and descenders.
    const probe = metrics(ctx, "Ữ Tiếng Việt gỵ");
    const ascent = Math.max(Math.ceil(size * .74), probe.ascent, ...outlines.map(x => x.ascent));
    const descent = Math.max(Math.ceil(size * .18), probe.descent, ...outlines.map(x => x.descent));
    if (ascent + descent > lineHeight) return null;
    return { size, lines, outlines, lineHeight, baseline: (lineHeight + ascent - descent) / 2 };
  }
  function fit(ctx, text, width, height) {
    let lo = MIN_SIZE, hi = Math.min(120, Math.floor(height)), best = null;
    while (lo <= hi) {
      const size = (lo + hi) >> 1;
      const plan = wrapped(ctx, text, size, width, height);
      if (plan) { best = plan; lo = size + 1; }
      else { hi = size - 1; }
    }
    return best;
  }
  function box(r, width, height) {
    if (!r || ![r.x, r.y, r.width, r.height].every(Number.isSafeInteger)
        || r.x < 0 || r.y < 0 || r.width < 1 || r.height < 1
        || r.width > width - r.x || r.height > height - r.y) return null;
    return { x:r.x, y:r.y, w:r.width, h:r.height };
  }
  const intersects = (a,b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
  const srgb = b => { const c = b / 255; return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4; };
  const luminance = rgb => .2126 * srgb(rgb[0]) + .7152 * srgb(rgb[1]) + .0722 * srgb(rgb[2]);
  function colors(ctx, r, width, height) {
    const sum = [0,0,0];
    let count = 0;
    const point = (x,y) => {
      if (x < 0 || x >= width || y < 0 || y >= height) return;
      try {
        const d = ctx.getImageData(x,y,1,1).data;
        if (d[3] < 240) return;
        count++;
        for (let i = 0; i < 3; i++) sum[i] += d[i];
      } catch (_) { /* Use the opaque fallback rather than sampling unrelated pixels. */ }
    };
    for (const n of [.2,.5,.8]) {
      const x = r.x + Math.floor((r.w - 1) * n), y = r.y + Math.floor((r.h - 1) * n);
      point(x,r.y-1); point(x,r.y+r.h); point(r.x-1,y); point(r.x+r.w,y);
    }
    let rgb = count ? sum.map(value => Math.round(value / count)) : [28,35,44];
    const dark = luminance(rgb) < .179;
    for (let i = 0; i < 8; i++) {
      const l = luminance(rgb);
      if ((dark ? 1.05 / (l + .05) : (l + .05) / .05) >= 7) break;
      rgb = rgb.map(c => dark ? Math.floor(c * .86) : Math.ceil(c + (255 - c) * .16));
    }
    return { matte: "rgb(" + rgb.join(",") + ")", ink: dark ? "#fff" : "#000" };
  }
  const validId = id => Number.isSafeInteger(id) && id >= 0;
  function indexTranslations(translations) {
    const map = new Map(), duplicate = new Set();
    for (const tr of translations) {
      if (!tr || !validId(tr.id)) continue;
      if (map.has(tr.id)) duplicate.add(tr.id);
      else map.set(tr.id,tr);
    }
    for (const id of duplicate) map.delete(id);
    return map;
  }
  function draw({sourceCanvas,targetCanvas,regions,translations}) {
    if (!sourceCanvas || !targetCanvas || sourceCanvas === targetCanvas) throw new TypeError("Separate image canvases required");
    if (!Array.isArray(regions) || !Array.isArray(translations)) throw new TypeError("Image regions and translations required");
    const {width,height} = sourceCanvas;
    if (!Number.isSafeInteger(width) || width < 1 || !Number.isSafeInteger(height) || height < 1) throw new RangeError("Invalid image dimensions");
    const source = sourceCanvas.getContext("2d");
    targetCanvas.width = width; targetCanvas.height = height;
    const target = targetCanvas.getContext("2d");
    if (!source || !target) throw new Error("Canvas 2D unavailable");
    target.drawImage(sourceCanvas,0,0);
    const ids = regions.map(r => r && r.id).filter(validId);
    if (regions.length > MAX_REGIONS || translations.length > MAX_REGIONS) return [...new Set(ids)];
    const src = regions.map(r => ({ id:r && r.id, bounds:box(r,width,height) }));
    const localized = indexTranslations(translations);
    const unresolved = new Set();
    for (const [i,item] of src.entries()) {
      if (!validId(item.id)) continue;
      const tr = localized.get(item.id);
      const r = item.bounds;
      if (!r || src.some((other,j) => i !== j && other.id === item.id)) { unresolved.add(item.id); continue; }
      if (tr && (tr.preserve === true || (typeof item.text === "string" && typeof tr.text === "string" && tr.text.normalize("NFC").trim() === item.text.normalize("NFC").trim()))) continue;
      const text = tr && typeof tr.text === "string" && tr.text.length <= MAX_TEXT
        ? tr.text.normalize("NFC").replace(/\r\n?/g,"\n").trim() : "";
      if (!text || src.some((other,j) => i !== j && other.bounds && intersects(r,other.bounds))) {
        unresolved.add(item.id); continue;
      }
      const padX = Math.max(2, Math.min(8, Math.round(r.w * .035)));
      const padY = Math.max(1, Math.min(8, Math.round(r.h * .045)));
      target.save();
      try {
        const plan = fit(target,text,r.w-2*padX,r.h-2*padY);
        if (!plan) { unresolved.add(item.id); continue; }
        const color = colors(source,r,width,height);
        target.beginPath();
        target.rect(r.x,r.y,r.w,r.h);
        target.clip();
        target.fillStyle = color.matte;
        target.fillRect(r.x,r.y,r.w,r.h);
        target.fillStyle = color.ink;
        target.font = "600 " + plan.size + "px " + FAMILY;
        target.textAlign = "left";
        target.textBaseline = "alphabetic";
        const top = r.y + Math.floor((r.h - plan.lines.length * plan.lineHeight) / 2);
        for (const [j,line] of plan.lines.entries()) {
          if (line) target.fillText(line,r.x+padX+plan.outlines[j].left,top+plan.baseline+j*plan.lineHeight);
        }
      } finally { target.restore(); }
    }
    return [...unresolved];
  }
  const api = Object.freeze({draw});
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.NioImageOverlay = api;
})(typeof globalThis === "object" ? globalThis : this);