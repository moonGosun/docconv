/* docconv 前端：无构建步骤、零外部依赖。 */

const ROUTE_ORDER = ["pdf", "typ", "docx", "png", "jpg", "extract", "merge"];
const DEFAULT_ROUTES = {
  pdf: {
    id: "pdf", title: "转为 PDF", label: "PDF 文档", sub: "排版输出", icon: "ic-pdf", tone: "coral",
    desc: "Typst 排版输出高质量 PDF，标题、表格、图片与公式原样保留。",
    from: ["docx", "xlsx", "pptx", "typ"], steps: ["解析文档", "Typst 排版", "输出 PDF"], minFiles: 1,
  },
  typ: {
    id: "typ", title: "转为 Typst 源码", label: "Typst 源码", sub: ".typ 可编辑", icon: "ic-pen", tone: "violet",
    desc: "生成可编辑、可版本管理的 .typ 源文件，方便二次排版。",
    from: ["docx", "xlsx", "pptx"], steps: ["解析文档", "生成 Typst 标记"], minFiles: 1,
  },
  docx: {
    id: "docx", title: "转为 Word", label: "Word 文档", sub: "原样 / 可编辑", icon: "ic-word", tone: "blue",
    desc: "原样还原版式，或重排为可编辑文字与表格。",
    from: ["pdf"], steps: ["分析 PDF 版面", "重建 Word 文档"], minFiles: 1,
  },
  png: {
    id: "png", title: "导出 PNG 图片", label: "PNG 图片", sub: "无损 · 高清", icon: "ic-image", tone: "emerald",
    desc: "每页渲染为高清无损 PNG，单页直接输出图片，多页自动打包为 ZIP。",
    from: ["pdf", "docx", "xlsx", "pptx", "typ"], steps: ["解析内容", "渲染页面", "单页输出图片 / 多页打包 ZIP"], minFiles: 1,
  },
  jpg: {
    id: "jpg", title: "导出 JPG 图片", label: "JPG 图片", sub: "更小体积", icon: "ic-image", tone: "amber",
    desc: "每页渲染为高清 JPG，体积更小，单页直接输出图片，多页自动打包为 ZIP。",
    from: ["pdf", "docx", "xlsx", "pptx", "typ"], steps: ["解析内容", "渲染页面", "单页输出图片 / 多页打包 ZIP"], minFiles: 1,
  },
  extract: {
    id: "extract", title: "抽取 PDF 页面", label: "抽取页面", sub: "导出新 PDF", icon: "ic-scissors", tone: "cyan",
    desc: "按页码范围导出为新 PDF，支持 1-3,5、3-、-2 等写法。",
    from: ["pdf"], steps: ["解析页码范围", "抽取页面"], minFiles: 1,
  },
  merge: {
    id: "merge", title: "合并 PDF", label: "合并 PDF", sub: "按序合成", icon: "ic-merge", tone: "indigo",
    desc: "按文件列表顺序，把多个 PDF 合并成一个文件。",
    from: ["pdf"], steps: ["读取多个 PDF", "按顺序合并"], minFiles: 2,
  },
};

const ALLOWED_EXTS = ["docx", "xlsx", "pptx", "pdf", "typ"];
const EXT_LABELS = { docx: "Word 文档", xlsx: "Excel 工作簿", pptx: "PowerPoint", pdf: "PDF 文档", typ: "Typst 源码", png: "PNG 图片", jpg: "JPG 图片" };
const TYPE_LABELS = { pdf: "PDF", docx: "DOC", xlsx: "XLS", pptx: "PPT", typ: "TYP", png: "PNG", jpg: "JPG", zip: "ZIP", other: "FILE" };
const MODE_LABELS = {
  pdf: "转为 PDF", typ: "转为 Typst", docx: "PDF 转 Word", png: "导出 PNG", jpg: "导出 JPG",
  extract: "抽取页面", merge: "合并 PDF",
  office2pdf: "文档转 PDF", office2typ: "文档转 Typst", pdf2docx: "PDF 转 Word",
  pdf2img: "PDF 转图片", pdf_extract: "PDF 页面抽取", pdf_merge: "PDF 合并",
};
const HISTORY_DB = "docconv-history";
const HISTORY_STORE = "entries";
const HISTORY_LIMIT = 24;
const MAX_BATCH_BYTES = 300 * 1024 * 1024;
const CLIENT_CONCURRENCY = 2;
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent || "");
const SHORTCUT_MOD = IS_MAC ? "⌘" : "Ctrl";

const $ = (id) => document.getElementById(id);
const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));

const state = {
  routes: Object.fromEntries(ROUTE_ORDER.map((id) => [id, { ...DEFAULT_ROUTES[id], from: [...DEFAULT_ROUTES[id].from], steps: [...DEFAULT_ROUTES[id].steps] }])),
  caps: null,
  availability: new Map(),
  files: [],
  fileSeq: 0,
  route: null,
  preferredRoute: null,
  layout: "visual",
  dpi: 300,
  quality: 92,
  pagesByRoute: { png: "", jpg: "", extract: "1" },
  converting: false,
  cancelRequested: false,
  jobToken: 0,
  activeXhrs: new Set(),
  currentEntryId: null,
  batchEntryId: null,
  entries: [],
  activeEntryId: null,
  dbPromise: null,
  token: null,
  tokenPromise: null,
  preview: null,
  previewToken: 0,
  pdfjsPromise: null,
  pdfPageCounts: new Map(),
  pdfPagePending: new Map(),
  pdfPageProbeToken: 0,
  modalKind: null,
  lastFocus: null,
};

function specOf(id) {
  return state.routes[id] || null;
}

/* ---------------- small helpers ---------------- */
function formatSize(bytes) {
  if (!Number.isFinite(bytes)) return "—";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

function extOf(name) {
  const index = name.lastIndexOf(".");
  return index >= 0 ? name.slice(index + 1).toLowerCase() : "";
}

function kindOf(name) {
  const ext = extOf(name);
  const kind = ext === "jpeg" ? "jpg" : ext;
  return ["pdf", "docx", "xlsx", "pptx", "typ", "png", "jpg", "zip"].includes(kind) ? kind : "other";
}

function filenameFromDisposition(header) {
  if (!header) return null;
  const utf8 = /filename\*\s*=\s*UTF-8''([^;]+)/i.exec(header);
  if (utf8) {
    try {
      return decodeURIComponent(utf8[1].trim().replace(/^"|"$/g, ""));
    } catch (err) {
      return null;
    }
  }
  const quoted = /filename\s*=\s*"([^"]+)"/i.exec(header);
  if (quoted) return quoted[1];
  const plain = /filename\s*=\s*([^;]+)/i.exec(header);
  return plain ? plain[1].trim() : null;
}

function formatClock(timestamp) {
  if (!timestamp) return "";
  return new Date(timestamp).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" });
}

function dayLabel(timestamp) {
  const date = new Date(timestamp);
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const yesterday = today - 86400000;
  if (timestamp >= today) return "今天";
  if (timestamp >= yesterday) return "昨天";
  return `${date.getMonth() + 1}月${date.getDate()}日`;
}

function modeLabel(mode) {
  return MODE_LABELS[mode] || mode || "转换";
}

function iconHtml(id, cls = "icon") {
  return `<svg class="${cls}"><use href="#${id}"></use></svg>`;
}

function setToneClass(el, tone) {
  el.className = el.className.replace(/\btone-[a-z]+\b/g, "").trim() + ` tone-${tone}`;
}

function showToast(message, kind = "ok") {
  const stack = $("toast-stack");
  if (!stack) return;
  const toast = document.createElement("div");
  toast.className = `toast ${kind === "error" ? "error" : kind === "info" ? "info" : ""}`;
  const icon = kind === "error" ? "ic-alert" : kind === "info" ? "ic-info" : "ic-check";
  toast.innerHTML = `${iconHtml(icon)}<span></span>`;
  toast.querySelector("span").textContent = message;
  stack.appendChild(toast);
  const lifetime = kind === "error" ? 5600 : 3400;
  setTimeout(() => {
    toast.classList.add("out");
    setTimeout(() => toast.remove(), 260);
  }, lifetime);
}

function copyText(text) {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    return navigator.clipboard.writeText(text).catch(() => fallbackCopy(text));
  }
  return Promise.resolve(fallbackCopy(text));
}

function fallbackCopy(text) {
  const area = document.createElement("textarea");
  area.value = text;
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.appendChild(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch (err) {
    ok = false;
  }
  area.remove();
  return ok;
}

/* ---------------- theme ---------------- */
function applyTheme(theme) {
  document.documentElement.dataset.theme = theme;
  const icon = $("theme-icon");
  if (icon) icon.setAttribute("href", theme === "dark" ? "#ic-sun" : "#ic-moon");
  const btn = $("theme-toggle");
  if (btn) btn.title = theme === "dark" ? "切换到浅色主题" : "切换到深色主题";
}

/* ---------------- IndexedDB history ---------------- */
function openHistoryDb() {
  if (!state.dbPromise) {
    state.dbPromise = new Promise((resolve, reject) => {
      if (!("indexedDB" in window)) {
        reject(new Error("IndexedDB unavailable"));
        return;
      }
      const req = indexedDB.open(HISTORY_DB, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(HISTORY_STORE)) {
          db.createObjectStore(HISTORY_STORE, { keyPath: "id" });
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error || new Error("IndexedDB open failed"));
    }).catch((err) => {
      state.dbPromise = null;
      throw err;
    });
  }
  return state.dbPromise;
}

async function dbGetAll() {
  const db = await openHistoryDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(HISTORY_STORE, "readonly");
    const req = tx.objectStore(HISTORY_STORE).getAll();
    req.onsuccess = () => resolve(req.result || []);
    req.onerror = () => reject(req.error);
  });
}

async function dbPut(record) {
  const db = await openHistoryDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(HISTORY_STORE, "readwrite");
    tx.objectStore(HISTORY_STORE).put(record);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error);
  });
}

