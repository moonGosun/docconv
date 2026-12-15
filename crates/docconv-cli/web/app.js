const MODES = {
  office2pdf: {
    title: "文档转 PDF",
    desc: "把 Word、Excel 或 PowerPoint 文件转换为 PDF，保留标题、表格、图片和排版样式。",
    accept: ".docx,.xlsx,.pptx",
    hint: "支持 .docx / .xlsx / .pptx，单个文件",
    multiple: false,
  },
  office2typ: {
    title: "文档转 Typst",
    desc: "把 Office 文档转换为可继续编辑的 Typst 源文件（.typ），方便二次排版。",
    accept: ".docx,.xlsx,.pptx",
    hint: "支持 .docx / .xlsx / .pptx，单个文件",
    multiple: false,
  },
  pdf2docx: {
    title: "PDF 转 Word",
    desc: "按文字坐标与字号重排 PDF 内容；扫描件自动 OCR 并重建文字与表格，生成可编辑的 .docx 文档。",
    accept: ".pdf",
    hint: "支持 .pdf，单个文件",
    multiple: false,
  },
  pdf2img: {
    title: "PDF 转图片",
    desc: "把 PDF 的每一页渲染为高清图片，支持 PNG / JPG 与 150–600 DPI，多页结果自动打包为 ZIP。",
    accept: ".pdf",
    hint: "支持 .pdf，单个文件",
    multiple: false,
    options: true,
  },
  pdf_extract: {
    title: "PDF 页面抽取",
    desc: "从 PDF 中抽取指定页码，支持区间与开放范围写法。",
    accept: ".pdf",
    hint: "支持 .pdf，单个文件",
    multiple: false,
    options: true,
  },
  pdf_merge: {
    title: "PDF 合并",
    desc: "把多个 PDF 按列表顺序合并成一个文件。",
    accept: ".pdf",
    hint: "支持 .pdf，可一次选择多个文件",
    multiple: true,
  },
};

const TYPE_LABELS = { pdf: "PDF", docx: "DOC", xlsx: "XLS", pptx: "PPT", typ: "TYP", zip: "ZIP", other: "FILE" };
const HISTORY_DB = "docconv-history";
const HISTORY_STORE = "entries";
const HISTORY_LIMIT = 24;

const $ = (id) => document.getElementById(id);

const state = {
  mode: "office2pdf",
  files: [],
  fileStatus: "idle",
  currentEntryId: null,
  entries: [],
  activeEntryId: null,
  preview: null,
  converting: false,
  jobToken: 0,
  progressTimer: null,
  fileProgress: 0,
  xhr: null,
  dbPromise: null,
};

let previewToken = 0;
let pdfjsPromise = null;

function loadPdfJs() {
  if (!pdfjsPromise) {
    pdfjsPromise = import("/vendor/pdf.mjs")
      .then((lib) => {
        lib.GlobalWorkerOptions.workerSrc = "/vendor/pdf.worker.mjs";
        return lib;
      })
      .catch((err) => {
        pdfjsPromise = null;
        throw err;
      });
  }
  return pdfjsPromise;
}

function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

function extOf(name) {
  const i = name.lastIndexOf(".");
  return i >= 0 ? name.slice(i + 1).toLowerCase() : "";
}

function kindOf(name) {
  const ext = extOf(name);
  return ["pdf", "docx", "xlsx", "pptx", "typ", "zip"].includes(ext) ? ext : "other";
}

