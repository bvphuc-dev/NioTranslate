/* Image intake is local. Only a trusted paste or file drop in the editor enters OCR. */
(function (global) {
  "use strict";
  const MAX_BYTES = 8 * 1024 * 1024;
  const MAX_PIXELS = 12_000_000;
  const MAX_SIDE = 4096;
  const IMAGE_ERROR = "Chỉ hỗ trợ ảnh PNG, JPEG hoặc WebP hợp lệ.";
  const SIZE_ERROR = "Ảnh quá lớn. Hãy dùng ảnh tối đa 8 MB, 12 triệu điểm ảnh và 4096 px mỗi cạnh.";
  const DEAD = Symbol("superseded image");
  const magic = (b, at, chars) => [...chars].every((c, i) => b[at + i] === c.charCodeAt(0));
  const equal = (b, at, bytes) => bytes.every((x, i) => b[at + i] === x);
  const valid = (width, height) => Number.isInteger(width) && Number.isInteger(height) && width > 0 && height > 0 &&
    width <= MAX_SIDE && height <= MAX_SIDE && width * height <= MAX_PIXELS;
  function dimensions(buffer) {
    const b = new Uint8Array(buffer);
    const d = new DataView(b.buffer, b.byteOffset, b.byteLength);
    const shape = (mime, width, height) => {
      if (!width || !height) throw new Error(IMAGE_ERROR);
      if (!valid(width, height)) throw new Error(SIZE_ERROR);
      return { mime, width, height };
    };
    if (b.length >= 33 && equal(b, 0, [137, 80, 78, 71, 13, 10, 26, 10]) && d.getUint32(8) === 13 && magic(b, 12, "IHDR")) {
      return shape("image/png", d.getUint32(16), d.getUint32(20));
    }
    if (b.length >= 4 && equal(b, 0, [0xff, 0xd8])) {
      for (let i = 2; i + 3 < b.length;) {
        if (b[i++] !== 0xff) break;
        while (i < b.length && b[i] === 0xff) ++i;
        const marker = b[i++];
        if (marker === 0xd9 || marker === 0xda || i + 1 >= b.length) break;
        const len = d.getUint16(i);
        if (len < 2 || i + len > b.length) break;
        if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
          if (len < 8) break;
          return shape("image/jpeg", d.getUint16(i + 5), d.getUint16(i + 3));
        }
        i += len;
      }
    }
    if (b.length >= 25 && magic(b, 0, "RIFF") && magic(b, 8, "WEBP")) {
      const chunkSize = d.getUint32(16, true);
      if (d.getUint32(4, true) + 8 !== b.length || chunkSize + 20 > b.length) throw new Error(IMAGE_ERROR);
      if (magic(b, 12, "VP8X") && chunkSize >= 10) {
        if (b[20] & 2) throw new Error("Ảnh WebP động chưa được hỗ trợ.");
        const int24 = i => b[i] | (b[i + 1] << 8) | (b[i + 2] << 16);
        return shape("image/webp", 1 + int24(24), 1 + int24(27));
      }
      if (magic(b, 12, "VP8L") && chunkSize >= 5 && b[20] === 0x2f) {
        const dims = d.getUint32(21, true);
        return shape("image/webp", 1 + (dims & 0x3fff), 1 + ((dims >>> 14) & 0x3fff));
      }
      if (magic(b, 12, "VP8 ") && chunkSize >= 10 && equal(b, 23, [0x9d, 0x01, 0x2a])) {
        return shape("image/webp", d.getUint16(26, true) & 0x3fff, d.getUint16(28, true) & 0x3fff);
      }
    }
    throw new Error(IMAGE_ERROR);
  }
  async function normalize(file, current = () => true) {
    const ensure = () => { if (!current()) throw DEAD; };
    if (!file || typeof file.arrayBuffer !== "function" || !Number.isSafeInteger(file.size) || file.size < 1) throw new Error(IMAGE_ERROR);
    if (file.size > MAX_BYTES) throw new Error(SIZE_ERROR);
    const input = await file.arrayBuffer();
    ensure();
    if (input.byteLength > MAX_BYTES) throw new Error(SIZE_ERROR);
    const source = dimensions(input);
    if (typeof global.createImageBitmap !== "function") throw new Error("Phiên bản WebView này chưa mở được ảnh.");
    let bitmap;
    try {
      bitmap = await global.createImageBitmap(new Blob([input], {type: source.mime}), {imageOrientation: "from-image"});
    } catch {
      ensure();
      throw new Error(IMAGE_ERROR);
    }
    const canvas = global.document.createElement("canvas");
    try {
      ensure();
      const { width, height } = bitmap;
      if (!valid(width, height)) throw new Error(SIZE_ERROR);
      if (!((width === source.width && height === source.height) || (width === source.height && height === source.width))) {
        throw new Error(IMAGE_ERROR);
      }
      canvas.width = width; canvas.height = height;
      const ctx = canvas.getContext("2d", {alpha: false});
      if (!ctx) throw new Error("Không thể chuẩn bị ảnh để nhận chữ.");
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, width, height);
      ctx.drawImage(bitmap, 0, 0);
    } finally { bitmap.close(); }
    const png = await new Promise(resolve => canvas.toBlob(resolve, "image/png"));
    ensure();
    if (!png) throw new Error("Không thể chuẩn bị ảnh để nhận chữ.");
    if (png.size > MAX_BYTES) throw new Error("Ảnh sau khi xử lý vượt 8 MB. Hãy dùng ảnh nhỏ hơn.");
    const bytes = new Uint8Array(await png.arrayBuffer());
    ensure();
    return {bytes, width:canvas.width, height:canvas.height, canvas};
  }
  function mount(root, {onImage, onError = () => {}, isActive = () => true} = {}) {
    let revision = 0, disposed = false, decodeTail = Promise.resolve();
    const active = event => !disposed && event.isTrusted !== false && isActive();
    const prevent = event => event.preventDefault();
    const typesOf = data => Array.from(data?.types ?? []);
    const filesOf = data => Array.from(data?.files ?? []);
    const hasFiles = data => typesOf(data).includes("Files") || filesOf(data).length > 0;
    const hasLink = data => typesOf(data).includes("text/uri-list");
    function take(files) {
      const rev = ++revision;
      const live = () => !disposed && revision === rev && isActive();
      const decode = decodeTail.then(() => {
        if (!live()) throw DEAD;
        if (files.length !== 1) throw new Error("Chỉ nhận một ảnh mỗi lần.");
        return normalize(files[0], live);
      });
      decodeTail = decode.then(() => undefined, () => undefined);
      return decode.then(async image => {
        if (!live()) return false;
        await onImage(image);
        return live();
      }).catch(error => {
        if (error !== DEAD && live()) onError(error);
        return false;
      });
    }
    const paste = event => {
      if (!active(event) || event.isComposing) return;
      const data = event.clipboardData;
      const items = Array.from(data?.items ?? []).filter(item => item.kind === "file" && /^image\//i.test(item.type));
      const files = items.length ? items.map(item => item.getAsFile()).filter(Boolean) : filesOf(data).filter(file => /^image\//i.test(file.type));
      if (!files.length) return;
      prevent(event);
      take(files);
    };
    const over = event => {
      const data = event.dataTransfer;
      if (!hasFiles(data) && !hasLink(data)) return;
      prevent(event);
      if (data) data.dropEffect = active(event) && hasFiles(data) ? "copy" : "none";
    };
    const drop = event => {
      const data = event.dataTransfer;
      if (!hasFiles(data) && !hasLink(data)) return;
      prevent(event);
      const files = filesOf(data);
      if (files.length && active(event)) take(files);
      else if (active(event)) onError(new Error("Hãy thả tệp ảnh, không phải đường dẫn."));
    };
    const handlers = [["paste", paste], ["dragover", over], ["drop", drop]];
    handlers.forEach(([name, fn]) => root.addEventListener(name, fn, true));
    return {
      ingest(file) { return !disposed && isActive() ? take([file]) : Promise.resolve(false); },
      cancel() { ++revision; },
      dispose() {
        disposed = true; ++revision;
        handlers.forEach(([name, fn]) => root.removeEventListener(name, fn, true));
      }
    };
  }
  const api = Object.freeze({ mount, dimensions, MAX_BYTES, MAX_PIXELS, MAX_SIDE });
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else global.NioImageIntake = api;
})(globalThis);
