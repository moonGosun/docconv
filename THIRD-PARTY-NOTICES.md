# 第三方组件与许可证声明

docconv 本体采用 [MIT License](LICENSE)。以下列出主要第三方组件；完整依赖树与精确版本以 `Cargo.lock`、`package-lock.json` 为准，各组件保留其原始许可证与版权声明。

## 运行时与内嵌资源

| 组件 | 用途 | 许可证 |
| --- | --- | --- |
| [PDF.js](https://mozilla.github.io/pdf.js/)（`crates/docconv-cli/web/vendor/pdf.mjs`、`pdf.worker.mjs`） | 浏览器内 PDF 预览与缩略图渲染 | Apache-2.0（见同目录 `LICENSE`） |
| [Typst](https://typst.app/)（`typst`、`typst-pdf`、`typst-layout`、`typst-kit`） | 文档排版与 PDF 编译 | Apache-2.0 |
| Typst 内嵌字体（通过 `typst-kit` 的 `embedded-fonts` 引入） | 排版字体回退 | 主要为 SIL Open Font License 1.1（如 Libertinus、New Computer Modern、DejaVu 等，具体以 Typst 发布物为准） |
| [Tauri](https://tauri.app/) 2 及插件 `tauri-plugin-dialog` | 桌面壳与原生保存对话框（仅桌面端） | MIT / Apache-2.0 |

## 主要 Rust 依赖

| 组件 | 用途 | 许可证 |
| --- | --- | --- |
| `zip` | OOXML / ZIP 包读写 | MIT |
| `quick-xml` | OOXML XML 解析 | MIT |
| `docx-rs` | 生成 DOCX | MIT |
| `lopdf` | PDF 合并、抽页与结构处理 | MIT |
| `hayro` | 纯 Rust PDF 解析与页面光栅化 | Apache-2.0 / MIT（以 crate 声明为准） |
| `image` | PNG / JPEG 编解码 | MIT / Apache-2.0 |
| `serde` / `serde_json` | 能力清单与接口 JSON | MIT / Apache-2.0 |
| `thiserror` | 错误类型派生 | MIT / Apache-2.0 |
| `base64`（桌面端） | 保存对话框数据传输编码 | MIT / Apache-2.0 |

## 开发与构建依赖

| 组件 | 用途 | 许可证 |
| --- | --- | --- |
| `@tauri-apps/cli` | 桌面端开发与打包命令 | MIT / Apache-2.0 |
| `tempfile`（如仍在依赖树中） | 测试 / 临时文件工具 | MIT / Apache-2.0 |

## 说明

- 本文件用于合规提示，不构成法律意见；发布二进制或安装包时请同时附带各组件许可证要求的声明文本。
- 如果新增了第三方依赖、字体或前端资源，请在 PR 中同步更新本文件及 `README.md` 的许可证说明。