function formatClock(timestamp) {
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

function makeTypeTile(kind, className = "type-tile") {
  const tile = document.createElement("span");
  tile.className = className;
  setTileKind(tile, kind);
  return tile;
}

function setTileKind(tile, kind) {
  tile.dataset.kind = kind;
  tile.textContent = TYPE_LABELS[kind] || "FILE";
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

function deleteHistoryEntry(id) {
  const index = state.entries.findIndex((entry) => entry.id === id);
  if (index < 0) return;
  const [removed] = state.entries.splice(index, 1);
  URL.revokeObjectURL(removed.url);
  if (state.activeEntryId === id) {
    state.activeEntryId = null;
    resetPreview();
  }
  renderHistory();
  dbDelete(id).catch(() => {});
}

function clearHistory() {
  for (const entry of state.entries) URL.revokeObjectURL(entry.url);
  state.entries = [];
  state.activeEntryId = null;
  resetPreview();
  renderHistory();
  dbClear().catch(() => {});
}

function renderHistory() {
  const list = $("history-list");
  list.innerHTML = "";
  $("clear-history").classList.toggle("hidden", state.entries.length === 0);
  if (!state.entries.length) {
    const empty = document.createElement("div");
    empty.className = "history-empty";
    empty.innerHTML = `
      <div class="empty-badge"><svg class="icon"><use href="#ic-history"></use></svg></div>
      <strong>还没有转换记录</strong>
      <p>完成一次转换后<br>会显示在这里，方便回看与预览</p>`;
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

    const tile = makeTypeTile(kindOf(entry.name));
    const info = document.createElement("div");
    info.className = "history-info";
    const name = document.createElement("span");
    name.className = "history-name";
    name.textContent = entry.name;
    const meta = document.createElement("span");
    meta.className = "history-meta";
    meta.textContent = `${formatSize(entry.size)} · ${MODES[entry.mode]?.title || entry.mode} · ${formatClock(entry.createdAt)}`;
    info.append(name, meta);

    const del = document.createElement("button");
    del.type = "button";
    del.className = "history-del";
    del.title = "删除这条记录";
    del.setAttribute("aria-label", `删除 ${entry.name}`);
    del.innerHTML = `<svg class="icon"><use href="#ic-trash"></use></svg>`;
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

function openEntry(entry, options = {}) {
  state.activeEntryId = entry.id;
  renderHistory();
  showPreview(entry);
  setWorkspaceVisible(true);
  if (options.scroll !== false) {
    const target = $("result-card").classList.contains("hidden") ? $("preview-section") : $("result-card");
    target.scrollIntoView({ behavior: "smooth", block: "start" });
  }
}

/* ---------------- upload & convert ---------------- */
function clearStatus() {
  const el = $("status");
  el.className = "status hidden";
  el.innerHTML = "";
}

function showWorking() {
  const el = $("status");
  el.className = "status working";
  el.innerHTML = `
    <div class="progress-head">
      <span id="progress-label" class="progress-label">准备转换…</span>
      <span id="progress-percent" class="progress-percent">0%</span>
    </div>
    <div id="progress-track" class="progress-track" role="progressbar" aria-label="转换进度" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0">
      <div id="progress-fill" class="progress-fill"></div>
    </div>
    <div id="progress-detail" class="progress-detail">文件仅在本机处理，请稍候</div>`;
  setProgress(0, "准备转换…", "文件仅在本机处理，请稍候");
}

function stopProgress() {
  if (state.progressTimer) {
    clearInterval(state.progressTimer);
    state.progressTimer = null;
  }
}

function setProgress(percent, label, detail) {
  const value = Math.max(0, Math.min(100, Math.round(percent)));
  state.fileProgress = value;
  const fill = $("progress-fill");
  if (!fill) return;
  fill.style.width = `${value}%`;
  const track = $("progress-track");
  if (track) track.setAttribute("aria-valuenow", String(value));
  const pct = $("progress-percent");
  if (pct) pct.textContent = `${value}%`;
  if (label) $("progress-label").textContent = label;
  if (detail) $("progress-detail").textContent = detail;
  const btn = $("convert-btn");
  if (btn && state.converting) {
    const span = btn.querySelector("span");
    if (span) span.textContent = `转换中 ${value}%`;
  }
  document.querySelectorAll(".file-progress-num").forEach((el) => {
    el.textContent = `${value}%`;
  });
}

function setWorkspaceVisible(visible) {
  const shell = document.querySelector(".shell");
  if (shell) shell.classList.toggle("has-preview", visible);
  if (!visible) {
    $("result-card").classList.add("hidden");
    $("preview-section").classList.add("hidden");
  }
}

function progressPhases(mode) {
  switch (mode) {
    case "office2pdf": return ["正在解析文档…", "正在排版与渲染 PDF…", "正在生成文件…"];
    case "office2typ": return ["正在解析文档…", "正在生成 Typst 源码…"];
    case "pdf2docx": return ["正在分析 PDF 版式…", "正在重排文字与重建表格…", "正在生成 Word 文档…"];
    case "pdf2img": return ["正在分析页面参数…", "正在渲染高清图片…", "正在打包 ZIP…"];
    case "pdf_extract": return ["正在解析页面范围…", "正在抽取页面…"];
    case "pdf_merge": return ["正在解析 PDF…", "正在合并文档…"];
    default: return ["正在转换…"];
  }
}

function showError(message) {
  const el = $("status");
  el.className = "status error";
  el.textContent = message;
}

let toastTimer = null;
function showToast(message, kind = "ok") {
  let el = $("app-toast");
  if (!el) {
    el = document.createElement("div");
    el.id = "app-toast";
    el.setAttribute("role", "status");
    el.setAttribute("aria-live", "polite");
    document.body.appendChild(el);
  }
  el.textContent = message;
  el.className = `toast show${kind === "error" ? " error" : ""}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    el.className = "toast";
  }, kind === "error" ? 6000 : 4000);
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
  if (desktopSaving) return true;
  desktopSaving = true;
  showToast("正在准备文件，请稍候…");
  try {
    const data = await blobToBase64(entry.blob);
    const savedPath = await invoke("save_result", { fileName: entry.name, data });
    if (savedPath) {
      showToast(`已保存：${savedPath}`);
    } else {
      showToast("已取消保存");
    }
  } catch (err) {
    showToast(`保存失败：${err?.message || err}`, "error");
  } finally {
    desktopSaving = false;
  }
  return true;
}

function setConvertLoading(loading) {
  const btn = $("convert-btn");
  if (loading) {
    btn.innerHTML = `<span>转换中…</span>`;
  } else {
    btn.innerHTML = `<svg class="icon"><use href="#ic-refresh"></use></svg><span>开始转换</span>`;
  }
}

function setMode(mode) {
  if (state.xhr) {
    const xhr = state.xhr;
    state.xhr = null;
    xhr.abort();
  }
  state.jobToken += 1;
  stopProgress();
  state.converting = false;
  state.fileProgress = 0;
  setConvertLoading(false);
  clearStatus();
  state.mode = mode;
  state.files = [];
  state.fileStatus = "idle";
  state.currentEntryId = null;
  state.activeEntryId = null;
  const cfg = MODES[mode];
  $("mode-title").textContent = cfg.title;
  $("mode-desc").textContent = cfg.desc;
  $("drop-hint").textContent = cfg.hint;
  $("file-input").accept = cfg.accept;
  $("file-input").multiple = !!cfg.multiple;
  $("options").classList.toggle("hidden", !cfg.options);
  const isImage = mode === "pdf2img";
  document.querySelectorAll(".image-option").forEach((el) => {
    el.classList.toggle("hidden", !isImage);
  });
  $("pages").value = isImage ? "" : "1";
  $("pages").placeholder = isImage ? "留空为全部页面，例如 1-3,5" : "例如 1-3,5 或 3- / -2";
  $("option-hint").textContent = isImage
    ? "留空导出全部页面；默认 300 DPI 高清，600 DPI 适合打印，多页结果打包为 ZIP"
    : "支持 1-3,5；3- 表示到末页；-2 表示从首页到第 2 页";
  document.title = `${cfg.title} · docconv`;
  document.querySelectorAll(".nav-item").forEach((el) => {
    el.classList.toggle("active", el.dataset.mode === mode);
  });
  resetPreview();
  renderHistory();
  renderFiles();
  refreshButtons();
}

function refreshButtons() {
  $("convert-btn").disabled = state.files.length === 0 || state.converting;
  $("clear-btn").disabled = state.files.length === 0 || state.converting;
}

function renderFiles() {
  const list = $("file-list");
  list.innerHTML = "";
  state.files.forEach((file, index) => {
    const row = document.createElement("div");
    row.className = "file-row";

    const kind = kindOf(file.name);
    const tile = makeTypeTile(kind);
    const info = document.createElement("div");
    info.className = "file-info";
    const name = document.createElement("span");
    name.className = "file-name";
    name.textContent = file.name;
    name.title = file.name;
    const meta = document.createElement("span");
    meta.className = "file-meta";
    meta.textContent = `${formatSize(file.size)} · ${(extOf(file.name) || "文件").toUpperCase()} 文件`;
    info.append(name, meta);

    const status = document.createElement("span");
    const statusText = {
      idle: "待转换",
      working: "转换中…",
      done: "已转换",
      error: "转换失败",
    }[state.fileStatus] || "待转换";
    status.className = `file-status ${state.fileStatus === "idle" ? "" : state.fileStatus}`.trim();
    if (state.fileStatus === "working") {
      status.innerHTML = `<span class="file-progress-text">转换中 <span class="file-progress-num">${state.fileProgress || 0}%</span></span>`;
    } else {
      status.textContent = statusText;
    }

    row.append(tile, info, status);

    if (state.fileStatus === "done" && state.currentEntryId) {
      const entry = state.entries.find((item) => item.id === state.currentEntryId);
      if (entry) {
        const eye = document.createElement("button");
        eye.type = "button";
        eye.className = "file-eye";
        eye.title = "预览转换结果";
        eye.setAttribute("aria-label", "预览转换结果");
        eye.innerHTML = `<svg class="icon"><use href="#ic-eye"></use></svg>`;
        eye.addEventListener("click", () => openEntry(entry));
        row.appendChild(eye);
      }
    }

    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "remove";
    remove.title = "移除文件";
    remove.setAttribute("aria-label", "移除文件");
    remove.innerHTML = `<svg class="icon"><use href="#ic-trash"></use></svg>`;
    remove.disabled = state.converting;
    remove.addEventListener("click", () => {
      if (state.converting) return;
      state.files.splice(index, 1);
      state.fileStatus = "idle";
      state.currentEntryId = null;
      clearStatus();
      renderFiles();
      refreshButtons();
    });
    row.appendChild(remove);
    list.appendChild(row);
  });
  refreshButtons();
}

function addFiles(fileList) {
  if (state.converting) return;
  const cfg = MODES[state.mode];
  const allowed = cfg.accept.split(",").map((s) => s.trim().replace(".", ""));
  const incoming = Array.from(fileList);
  const rejected = incoming.filter((f) => !allowed.includes(extOf(f.name)));
  if (rejected.length) {
    showError(`不支持的文件类型：${rejected.map((f) => f.name).join("、")}\n当前模式仅支持 ${cfg.accept}`);
    return;
  }
  if (!incoming.length) return;
  if (cfg.multiple) {
    for (const file of incoming) {
      if (!state.files.some((f) => f.name === file.name && f.size === file.size)) {
        state.files.push(file);
      }
    }
  } else {
    state.files = incoming.slice(0, 1);
  }
  state.fileStatus = "idle";
  state.currentEntryId = null;
  clearStatus();
  renderFiles();
  refreshButtons();
}

async function buildPayload(files) {
  const enc = new TextEncoder();
  const parts = [];
  for (const file of files) {
    const data = new Uint8Array(await file.arrayBuffer());
    const name = enc.encode(file.name);
    const head = new Uint8Array(4);
    new DataView(head.buffer).setUint32(0, name.length, true);
    const len = new Uint8Array(8);
    new DataView(len.buffer).setBigUint64(0, BigInt(data.length), true);
    parts.push(head, name, len, data);
  }
  return new Blob(parts);
}

function outputName(mode, files) {
  const base = (files[0]?.name || "output").replace(/\.[^.]+$/, "");
  switch (mode) {
    case "office2pdf": return `${base}.pdf`;
    case "office2typ": return `${base}.typ`;
    case "pdf2docx": return `${base}.docx`;
    case "pdf2img": return `${base}-images.zip`;
    case "pdf_extract": return `${base}-pages.pdf`;
    case "pdf_merge": return "merged.pdf";
    default: return "output.bin";
  }
}

async function convert() {
  if (!state.files.length || state.converting) return;
  clearStatus();
  const mode = state.mode;
  const files = [...state.files];
  if (mode === "pdf_merge" && files.length < 2) {
    showError("PDF 合并至少需要 2 个文件。");
    return;
  }
  const params = new URLSearchParams({ task: mode });
  let note = "";
  if (mode === "pdf_extract") {
    const pages = $("pages").value.trim();
    if (!pages) {
      showError("请输入要抽取的页码，例如 1-3,5。");
      return;
    }
    params.set("pages", pages);
  }
  if (mode === "pdf2img") {
    const pages = $("pages").value.trim();
    const dpi = $("dpi").value;
    const format = $("img-format").value;
    if (pages) params.set("pages", pages);
    params.set("dpi", dpi);
    params.set("format", format);
    note = `${dpi} DPI · ${format === "png" ? "PNG 无损" : "JPG"} · ${pages ? `第 ${pages} 页` : "全部页面"}`;
  }

  state.converting = true;
  state.fileStatus = "working";
  state.currentEntryId = null;
  state.activeEntryId = null;
  const job = ++state.jobToken;
  resetPreview();
  renderHistory();
  showWorking();
  setConvertLoading(true);
  renderFiles();
  refreshButtons();
  const started = performance.now();
  const phases = progressPhases(mode);

  try {
    const payload = await buildPayload(files);
    if (job !== state.jobToken) return;
    const blob = await new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      state.xhr = xhr;
      xhr.open("POST", `/api/convert?${params.toString()}`);
      xhr.responseType = "blob";
      xhr.setRequestHeader("Content-Type", "application/octet-stream");
      let phaseStart = 0;
      let converting = false;
      let settled = false;
      const startConversionPhase = () => {
        if (converting || settled) return;
        converting = true;
        if (job !== state.jobToken) return;
        phaseStart = performance.now();
        setProgress(28, phases[0], "文件已上传，正在本机转换");
        stopProgress();
        state.progressTimer = setInterval(() => {
          if (job !== state.jobToken) return;
          const elapsed = performance.now() - phaseStart;
          const percent = 28 + 66 * (1 - Math.exp(-elapsed / 5000));
          const idx = Math.min(phases.length - 1, Math.floor(elapsed / 3000));
          setProgress(Math.min(94, percent), phases[idx], "请稍候，文件仅在本机处理");
        }, 160);
      };
      xhr.upload.onprogress = (event) => {
        if (settled || job !== state.jobToken || !event.lengthComputable) return;
        const percent = 2 + 24 * (event.loaded / event.total);
        setProgress(percent, "正在上传文件…", `已上传 ${Math.round((event.loaded / event.total) * 100)}%`);
      };
      xhr.upload.onload = startConversionPhase;
      xhr.onload = () => {
        if (job !== state.jobToken) return;
        settled = true;
        stopProgress();
        if (state.xhr === xhr) state.xhr = null;
        if (xhr.status >= 200 && xhr.status < 300) {
          setProgress(100, "转换完成", "正在准备预览与下载");
          resolve(xhr.response);
        } else {
          const failed = xhr.response;
          const fallback = new Error(`服务器返回 ${xhr.status}`);
          if (failed && typeof failed.text === "function") {
            failed.text().then(
              (text) => reject(text ? new Error(text) : fallback),
              () => reject(fallback)
            );
          } else {
            reject(fallback);
          }
        }
      };
      xhr.onerror = () => {
        settled = true;
        stopProgress();
        if (state.xhr === xhr) state.xhr = null;
        reject(new Error("无法连接到本地服务"));
      };
      xhr.onabort = () => {
        settled = true;
        stopProgress();
        if (state.xhr === xhr) state.xhr = null;
        reject(new Error("转换已取消"));
      };
      xhr.send(payload);
    });
    if (job !== state.jobToken) return;
    const duration = (performance.now() - started) / 1000;
    const name = outputName(mode, files);
    const entry = addHistory({
      name,
      mode,
      size: blob.size,
      duration,
      createdAt: Date.now(),
      blob,
      source: files.map((file) => file.name).join(" + "),
      note,
    });
    state.fileStatus = "done";
    state.currentEntryId = entry.id;
    await new Promise((resolve) => setTimeout(resolve, 320));
    if (job !== state.jobToken) return;
    state.converting = false;
    clearStatus();
    setConvertLoading(false);
    renderFiles();
    refreshButtons();
    openEntry(entry);
  } catch (err) {
    if (job !== state.jobToken) return;
    stopProgress();
    state.fileStatus = "error";
    showError(`转换失败：${err.message || err}`);
  } finally {
    if (job === state.jobToken) {
      stopProgress();
      state.converting = false;
      setConvertLoading(false);
      renderFiles();
      refreshButtons();
    }
  }
}

/* ---------------- preview workspace ---------------- */
const INITIAL_STAGE_HTML = $("preview-stage").innerHTML;
const INITIAL_INFO_HTML = $("info-list").innerHTML;
const SKELETON_THUMBS_HTML = `
  <div class="page-thumb skeleton"><span class="thumb-paper"></span></div>
  <div class="page-thumb skeleton"><span class="thumb-paper"></span></div>
  <div class="page-thumb skeleton"><span class="thumb-paper"></span></div>`;

function resetPreview() {
  previewToken += 1;
  disposePreview();
  state.preview = null;
  setWorkspaceVisible(false);
  setTileKind($("preview-badge"), "other");
  $("preview-badge").textContent = "—";
  $("preview-name").textContent = "预览工作区";
  $("preview-name").title = "";
  $("preview-sub").textContent = "转换完成后在这里查看结果";
  $("preview-status").textContent = "等待转换";
  $("preview-status").className = "status-pill idle";
  for (const link of [$("preview-download"), $("side-download")]) {
    link.removeAttribute("href");
    link.removeAttribute("download");
    link.classList.add("disabled-link");
  }
  $("copy-typ").classList.add("hidden");
  $("page-thumbs").innerHTML = SKELETON_THUMBS_HTML;
  $("preview-stage").innerHTML = INITIAL_STAGE_HTML;
  $("info-list").innerHTML = INITIAL_INFO_HTML;
  $("preview-tip").textContent = "PDF 使用内置渲染器预览；Typst 以源码形式展示，便于复制与二次排版。";
  syncToolbar();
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

function syncToolbar() {
  const p = state.preview;
  const isPdf = !!p && p.kind === "pdf";
  const pageCount = p ? p.pageCount : 0;
  $("page-total").textContent = p ? String(isPdf ? pageCount : 1) : "0";
  $("page-input").value = p ? String(p.page) : "1";
  $("page-input").max = p ? String(isPdf ? pageCount : 1) : "1";
  $("page-input").disabled = !isPdf || pageCount <= 1;
  $("prev-page").disabled = !isPdf || p.page <= 1;
  $("next-page").disabled = !isPdf || p.page >= pageCount;
  $("zoom-out").disabled = !p || p.zoom <= 0.5;
  $("zoom-in").disabled = !p || p.zoom >= 1.5;
  $("zoom-fit").disabled = !p;
  $("zoom-label").textContent = `${Math.round((p?.zoom ?? 1) * 100)}%`;
}

function applyZoom() {
  const p = state.preview;
  if (!p) return;
  $("zoom-label").textContent = `${Math.round(p.zoom * 100)}%`;
  if (p.kind === "pdf") {
    renderPdfPage(p.page);
    return;
  }
  const target = $("preview-stage").querySelector(".pdf-wrap, .code-wrap, .doc-page");
  if (target) target.style.zoom = String(p.zoom);
}

async function renderPdfPage(pageNumber) {
  const p = state.preview;
  if (!p || p.kind !== "pdf" || !p.pdfDoc) return;
  const token = previewToken;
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
  if (token !== previewToken || generation !== p.renderGeneration) return;
  const unscaled = page.getViewport({ scale: 1 });
  const available = Math.max(240, stage.clientWidth - 64);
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

function renderPdfThumbs(pdfDoc, token) {
  const box = $("page-thumbs");
  box.innerHTML = "";
  const p = state.preview;
  if (!p) return;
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
    more.className = "history-group-label";
    more.textContent = `共 ${pageCount} 页`;
    box.appendChild(more);
  }
  const worker = async () => {
    for (let pageNumber = 1; pageNumber <= shown; pageNumber += 1) {
      if (token !== previewToken) return;
      const slot = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
      if (!slot) continue;
      try {
        const page = await pdfDoc.getPage(pageNumber);
        const base = page.getViewport({ scale: 1 });
        const scale = Math.min(92 / base.width, 118 / base.height);
        const viewport = page.getViewport({ scale });
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const canvas = document.createElement("canvas");
        canvas.className = "thumb-canvas";
        canvas.width = Math.max(1, Math.floor(viewport.width * dpr));
        canvas.height = Math.max(1, Math.floor(viewport.height * dpr));
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;
        await page.render({
          canvasContext: canvas.getContext("2d"),
          viewport,
          transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
        }).promise;
        if (token !== previewToken) return;
        const current = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
        if (current) {
          current.innerHTML = "";
          current.appendChild(canvas);
        }
      } catch (err) {
        const current = box.querySelector(`[data-page="${pageNumber}"] .thumb-paper`);
        if (current) current.innerHTML = `<span class="thumb-loading"></span>`;
      }
    }
  };
  worker();
}

function renderStaticThumb(label, code = false) {
  const box = $("page-thumbs");
  box.innerHTML = "";
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = `page-thumb active${code ? " code-thumb" : ""}`;
  btn.innerHTML = `<span class="thumb-paper"></span><span class="thumb-num">${label}</span>`;
  btn.addEventListener("click", () => {});
  box.appendChild(btn);
}

function setPage(page) {
  const p = state.preview;
  if (!p || p.kind !== "pdf") return;
  const next = Math.min(Math.max(1, Math.round(page) || 1), p.pageCount);
  if (next === p.page) {
    syncToolbar();
    return;
  }
  p.page = next;
  if (p.pdfDoc) renderPdfPage(next);
  document.querySelectorAll("#page-thumbs .page-thumb[data-page]").forEach((el) => {
    el.classList.toggle("active", Number(el.dataset.page) === next);
  });
  const activeThumb = document.querySelector(`#page-thumbs .page-thumb[data-page="${next}"]`);
  if (activeThumb) activeThumb.scrollIntoView({ block: "nearest" });
  syncToolbar();
}

function setInfo(entry, extraRows = []) {
  const rows = [
    ["文件名", entry.name],
    ["格式", TYPE_LABELS[kindOf(entry.name)] || "FILE"],
    ["大小", formatSize(entry.size)],
    ["来源模式", MODES[entry.mode]?.title || entry.mode],
    ["用时", Number.isFinite(entry.duration) ? `${entry.duration.toFixed(1)} 秒` : "—"],
    ...extraRows,
  ];
  if (entry.source) rows.push(["源文件", entry.source]);
  const dl = $("info-list");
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

function buildDocPage(kindLabel, title, message) {
  const stage = document.createElement("div");
  stage.className = "doc-stage";
  const page = document.createElement("div");
  page.className = "doc-page";
  const kind = document.createElement("span");
  kind.className = "doc-kind";
  kind.textContent = kindLabel;
  const h4 = document.createElement("h4");
  h4.textContent = title;
  const p = document.createElement("p");
  p.textContent = message;
  const lines = document.createElement("div");
  lines.className = "doc-lines";
  page.append(kind, h4, p, lines);
  stage.appendChild(page);
  return stage;
}

function showDownloadOnly(entry, kind) {
  previewToken += 1;
  disposePreview();
  state.preview = null;
  $("preview-section").classList.add("hidden");
  const card = $("result-card");
  card.classList.remove("hidden");
  setWorkspaceVisible(true);
  setTileKind($("result-badge"), kind);
  $("result-name").textContent = entry.name;
  $("result-name").title = entry.name;
  const suffix = entry.mode === "pdf2img"
    ? `${entry.note || "高清图片"} · ZIP 打包，解压后查看原图`
    : "该格式不支持浏览器内预览，请下载后查看";
  $("result-sub").textContent = `${MODES[entry.mode]?.title || entry.mode} · ${formatSize(entry.size)} · ${formatClock(entry.createdAt)} · ${suffix}`;
  const link = $("result-download");
  link.href = entry.url;
  link.download = entry.name;
}

async function showPreview(entry) {
  const kind = kindOf(entry.name);
  if (kind !== "pdf" && kind !== "typ") {
    showDownloadOnly(entry, kind);
    return;
  }
  $("result-card").classList.add("hidden");
  $("preview-section").classList.remove("hidden");
  setWorkspaceVisible(true);
  const token = ++previewToken;
  disposePreview();
  state.preview = { entry, kind, pageCount: 1, page: 1, zoom: 1, text: null, pdfDoc: null };

  setTileKind($("preview-badge"), kind);
  $("preview-name").textContent = entry.name;
  $("preview-name").title = entry.name;
  $("preview-sub").textContent = `${MODES[entry.mode]?.title || entry.mode} · ${formatSize(entry.size)} · ${formatClock(entry.createdAt)}`;
  $("preview-status").textContent = "已完成";
  $("preview-status").className = "status-pill done";

  for (const link of [$("preview-download"), $("side-download")]) {
    link.href = entry.url;
    link.download = entry.name;
    link.classList.remove("disabled-link");
  }
  $("copy-typ").classList.add("hidden");
  $("page-thumbs").innerHTML = "";
  $("preview-stage").innerHTML = "";
  $("info-list").innerHTML = "";
  syncToolbar();
  setInfo(entry);

  if (kind === "pdf") {
    const loading = document.createElement("div");
    loading.className = "pdf-loading";
    loading.innerHTML = `<span class="spinner"></span><span>正在加载 PDF 预览…</span>`;
    $("preview-stage").appendChild(loading);
    $("page-thumbs").innerHTML = SKELETON_THUMBS_HTML;
    $("preview-tip").textContent = "使用内置 PDF 渲染器预览；左侧缩略图可跳转页面，顶部支持翻页与缩放。";
    try {
      const pdfjsLib = await loadPdfJs();
      const data = new Uint8Array(await entry.blob.arrayBuffer());
      if (token !== previewToken) return;
      const pdfDoc = await pdfjsLib.getDocument({ data }).promise;
      if (token !== previewToken) {
        pdfDoc.destroy().catch(() => {});
        return;
      }
      const p = state.preview;
      p.pdfDoc = pdfDoc;
      p.pageCount = pdfDoc.numPages;
      p.page = 1;
      p.renderGeneration = 0;
      setInfo(entry, [["页数", `${pdfDoc.numPages} 页`]]);
      syncToolbar();
      await renderPdfPage(1);
      if (token !== previewToken) return;
      renderPdfThumbs(pdfDoc, token);
    } catch (err) {
      if (token !== previewToken) return;
      $("preview-stage").innerHTML = `
        <div class="preview-empty">
          <h4>PDF 预览加载失败</h4>
          <p>该文件暂时无法在浏览器内预览，可点击右侧「下载文件」查看。</p>
        </div>`;
      $("page-thumbs").innerHTML = "";
    }
    return;
  }

  if (kind === "typ") {
    let text = "";
    try {
      text = await entry.blob.text();
    } catch (err) {
      text = "// 无法读取 Typst 源文件";
    }
    if (token !== previewToken) return;
    state.preview.text = text;
    renderStaticThumb("源码", true);
    const lines = text.replace(/\r\n?/g, "\n").split("\n");
    const shown = Math.min(lines.length, 5000);
    const wrap = document.createElement("div");
    wrap.className = "code-wrap";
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
      wrap.appendChild(row);
    }
    if (lines.length > shown) {
      const more = document.createElement("div");
      more.className = "code-line";
      more.innerHTML = `<span class="ln">…</span><span class="lc">（内容较长，仅预览前 ${shown} 行，请下载或复制完整文件）</span>`;
      wrap.appendChild(more);
    }
    $("preview-stage").appendChild(wrap);
    $("copy-typ").classList.remove("hidden");
    $("preview-tip").textContent = "Typst 源码以只读方式展示；可点击右侧「复制 Typst」把完整源码复制到剪贴板。";
    setInfo(entry, [["行数", `${lines.length} 行`]]);
    syncToolbar();
    return;
  }

}

/* ---------------- events ---------------- */
const dropzone = $("dropzone");
const input = $("file-input");
dropzone.addEventListener("click", (event) => {
  if (event.target === input) return;
  input.click();
});
dropzone.addEventListener("keydown", (event) => {
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    input.click();
  }
});
input.addEventListener("change", () => {
  addFiles(input.files);
  input.value = "";
});
["dragenter", "dragover"].forEach((evt) =>
  dropzone.addEventListener(evt, (event) => {
    event.preventDefault();
    dropzone.classList.add("dragging");
  })
);
["dragleave", "drop"].forEach((evt) =>
  dropzone.addEventListener(evt, (event) => {
    event.preventDefault();
    dropzone.classList.remove("dragging");
  })
);
dropzone.addEventListener("drop", (event) => {
  if (event.dataTransfer?.files?.length) addFiles(event.dataTransfer.files);
});

document.querySelectorAll("[data-mode]").forEach((btn) => {
  btn.addEventListener("click", () => {
    if (state.mode === btn.dataset.mode) return;
    setMode(btn.dataset.mode);
  });
});

$("convert-btn").addEventListener("click", convert);
$("clear-btn").addEventListener("click", () => {
  if (state.converting) return;
  state.files = [];
  state.fileStatus = "idle";
  state.currentEntryId = null;
  clearStatus();
  renderFiles();
  refreshButtons();
});

$("clear-history").addEventListener("click", clearHistory);
$("prev-page").addEventListener("click", () => {
  if (state.preview?.kind === "pdf") setPage(state.preview.page - 1);
});
$("next-page").addEventListener("click", () => {
  if (state.preview?.kind === "pdf") setPage(state.preview.page + 1);
});
$("page-input").addEventListener("change", () => {
  const p = state.preview;
  if (!p || p.kind !== "pdf") return;
  const value = parseInt($("page-input").value, 10);
  setPage(Number.isFinite(value) ? value : p.page);
});
$("page-input").addEventListener("keydown", (event) => {
  if (event.key === "Enter") $("page-input").blur();
});
$("zoom-out").addEventListener("click", () => {
  const p = state.preview;
  if (!p) return;
  p.zoom = Math.max(0.5, Math.round((p.zoom - 0.1) * 10) / 10);
  applyZoom();
  syncToolbar();
});
$("zoom-in").addEventListener("click", () => {
  const p = state.preview;
  if (!p) return;
  p.zoom = Math.min(1.5, Math.round((p.zoom + 0.1) * 10) / 10);
  applyZoom();
  syncToolbar();
});
$("zoom-fit").addEventListener("click", () => {
  const p = state.preview;
  if (!p) return;
  p.zoom = 1;
  applyZoom();
  syncToolbar();
});
$("copy-typ").addEventListener("click", async () => {
  const p = state.preview;
  if (!p || !p.text) return;
  let copied = false;
  try {
    await navigator.clipboard.writeText(p.text);
    copied = true;
  } catch (err) {
    const area = document.createElement("textarea");
    area.value = p.text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    copied = document.execCommand("copy");
    area.remove();
  }
  const label = $("copy-typ").querySelector("span");
  const original = label.textContent;
  label.textContent = copied ? "已复制" : "复制失败";
  setTimeout(() => {
    label.textContent = original;
  }, 1500);
});
$("back-to-upload").addEventListener("click", () => {
  $("upload-card").scrollIntoView({ behavior: "smooth", block: "start" });
});
$("result-back").addEventListener("click", () => {
  window.scrollTo({ top: 0, behavior: "smooth" });
});

document.addEventListener("click", async (event) => {
  if (!document.body.classList.contains("is-desktop")) return;
  const link = event.target instanceof Element ? event.target.closest("a[download]") : null;
  if (!link || link.classList.contains("disabled-link")) return;
  const entry = state.entries.find((item) => item.id === state.activeEntryId);
  if (!entry) return;
  event.preventDefault();
  await saveEntryOnDesktop(entry);
});

/* ---------------- init ---------------- */
if (new URLSearchParams(location.search).has("desktop")) {
  document.body.classList.add("is-desktop");
}
setMode("office2pdf");
renderHistory();
loadHistory();