async function dbDelete(id) {
  const db = await openHistoryDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(HISTORY_STORE, "readwrite");
    tx.objectStore(HISTORY_STORE).delete(id);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

async function dbClear() {
  const db = await openHistoryDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(HISTORY_STORE, "readwrite");
    tx.objectStore(HISTORY_STORE).clear();
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

function historyRecord(entry) {
  return {
    id: entry.id,
    name: entry.name,
    source: entry.source,
    mode: entry.mode,
    size: entry.size,
    duration: entry.duration,
    createdAt: entry.createdAt,
    note: entry.note,
    blob: entry.blob,
  };
}

async function loadHistory() {
  try {
    const records = await dbGetAll();
    records.sort((a, b) => b.createdAt - a.createdAt);
    const seen = new Set();
    for (const record of records) {
      if (!record || seen.has(record.id) || !(record.blob instanceof Blob)) continue;
      seen.add(record.id);
      if (state.entries.length >= HISTORY_LIMIT) {
        dbDelete(record.id).catch(() => {});
        continue;
      }
      state.entries.push({ ...record, url: URL.createObjectURL(record.blob) });
    }
  } catch (err) {
    // IndexedDB 不可用时退化为本次会话内存历史
  }
  renderHistory();
}

function addHistory(entryData) {
  const entry = {
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    ...entryData,
    url: URL.createObjectURL(entryData.blob),
  };
  state.entries.unshift(entry);
  while (state.entries.length > HISTORY_LIMIT) {
    const removed = state.entries.pop();
    URL.revokeObjectURL(removed.url);
    dbDelete(removed.id).catch(() => {});
  }
  renderHistory();
  dbPut(historyRecord(entry)).catch(() => {});
  return entry;
}

function updateHistoryEntry(id, entryData) {
  const index = state.entries.findIndex((entry) => entry.id === id);
  if (index < 0) return null;
  const previous = state.entries[index];
  URL.revokeObjectURL(previous.url);
  const entry = { ...previous, ...entryData, id, url: URL.createObjectURL(entryData.blob) };
  state.entries[index] = entry;
  renderHistory();
  dbPut(historyRecord(entry)).catch(() => {});
  return entry;
}

function deleteHistoryEntry(id) {
  const index = state.entries.findIndex((entry) => entry.id === id);
  if (index < 0) return;
  const [removed] = state.entries.splice(index, 1);
  URL.revokeObjectURL(removed.url);
  if (state.activeEntryId === id) {
    state.activeEntryId = null;
    closeModal(true);
  }
  renderHistory();
  dbDelete(id).catch(() => {});
}

function clearHistory() {
  for (const entry of state.entries) URL.revokeObjectURL(entry.url);
  state.entries = [];
  state.activeEntryId = null;
  closeModal(true);
  renderHistory();
  dbClear().catch(() => {});
}

/* ---------------- capabilities ---------------- */
async function loadCapabilities() {
  try {
    const res = await fetch("/api/capabilities", { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const caps = await res.json();
    state.caps = caps;
    if (Array.isArray(caps.routes)) {
      for (const remote of caps.routes) {
        const local = state.routes[remote.id];
        if (!local) continue;
        if (Array.isArray(remote.from) && remote.from.length) local.from = [...remote.from];
        if (Array.isArray(remote.steps) && remote.steps.length) local.steps = [...remote.steps];
        if (Number.isFinite(remote.minFiles)) local.minFiles = remote.minFiles;
        if (typeof remote.desc === "string" && remote.desc) local.desc = remote.desc;
        if (typeof remote.title === "string" && remote.title) local.title = remote.title;
      }
    }
    const maxBytes = Number(caps.maxUploadBytes) || MAX_BATCH_BYTES;
    const maxMb = Math.round(maxBytes / 1024 / 1024);
    const dzMeta = document.querySelector(".dz-meta span:last-child");
    if (dzMeta) dzMeta.textContent = `单次最多 ${maxMb} MB`;
    $("engine-limit").textContent = `${maxMb} MB`;
    if (Number.isFinite(caps.concurrency)) $("engine-concurrency").textContent = `${caps.concurrency} 路并行`;
    const ocr = caps.ocr || {};
    const ocrEl = $("engine-ocr");
    const chip = $("chip-ocr");
    if (ocr.available) {
      ocrEl.textContent = ocr.engine || "可用";
      ocrEl.className = "good";
      chip.textContent = "OCR 已就绪";
      chip.className = "chip chip-ghost good";
    } else {
      ocrEl.textContent = "未内置（自动回退）";
      ocrEl.className = "warn";
      chip.textContent = "扫描件自动回退图片识别";
      chip.className = "chip chip-ghost warn";
    }
    if (caps.version) {
      $("foot-version").textContent = `v${caps.version}`;
      document.title = `docconv · 本地文档格式转换`;
    }
    renderPresets();
    if (state.files.length) {
      recomputeRoutes(false);
      renderAll();
    }
  } catch (err) {
    $("chip-ocr").textContent = "本机服务未连接";
    $("chip-ocr").className = "chip chip-ghost warn";
    $("engine-ocr").textContent = "—";
    $("engine-concurrency").textContent = "—";
  }
}

/* ---------------- session token + conversion request ---------------- */
async function getToken(force = false) {
  if (state.token && !force) return state.token;
  if (!state.tokenPromise || force) {
    state.tokenPromise = fetch("/api/session", { cache: "no-store" })
      .then((res) => {
        if (!res.ok) throw new Error("无法获取本地会话令牌，请刷新页面重试");
        return res.json();
      })
      .then((data) => {
        if (!data || !data.token) throw new Error("本地会话令牌无效");
        state.token = data.token;
        return state.token;
      })
      .finally(() => {
        state.tokenPromise = null;
      });
  }
  return state.tokenPromise;
}

async function buildPayload(files) {
  const encoder = new TextEncoder();
  const parts = [];
  for (const file of files) {
    const data = new Uint8Array(await file.arrayBuffer());
    const name = encoder.encode(file.name);
    const head = new Uint8Array(4);
    new DataView(head.buffer).setUint32(0, name.length, true);
    const len = new Uint8Array(8);
    new DataView(len.buffer).setBigUint64(0, BigInt(data.length), true);
    parts.push(head, name, len, data);
  }
  return new Blob(parts, { type: "application/octet-stream" });
}

function requestConversion(files, params, phases, job, onProgress, retried = false) {
  return getToken(retried).then((token) => {
    if (job !== state.jobToken || state.cancelRequested) {
      throw Object.assign(new Error("转换已取消"), { canceled: true });
    }
    return buildPayload(files).then((payload) => {
      if (job !== state.jobToken || state.cancelRequested) {
        throw Object.assign(new Error("转换已取消"), { canceled: true });
      }
      return new Promise((resolve, reject) => {
        const xhr = new XMLHttpRequest();
        state.activeXhrs.add(xhr);
        xhr.open("POST", `/api/convert?${params.toString()}`);
        xhr.responseType = "blob";
        xhr.setRequestHeader("Content-Type", "application/octet-stream");
        xhr.setRequestHeader("X-Docconv-Token", token);
        let timer = null;
        let settled = false;
        let converting = false;
        const cleanup = () => {
          state.activeXhrs.delete(xhr);
          if (timer) {
            clearInterval(timer);
            timer = null;
          }
        };
        const report = (percent, label, detail) => {
          if (settled || job !== state.jobToken || state.cancelRequested) return;
          onProgress(percent, label, detail);
        };
        const startConversion = () => {
          if (converting || settled) return;
          converting = true;
          if (job !== state.jobToken) return;
          const phaseStart = performance.now();
          report(28, phases[0], "文件已上传，正在本机转换");
          if (timer) clearInterval(timer);
          timer = setInterval(() => {
            if (job !== state.jobToken || settled) return;
            const elapsed = performance.now() - phaseStart;
            const percent = 28 + 66 * (1 - Math.exp(-elapsed / 4800));
            const phase = phases[Math.min(phases.length - 1, Math.floor(elapsed / 2800))];
            report(Math.min(94, percent), phase, "请稍候，文件仅在本机处理");
          }, 150);
        };
        xhr.upload.onprogress = (event) => {
          if (settled || !event.lengthComputable) return;
          const percent = 2 + 24 * (event.loaded / event.total);
          report(percent, "正在发送到本机引擎…", `已传输 ${Math.round((event.loaded / event.total) * 100)}%`);
        };
        xhr.upload.onload = startConversion;
        xhr.onload = () => {
          if (settled) return;
          settled = true;
          cleanup();
          if (xhr.status >= 200 && xhr.status < 300) {
            report(100, "转换完成", "正在准备结果");
            let filename = null;
            try {
              filename = filenameFromDisposition(xhr.getResponseHeader("Content-Disposition"));
            } catch (err) {
              filename = null;
            }
            resolve({ blob: xhr.response, filename });
            return;
          }
          const failed = xhr.response;
          const fallback = new Error(`本机服务返回 ${xhr.status}`);
          if (failed && typeof failed.text === "function") {
            failed.text().then(
              (text) => {
                if (xhr.status === 403 && !retried && job === state.jobToken) {
                  state.token = null;
                  requestConversion(files, params, phases, job, onProgress, true).then(resolve, reject);
                } else {
                  reject(new Error(text || fallback.message));
                }
              },
              () => reject(fallback)
            );
          } else {
            reject(fallback);
          }
        };
        xhr.onerror = () => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(new Error("无法连接到本地服务，请确认 docconv 仍在运行"));
        };
        xhr.onabort = () => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(Object.assign(new Error("转换已取消"), { canceled: true }));
        };
        xhr.send(payload);
      });
    });
  });
}

/* ---------------- file picker & workbench ---------------- */
function openPicker(route = null) {
  if (state.converting) {
    showToast("正在转换中，请稍候再添加文件", "info");
    return;
  }
  const input = $("file-input");
  const spec = route ? specOf(route) : null;
  input.accept = spec ? spec.from.map((ext) => `.${ext}`).join(",") : ALLOWED_EXTS.map((ext) => `.${ext}`).join(",");
  input.dataset.preset = route || "";
  input.value = "";
  input.click();
}

function makeFileItem(file) {
  return {
    id: `f-${++state.fileSeq}`,
    file,
    name: file.name,
    size: file.size,
    lastModified: file.lastModified,
    ext: extOf(file.name),
    status: "idle",
    progress: 0,
    error: "",
    blob: null,
    outputName: null,
  };
}

function currentTotalBytes() {
  return state.files.reduce((sum, item) => sum + item.size, 0);
}

function addFiles(fileList) {
  if (state.converting) {
    showToast("正在转换中，请稍候再添加文件", "info");
    return;
  }
  const incoming = Array.from(fileList || []);
  if (!incoming.length) return;
  const supported = [];
  const rejected = [];
  for (const file of incoming) {
    if (ALLOWED_EXTS.includes(extOf(file.name))) supported.push(file);
    else rejected.push(file);
  }
  if (rejected.length) {
    showToast(`已忽略不支持的文件：${rejected.slice(0, 4).map((f) => f.name).join("、")}${rejected.length > 4 ? " 等" : ""}`, "error");
  }
  if (!supported.length) return;
  const next = [...state.files];
  for (const file of supported) {
    const exists = next.some((item) => item.name === file.name && item.size === file.size && item.lastModified === file.lastModified);
    if (!exists) next.push(makeFileItem(file));
  }
  if (next.length === state.files.length) return;
  const max = (state.caps && Number(state.caps.maxUploadBytes)) || MAX_BATCH_BYTES;
  const total = next.reduce((sum, item) => sum + item.size, 0);
  if (total > max) {
    showToast(`文件总大小 ${formatSize(total)} 超过单次 ${Math.round(max / 1024 / 1024)} MB 上限，请减少后再试`, "error");
    return;
  }
  if (next.length > 40) {
    showToast("单次最多添加 40 个文件", "error");
    return;
  }
  state.files = next;
  resetFileResults();
  recomputeRoutes();
  syncPdfPageCount();
  renderAll();
  if (state.files.length === 1 && !state.caps) {
    // 能力清单加载失败时也保证界面可操作
  }
}

function removeFile(id) {
  if (state.converting) return;
  state.files = state.files.filter((item) => item.id !== id);
  resetFileResults();
  recomputeRoutes();
  syncPdfPageCount();
  renderAll();
}

function moveFile(index, direction) {
  if (state.converting) return;
  const target = index + direction;
  if (target < 0 || target >= state.files.length) return;
  const next = [...state.files];
  [next[index], next[target]] = [next[target], next[index]];
  state.files = next;
  resetFileResults();
  renderFiles();
  refreshButtons();
  updateActionTip();
}

function clearFiles() {
  if (state.converting) return;
  state.files = [];
  resetFileResults();
  recomputeRoutes();
  syncPdfPageCount();
  renderAll();
}

function resetFileResults() {
  state.jobToken += 1;
  state.cancelRequested = false;
  state.currentEntryId = null;
  state.batchEntryId = null;
  for (const item of state.files) {
    item.status = "idle";
    item.progress = 0;
    item.error = "";
    item.blob = null;
    item.outputName = null;
  }
  hideProgress();
  clearStatus();
}

function invalidateResults() {
  if (state.converting) return;
  const hadResults = state.files.some((item) => item.status !== "idle");
  resetFileResults();
  if (hadResults) renderFiles();
  refreshButtons();
  updateActionTip();
}

/* ---------------- routes & availability ---------------- */
function computeAvailability() {
  const map = new Map();
  const exts = state.files.map((item) => item.ext);
  const count = state.files.length;
  for (const id of ROUTE_ORDER) {
    const spec = specOf(id);
    if (!spec) continue;
    if (count === 0) {
      map.set(id, { enabled: false, reason: "请先添加文件", fullReason: "请先添加文件" });
      continue;
    }
    if (count < spec.minFiles) {
      map.set(id, {
        enabled: false,
        reason: `需 ${spec.minFiles}+ 个 PDF`,
        fullReason: `${spec.title}至少需要 ${spec.minFiles} 个 PDF 文件`,
      });
      continue;
    }
    const bad = exts.filter((ext) => !spec.from.includes(ext));
    if (bad.length) {
      map.set(id, {
        enabled: false,
        reason: bad.length === count ? "类型不匹配" : "含不支持文件",
        fullReason: `${spec.title}仅支持 .${spec.from.join(" / .")} 文件`,
      });
      continue;
    }
    map.set(id, { enabled: true, reason: "", fullReason: "" });
  }
  return map;
}

function pickDefaultRoute() {
  const enabled = ROUTE_ORDER.filter((id) => state.availability.get(id)?.enabled);
  if (!enabled.length) return null;
  const exts = state.files.map((item) => item.ext);
  const count = state.files.length;
  if (count === 1) {
    if (exts[0] === "pdf") return enabled.includes("docx") ? "docx" : enabled[0];
    return enabled.includes("pdf") ? "pdf" : enabled[0];
  }
  if (exts.every((ext) => ext === "pdf") && enabled.includes("merge")) return "merge";
  if (enabled.includes("pdf")) return "pdf";
  if (enabled.includes("docx")) return "docx";
  return enabled[0];
}

function recomputeRoutes() {
  state.availability = computeAvailability();
  let next = state.route;
  if (state.preferredRoute) {
    if (state.availability.get(state.preferredRoute)?.enabled) next = state.preferredRoute;
    state.preferredRoute = null;
  } else if (!next || !state.availability.get(next)?.enabled) {
    next = pickDefaultRoute();
  }
  state.route = next;
}

function setRoute(route) {
  if (state.converting || !route || route === state.route) return;
  if (!state.availability.get(route)?.enabled) return;
  state.route = route;
  state.preferredRoute = null;
  resetFileResults();
  renderAll();
}

function buildParams(route) {
  const params = new URLSearchParams({ target: route });
  let note = "";
  if (route === "docx") {
    params.set("layout", state.layout);
    note = state.layout === "visual" ? "原样还原 · 文字不可编辑" : "可编辑文字 · 重排";
  }
  if (route === "png" || route === "jpg") {
    const pages = (state.pagesByRoute[route] || "").trim();
    params.set("dpi", String(state.dpi));
    if (route === "jpg") params.set("quality", String(state.quality));
    if (pages) params.set("pages", pages);
    note = `${state.dpi} DPI · ${route === "png" ? "PNG 无损" : "JPG"} · ${pages ? `第 ${pages} 页` : "全部页面"}`;
  }
  if (route === "extract") {
    const pages = (state.pagesByRoute.extract || "").trim();
    if (!pages) return { params, note, error: "请输入要抽取的页码，例如 1-3,5。" };
    params.set("pages", pages);
    note = `第 ${pages} 页`;
  }
  return { params, note, error: "" };
}

function outputName(route, files) {
  const base = (files[0]?.name || "output").replace(/\.[^.]+$/, "");
  switch (route) {
    case "pdf": return `${base}.pdf`;
    case "typ": return `${base}.typ`;
    case "docx": return `${base}.docx`;
    case "png":
    case "jpg": return `${base}-images.zip`;
    case "extract": return `${base}-pages.pdf`;
    case "merge": return "merged.pdf";
    default: return "output.bin";
  }
}

function appendToStem(name, suffix) {
  const dot = name.lastIndexOf(".");
  const stem = dot > 0 ? name.slice(0, dot) : name;
  const ext = dot > 0 ? name.slice(dot) : "";
  return `${stem}${suffix}${ext}`;
}

function assignBatchNames(items, route) {
  const desired = items.map((item) => item.outputName || outputName(route, [item.file]));
  const counts = new Map();
  for (const name of desired) {
    const key = name.toLowerCase();
    counts.set(key, (counts.get(key) || 0) + 1);
  }
  const used = new Set();
  return desired.map((name, index) => {
    let candidate = name;
    if ((counts.get(name.toLowerCase()) || 0) > 1) {
      const sourceExt = extOf(items[index].name || "");
      if (sourceExt) candidate = appendToStem(name, `-${sourceExt}`);
    }
    return uniqueZipName(candidate, used);
  });
}

/* ---------------- rendering: presets ---------------- */
function renderPresets() {
  const grid = $("preset-grid");
  if (!grid) return;
  grid.innerHTML = "";
  ROUTE_ORDER.forEach((id, index) => {
    const spec = specOf(id);
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `preset-card tone-${spec.tone}`;
    btn.dataset.preset = id;
    btn.style.setProperty("--i", String(index));
    btn.innerHTML = `
      <span class="preset-icon">${iconHtml(spec.icon)}</span>
      <span class="preset-copy"><strong></strong><small></small></span>
      <span class="preset-from"></span>
      <span class="preset-go">${iconHtml("ic-arrow-right")}</span>`;
    btn.querySelector("strong").textContent = spec.title;
    btn.querySelector("small").textContent = spec.desc;
    btn.querySelector(".preset-from").textContent = spec.from.map((ext) => ext.toUpperCase()).join(" · ");
    btn.addEventListener("click", () => {
      if (state.converting) {
        showToast("正在转换中，请稍候再添加文件", "info");
        return;
      }
      state.preferredRoute = id;
      openPicker(id);
    });
    grid.appendChild(btn);
  });
  const hint = document.createElement("div");
  hint.className = "preset-card hint-card";
  hint.style.setProperty("--i", String(ROUTE_ORDER.length));
  hint.innerHTML = `
    <span class="preset-icon">${iconHtml("ic-sparkles")}</span>
    <span class="preset-copy"><strong>直接拖入任意文件</strong><small>自动识别类型，并推荐所有可用的目标格式</small></span>
    <span class="preset-from">DOCX · XLSX · PPTX · PDF · TYP</span>`;
  grid.appendChild(hint);
}

/* ---------------- rendering: workbench ---------------- */
function updateWorkbenchVisibility() {
  const hasFiles = state.files.length > 0;
  $("hero").classList.toggle("hidden", hasFiles);
  $("workbench").classList.toggle("hidden", !hasFiles);
}

function renderAll() {
  updateWorkbenchVisibility();
  renderFiles();
  renderRoutes();
  syncOptions();
  refreshButtons();
  updateActionTip();
}

function renderFiles() {
  const list = $("file-list");
  list.innerHTML = "";
  $("file-count").textContent = String(state.files.length);
  $("file-total-size").textContent = state.files.length
    ? `共 ${state.files.length} 个文件 · ${formatSize(currentTotalBytes())}`
    : "";
  const isMerge = state.route === "merge";
  state.files.forEach((item, index) => {
    const row = document.createElement("div");
    row.className = "file-row";
    row.dataset.id = item.id;

    if (isMerge) {
      const order = document.createElement("span");
      order.className = "file-order";
      order.textContent = String(index + 1);
      row.appendChild(order);
    }

    const tile = document.createElement("span");
    tile.className = "type-tile";
    const kind = kindOf(item.name);
    tile.dataset.kind = kind;
    tile.textContent = TYPE_LABELS[kind] || "FILE";
    row.appendChild(tile);

    const info = document.createElement("div");
    info.className = "file-info";
    const name = document.createElement("span");
    name.className = "file-name";
    name.textContent = item.name;
    name.title = item.name;
    const meta = document.createElement("span");
    meta.className = "file-meta";
    meta.textContent = `${formatSize(item.size)} · ${EXT_LABELS[item.ext] || item.ext.toUpperCase()}`;
    const error = document.createElement("span");
    error.className = "file-error";
    info.append(name, meta, error);
    row.appendChild(info);

    if (isMerge && state.files.length > 1) {
      const reorder = document.createElement("div");
      reorder.className = "reorder";
      const up = document.createElement("button");
      up.type = "button";
      up.className = "icon-btn small";
      up.title = "上移";
      up.setAttribute("aria-label", `上移 ${item.name}`);
      up.innerHTML = iconHtml("ic-chev-up");
      up.disabled = index === 0;
      up.addEventListener("click", () => moveFile(index, -1));
      const down = document.createElement("button");
      down.type = "button";
      down.className = "icon-btn small";
      down.title = "下移";
      down.setAttribute("aria-label", `下移 ${item.name}`);
      down.innerHTML = iconHtml("ic-chev-down");
      down.disabled = index === state.files.length - 1;
      down.addEventListener("click", () => moveFile(index, 1));
      reorder.append(up, down);
      row.appendChild(reorder);
    }

    const status = document.createElement("span");
    status.className = "file-state";
    row.appendChild(status);

    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "icon-btn small remove";
    remove.title = "移除文件";
    remove.setAttribute("aria-label", `移除 ${item.name}`);
    remove.innerHTML = iconHtml("ic-trash");
    remove.addEventListener("click", () => removeFile(item.id));
    row.appendChild(remove);

    const line = document.createElement("span");
    line.className = "file-progress-line";
    row.appendChild(line);

    paintFileRow(row, item);
    list.appendChild(row);
  });
  if (!state.files.length) list.innerHTML = "";
}

function paintFileRow(row, item) {
  if (!row) return;
  const statusEl = row.querySelector(".file-state");
  const errorEl = row.querySelector(".file-error");
  const line = row.querySelector(".file-progress-line");
  const status = item.status || "idle";
  row.classList.toggle("is-working", status === "working");
  row.classList.toggle("is-error", status === "error");
  row.classList.toggle("is-done", status === "done");
  if (status === "working") {
    statusEl.className = "file-state working";
    statusEl.innerHTML = `<span class="spinner tiny"></span><span>${Math.round(item.progress || 0)}%</span>`;
    line.style.width = `${Math.max(0, Math.min(100, item.progress || 0))}%`;
  } else {
    statusEl.className = `file-state ${status}`;
    const label = { idle: "待转换", waiting: "排队中", done: "已完成", error: "失败", canceled: "已取消" }[status] || "待转换";
    if (status === "done") statusEl.innerHTML = `${iconHtml("ic-check")}<span>${label}</span>`;
    else statusEl.textContent = label;
    line.style.width = "0%";
  }
  const message = status === "error" && item.error ? item.error : "";
  errorEl.textContent = message;
  errorEl.title = message;
  errorEl.classList.toggle("visible", !!message);
  const remove = row.querySelector(".remove");
  if (remove) remove.disabled = state.converting;
  $$(".reorder button", row).forEach((btn) => {
    const idx = state.files.findIndex((f) => f.id === item.id);
    const isUp = btn.title === "上移";
    if (idx >= 0) btn.disabled = state.converting || (isUp ? idx === 0 : idx === state.files.length - 1);
  });
}

function refreshFileRow(item) {
  const row = $("file-list").querySelector(`.file-row[data-id="${item.id}"]`);
  if (row) paintFileRow(row, item);
  else renderFiles();
}

function renderRoutes() {
  const grid = $("route-grid");
  grid.innerHTML = "";
  for (const id of ROUTE_ORDER) {
    const spec = specOf(id);
    const avail = state.availability.get(id) || { enabled: false, reason: "", fullReason: "" };
    const active = state.route === id;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `route-card tone-${spec.tone}${active ? " active" : ""}`;
    btn.dataset.route = id;
    btn.setAttribute("role", "radio");
    btn.setAttribute("aria-checked", String(active));
    btn.disabled = !avail.enabled;
    btn.title = avail.enabled ? `${spec.title} — ${spec.desc}` : `${spec.title}：${avail.fullReason || avail.reason}`;
    btn.innerHTML = `
      <span class="route-tick">${iconHtml("ic-check")}</span>
      <span class="route-icon">${iconHtml(spec.icon)}</span>
      <span class="route-name"></span>
      <span class="route-sub"></span>`;
    btn.querySelector(".route-name").textContent = spec.label;
    btn.querySelector(".route-sub").textContent = avail.enabled ? spec.sub : avail.reason;
    btn.addEventListener("click", () => setRoute(id));
    grid.appendChild(btn);
  }
  renderRouteDetail();
}

function renderRouteDetail() {
  const box = $("route-detail");
  const spec = state.route ? specOf(state.route) : null;
  if (!spec) {
    box.className = "route-detail warn";
    box.innerHTML = `<div class="rd-main"><strong>这些文件没有共同的目标格式</strong><p>请移除部分文件，或分别转换后再合并。</p></div>`;
    return;
  }
  box.className = "route-detail";
  box.innerHTML = `<div class="rd-main"><strong></strong><p></p></div><div class="route-steps"></div>`;
  box.querySelector("strong").textContent = spec.title;
  box.querySelector("p").textContent = spec.desc;
  const steps = box.querySelector(".route-steps");
  spec.steps.forEach((step, index) => {
    if (index > 0) {
      const arrow = document.createElement("span");
      arrow.className = "step-arrow";
      arrow.innerHTML = iconHtml("ic-arrow-right");
      steps.appendChild(arrow);
    }
    const chip = document.createElement("span");
    chip.className = "step";
    chip.textContent = step;
    steps.appendChild(chip);
  });
}

/* ---------------- rendering: options ---------------- */
function pdfFileKey(file) {
  return JSON.stringify([file.name, file.size, file.lastModified]);
}

function singlePdfItem() {
  if (state.files.length !== 1) return null;
  const item = state.files[0];
  return extOf(item.name) === "pdf" ? item : null;
}

function currentPdfPageCount() {
  const item = singlePdfItem();
  if (!item) return null;
  return state.pdfPageCounts.get(pdfFileKey(item.file)) || null;
}

function probePdfPageCount(file) {
  const key = pdfFileKey(file);
  if (state.pdfPageCounts.has(key)) return Promise.resolve(state.pdfPageCounts.get(key));
  if (state.pdfPagePending.has(key)) return state.pdfPagePending.get(key);
  const task = Promise.resolve().then(async () => {
    let pdfDoc = null;
    try {
      const pdfjsLib = await loadPdfJs();
      const data = new Uint8Array(await file.arrayBuffer());
      const loading = pdfjsLib.getDocument({ data });
      pdfDoc = await loading.promise;
      const count = Number(pdfDoc?.numPages);
      if (Number.isFinite(count) && count > 0) {
        state.pdfPageCounts.set(key, count);
        return count;
      }
      return null;
    } catch (err) {
      return null;
    } finally {
      if (pdfDoc) {
        try { await pdfDoc.destroy(); } catch (err) {}
      }
      state.pdfPagePending.delete(key);
    }
  });
  state.pdfPagePending.set(key, task);
  return task;
}

function syncPdfPageCount() {
  const token = ++state.pdfPageProbeToken;
  const item = singlePdfItem();
  if (!item) return;
  const key = pdfFileKey(item.file);
  if (state.pdfPageCounts.has(key)) return;
  probePdfPageCount(item.file).then((count) => {
    if (!count || token !== state.pdfPageProbeToken) return;
    const current = singlePdfItem();
    if (!current || pdfFileKey(current.file) !== key) return;
    if (state.route === "png" || state.route === "jpg" || state.route === "extract") {
      renderPageChips();
    }
  });
}

function pageChipPresets(isExtract, totalPages) {
  const known = Number.isFinite(totalPages) && totalPages > 0;
  const presets = [];
  if (!isExtract) presets.push(["全部", ""]);
  presets.push([isExtract ? "第 1 页" : "仅第 1 页", "1"]);
  if (!known) {
    presets.push(["1-3", "1-3"], ["1,3,5", "1,3,5"]);
    return presets;
  }
  if (totalPages > 1) {
    const rangeEnd = Math.min(3, totalPages);
    presets.push([`1-${rangeEnd}`, `1-${rangeEnd}`]);
  }
  if (totalPages >= 5) presets.push(["1,3,5", "1,3,5"]);
  return presets;
}

function renderPageChips() {
  const route = state.route;
  const box = $("page-chips");
  box.innerHTML = "";
  const isExtract = route === "extract";
  const presets = pageChipPresets(isExtract, currentPdfPageCount());
  const current = (state.pagesByRoute[route] || "").trim();
  for (const [label, value] of presets) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = label;
    btn.classList.toggle("active", current === value);
    btn.addEventListener("click", () => {
      state.pagesByRoute[route] = value;
      $("pages").value = value;
      renderPageChips();
      updateActionTip();
    });
    box.appendChild(btn);
  }
}

function syncOptions() {
  const route = state.route;
  const showLayout = route === "docx";
  const showImage = route === "png" || route === "jpg";
  const showPages = showImage || route === "extract";
  const showQuality = route === "jpg";
  const any = showLayout || showImage || showPages;
  $("options").classList.toggle("hidden", !any);
  if (!any) return;

  $("opt-layout").classList.toggle("hidden", !showLayout);
  $("opt-image").classList.toggle("hidden", !showImage);
  $("opt-quality-field").classList.toggle("hidden", !showQuality);
  $("opt-pages").classList.toggle("hidden", !showPages);

  $$("#layout-choice .choice-card").forEach((card) => {
    const active = card.dataset.layout === state.layout;
    card.classList.toggle("active", active);
    card.setAttribute("aria-checked", String(active));
  });
  $$("#dpi-seg button").forEach((btn) => {
    btn.classList.toggle("active", Number(btn.dataset.dpi) === state.dpi);
  });
  $("dpi-val").textContent = `${state.dpi} DPI`;
  $("quality").value = String(state.quality);
  $("quality-val").textContent = String(state.quality);

  if (showPages) {
    const isExtract = route === "extract";
    $("pages-label").textContent = isExtract ? "要抽取的页码" : "页码范围";
    $("pages").placeholder = isExtract ? "例如 1-3,5" : "留空导出全部页面，例如 1-3,5";
    $("pages").value = state.pagesByRoute[route] ?? "";
    $("pages-hint").textContent = isExtract
      ? "支持区间与开放范围：1-3,5、3-、-2"
      : "留空导出全部页面；单页直接输出图片，多页自动打包为 ZIP，批量时所有文件共用这些选项";
    renderPageChips();
  }
  const badge = {
    docx: state.layout === "visual" ? "原样还原" : "可编辑文字",
    png: `${state.dpi} DPI · PNG`,
    jpg: `${state.dpi} DPI · JPG`,
    extract: "按页码导出",
  }[route] || "";
  $("option-badge").textContent = badge;
}

function updateActionTip() {
  const tip = $("action-tip");
  if (!tip) return;
  if (!state.route) {
    tip.textContent = "";
    return;
  }
  const built = buildParams(state.route);
  tip.textContent = built.error ? "" : built.note ? `${built.note} · 本机处理` : "文件仅在本机处理";
}

/* ---------------- progress & status ---------------- */
function showProgress() {
  $("progress-panel").classList.remove("hidden");
}

function hideProgress() {
  $("progress-panel").classList.add("hidden");
}

function setOverallProgress(percent, label, detail) {
  const value = Math.max(0, Math.min(100, Math.round(percent)));
  $("progress-fill").style.width = `${value}%`;
  $("progress-track").setAttribute("aria-valuenow", String(value));
  $("progress-percent").textContent = `${value}%`;
  if (label) $("progress-label").textContent = label;
  if (detail) $("progress-detail").textContent = detail;
  if (state.converting) {
    $("convert-label").textContent = `转换中 ${value}%`;
  }
}

function updateOverallProgress() {
  const total = state.files.length;
  if (!total) return;
  let done = 0;
  let failed = 0;
  let canceled = 0;
  let workingFraction = 0;
  let workingIndex = -1;
  state.files.forEach((item, index) => {
    if (item.status === "done") done += 1;
    else if (item.status === "error") failed += 1;
    else if (item.status === "canceled") canceled += 1;
    else if (item.status === "working") {
      if (workingIndex < 0) workingIndex = index;
      workingFraction += Math.max(0, Math.min(100, item.progress || 0)) / 100;
    }
  });
  const completed = done + failed + canceled;
  const percent = Math.min(100, ((completed + workingFraction) / total) * 100);
  let label;
  let detail;
  if (state.route === "merge") {
    const spec = specOf("merge");
    label = state.converting ? "正在合并 PDF…" : "合并完成";
    detail = `按列表顺序合并 ${total} 个文件 · 文件仅在本机处理`;
    setOverallProgress(percent, label, detail);
    return;
  }
  if (state.converting && workingIndex >= 0) {
    const workingCount = state.files.filter((item) => item.status === "working").length;
    label = total === 1
      ? progressPhases(state.route)[0]
      : `正在转换 ${Math.min(total, completed + workingCount)}/${total} · 成功 ${done} · 失败 ${failed}`;
    detail = total === 1
      ? "文件仅在本机处理，请稍候"
      : `当前文件：${state.files[workingIndex].name}`;
  } else {
    label = `已完成 ${completed}/${total} 个 · 成功 ${done} · 失败 ${failed}`;
    detail = ["文件仅在本机处理", canceled ? `已取消 ${canceled} 个` : ""].filter(Boolean).join(" · ");
  }
  setOverallProgress(percent, label, detail);
}

function progressPhases(route) {
  switch (route) {
    case "pdf": return ["正在解析文档…", "正在排版与渲染 PDF…", "正在生成文件…"];
    case "typ": return ["正在解析文档…", "正在生成 Typst 源码…"];
    case "docx": return state.layout === "visual"
      ? ["正在分析 PDF 页面…", "正在嵌入高清页面…", "正在生成 Word 文档…"]
      : ["正在分析 PDF 版式…", "正在重排文字与重建表格…", "正在生成 Word 文档…"];
    case "png":
    case "jpg": return ["正在分析页面参数…", "正在渲染高清图片…", "正在生成图片文件…"];
    case "extract": return ["正在解析页面范围…", "正在抽取页面…"];
    case "merge": return ["正在读取多个 PDF…", "正在合并文档…"];
    default: return ["正在转换…"];
  }
}

function clearStatus() {
  const el = $("status");
  el.className = "status hidden";
  el.innerHTML = "";
}

function showStatusError(message) {
  const el = $("status");
  el.className = "status";
  el.innerHTML = `${iconHtml("ic-alert")}<span></span>`;
  el.querySelector("span").textContent = message;
}

function setCancelState(canceling) {
  const btn = $("cancel-btn");
  if (!btn) return;
  btn.disabled = !!canceling;
  btn.textContent = canceling ? "正在取消…" : "取消转换";
}

function setCancelVisible(visible) {
  const btn = $("cancel-btn");
  if (!btn) return;
  btn.classList.toggle("hidden", !visible);
  if (!visible) setCancelState(false);
}

function refreshButtons() {
  const route = state.route;
  const enabled = !!(route && state.availability.get(route)?.enabled);
  const count = state.files.length;
  $("convert-btn").disabled = !count || state.converting || !enabled;
  $("clear-btn").disabled = !count || state.converting;
  $("add-more-btn").disabled = state.converting;
  $("convert-kbd").textContent = `${SHORTCUT_MOD}↵`;
  const spinner = $("convert-spinner");
  const icon = $("convert-icon");
  if (state.converting) {
    spinner.classList.remove("hidden");
    icon.classList.add("hidden");
  } else {
    spinner.classList.add("hidden");
    icon.classList.remove("hidden");
    let label = "开始转换";
    if (!count) label = "开始转换";
    else if (!enabled) label = "请选择目标格式";
    else if (route === "merge") label = `开始合并 · ${count} 个文件`;
    else if (count > 1) label = `开始批量转换 · ${count} 个文件`;
    else label = `开始转换 · ${specOf(route).label}`;
    $("convert-label").textContent = label;
  }
  setCancelVisible(state.converting);
  const retryable = state.files.filter((item) => item.status === "error" || item.status === "canceled");
  const showRetry = count > 0 && !state.converting && enabled && retryable.length > 0;
  $("retry-btn").classList.toggle("hidden", !showRetry);
  if (showRetry) $("retry-btn").textContent = `重试未完成项 (${retryable.length})`;
}

/* ---------------- conversion engine ---------------- */
async function convertSingle(fileItem, request, job, started) {
  const route = state.route;
  fileItem.status = "working";
  fileItem.progress = 0;
  fileItem.error = "";
  fileItem.blob = null;
  refreshFileRow(fileItem);
  updateOverallProgress();
  try {
    const result = await requestConversion([fileItem.file], request.params, progressPhases(route), job, (percent, label, detail) => {
      if (job !== state.jobToken) return;
      fileItem.progress = percent;
      refreshFileRow(fileItem);
      setOverallProgress(percent, label, detail);
    });
    if (job !== state.jobToken) return { entry: null, canceled: false, failed: 0, succeeded: 0 };
    const blob = result.blob;
    const name = result.filename || outputName(route, [fileItem.file]);
    fileItem.status = "done";
    fileItem.progress = 100;
    fileItem.error = "";
    fileItem.blob = blob;
    fileItem.outputName = name;
    const entry = addHistory({
      name,
      mode: route,
      size: blob.size,
      duration: (performance.now() - started) / 1000,
      createdAt: Date.now(),
      blob,
      source: fileItem.name,
      note: request.note,
    });
    state.currentEntryId = entry.id;
    refreshFileRow(fileItem);
    return { entry, canceled: false, failed: 0, succeeded: 1 };
  } catch (err) {
    if (job !== state.jobToken) return { entry: null, canceled: false, failed: 0, succeeded: 0 };
    if (err && err.canceled) {
      fileItem.status = "canceled";
      fileItem.progress = 0;
      fileItem.blob = null;
      refreshFileRow(fileItem);
      return { entry: null, canceled: true, failed: 0, succeeded: 0 };
    }
    fileItem.status = "error";
    fileItem.progress = 0;
    fileItem.blob = null;
    fileItem.error = err?.message || String(err);
    refreshFileRow(fileItem);
    return { entry: null, canceled: false, failed: 1, succeeded: 0 };
  }
}

async function convertBatch(targets, request, job, started) {
  const route = state.route;
  const queue = [...targets];
  for (const item of targets) {
    item.status = "waiting";
    item.progress = 0;
    item.error = "";
    item.blob = null;
    item.outputName = null;
    refreshFileRow(item);
  }
  updateOverallProgress();
  let canceled = false;
  const worker = async () => {
    while (queue.length) {
      if (job !== state.jobToken || state.cancelRequested) return;
      const item = queue.shift();
      if (!item) return;
      item.status = "working";
      item.progress = 0;
      item.error = "";
      item.outputName = null;
      refreshFileRow(item);
      updateOverallProgress();
      try {
        const result = await requestConversion([item.file], request.params, progressPhases(route), job, (percent) => {
          if (job !== state.jobToken) return;
          item.progress = percent;
          refreshFileRow(item);
          updateOverallProgress();
        });
        if (job !== state.jobToken) return;
        item.status = "done";
        item.progress = 100;
        item.error = "";
        item.blob = result.blob;
        item.outputName = result.filename || outputName(route, [item.file]);
      } catch (err) {
        if (job !== state.jobToken) return;
        if (err && err.canceled) {
          item.status = "canceled";
          item.progress = 0;
          item.blob = null;
          item.error = "";
          canceled = true;
        } else {
          item.status = "error";
          item.progress = 0;
          item.blob = null;
          item.error = err?.message || String(err);
        }
      }
      refreshFileRow(item);
      updateOverallProgress();
    }
  };
  const runnerCount = Math.min(CLIENT_CONCURRENCY, queue.length);
  await Promise.all(Array.from({ length: runnerCount }, () => worker()));
  if (job !== state.jobToken) return { entry: null, canceled: false, failed: 0, succeeded: 0 };
  if (state.cancelRequested || canceled) {
    canceled = true;
    for (const item of state.files) {
      if (item.status === "waiting" || item.status === "idle") {
        item.status = "canceled";
        item.progress = 0;
        refreshFileRow(item);
      }
    }
  }
  const successes = state.files.filter((item) => item.status === "done" && item.blob);
  const failures = state.files.filter((item) => item.status === "error");
  if (successes.length) {
    setOverallProgress(100, "正在打包 ZIP…", `正在写入 ${successes.length} 个转换结果`);
    const summary = `批量转换 · 成功 ${successes.length} / 共 ${state.files.length} 个`;
    const names = assignBatchNames(successes, route);
    const entries = successes.map((item, index) => ({
      name: names[index],
      blob: item.blob,
    }));
    const zipBlob = await buildZipBlob(entries);
    if (job !== state.jobToken) return { entry: null, canceled: false, failed: failures.length, succeeded: successes.length };
    const entryData = {
      name: `docconv-batch-${zipTimestamp()}.zip`,
      mode: route,
      size: zipBlob.size,
      duration: (performance.now() - started) / 1000,
      createdAt: Date.now(),
      blob: zipBlob,
      source: successes.map((item) => item.name).join(" + "),
      note: request.note ? `${summary} · ${request.note}` : summary,
    };
    let entry = null;
    if (state.batchEntryId) entry = updateHistoryEntry(state.batchEntryId, entryData);
    if (!entry) {
      entry = addHistory(entryData);
      state.batchEntryId = entry.id;
    }
    return { entry, canceled, failed: failures.length, succeeded: successes.length };
  }
  return { entry: null, canceled, failed: failures.length, succeeded: 0 };
}

async function runConversion(retry = false) {
  if (state.converting) return;
  const route = state.route;
  const spec = route ? specOf(route) : null;
  if (!spec || !state.files.length || !state.availability.get(route)?.enabled) return;
  if (route === "merge" && state.files.length < 2) {
    showStatusError("PDF 合并至少需要 2 个文件。");
    return;
  }
  const request = buildParams(route);
  if (request.error) {
    showStatusError(request.error);
    return;
  }
  const max = (state.caps && Number(state.caps.maxUploadBytes)) || MAX_BATCH_BYTES;
  const total = currentTotalBytes();
  if (total > max) {
    showStatusError(`选中的文件总大小为 ${formatSize(total)}，超过单次 ${Math.round(max / 1024 / 1024)} MB 的上限，请减少文件后再试。`);
    return;
  }

  if (!retry) {
    resetFileResults();
  } else {
    hideProgress();
    clearStatus();
    state.currentEntryId = null;
    for (const item of state.files) {
      if (item.status !== "done") {
        item.status = "idle";
        item.progress = 0;
        item.error = "";
        item.blob = null;
      }
    }
  }
  const files = [...state.files];
  state.converting = true;
  state.cancelRequested = false;
  state.jobToken += 1;
  const job = state.jobToken;
  closeModal(true);
  state.activeEntryId = null;
  renderHistory();
  showProgress();
  clearStatus();
  renderFiles();
  refreshButtons();
  setOverallProgress(0, route === "merge" ? "准备合并 PDF…" : "准备转换…", "文件仅在本机处理，请稍候");

  const started = performance.now();
  let outcome = { entry: null, canceled: false, failed: 0, succeeded: 0 };
  let unexpected = "";
  try {
    if (route === "merge") {
      for (const item of files) {
        item.status = "working";
        item.progress = 0;
        item.error = "";
        item.blob = null;
      }
      renderFiles();
      updateOverallProgress();
      try {
        const result = await requestConversion(
          files.map((item) => item.file),
          request.params,
          progressPhases("merge"),
          job,
          (percent, label, detail) => {
            if (job !== state.jobToken) return;
            for (const item of files) {
              item.progress = percent;
              refreshFileRow(item);
            }
            setOverallProgress(percent, label, detail);
          }
        );
        if (job === state.jobToken) {
          const blob = result.blob;
          const duration = (performance.now() - started) / 1000;
          const entry = addHistory({
            name: result.filename || outputName("merge", files),
            mode: "merge",
            size: blob.size,
            duration,
            createdAt: Date.now(),
            blob,
            source: files.map((item) => item.name).join(" + "),
            note: `合并 ${files.length} 个 PDF`,
          });
          for (const item of files) {
            item.status = "done";
            item.progress = 100;
            item.error = "";
            item.blob = blob;
            refreshFileRow(item);
          }
          state.currentEntryId = entry.id;
          outcome = { entry, canceled: false, failed: 0, succeeded: files.length };
        }
      } catch (err) {
        if (job === state.jobToken) {
          if (err && err.canceled) {
            for (const item of files) {
              item.status = "canceled";
              item.progress = 0;
              item.blob = null;
              refreshFileRow(item);
            }
            outcome = { entry: null, canceled: true, failed: 0, succeeded: 0 };
          } else {
            const message = err?.message || String(err);
            for (const item of files) {
              item.status = "error";
              item.progress = 0;
              item.error = message;
              item.blob = null;
              refreshFileRow(item);
            }
            outcome = { entry: null, canceled: false, failed: files.length, succeeded: 0 };
          }
        }
      }
    } else if (files.length === 1) {
      outcome = await convertSingle(files[0], request, job, started);
    } else {
      const targets = retry ? files.filter((item) => item.status !== "done") : files;
      if (!targets.length) showToast("没有需要重试的文件", "info");
      else outcome = await convertBatch(targets, request, job, started);
    }
  } catch (err) {
    if (job === state.jobToken) unexpected = err?.message || String(err);
  } finally {
    if (job === state.jobToken) {
      state.cancelRequested = false;
      state.converting = false;
      setCancelState(false);
      hideProgress();
      renderFiles();
      refreshButtons();
      updateActionTip();
    }
  }
  if (job !== state.jobToken) return;

  if (outcome.entry) {
    state.activeEntryId = outcome.entry.id;
    renderHistory();
    openEntry(outcome.entry);
    if (outcome.canceled) showToast(`已取消，已保留并打包 ${outcome.succeeded} 个成功结果`, "info");
    else if (outcome.failed) showToast(`转换完成：成功 ${outcome.succeeded} 个，失败 ${outcome.failed} 个`, "error");
    else if (route === "merge") showToast(`已合并 ${files.length} 个 PDF`);
    else if (files.length > 1) showToast(`批量转换完成：共 ${outcome.succeeded} 个文件`);
    else showToast("转换完成");
    return;
  }
  if (outcome.canceled) {
    showToast("已取消转换", "info");
    showStatusError("转换已取消，没有可下载的成功结果。");
    return;
  }
  if (unexpected) {
    showStatusError(`转换失败：${unexpected}`);
    return;
  }
  const failures = state.files.filter((item) => item.status === "error");
  const firstError = failures.find((item) => item.error)?.error;
  if (failures.length) {
    if (files.length === 1 || route === "merge") {
      showStatusError(`转换失败：${firstError || "未知错误"}`);
    } else {
      showStatusError(`转换失败：${failures.length} / ${files.length} 个文件未能转换${firstError ? `\n首个错误：${firstError}` : ""}`);
    }
  }
}

function cancelConversion() {
  if (!state.converting) return;
  state.cancelRequested = true;
  setCancelState(true);
  for (const xhr of Array.from(state.activeXhrs)) {
    try {
      xhr.abort();
    } catch (err) {
      // 忽略已结束的请求
    }
  }
  state.activeXhrs.clear();
}

/* ---------------- ZIP builder ---------------- */
const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let value = i;
    for (let bit = 0; bit < 8; bit += 1) {
      value = value & 1 ? (0xedb88320 ^ (value >>> 1)) : value >>> 1;
    }
    table[i] = value >>> 0;
  }
  return table;
})();

