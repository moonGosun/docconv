# 格式转换工具（docconv）

[中文](README.md) · [English](README.en.md)

基于 Rust 的离线 / 本地优先文档格式转换工具：把 **DOCX / XLSX / PPTX** 转成 **PDF** 或可继续编辑的 **Typst 源文件**，并提供 **PDF → DOCX**、**PDF → 高清图片** 与 **PDF 合并 / 抽取**。排版由 Typst 完成，不依赖 Office、LibreOffice、云端 API 或浏览器。同一套核心同时驱动命令行、本地 Web 界面与 Tauri 2 桌面端，文件不离开本机。

## 界面预览

![docconv 桌面端浅色首页](docs/screenshots/home-light.png)

| 深色主题 | PNG 转换工作台 |
| --- | --- |
| ![docconv 深色首页](docs/screenshots/home-dark.png) | ![PNG 转换工作台](docs/screenshots/workbench-png.png) |

> 截图来自 v0.2.0 桌面端（1440×960 默认窗口）。

## 能力一览

| 命令 | 说明 |
| --- | --- |
| `docconv-cli docx2pdf <输入.docx> <输出.pdf>` | Word 文档 → PDF（保留标题、列表、表格、图片、公式、页眉页脚等常见结构） |
| `docconv-cli docx2typ <输入.docx> <输出.typ>` | Word 文档 → Typst 源文件，便于二次排版 |
| `docconv-cli xlsx2pdf` / `xlsx2typ` | 电子表格 → PDF / Typst（多工作表、合并单元格、主题色、数字格式、隐藏表过滤） |
| `docconv-cli pptx2pdf` / `pptx2typ` | 演示文稿 → PDF / Typst（形状、文本框、表格、图片、占位符与母版/版式继承） |
| `docconv-cli pdf2docx <输入.pdf> <输出.docx> [--layout visual\|editable]` | PDF → Word。默认 `editable`：按版面分析重排文字，纯扫描件自动 OCR（macOS Vision，中文/英文、离线）并检测表格线，重建可编辑的文字、统一字号与带边框的 Word 表格；OCR 不可用时退化为嵌入原扫描页图片。`--layout visual`：每页整页高清图写入 Word，原样还原版式（文字不可编辑） |
| `docconv-cli pdf2img <输入.pdf> <输出目录> [--dpi 300] [--format png\|jpg] [--quality 92] [--pages 1-3,5]` | 把 PDF 每页渲染成高清图片（默认 300 DPI，支持 36–600 DPI、PNG/JPG；可指定页码），输出到目录，文件名形如 `<输入名>-page-001.png` |
| `docconv-cli pdf-merge <输出.pdf> <输入1.pdf> ...` | 合并多个 PDF |
| `docconv-cli pdf-extract <输入.pdf> <输出.pdf> <页码>` | 抽取页面，支持 `1-3,5`、`3-`（到末页）、`-3`（从首页到第 3 页） |
| `docconv-cli typ <输入.typ> <输出.pdf>` | 直接编译 Typst 源文件 |
| `docconv-cli serve [--port 7878] [--no-open]` | 启动本地 Web 界面（默认 `http://127.0.0.1:7878`），拖入文件即可转换 |

### Web 转换目标

Web 服务由 `crates/docconv-core/src/pipeline.rs` 的能力注册表驱动，`POST /api/convert` 接受 `target` 参数：

| `target` | 来源格式 | 选项 | 输出文件名 |
| --- | --- | --- | --- |
| `pdf` | docx / xlsx / pptx / typ | — | `<stem>.pdf` |
| `typ` | docx / xlsx / pptx | — | `<stem>.typ` |
| `docx` | pdf | `layout=visual\|editable` | `<stem>.docx` |
| `png` / `jpg` | pdf / docx / xlsx / pptx / typ | `pages` `dpi` `quality` | 多页：`<stem>-images.zip`；单页：`<stem>-page-<页码>.png` / `.jpg` |
| `extract` | pdf | `pages`（必填） | `<stem>-pages.pdf` |
| `merge` | ≥ 2 个 PDF | — | `merged.pdf` |

旧参数 `task=office2pdf|office2typ|pdf2docx|pdf2img|pdf_extract|pdf_merge` 仍然兼容，同时提供 `target` 时以 `target` 为准。`GET /api/capabilities` 返回格式、路线、选项、OCR 状态、并发数与大小上限的 JSON，`GET /api/session` 下发本次进程的会话令牌。

## 构建与运行

需要 Rust 稳定工具链（edition 2021）。首次构建会编译 Typst 相关依赖，耗时稍长。

macOS 上扫描件 OCR 由系统自带的 Swift / Vision 框架完成（需要 Xcode Command Line Tools 提供 `swiftc`）；没有 `swiftc` 时仍可正常构建，扫描件只嵌入页面图片，不会生成空白 Word。扫描件重排会在图片中检测表格横竖线，将 OCR 文字框映射到单元格，重建 Word 表格并按文字宽度估算字号。

