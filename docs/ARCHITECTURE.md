# 架构说明

docconv 是一个**离线 / 本地优先**的文档格式转换工具：同一套 Rust 核心同时服务于命令行 `docconv-cli`、本地 Web 界面（`docconv-cli serve`）与 Tauri 2 桌面端。整个项目不依赖 Office、LibreOffice、云端 API 或外部 CDN。

## 总览

```
┌────────────────────────────── 客户端层 ──────────────────────────────┐
│  浏览器 / Tauri WebView（同一份 crates/docconv-cli/web/ 静态资源）    │
│  index.html + style.css + app.js + vendor/pdf.mjs（PDF.js 预览）       │
└───────────────┬──────────────────────────────────────────────────────┘
                │ 同源 HTTP（仅 127.0.0.1，X-Docconv-Token）
┌───────────────▼──────────────────────────────────────────────────────┐
│  docconv-cli::server（零依赖本地 HTTP 服务）                          │
│  /api/capabilities · /api/session · POST /api/convert                │
│  Host / Origin / Token 校验 · 并发信号量 · 300 MB 上限 · 静态资源内嵌  │
└───────────────┬──────────────────────────────────────────────────────┘
                │ pipeline::convert_bytes / merge_pdfs
┌───────────────▼──────────────────────────────────────────────────────┐
│  docconv-core                                                         │
│  convert（字节级入口）→ docx / xlsx / pptx 解析 → ir                 │
│  ir → render（Typst 标记 + 编译 PDF）→ pdf（合并/抽页/栅格化/DOCX 重建）│
│  pdf::ocr（macOS Vision，可选）· pdf::images（hayro，纯 Rust）        │
│  workdir（0700 临时目录 + Drop 清理）                                  │
└──────────────────────────────────────────────────────────────────────┘
```

## Workspace 结构

| 路径 | 职责 |
| --- | --- |
| `crates/docconv-core` | 纯 Rust 转换引擎与管线注册表，可独立作为库使用 |
| `crates/docconv-cli` | 命令行入口 + 内嵌静态资源的本地 HTTP 服务 |
| `src-tauri` | Tauri 2 桌面壳，复用 `docconv_cli::server::start_background` 启动同源服务，窗口加载 `http://127.0.0.1:{port}/?desktop=1` |
| `fixtures/` | 端到端回归测试样例（DOCX/XLSX/PPTX） |
| `crates/docconv-cli/web/` | 无构建步骤的前端（原生 HTML/CSS/JS + 内置 PDF.js） |
| `docs/` | 架构、扩展指南等工程文档 |

## 转换管线（`docconv-core/src/pipeline.rs`）

核心思想是「按目标格式声明能力」：调用方只需要传 `target`，由 `ROUTES` 注册表决定来源校验、选项、输出文件名与 MIME。

| 目标 `target` | 来源 | 选项 | 输出文件名 |
| --- | --- | --- | --- |
| `pdf` | docx / xlsx / pptx / typ | — | `<stem>.pdf` |
| `typ` | docx / xlsx / pptx | — | `<stem>.typ` |
| `docx` | pdf | `layout=visual\|editable` | `<stem>.docx` |
| `png` | pdf / docx / xlsx / pptx / typ | `pages` `dpi` `quality` | 多页：`<stem>-images.zip`；单页：`<stem>-page-<页码>.png`（`image/png`） |
| `jpg` | pdf / docx / xlsx / pptx / typ | `pages` `dpi` `quality` | 多页：`<stem>-images.zip`；单页：`<stem>-page-<页码>.jpg`（`image/jpeg`） |
| `extract` | pdf | `pages`（必填） | `<stem>-pages.pdf` |
| `merge` | ≥2 个 pdf | — | `merged.pdf` |

- 多步链路在管线内部复用：例如 Office / Typst → PNG 会先由 Typst 排版成 PDF，再交给 `pdf::images` 用 hayro 光栅化：单页直接返回图片字节与对应 MIME，多页打包为 ZIP。
- `available_routes(exts, count)` 求所有文件共同可用的目标，供 UI 自动禁用不可用路线。
- `capabilities_json()` 输出格式、路线、选项、OCR 状态与能力版本，供 `/api/capabilities` 与未来 CLI 复用。
- 字节级入口在 `convert.rs`：`*_bytes_to_pdf` / `*_bytes_to_markup` / `pdf_bytes_to_docx` / `pdf_bytes_to_visual_docx`，避免服务端反复落盘。

### 模块划分（core）

- `ir`：中间文档模型（段落、表格、幻灯片、页眉页脚、编号）。
- `ooxml`：OOXML ZIP/XML 读取、主题色与单位换算。
- `docx` / `xlsx` / `pptx`：各自解析器与 DOCX 写出器。
- `render`：IR → Typst 标记 → 编译 PDF（嵌入字体回退）。
- `pdf`：文字抽取、版面重建、合并、页面抽取、`images`（栅格化）、`ocr`（可选系统 OCR + 表格线检测）。
- `convert`：高层文件 / 字节入口。
- `workdir`：缓存根目录（`DOCCONV_CACHE_DIR` 可覆盖）下创建 `0700` 临时目录，`Drop` 时自动清理。

## 本地 HTTP 服务（`crates/docconv-cli/src/server.rs`）

服务只监听 `127.0.0.1`，使用标准库实现的最小 HTTP/1.1（`Connection: close`），零额外 Web 框架依赖。