function crc32(bytes) {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i += 1) {
    crc = CRC32_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function dosDateTime(date = new Date()) {
  const time = ((date.getHours() & 0x1f) << 11) | ((date.getMinutes() & 0x3f) << 5) | ((date.getSeconds() >>> 1) & 0x1f);
  const day = (((date.getFullYear() - 1980) & 0x7f) << 9) | (((date.getMonth() + 1) & 0x0f) << 5) | (date.getDate() & 0x1f);
  return { time, date: day };
}

function zipTimestamp(date = new Date()) {
  const pad = (value) => String(value).padStart(2, "0");
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}`;
}

function uniqueZipName(name, used) {
  const keyOf = (value) => value.toLowerCase();
  let candidate = name;
  let index = 2;
  while (used.has(keyOf(candidate))) {
    const dot = name.lastIndexOf(".");
    const stem = dot > 0 ? name.slice(0, dot) : name;
    const ext = dot > 0 ? name.slice(dot) : "";
    candidate = `${stem} (${index})${ext}`;
    index += 1;
  }
  used.add(keyOf(candidate));
  return candidate;
}

async function buildZipBlob(entries) {
  const encoder = new TextEncoder();
  const { time, date } = dosDateTime();
  const localChunks = [];
  const centralChunks = [];
  let offset = 0;
  for (const entry of entries) {
    const data = new Uint8Array(await entry.blob.arrayBuffer());
    const nameBytes = encoder.encode(entry.name);
    const checksum = crc32(data);
    const local = new Uint8Array(30 + nameBytes.length);
    const lv = new DataView(local.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true);
    lv.setUint16(6, 0x0800, true);
    lv.setUint16(8, 0, true);
    lv.setUint16(10, time, true);
    lv.setUint16(12, date, true);
    lv.setUint32(14, checksum, true);
    lv.setUint32(18, data.length, true);
    lv.setUint32(22, data.length, true);
    lv.setUint16(26, nameBytes.length, true);
    lv.setUint16(28, 0, true);
    local.set(nameBytes, 30);
    localChunks.push(local, data);

    const central = new Uint8Array(46 + nameBytes.length);
    const cv = new DataView(central.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 0x0314, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, 0x0800, true);
    cv.setUint16(10, 0, true);
    cv.setUint16(12, time, true);
    cv.setUint16(14, date, true);
    cv.setUint32(16, checksum, true);
    cv.setUint32(20, data.length, true);
    cv.setUint32(24, data.length, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint16(30, 0, true);
    cv.setUint16(32, 0, true);
    cv.setUint16(34, 0, true);
    cv.setUint16(36, 0, true);
    // version made by 为 Unix（0x0314）时，external attributes 高 16 位存放 st_mode；
    // 设为普通文件 0644，避免 macOS unzip 解压出 000 权限导致文件无法打开。
    cv.setUint32(38, (0o100644 << 16) >>> 0, true);
    cv.setUint32(42, offset, true);
    central.set(nameBytes, 46);
    centralChunks.push(central);
    offset += local.length + data.length;
  }
  if (entries.length > 0xffff || offset > 0xffffffff) {
    throw new Error("批量结果过大，无法打包为 ZIP");
  }
  const centralSize = centralChunks.reduce((sum, chunk) => sum + chunk.length, 0);
  const end = new Uint8Array(22);
  const ev = new DataView(end.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(4, 0, true);
  ev.setUint16(6, 0, true);
  ev.setUint16(8, entries.length, true);
  ev.setUint16(10, entries.length, true);
  ev.setUint32(12, centralSize, true);
  ev.setUint32(16, offset, true);
  ev.setUint16(20, 0, true);
  return new Blob([...localChunks, ...centralChunks, end], { type: "application/zip" });
}

/* ---------------- history rendering ---------------- */
function renderHistory() {
  const list = $("history-list");
  if (!list) return;
  list.innerHTML = "";
  const count = state.entries.length;
  $("history-count").textContent = String(count);
  const badge = $("history-badge");
  badge.textContent = String(count);
  badge.classList.toggle("hidden", count === 0);
  $("clear-history").classList.toggle("hidden", count === 0);
  if (!count) {
    const empty = document.createElement("div");
    empty.className = "history-empty";
    empty.innerHTML = `
      <div class="empty-badge">${iconHtml("ic-history")}</div>
      <strong>还没有转换记录</strong>
      <p>完成一次转换后会保存在本机浏览器中<br>方便随时回看、预览与再次下载</p>`;
    list.appendChild(empty);
    return;
  }
  let lastLabel = null;
  for (const entry of state.entries) {
    const label = dayLabel(entry.createdAt);
    if (label !== lastLabel) {
      const group = document.createElement("div");
      group.className = "history-group-label";
      group.textContent = label;
      list.appendChild(group);
      lastLabel = label;
    }
    const item = document.createElement("div");
    item.className = `history-item${entry.id === state.activeEntryId ? " active" : ""}`;
    item.tabIndex = 0;
    item.setAttribute("role", "button");
    item.title = `预览 ${entry.name}`;

    const tile = document.createElement("span");
    tile.className = "type-tile";
    const kind = kindOf(entry.name);
    tile.dataset.kind = kind;
    tile.textContent = TYPE_LABELS[kind] || "FILE";

    const info = document.createElement("div");
    info.className = "history-info";
    const name = document.createElement("span");
    name.className = "history-name";
    name.textContent = entry.name;
    const meta = document.createElement("span");
    meta.className = "history-meta";
    meta.textContent = `${formatSize(entry.size)} · ${modeLabel(entry.mode)} · ${formatClock(entry.createdAt)}`;
    info.append(name, meta);

    const del = document.createElement("button");
    del.type = "button";
    del.className = "history-del";
    del.title = "删除这条记录";
    del.setAttribute("aria-label", `删除 ${entry.name}`);
    del.innerHTML = iconHtml("ic-trash");
    del.addEventListener("click", (event) => {
      event.stopPropagation();
      deleteHistoryEntry(entry.id);
    });

    item.addEventListener("click", () => openEntry(entry));
    item.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        openEntry(entry);
      }
    });
    item.append(tile, info, del);
    list.appendChild(item);
  }
}

function openEntry(entry) {
  state.activeEntryId = entry.id;
  renderHistory();
  closeHistoryDrawer();
  openPreview(entry);
}

/* ---------------- modal & desktop bridge ---------------- */
function isDesktop() {
  return document.body.classList.contains("is-desktop");
}

function tileHtml(kind) {
  return `<span class="type-tile" data-kind="${kind}">${TYPE_LABELS[kind] || "FILE"}</span>`;
}

function openModal(resultStyle = false) {
  const modal = $("modal");
  const shell = $("modal-shell");
  shell.classList.toggle("result", resultStyle);
  if (!modal.classList.contains("hidden")) {
    modal.classList.add("open");
    return;
  }
  state.lastFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  modal.classList.remove("hidden");
  document.body.classList.add("modal-open");
  requestAnimationFrame(() => {
    modal.classList.add("open");
    shell.focus({ preventScroll: true });
  });
}

function closeModal(silent = false) {
  const modal = $("modal");
  if (!modal || modal.classList.contains("hidden")) return;
  modal.classList.remove("open");
  disposePreview();
  state.preview = null;
  state.previewToken += 1;
  clearTimeout(state.modalTimer);
  state.modalTimer = setTimeout(() => {
    if (modal.classList.contains("open")) return;
    modal.classList.add("hidden");
    $("modal-body").innerHTML = "";
    document.body.classList.remove("modal-open");
  }, 220);
  if (!silent) {
    state.activeEntryId = null;
    renderHistory();
  }
  if (state.lastFocus && document.contains(state.lastFocus)) {
    state.lastFocus.focus({ preventScroll: true });
  }
}

function applyDesktopMode() {
  const desktop = new URLSearchParams(location.search).has("desktop") || !!window.__TAURI_INTERNALS__;
  document.body.classList.toggle("is-desktop", desktop);
}

function blobToBase64(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result || "");
      const comma = result.indexOf(",");
      resolve(comma >= 0 ? result.slice(comma + 1) : result);
    };
    reader.onerror = () => reject(reader.error || new Error("读取文件失败"));
    reader.readAsDataURL(blob);
  });
}

let desktopSaving = false;
async function saveEntryOnDesktop(entry) {
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  if (!invoke || !entry) return false;
  if (desktopSaving) {
    showToast("上一次保存尚未完成，请稍候", "info");
    return true;
  }
  desktopSaving = true;
  showToast("正在准备保存，请选择保存位置…", "info");
  try {
    const data = await blobToBase64(entry.blob);
    const savedPath = await invoke("save_result", { fileName: entry.name, data });
    if (savedPath) showToast(`已保存：${savedPath}`);
    else showToast("已取消保存", "info");
  } catch (err) {
    showToast(`保存失败：${err?.message || err}`, "error");
  } finally {
    desktopSaving = false;
  }
  return true;
}

function wireDownloadLink(link, entry) {
  if (!link) return;
  link.href = entry.url;
  link.download = entry.name;
  link.dataset.entryId = entry.id;
  const label = link.querySelector(".js-save-label") || link.querySelector("span");
  if (label) label.textContent = isDesktop() ? "保存到本机" : "下载文件";
}

/* ---------------- preview workspace ---------------- */
const INITIAL_THUMBS_HTML = `
  <div class="page-thumb"><span class="thumb-paper"><span class="thumb-loading"></span></span></div>
  <div class="page-thumb"><span class="thumb-paper"><span class="thumb-loading"></span></span></div>
  <div class="page-thumb"><span class="thumb-paper"><span class="thumb-loading"></span></span></div>
  <div class="page-thumb"><span class="thumb-paper"><span class="thumb-loading"></span></span></div>`;

function loadPdfJs() {
  if (!state.pdfjsPromise) {
    state.pdfjsPromise = import("/vendor/pdf.mjs")
      .then((lib) => {
        lib.GlobalWorkerOptions.workerSrc = "/vendor/pdf.worker.mjs";
        return lib;
      })
      .catch((err) => {
        state.pdfjsPromise = null;
        throw err;
      });
  }
  return state.pdfjsPromise;
}

function disposePreview() {
  const old = state.preview;
  if (!old) return;
  if (old.renderTask) {
    try {
      old.renderTask.cancel();
    } catch (err) {
      // 忽略已完成的渲染任务
    }
    old.renderTask = null;
  }
  if (old.pdfDoc) {
    old.pdfDoc.destroy().catch(() => {});
    old.pdfDoc = null;
  }
}

function previewLayoutHtml({ kind, entry, withThumbs }) {
  const isPdf = kind === "pdf";
  const isTyp = kind === "typ";
  return `
    <div class="pv-layout${withThumbs ? "" : " no-thumbs"}">
      ${withThumbs ? `
      <aside class="pv-thumbs">
        <div class="pv-pane-title"><span>页面</span><span id="thumb-total"></span></div>
        <div class="page-thumbs" id="page-thumbs">${INITIAL_THUMBS_HTML}</div>
      </aside>` : ""}
      <section class="pv-main">
        <header class="pv-head">
          ${tileHtml(kind)}
          <div class="pv-head-copy">
            <h3 id="pv-name"></h3>
            <p id="pv-sub"></p>
          </div>
          <span class="status-pill" id="pv-status">已完成</span>
        </header>
        <div class="pv-toolbar">
          <div class="toolbar-group${isPdf ? "" : " hidden"}" id="pv-pdf-tools">
            <button class="icon-btn" id="prev-page" type="button" title="上一页 (←)" aria-label="上一页">${iconHtml("ic-chev-left")}</button>
            <span class="page-indicator">
              <input class="page-input" id="page-input" type="text" inputmode="numeric" value="1" aria-label="当前页码">
              <span>/ <span id="page-total">1</span></span>
            </span>
            <button class="icon-btn" id="next-page" type="button" title="下一页 (→)" aria-label="下一页">${iconHtml("ic-chev-right")}</button>
          </div>
          <div class="toolbar-group${isTyp ? "" : " hidden"}" id="pv-code-tools">
            <span class="code-stat" id="code-stat">Typst 源码</span>
          </div>
          <div class="toolbar-group" id="pv-zoom-tools">
            <button class="icon-btn" id="zoom-out" type="button" title="缩小" aria-label="缩小">${iconHtml("ic-minus")}</button>
            <span class="zoom-label" id="zoom-label">100%</span>
            <button class="icon-btn" id="zoom-in" type="button" title="放大" aria-label="放大">${iconHtml("ic-plus")}</button>
            <button class="icon-btn" id="zoom-fit" type="button" title="适应宽度" aria-label="适应宽度">${iconHtml("ic-fit")}</button>
          </div>
        </div>
        <div class="preview-stage" id="preview-stage"></div>
      </section>
      <aside class="pv-side">
        <div class="pv-pane-title"><span>文件信息</span></div>
        <dl class="info-list" id="info-list"></dl>
        <div class="pv-pane-title"><span>操作</span></div>
        <div class="pv-actions">
          <a class="btn primary" id="pv-download" download>${iconHtml("ic-download")}<span class="js-save-label">下载文件</span></a>
          <button class="btn subtle${isTyp ? "" : " hidden"}" id="copy-typ" type="button">${iconHtml("ic-copy")}<span>复制 Typst</span></button>
        </div>
        <div class="pv-tip" id="preview-tip">${iconHtml("ic-info")}<span></span></div>
      </aside>
    </div>`;
}

function setInfo(entry, extraRows = []) {
  const dl = $("info-list");
  if (!dl) return;
  const kind = kindOf(entry.name);
  const rows = [
    ["文件名", entry.name],
    ["格式", EXT_LABELS[kind] || TYPE_LABELS[kind] || (kind || "file").toUpperCase()],
    ["大小", formatSize(entry.size)],
    ["转换方式", modeLabel(entry.mode)],
    ["用时", Number.isFinite(entry.duration) ? `${entry.duration.toFixed(1)} 秒` : "—"],
    ...extraRows,
  ];
  if (entry.source) rows.push(["源文件", entry.source]);
  dl.innerHTML = "";
  for (const [label, value] of rows) {
    const row = document.createElement("div");
    const dt = document.createElement("dt");
    dt.textContent = label;
    const dd = document.createElement("dd");
    dd.textContent = value;
    dd.title = value;
    row.append(dt, dd);
    dl.appendChild(row);
  }
}

function syncPreviewToolbar() {
  const label = $("zoom-label");
  if (!label) return;
  const p = state.preview;
  const isPdf = !!p && p.kind === "pdf";
  const pageCount = p && isPdf ? p.pageCount : p ? 1 : 0;
  $("page-total").textContent = p ? String(pageCount) : "0";
  const input = $("page-input");
  input.value = p ? String(p.page) : "1";
  input.max = String(Math.max(1, pageCount));
  input.disabled = !isPdf || pageCount <= 1;
  $("prev-page").disabled = !isPdf || !p || p.page <= 1;
  $("next-page").disabled = !isPdf || !p || p.page >= pageCount;
  $("zoom-out").disabled = !p || p.zoom <= 0.5;
  $("zoom-in").disabled = !p || p.zoom >= 2;
  $("zoom-fit").disabled = !p || Math.abs(p.zoom - 1) < 0.001;
  label.textContent = `${Math.round((p?.zoom ?? 1) * 100)}%`;
  $("pv-pdf-tools").classList.toggle("hidden", !isPdf);
  $("pv-code-tools").classList.toggle("hidden", !p || p.kind !== "typ");
}

function applyZoom() {
  const p = state.preview;
  if (!p) return;
  const label = $("zoom-label");
  if (label) label.textContent = `${Math.round(p.zoom * 100)}%`;
  if (p.kind === "pdf") {
    renderPdfPage(p.page);
    syncPreviewToolbar();
    return;
  }
  const code = $("preview-stage")?.querySelector(".code-wrap");
  if (code) code.style.fontSize = `${(12 * p.zoom).toFixed(2)}px`;
  syncPreviewToolbar();
}

async function renderPdfPage(pageNumber) {
  const p = state.preview;
  if (!p || p.kind !== "pdf" || !p.pdfDoc) return;
  const token = state.previewToken;
  const generation = (p.renderGeneration = (p.renderGeneration || 0) + 1);
  if (p.renderTask) {
    try {
      p.renderTask.cancel();
    } catch (err) {
      // 忽略已完成的渲染任务
    }
    p.renderTask = null;
  }
  const stage = $("preview-stage");
  if (!stage) return;
  let wrap = stage.querySelector(".pdf-page-wrap");
  if (!wrap) {
    stage.innerHTML = "";
    wrap = document.createElement("div");
    wrap.className = "pdf-page-wrap";
    const canvas = document.createElement("canvas");
    canvas.className = "pdf-canvas";
    wrap.appendChild(canvas);
    stage.appendChild(wrap);
  }
  const canvas = wrap.querySelector("canvas");
  let page;
  try {
    page = await p.pdfDoc.getPage(pageNumber);
  } catch (err) {
    return;
  }
  if (token !== state.previewToken || generation !== p.renderGeneration) return;
  const unscaled = page.getViewport({ scale: 1 });
  const available = Math.max(260, (stage.clientWidth || 720) - 64);
  const baseScale = available / unscaled.width;
  const scale = baseScale * p.zoom;
  const viewport = page.getViewport({ scale });
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.max(1, Math.floor(viewport.width * dpr));
  canvas.height = Math.max(1, Math.floor(viewport.height * dpr));
  canvas.style.width = `${Math.floor(viewport.width)}px`;
  canvas.style.height = `${Math.floor(viewport.height)}px`;
  const ctx = canvas.getContext("2d");
  ctx.save();
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.restore();
  const task = page.render({
    canvasContext: ctx,
    viewport,
    transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
  });
  p.renderTask = task;
  try {
    await task.promise;
  } catch (err) {
    if (err && err.name !== "RenderingCancelledException") {
      console.warn("PDF 页面渲染失败", err);
    }
  }
  if (p.renderTask === task) p.renderTask = null;
}

async function renderPdfThumbs(pdfDoc, token) {
  const box = $("page-thumbs");
  if (!box) return;
  const p = state.preview;
  if (!p) return;
  box.innerHTML = "";
  const pageCount = p.pageCount;
  const shown = Math.min(pageCount, 30);
  for (let page = 1; page <= shown; page += 1) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `page-thumb${page === p.page ? " active" : ""}`;
    btn.dataset.page = String(page);
    btn.title = `第 ${page} 页`;
    btn.innerHTML = `<span class="thumb-paper"><span class="thumb-loading"></span></span><span class="thumb-num">${page}</span>`;
    btn.addEventListener("click", () => setPage(page));
    box.appendChild(btn);
  }
  if (pageCount > shown) {
    const more = document.createElement("div");
    more.className = "thumb-more";
    more.textContent = `共 ${pageCount} 页 · 仅显示前 ${shown} 页`;
    box.appendChild(more);
  }
  let cursor = 1;
  const worker = async () => {
    while (true) {
      if (token !== state.previewToken) return;
      const pageNumber = cursor;
      cursor += 1;
      if (pageNumber > shown) return;
      const slot = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
      if (!slot) continue;
      try {
        const page = await pdfDoc.getPage(pageNumber);
        const base = page.getViewport({ scale: 1 });
        const scale = Math.min(88 / base.width, 112 / base.height);
        const viewport = page.getViewport({ scale });
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const canvas = document.createElement("canvas");
        canvas.width = Math.max(1, Math.floor(viewport.width * dpr));
        canvas.height = Math.max(1, Math.floor(viewport.height * dpr));
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;
        await page.render({
          canvasContext: canvas.getContext("2d"),
          viewport,
          transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
        }).promise;
        if (token !== state.previewToken) return;
        const current = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
        if (current) {
          current.innerHTML = "";
          current.appendChild(canvas);
        }
      } catch (err) {
        if (token !== state.previewToken) return;
        const current = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
        if (current) current.innerHTML = "";
      }
    }
  };
  await Promise.all([worker(), worker(), worker()]);
}

function setPage(page) {
  const p = state.preview;
  if (!p || p.kind !== "pdf") return;
  const next = Math.min(Math.max(1, Math.round(page) || 1), p.pageCount);
  if (next === p.page) {
    syncPreviewToolbar();
    return;
  }
  p.page = next;
  if (p.pdfDoc) renderPdfPage(next);
  $$("#page-thumbs .page-thumb[data-page]").forEach((el) => {
    el.classList.toggle("active", Number(el.dataset.page) === next);
  });
  const activeThumb = document.querySelector(`#page-thumbs .page-thumb[data-page="${next}"]`);
  if (activeThumb) activeThumb.scrollIntoView({ block: "nearest" });
  syncPreviewToolbar();
}