网页界面的 PDF 转 Word 默认使用“原样还原”（`layout=visual`）：按 200 DPI 将每页整页渲染并铺满 Word 页面，图片、产品图、尺寸图、接线图、表格线和颜色与 PDF 一致，但文字不可编辑。选择“可编辑文字（重排）”则使用 `layout=editable` 的文字重排流程。CLI 的 `pdf2docx` 默认保持 `editable`，需要原版视觉时传 `--layout visual`。

```bash
cargo build --release
./target/release/docconv-cli docx2pdf fixtures/sample.docx /tmp/sample.pdf
```

不带参数运行会打印全部子命令用法。错误信息为中文并以非零状态码退出。

## 本地 Web 界面

```bash
./target/debug/docconv-cli serve
# 或指定端口 / 不自动打开浏览器
./target/debug/docconv-cli serve --port 8080 --no-open
```

界面为「拖入即转换」的本地工作台，无外部网络请求（图标为内联 SVG sprite，PDF.js 内嵌于二进制）：

- **拖放优先**：任意位置拖入文件即可，自动识别 `DOCX / XLSX / PPTX / PDF / TYP` 并推荐目标；拖拽过程中显示全局覆盖层。
- **快捷入口**：首页 8 张目标卡片（转为 PDF、Typst 源码、Word、PNG、JPG、抽取页面、合并 PDF 与提示卡），也可直接按目标开始。
- **工作台**：文件列表（合并时显示顺序并支持调整）、只对所有已选文件可用的路线卡片（不可用路线禁用并说明原因）、按目标联动的选项面板（Word 原样还原 / 可编辑文字、图片 DPI / 质量 / 页码范围、抽页必填页码）与阶段进度。
- **批量转换**：浏览器内最多 2 路并发；每个文件独立进度、取消与失败重试；多个结果在客户端打包为 `docconv-batch-<时间戳>.zip`；单次选中的文件总大小上限 300 MB。
- **预览工作区**（转换完成或点击历史记录时打开）：
  - PDF：内置 PDF.js 渲染页面与真实缩略图（最多 30 页），支持翻页（按钮与方向键）、50%–200% 缩放与适应窗口；
  - Typst：带行号的只读源码，支持一键复制；
  - Word / Excel / PowerPoint、单张图片 / 图片 ZIP 等不可预览格式：展示结果卡片，包含大小、用时、选项与下载按钮。
- **转换历史**：保存在浏览器 IndexedDB（`docconv-history/entries`，最多 24 条），按天分组，可重新预览、下载、删除，兼容旧版本记录。
- **外观与快捷键**：浅色 / 深色主题跟随系统并可手动切换，窄屏下历史变为抽屉；`⌘/Ctrl+Enter` 开始转换，`Esc` 关闭弹窗。

服务只监听 `127.0.0.1`，转换全部在本地完成，并带有本地 HTTP 安全加固：

- Host 校验（`127.0.0.1:<port>` / `localhost:<port>`）防止 DNS 重绑定；
- `POST` 的 Origin 校验与无 CORS 响应头；
- 每次进程启动随机的会话令牌（`GET /api/session`，`X-Docconv-Token` 请求头，常量时间比较），页面遇到 `403` 自动刷新令牌重试一次；
- 进程内转换并发信号量（`DOCCONV_MAX_CONCURRENCY=1..=16`，默认 `available_parallelism().clamp(2, 4)`，排队超过 300 秒返回 `503`）；
- 请求体上限 300 MB（`413`）、请求头限制、套接字超时与 `nosniff` / `no-referrer` / `X-Frame-Options: DENY` 安全头；
- OCR 等临时文件位于缓存目录下 `0700` 权限目录并自动清理（`DOCCONV_CACHE_DIR` 可覆盖）；OCR 子进程带超时（默认 180 秒，`DOCCONV_OCR_TIMEOUT_SECS` 可覆盖）。

完整说明见 [SECURITY.md](SECURITY.md)。PDF.js 位于 `crates/docconv-cli/web/vendor/`，遵循 Apache-2.0 许可证（见同目录 `LICENSE`）。

## 桌面端（Tauri）

项目包含 Tauri 2 桌面端：`src-tauri/` 在启动时于后台绑定本地端口（默认 `17878`，被占用时退回系统分配的空闲端口），复用 `docconv-cli` 的内嵌 HTTP 服务，再用原生窗口加载该地址。Web 界面、PDF.js 预览、转换逻辑与浏览器版完全一致，不需要独立的前端构建步骤，也不会与已运行的 `docconv-cli serve`（默认 `7878`）抢占端口。固定端口同时保证 WebView 的转换历史（IndexedDB）跨次启动保留。

桌面端点击「下载文件」时不再依赖 WebView 对 blob 链接的下载支持，而是通过 Tauri 命令调起系统原生保存对话框（默认定位到「下载」目录并预填文件名），由 Rust 直接写入磁盘；保存成功或失败会在右下角提示。浏览器版仍使用标准浏览器下载。

