# 更新日志

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 风格，版本号遵循语义化版本。

## [Unreleased]

## [0.2.0] - 2026-12-17

### Added

- **按目标格式的统一转换管线**：新增 `docconv_core::pipeline`，以 `target=pdf|typ|docx|png|jpg|extract|merge` 描述能力、来源、选项、输出文件名与 MIME；提供字节级转换入口，Office / Typst 导出图片可自动走「排版 PDF → 光栅化 → ZIP」链路。
- **能力清单与本地会话接口**：`GET /api/capabilities` 返回路线、选项、格式、OCR 状态、并发数、平台与包大小上限；`GET /api/session` 下发每次进程启动随机的会话令牌。
- **全新拖放优先 Web 界面**：任意位置拖入文件并自动识别类型与推荐目标、全局拖放覆盖层、按文件交集自动禁用不可用路线、上下文选项面板（Word 原样/可编辑、图片 DPI/质量/页码、抽页任意页码）、批量转换与客户端 ZIP 打包、每文件进度/取消/重试、结果预览模态（PDF.js 缩略图/翻页/缩放，Typst 源码复制）、按天分组的历史抽屉、浅色/深色主题、Toast 提示、键盘快捷键与响应式布局；零外部网络请求。
- **服务端加固**：Host 与 Origin 校验、常量时间会话令牌比较、无 CORS 头、进程内转换并发信号量（排队超时 503）、300 MB 请求上限（413）、套接字超时与安全响应头；兼容旧 `task=` 参数（`office2pdf`、`office2typ`、`pdf2docx`、`pdf2img`、`pdf_extract`、`pdf_merge`）。
- **工作目录与 OCR 子进程治理**：核心新增 `workdir` 模块（平台缓存目录下 `0700` 临时目录 + `Drop` 清理，可用 `DOCCONV_CACHE_DIR` 覆盖）；OCR 辅助程序管道改用独立线程读取、增加超时与超时终止（`DOCCONV_OCR_TIMEOUT_SECS`）。
- **工程化文档与 CI**：新增 `.github/workflows/ci.yml`（Linux/macOS clippy + 全量测试 + 前端语法检查）、`docs/ARCHITECTURE.md`、`docs/ADDING-A-CONVERTER.md`、`CONTRIBUTING.md`、`SECURITY.md`、`THIRD-PARTY-NOTICES.md`、英文 `README.en.md`。
- 统一 workspace 各 crate 版本号为 `0.2.0`，与桌面端版本保持一致。

### Changed

- Web 界面重写为「拖入即转换」工作台：显示 OCR 与并发状态，预览/下载/桌面保存交互保留并与新管线对接。
- 清理 `docconv-core` 中未使用的 `tempfile` 依赖与若干 clippy 告警，CI 以 `-D warnings` 运行。
- 桌面端短窗口适配：首页与工作台采用紧凑布局，默认 1440×960 窗口中全部目标格式与转换选项一屏可见，多文件时源文件列表在面板内滚动。
- 桌面端页脚隐藏对普通用户无用的 `docconv-cli serve` 提示；由 CLI 启动的 Web 界面仍保留该提示。
- 文档更新：中文 README 更新界面、接口、安全与测试说明；中英文 README 增加 v0.2.0 桌面端界面截图。

### Fixed

- 修复 `Error::Invalid` 错误文案中「文档」重复显示的问题。
- PNG / JPG 导出在最终只渲染出 1 页时直接返回图片本体（`<stem>-page-<页码>.png|jpg`，MIME 为 `image/png` / `image/jpeg`），不再错误输出为 ZIP；多页仍打包为 `<stem>-images.zip`。
- 前端识别单张 PNG / JPG 结果与服务端返回的真实文件名，批量重名输出改为带源扩展名的可辨识名称；页码快捷选项按单个 PDF 的实际页数约束。
- 修复客户端批量 ZIP 中央目录 `external attributes` 为 0 导致 macOS `unzip` 解压出 000 权限无法打开文件的问题，现按 Unix 普通文件 `0644` 写入。
- 修复 macOS WKWebView 中浅色/深色主题切换后，页面底部残留上一主题色块的问题：主题背景改由根元素绘制，不再依赖会随内容高度变化的 `body` 背景。

## [0.1.4] - 2026-12-14

### Added

- 首个公开版本：DOCX / XLSX / PPTX → PDF / Typst 源文件，PDF → DOCX（原样还原 / 可编辑重排，macOS Vision 扫描件 OCR）、PDF → 高清 PNG/JPG、PDF 合并与页面抽取。
- 本地 Web 界面与 Tauri 2 桌面端（原生保存对话框）；PDF.js 内嵌预览与 IndexedDB 历史。
- 命令行 `docconv-cli` 子命令与核心库 API；fixture 端到端回归测试与 Tauri 打包工作流。