async function startPdfPreview(entry, token) {
  const p = state.preview;
  if (!p) return;
  $("preview-stage").innerHTML = `<div class="pdf-loading"><span class="spinner"></span><span>正在加载 PDF 预览…</span></div>`;
  $("preview-tip").querySelector("span").textContent = "使用内置 PDF 渲染器预览；左侧缩略图可跳转页面，顶部支持翻页与缩放，方向键 ← → 也可翻页。";
  try {
    const pdfjsLib = await loadPdfJs();
    const data = new Uint8Array(await entry.blob.arrayBuffer());
    if (token !== state.previewToken) return;
    const pdfDoc = await pdfjsLib.getDocument({ data }).promise;
    if (token !== state.previewToken) {
      pdfDoc.destroy().catch(() => {});
      return;
    }
    const current = state.preview;
    if (!current) {
      pdfDoc.destroy().catch(() => {});
      return;
    }
    current.pdfDoc = pdfDoc;
    current.pageCount = pdfDoc.numPages;
    current.page = 1;
    current.renderGeneration = 0;
    const thumbTotal = $("thumb-total");
    if (thumbTotal) thumbTotal.textContent = `${pdfDoc.numPages} 页`;
    setInfo(entry, [["页数", `${pdfDoc.numPages} 页`]]);
    syncPreviewToolbar();
    await renderPdfPage(1);
    if (token !== state.previewToken) return;
    renderPdfThumbs(pdfDoc, token);
  } catch (err) {
    if (token !== state.previewToken) return;
    const stage = $("preview-stage");
    if (stage) {
      stage.innerHTML = `
        <div class="preview-empty">
          <h4>PDF 预览加载失败</h4>
          <p>该文件暂时无法在浏览器内预览，可点击右侧「${isDesktop() ? "保存到本机" : "下载文件"}」后用本机阅读器查看。</p>
        </div>`;
    }
    const thumbs = $("page-thumbs");
    if (thumbs) thumbs.innerHTML = "";
    const tip = $("preview-tip")?.querySelector("span");
    if (tip) tip.textContent = "PDF 预览加载失败，但文件本身完好，可正常下载查看。";
  }
}