### 接口

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/` `/index.html` | 内嵌前端页面 |
| `GET` | `/style.css` `/app.js` `/vendor/pdf.mjs` `/vendor/pdf.worker.mjs` | 内嵌静态资源 |
| `GET` | `/api/capabilities` | 能力清单 JSON：`version` `maxUploadBytes` `maxBodyBytes` `ocr` `formats` `routes` `concurrency` `platform` `arch` |
| `GET` | `/api/session` | 返回本次进程的会话令牌 `{"token":"..."}`（64 位十六进制） |
| `POST` | `/api/convert?target=...` | 上传并转换；响应为附件字节流 |

兼容旧参数：`task=office2pdf|office2typ|pdf2docx|pdf2img|pdf_extract|pdf_merge` 会映射到对应的新 `target`（`pdf2img` 仍按 `format=jpeg|jpg` 映射到 `jpg`）。同时提供 `target` 时以 `target` 为准。

### 请求体帧格式

`POST /api/convert` 的 `Content-Type` 为 `application/octet-stream`，请求体由若干帧连续拼接：

```
[u32 LE 文件名长度][文件名 UTF-8][u64 LE 文件字节数][文件内容] ...
```

- 单文件目标取第一帧；`merge` 按帧顺序合并全部 PDF。
- 请求体总大小上限 300 MB（`MAX_UPLOAD_BYTES`），超过返回 `413`。
- 错误响应为 `text/plain; charset=utf-8`，常见状态码：`400` 请求体不完整、`403` 校验失败、`411` 缺少 `Content-Length`、`413` 过大、`422` 转换失败、`503` 并发队列等待超过 300 秒。

### 安全模型

- **Host 校验**：必须是 `127.0.0.1:<port>` 或 `localhost:<port>`（80 端口允许省略端口），阻止 DNS 重绑定。
- **Origin 校验**：`POST` 若携带 `Origin`，必须是 `http://127.0.0.1:<port>` 或 `http://localhost:<port>`。
- **会话令牌**：`POST` 必须携带 `X-Docconv-Token`，服务端使用常量时间比较；令牌通过同源 `GET /api/session` 下发，且不返回任何 CORS 头，跨站脚本无法读取。页面遇到 `403` 时会自动刷新令牌重试一次。
- **并发控制**：进程内信号量限制同时转换数，默认 `available_parallelism().clamp(2, 4)`，可用 `DOCCONV_MAX_CONCURRENCY=1..=16` 覆盖；排队超过 300 秒返回 `503`。
- **响应头**：`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer`、`X-Frame-Options: DENY`。
- **临时文件**：核心引擎的临时目录位于用户缓存目录下，权限 `0700`，退出作用域自动清理。
- **OCR 子进程**：macOS Vision 辅助程序超时默认 180 秒（`DOCCONV_OCR_TIMEOUT_SECS` 可覆盖），超时会终止子进程并返回中文错误，不挂起请求。

更完整的安全说明见 [SECURITY.md](../SECURITY.md)。

## 前端（`crates/docconv-cli/web/`）

无构建步骤、零外部请求：

- **`index.html`**：页面骨架 + 内联 SVG 图标 sprite（`<symbol>`）；顶部统计、入口英雄区、拖放区、快捷目标网格、工作台、预览模态、历史侧栏/抽屉、结果弹窗、Toast。
- **`style.css`**：设计令牌（浅色/深色 CSS 变量）、玻璃拟态卡片、渐变光晕、动效与响应式断点（1180 / 900 / 720 / 620 / 440px）、`prefers-reduced-motion`。
- **`app.js`**：
  - 首次并行加载 `/api/capabilities` 与 `/api/session`；`fetch` 令牌后写入 `X-Docconv-Token`，`403` 自动换令牌重试一次。
  - 拖放任意位置添加文件（全局覆盖层），自动识别 `DOCX/XLSX/PPTX/PDF/TYP` 并推荐目标；多文件时按可用路线交集显示卡片。
  - 批量转换：浏览器内最多 2 路并行请求；每文件进度/取消/重试；全部成功结果用客户端实现的 CRC32 ZIP 打包（`docconv-batch-<时间戳>.zip`）。
  - 预览工作区：PDF 用 `import("/vendor/pdf.mjs")` + worker 渲染页面与缩略图（最多 30 页缩略图）、缩放、翻页（含方向键）；Typst 源码前 5000 行带行号展示与一键复制；其他格式展示结果卡。
  - 历史：IndexedDB `docconv-history/entries`，最多保留 24 条，按天分组；兼容旧版 `mode` 字段（`office2pdf` 等）的记录。
  - 桌面桥：`?desktop=1` 或存在 `window.__TAURI_INTERNALS__` 时给 `body` 加 `is-desktop`；点击下载链接改为 `invoke("save_result", { fileName, data })` 调起原生保存对话框。
  - 主题：`localStorage["docconv-theme"]`，未保存时跟随系统 `prefers-color-scheme`。

## Tauri 桌面端

`src-tauri/src/main.rs` 在 `setup` 中调用 `docconv_cli::server::start_background(17878)`（端口被占用回退到系统分配端口），然后让原生窗口加载 `http://127.0.0.1:{port}/?desktop=1`。

- 与浏览器版同源，因此 IndexedDB 历史、PDF.js、全部接口行为一致；固定端口保证 WebView 来源稳定、历史跨次启动保留。
- Rust 侧暴露 `save_result(file_name, data)` 命令：base64 解码前端传入的数据，清理非法文件名字符，调起系统保存对话框并写入所选路径。
- `disable_drag_drop_handler()` 关闭 WebView2 默认拖放拦截，让前端的 HTML5 拖放事件生效。