前置条件：Rust 稳定工具链、Node.js 20+（仅用于调用 `@tauri-apps/cli`）。macOS 还需要 Xcode Command Line Tools，扫描件 OCR 使用系统自带的 Swift / Vision。

```bash
npm install
npm run desktop:dev      # 开发：编译并打开桌面窗口
npm run desktop:build    # 打包当前平台的安装包
```

打包产物位于 `target/release/bundle/`：

- macOS：`macos/docconv.app`、`dmg/docconv_*.dmg`
- Windows：`msi/docconv_*.msi`、`nsis/docconv_*_x64-setup.exe`

## 作为库使用

```rust
use std::path::Path;

let pdf = docconv_core::convert::docx_to_pdf(Path::new("input.docx"))?;
std::fs::write("output.pdf", pdf)?;

let markup = docconv_core::convert::pptx_to_markup(Path::new("deck.pptx"))?;
let merged = docconv_core::pdf::merge(&[pdf1.as_slice(), pdf2.as_slice()])?;
let pages = docconv_core::pdf::extract_pages(&pdf, "1-3,-1")?;

// 与服务端相同的按目标转换管线
let opts = docconv_core::pipeline::ConvertOptions::default();
let output = docconv_core::pipeline::convert_bytes("input.docx", &bytes, "pdf", &opts)?;
```

核心模块：

- `convert`：各格式到 PDF / Typst / DOCX 的高层入口（含字节级入口）。
- `pipeline`：按目标组织的路线注册表、选项、能力清单 JSON 与转换分发。
- `ir`：中间文档模型（段落、表格、幻灯片、页眉页脚、编号定义）。
- `docx` / `xlsx` / `pptx`：解析与 DOCX 写出器。
- `pdf`：PDF 文字抽取与版面重建、合并、页面抽取、高清图片渲染（`pdf::images`，基于 hayro，纯 Rust）与可选 OCR。
- `render`：IR 到 Typst 标记及排版编译（含嵌入字体回退）。
- `ooxml`：OOXML 包读取、XML 树、主题色与单位换算。
- `workdir`：缓存目录下 `0700` 临时目录与 `Drop` 自动清理。

更多文档：[架构说明](docs/ARCHITECTURE.md) · [新增转换能力](docs/ADDING-A-CONVERTER.md) · [参与贡献](CONTRIBUTING.md) · [安全说明](SECURITY.md) · [更新日志](CHANGELOG.md) · [第三方声明](THIRD-PARTY-NOTICES.md)。

## 测试

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --check crates/docconv-cli/web/app.js
```

CI（`.github/workflows/ci.yml`）在 Linux 与 macOS 上运行 clippy（`-D warnings`）、全部 workspace 测试与前端语法检查。

`crates/docconv-core/tests/fixtures.rs` 使用 `fixtures/` 下的样例做端到端回归：

- `sample.docx` / `rich.docx`：基础排版、表格、列表、图片、公式等；
- `sample.xlsx`：日期/货币/百分比格式、填充色、合并单元格、隐藏工作表；
- `sample.pptx`：背景色、段落级默认字体、表格、多页。

单元测试覆盖数字格式、PDF 页面范围解析、Form XObject 文字抽取、DOCX 写出/解析往返，以及 PDF 转图片（DPI/格式参数校验、300 DPI 尺寸、PNG/JPEG 文件头、多页 ZIP 打包）、管线路线矩阵与选项校验；服务端测试覆盖能力清单、Host / Origin / 令牌拒绝、真实转换与超大请求。

## 已知限制

- 不执行 Excel 公式；仅显示文件中已缓存的计算结果，没有缓存值的公式单元格会留空。
- PDF → DOCX 的 `editable` 模式是基于文字坐标和字号的启发式重排，不保留原 PDF 的版面图片、矢量图形或精确分栏。需要原版视觉时使用 `visual`（网页界面默认）：每页作为整页高清图嵌入 Word，版式、图片、表格线和颜色与 PDF 渲染结果一致，但文字不可编辑，也不会生成 Word 原生的文字、表格或图片对象。
- Typst 输出面向通用排版；复杂 SmartArt、图表对象、动画等 Office 专有特性会被忽略或退化为文本/表格。
- XLSX 页面设置、打印区域仅做基础映射；跨页分页由 Typst 表格自动处理。

## 调试示例

`crates/docconv-core/examples/` 下的 `dbg_runs.rs` 与 `dbg_overlap.rs` 用于打印 PDF 文字片段坐标/字号、排查行距重叠：

```bash
cargo run -p docconv-core --example dbg_runs -- input.pdf
```

## 开源协议

本项目采用 [MIT](LICENSE) 许可证。第三方依赖、内嵌的 PDF.js 与字体等组件保留各自原有的许可证，详见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。