function bindPreviewControls(entry) {
  $("prev-page")?.addEventListener("click", () => {
    if (state.preview?.kind === "pdf") setPage(state.preview.page - 1);
  });
  $("next-page")?.addEventListener("click", () => {
    if (state.preview?.kind === "pdf") setPage(state.preview.page + 1);
  });
  $("page-input")?.addEventListener("change", () => {
    const p = state.preview;
    if (!p || p.kind !== "pdf") return;
    const value = parseInt($("page-input").value, 10);
    setPage(Number.isFinite(value) ? value : p.page);
  });
  $("page-input")?.addEventListener("keydown", (event) => {
    if (event.key === "Enter") $("page-input").blur();
  });
  $("zoom-out")?.addEventListener("click", () => {
    const p = state.preview;
    if (!p) return;
    p.zoom = Math.max(0.5, Math.round((p.zoom - 0.1) * 10) / 10);
    applyZoom();
  });
  $("zoom-in")?.addEventListener("click", () => {
    const p = state.preview;
    if (!p) return;
    p.zoom = Math.min(2, Math.round((p.zoom + 0.1) * 10) / 10);
    applyZoom();
  });
  $("zoom-fit")?.addEventListener("click", () => {
    const p = state.preview;
    if (!p) return;
    p.zoom = 1;
    applyZoom();
  });
  $("copy-typ")?.addEventListener("click", async () => {
    const p = state.preview;
    if (!p || p.kind !== "typ" || !p.text) return;
    let copied = false;
    try {
      await navigator.clipboard.writeText(p.text);
      copied = true;
    } catch (err) {
      copied = !!fallbackCopy(p.text);
    }
    const span = $("copy-typ").querySelector("span");
    if (span) {
      const original = span.textContent;
      span.textContent = copied ? "已复制" : "复制失败";
      setTimeout(() => {
        if (span.isConnected) span.textContent = original;
      }, 1600);
    }
    showToast(copied ? "已复制 Typst 源码到剪贴板" : "复制失败，请手动选择源码复制", copied ? "ok" : "error");
  });
  const download = $("pv-download");
  wireDownloadLink(download, entry);
}

