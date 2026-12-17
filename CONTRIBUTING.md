# 参与贡献

感谢愿意改进 docconv！项目坚持**离线、本地优先、纯 Rust + Typst 栈**，欢迎提交问题反馈、转换质量改进、测试样例与界面优化。

## 开发环境

- Rust 稳定工具链（edition 2021）
- Node.js 20+（仅构建 Tauri 桌面端或做脚本语法检查时需要）
- macOS 如需扫描件可编辑 OCR：安装 Xcode Command Line Tools（提供 `swiftc`）
- 不要求安装 Office、LibreOffice 或任何浏览器插件

首次编译 Typst 相关依赖耗时较长，之后增量构建较快。

## 常用命令

```bash
# 运行本地 Web 界面（改前端后需重新编译 CLI，因为资源用 include_str! 内嵌）
cargo build -p docconv-cli
./target/debug/docconv-cli serve --no-open --port 7878

# 测试与检查
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --check crates/docconv-cli/web/app.js

# 桌面端（需要先 npm install）
npm run desktop:dev
npm run desktop:build
```

调试单个转换：

```bash
cargo run -p docconv-cli -- docx2pdf fixtures/sample.docx /tmp/sample.pdf
cargo run -p docconv-cli -- pdf2docx /tmp/sample.pdf /tmp/sample.docx --layout visual
cargo run -p docconv-core --example dbg_runs -- /tmp/sample.pdf
```

## 改动约定

- **面向用户的错误信息用中文**；CLI 失败使用非零退出码。
- **不引入外部网络请求**：前端不得出现 CDN、远程字体/图标/脚本；依赖尽量选择宽松许可证（MIT / Apache-2.0 / OFL 等）。
- **保持向后兼容**：`/api/convert?task=...` 旧参数、历史 IndexedDB 记录结构、Tauri `save_result` 命令与 `?desktop=1` 行为不要随意破坏。
- **前端无构建步骤**：`crates/docconv-cli/web/` 下的 `app.js` 为普通脚本（非 ES module，PDF.js 通过动态 `import()` 加载），保持零构建依赖；图标使用 `index.html` 中的内联 SVG sprite。
- **代码风格**：沿用周边模块结构与命名；提交前运行 `clippy -D warnings` 与全部测试。
- **临时文件**：核心引擎统一使用 `docconv_core::workdir::WorkDir`，不要自行在项目目录或 `/tmp` 随意落盘；`WorkDir` 会在 `Drop` 时清理。
- **安全**：不要把本地 HTTP 服务改成监听 `0.0.0.0`、放开 CORS 或移除 Host/Origin/令牌校验；详见 [SECURITY.md](SECURITY.md)。

## 添加新转换能力

请阅读 [docs/ADDING-A-CONVERTER.md](docs/ADDING-A-CONVERTER.md)，按注册表 → 服务端/CLI → 前端 → 测试 → 文档的顺序完成。

## 提交与 PR

1. 从最新主分支开分支开发；
2. 一个 PR 聚焦一件事，附上修改原因与验证方式（命令或截图/GIF）；
3. 涉及界面改动时，请附浅色与深色主题下的截图；涉及转换逻辑时，请附样例输入/输出说明或新增回归 fixture；
4. 确认 CI（clippy + 全 workspace 测试 + 前端语法检查）通过。

## 问题反馈

提交 issue 时请尽量包含：

- 操作系统与版本、docconv 版本（Web 界面右下角或 `git describe`）；
- 转换目标/参数（如 `target=docx&layout=editable`）；
- 最小可复现文件（可脱敏）；
- 报错原文与复现步骤。

安全问题请勿公开提交 issue，按 [SECURITY.md](SECURITY.md) 私下联系维护者。
