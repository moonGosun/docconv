# 新增一种转换能力

docconv 的 Web 界面、HTTP 接口和能力清单都由 `crates/docconv-core/src/pipeline.rs` 的 `ROUTES` 注册表驱动。新增转换目标时尽量按下面顺序改，保证 CLI / Web / 桌面端一致。

## 1. 在 core 实现转换入口

优先提供**字节级入口**，放在 `crates/docconv-core/src/convert.rs`（或对应模块），例如：

```rust
pub fn xlsx_bytes_to_csv(data: Vec<u8>) -> Result<Vec<u8>> {
    // 解析 + 转换，返回结果字节
}
```

约定：

- 错误使用 `docconv_core::Error`，面向用户的信息写中文；
- 不依赖 Office / LibreOffice / 网络；
- 大文件处理尽量流式或限制在内存上限内；临时文件放 `WorkDir::new("prefix")` 并依赖 `Drop` 自动清理；
- 可能需要外部子进程（如 OCR）时参考 `pdf/ocr.rs`：使用 `WorkDir`、带超时的 `try_wait` 轮询、超时终止子进程、stdout/stderr 独立线程读取避免管道阻塞。

随后在 `pipeline.rs` 的 `ROUTES` 加一条 `RouteSpec`：

```rust
RouteSpec {
    id: "csv",
    from: &["xlsx"],
    label: "CSV",
    title: "转为 CSV",
    desc: "导出第一张工作表为 UTF-8 CSV。",
    steps: &["解析工作簿", "导出 CSV"],
    options: &[], // 例如 &["pages", "dpi", "quality"]
    min_files: 1,
},
```

并在 `convert_bytes` 的 `match target` 中添加分支，返回：

```rust
Ok(Output {
    bytes,
    filename: format!("{stem}.csv"),
    content_type: "text/csv; charset=utf-8",
})
```

如果新能力是「多文件合成一个结果」（类似 `merge`），仿照 `merge_pdfs` 单独提供入口，并在 `convert_request` / 前端路由中处理。

## 2. 选项

已有选项字段在 `ConvertOptions`：

| 字段 | 说明 |
| --- | --- |
| `layout` | PDF → Word 的 `visual` / `editable` |
| `pages` | 页码表达式，支持 `1-3,5`、`3-`、`-2` |
| `dpi` | 图片清晰度，默认 300，允许范围由 `pdf::images` 校验 |
| `quality` | JPG 质量，默认 92 |

新选项需要同时修改：

1. `ConvertOptions` 与 `pipeline.rs` 中 `capabilities_json()` 暴露的 `options` 数组；
2. `crates/docconv-cli/src/server.rs` 的 `convert_request` 查询参数解析与校验；
3. 前端 `crates/docconv-cli/web/app.js` 的 `DEFAULT_ROUTES` / `buildParams` / `syncOptions` 及 `index.html` 中的选项控件。前端会读取 `/api/capabilities` 的 `routes[].options` 判断能力，但当前选项面板显式按 `png/jpg/extract/docx` 渲染，新选项需要在 `syncOptions` 里加对应显隐逻辑。

## 3. 服务端与 CLI

- 服务端通常无需改动：`convert_bytes` 会自动按 `target` 分发，`/api/capabilities` 自动包含新路线。
- 如需独立命令行子命令，在 `crates/docconv-cli/src/main.rs` 的 `match` 与用法文本中注册，并复用 `docconv_core::convert` / `pipeline`。
- 如希望支持旧参数兼容，在 `convert_request` 的 `task` 映射表中添加映射，保持已有 `task` 行为不变。

## 4. 前端

- `app.js` 顶部 `ROUTE_ORDER`、`DEFAULT_ROUTES`（标题、图标、色调、文案、步骤、`minFiles`）和 `MODE_LABELS` 中补充条目；
- `outputName(route, files)` 补充输出文件名规则；
- `progressPhases(route)` 补充进度阶段文案；
- 在 `crates/docconv-cli/web/index.html` 的 SVG sprite 中加入所需图标 `<symbol>`；
- 若输出可在浏览器内预览（PDF / TYP 之外），扩展 `openPreview` / `openResultModal` 与 `kindOf`；
- 确认 `ALLOWED_EXTS` 是否要加入新的来源扩展名，以及 `index.html` 中静态提示文案（支持格式、`dz-meta`）是否同步。

> 前端文件由 `server.rs` 用 `include_str!` 编译进二进制，改完前端后必须重新 `cargo build -p docconv-cli`（或重启 `cargo tauri dev`）才会生效。

## 5. 测试与文档

1. **核心单元测试**：在 `pipeline.rs` 的 `tests` 中补充路线矩阵、可用性、输出文件名与选项校验；涉及解析/渲染的算法放在对应模块的 `#[cfg(test)]`。
2. **端到端 fixture**：把小型样例放入 `fixtures/`，在 `crates/docconv-core/tests/fixtures.rs` 加回归断言（输出文件头、页数、关键结构等）。
3. **服务端测试**：`crates/docconv-cli/src/server.rs` 的测试覆盖了能力清单、Host/Origin/token 拒绝、合法转换与过大请求；新路线至少补一条 `POST /api/convert?target=...` 成功用例。
4. **质量检查**：

   ```bash
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   node --check crates/docconv-cli/web/app.js
   ```

5. **文档**：更新 `README.md` / `README.en.md` 能力表、`docs/ARCHITECTURE.md` 路线表与 `CHANGELOG.md` 的 Unreleased 部分；如引入新的第三方依赖或资源，同步 `THIRD-PARTY-NOTICES.md`。

## 设计约束

- 保持**离线 / 本地优先**：前端不引入外部 CDN、远程字体、远程图标或统计脚本；转换不走网络。
- 优先复用现有 Typst / PDF / OOXML 基础能力，不为了「格式数量」捆绑笨重的可选引擎（如 LibreOffice）。
- 保持二进制体积与启动速度；新增依赖需说明必要性与许可证。
- 错误信息始终用中文，前端直接展示服务端返回的文本。