async function startTypPreview(entry, token) {
  let text = "";
  try {
    text = await entry.blob.text();
  } catch (err) {
    text = "// 无法读取 Typst 源文件";
  }
  if (token !== state.previewToken) return;
  const p = state.preview;
  if (!p) return;
  p.text = text;
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const shown = Math.min(lines.length, 5000);
  const wrap = document.createElement("div");
  wrap.className = "code-wrap";
  const frag = document.createDocumentFragment();
  for (let i = 0; i < shown; i += 1) {
    const row = document.createElement("div");
    row.className = "code-line";
    const ln = document.createElement("span");
    ln.className = "ln";
    ln.textContent = String(i + 1);
    const lc = document.createElement("span");
    lc.className = "lc";
    lc.textContent = lines[i].length ? lines[i] : " ";
    row.append(ln, lc);
    frag.appendChild(row);
  }
  if (lines.length > shown) {
    const more = document.createElement("div");
    more.className = "code-line";
    const ln = document.createElement("span");
    ln.className = "ln";
    ln.textContent = "…";
    const lc = document.createElement("span");
    lc.className = "lc";
    lc.textContent = `（内容较长，仅预览前 ${shown} 行，请下载或复制完整文件）`;
    more.append(ln, lc);
    frag.appendChild(more);
  }
  wrap.appendChild(frag);
  const stage = $("preview-stage");
  stage.innerHTML = "";
  stage.appendChild(wrap);
  const stat = $("code-stat");
  if (stat) stat.textContent = `${lines.length} 行 · 只读预览`;
  $("copy-typ")?.classList.remove("hidden");
  const tip = $("preview-tip")?.querySelector("span");
  if (tip) tip.textContent = "Typst 源码以只读方式展示；可点击「复制 Typst」把完整源码复制到剪贴板，用于二次排版。";
  setInfo(entry, [["行数", `${lines.length} 行`]]);
  syncPreviewToolbar();
}

function openPreview(entry) {
  disposePreview();
  state.previewToken += 1;
  const token = state.previewToken;
  state.activeEntryId = entry.id;
  const kind = kindOf(entry.name);
  if (kind !== "pdf" && kind !== "typ") {
    state.preview = null;
    openResultModal(entry);
    return;
  }
  const withThumbs = kind === "pdf";
  state.preview = {
    entry,
    kind,
    pageCount: 1,
    page: 1,
    zoom: 1,
    text: null,
    pdfDoc: null,
    renderGeneration: 0,
    renderTask: null,
  };
  const body = $("modal-body");
  body.innerHTML = previewLayoutHtml({ kind, entry, withThumbs });
  $("pv-name").textContent = entry.name;
  $("pv-name").title = entry.name;
  $("pv-sub").textContent = `${modeLabel(entry.mode)} · ${formatSize(entry.size)} · ${formatClock(entry.createdAt)}`;
  setInfo(entry);
  bindPreviewControls(entry);
  syncPreviewToolbar();
  openModal(false);
  if (kind === "pdf") startPdfPreview(entry, token);
  else startTypPreview(entry, token);
}

function resultSubtitle(entry) {
  const kind = kindOf(entry.name);
  const mode = entry.mode || "";
  if (kind === "png" || kind === "jpg") {
    return `${entry.note || "高清图片"} · 单页图片已直接导出，可下载查看`;
  }
  if (kind === "zip") {
    if (mode === "png" || mode === "jpg" || mode === "pdf2img") {
      return `${entry.note || "高清图片"} · ZIP 压缩包，解压后查看图片`;
    }
    if (entry.note && entry.note.startsWith("批量转换")) {
      return `${entry.note} · ZIP 打包，解压后查看结果`;
    }
    return "ZIP 压缩包，解压后查看转换结果";
  }
  if (entry.note) return `${entry.note} · 该格式暂不支持浏览器内预览，请下载后查看`;
  return `${modeLabel(mode)} · 该格式暂不支持浏览器内预览，请下载后查看`;
}

function openResultModal(entry) {
  const kind = kindOf(entry.name);
  const body = $("modal-body");
  body.innerHTML = `
    <div class="result-modal">
      <div class="result-badge">
        <span class="result-badge-core">${iconHtml("ic-check")}</span>
      </div>
      <h3>转换完成</h3>
      <p class="result-name" id="result-name"></p>
      <p class="result-sub" id="result-sub"></p>
      <div class="result-chips" id="result-chips"></div>
      <p class="result-note hidden" id="result-note"></p>
      <div class="result-actions">
        <a class="btn primary" id="result-download" download>${iconHtml("ic-download")}<span class="js-save-label">下载文件</span></a>
        <button class="btn subtle" id="result-close" type="button">继续转换</button>
      </div>
      <p class="result-source hidden" id="result-source"></p>
    </div>`;
  $("result-name").textContent = entry.name;
  $("result-name").title = entry.name;
  $("result-sub").textContent = resultSubtitle(entry);
  const chips = [
    EXT_LABELS[kind] || (TYPE_LABELS[kind] || (kind || "file").toUpperCase()),
    formatSize(entry.size),
    modeLabel(entry.mode),
  ];
  if (Number.isFinite(entry.duration)) chips.push(`用时 ${entry.duration.toFixed(1)} 秒`);
  const chipBox = $("result-chips");
  for (const text of chips) {
    const chip = document.createElement("span");
    chip.className = "result-chip";
    chip.textContent = text;
    chipBox.appendChild(chip);
  }
  const noteEl = $("result-note");
  if (entry.note) {
    noteEl.textContent = `转换选项：${entry.note}`;
    noteEl.classList.remove("hidden");
  }
  const sourceEl = $("result-source");
  if (entry.source) {
    sourceEl.textContent = `源文件：${entry.source}`;
    sourceEl.classList.remove("hidden");
  }
  wireDownloadLink($("result-download"), entry);
  $("result-close").addEventListener("click", () => closeModal());
  openModal(true);
}

/* ---------------- events & initialization ---------------- */
function initTheme() {
  const saved = (() => {
    try { return localStorage.getItem("docconv-theme"); } catch (err) { return null; }
  })();
  const prefersDark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  applyTheme(saved || document.documentElement.dataset.theme || (prefersDark ? "dark" : "light"));
  $("theme-toggle").addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    applyTheme(next);
    try { localStorage.setItem("docconv-theme", next); } catch (err) {}
  });
}

function openHistoryDrawer() {
  document.body.classList.add("history-open");
}

function closeHistoryDrawer() {
  document.body.classList.remove("history-open");
}

function bindEvents() {
  const dropzone = $("dropzone");
  const input = $("file-input");

  dropzone.addEventListener("click", (event) => {
    if (event.target === input) return;
    openPicker();
  });
  dropzone.addEventListener("keydown", (event) => {
    if (event.target !== dropzone) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      openPicker();
    }
  });
  input.addEventListener("change", () => {
    const files = input.files;
    if (files && files.length) {
      addFiles(files);
      state.preferredRoute = null;
    }
    input.dataset.preset = "";
    input.value = "";
  });

  let dragDepth = 0;
  const carriesFiles = (event) => {
    const types = event.dataTransfer && event.dataTransfer.types;
    if (!types) return false;
    return Array.from(types).includes("Files");
  };
  window.addEventListener("dragenter", (event) => {
    if (!carriesFiles(event)) return;
    event.preventDefault();
    dragDepth += 1;
    document.body.classList.add("dragging-files");
  });
  window.addEventListener("dragover", (event) => {
    if (!carriesFiles(event)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
    document.body.classList.add("dragging-files");
  });
  window.addEventListener("dragleave", (event) => {
    if (!carriesFiles(event)) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) document.body.classList.remove("dragging-files");
  });
  window.addEventListener("drop", (event) => {
    if (!event.dataTransfer) return;
    event.preventDefault();
    dragDepth = 0;
    document.body.classList.remove("dragging-files");
    const files = event.dataTransfer.files;
    if (!files || !files.length) return;
    if (!$("modal").classList.contains("hidden")) closeModal();
    state.preferredRoute = null;
    addFiles(files);
  });

  $("add-more-btn").addEventListener("click", () => openPicker());
  $("clear-btn").addEventListener("click", clearFiles);
  $("convert-btn").addEventListener("click", () => runConversion(false));
  $("cancel-btn").addEventListener("click", cancelConversion);
  $("retry-btn").addEventListener("click", () => {
    if (state.converting) return;
    runConversion(true);
  });

  $$("#layout-choice .choice-card").forEach((card) => {
    card.addEventListener("click", () => {
      if (state.converting) return;
      if (state.layout === card.dataset.layout) return;
      state.layout = card.dataset.layout;
      invalidateResults();
      syncOptions();
      updateActionTip();
    });
  });
  $$("#dpi-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (state.converting) return;
      const dpi = Number(btn.dataset.dpi);
      if (state.dpi === dpi) return;
      state.dpi = dpi;
      invalidateResults();
      syncOptions();
      updateActionTip();
    });
  });
  $("quality").addEventListener("input", () => {
    if (state.converting) return;
    state.quality = Number($("quality").value);
    $("quality-val").textContent = String(state.quality);
    if (state.route === "jpg" && $("option-badge")) $("option-badge").textContent = `${state.dpi} DPI · JPG`;
    invalidateResults();
    updateActionTip();
  });
  $("pages").addEventListener("input", () => {
    if (state.converting) return;
    const route = state.route;
    if (route !== "png" && route !== "jpg" && route !== "extract") return;
    state.pagesByRoute[route] = $("pages").value;
    renderPageChips();
    invalidateResults();
    updateActionTip();
  });

  $("history-toggle").addEventListener("click", () => {
    document.body.classList.toggle("history-open");
  });
  $("history-backdrop").addEventListener("click", closeHistoryDrawer);
  $("clear-history").addEventListener("click", () => {
    if (!state.entries.length) return;
    clearHistory();
    showToast("已清空本地转换历史", "info");
  });

  $$("[data-close-modal]").forEach((el) => el.addEventListener("click", () => closeModal()));
  $("modal-shell").tabIndex = -1;

  document.addEventListener("click", async (event) => {
    const target = event.target instanceof Element ? event.target.closest("a[download]") : null;
    if (!target || !target.getAttribute("href")) return;
    const entry = state.entries.find((item) => item.id === target.dataset.entryId)
      || state.entries.find((item) => item.id === state.activeEntryId);
    if (!entry) return;
    if (isDesktop()) {
      event.preventDefault();
      await saveEntryOnDesktop(entry);
    } else {
      showToast(`已开始下载：${entry.name}`, "info");
    }
  });

  document.addEventListener("keydown", (event) => {
    const modal = $("modal");
    const modalOpen = !modal.classList.contains("hidden");
    if (event.key === "Escape") {
      if (modalOpen) {
        event.preventDefault();
        closeModal();
        return;
      }
      if (document.body.classList.contains("history-open")) closeHistoryDrawer();
      return;
    }
    if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
      if (!modalOpen && state.files.length && !state.converting) {
        event.preventDefault();
        runConversion(false);
      }
      return;
    }
    if (!modalOpen) return;
    const tag = (event.target instanceof HTMLElement ? event.target.tagName : "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select") return;
    const p = state.preview;
    if (!p || p.kind !== "pdf") return;
    if (event.key === "ArrowLeft" || event.key === "PageUp") {
      event.preventDefault();
      setPage(p.page - 1);
    } else if (event.key === "ArrowRight" || event.key === "PageDown") {
      event.preventDefault();
      setPage(p.page + 1);
    }
  });

  let resizeTimer = null;
  window.addEventListener("resize", () => {
    if (!state.preview || state.preview.kind !== "pdf" || !state.preview.pdfDoc) return;
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      const p = state.preview;
      if (p && p.kind === "pdf" && p.pdfDoc) renderPdfPage(p.page);
    }, 160);
  });
}

function init() {
  applyDesktopMode();
  initTheme();
  renderPresets();
  renderHistory();
  bindEvents();
  loadHistory();
  loadCapabilities();
}

init();


