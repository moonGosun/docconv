# docconv

**English** · [中文](README.md)

An offline, local-first document conversion toolkit written in Rust. Convert **DOCX / XLSX / PPTX** to **PDF** or editable **Typst source**, turn **PDF** into **Word**, **high-resolution PNG/JPG**, **extracted or merged PDFs**, and render **Typst** directly to PDF — layout is powered by Typst, with no Office, LibreOffice, cloud API or external browser dependency.

The same Rust core powers the CLI, the embedded local web UI and the Tauri 2 desktop app. Files never leave your machine.

## Screenshots

![docconv desktop home in the light theme](docs/screenshots/home-light.png)

| Dark theme | PNG conversion workbench |
| --- | --- |
| ![docconv desktop home in the dark theme](docs/screenshots/home-dark.png) | ![PNG conversion workbench](docs/screenshots/workbench-png.png) |

> Screenshots of the v0.2.0 desktop app (default 1440×960 window).

## Features

| Command | Description |
| --- | --- |
| `docconv-cli docx2pdf <in.docx> <out.pdf>` | Word → PDF (headings, lists, tables, images, formulas, headers/footers) |
| `docconv-cli docx2typ <in.docx> <out.typ>` | Word → editable Typst source |
| `docconv-cli xlsx2pdf` / `xlsx2typ` | Spreadsheet → PDF / Typst (multiple sheets, merged cells, theme colors, number formats, hidden-sheet filtering) |
| `docconv-cli pptx2pdf` / `pptx2typ` | Presentation → PDF / Typst (shapes, text boxes, tables, images, placeholders, master/layout inheritance) |
| `docconv-cli pdf2docx <in.pdf> <out.docx> [--layout visual\|editable]` | PDF → Word. `editable` (CLI default) rebuilds editable text and bordered Word tables with heuristic layout analysis, with offline OCR via macOS Vision for scanned PDFs (falls back to embedded page images when unavailable). `visual` embeds each page as a high-resolution image (web UI default). |
| `docconv-cli pdf2img <in.pdf> <out-dir> [--dpi 300] [--format png\|jpg] [--quality 92] [--pages 1-3,5]` | Render PDF pages to images (36–600 DPI, PNG/JPG, page ranges) |
| `docconv-cli pdf-merge <out.pdf> <in1.pdf> <in2.pdf> ...` | Merge multiple PDFs |
| `docconv-cli pdf-extract <in.pdf> <out.pdf> <pages>` | Extract pages (`1-3,5`, `3-`, `-3`) |
| `docconv-cli typ <in.typ> <out.pdf>` | Compile Typst source to PDF directly |
| `docconv-cli serve [--port 7878] [--no-open]` | Start the local drop-first web UI on `127.0.0.1` |

### Web conversion targets

The pipeline is driven by a capability registry (`crates/docconv-core/src/pipeline.rs`). `POST /api/convert` accepts a `target` query parameter:

| `target` | Sources | Options | Output |
| --- | --- | --- | --- |
| `pdf` | docx / xlsx / pptx / typ | — | `<stem>.pdf` |
| `typ` | docx / xlsx / pptx | — | `<stem>.typ` |
| `docx` | pdf | `layout=visual\|editable` | `<stem>.docx` |
| `png` / `jpg` | pdf / docx / xlsx / pptx / typ | `pages`, `dpi`, `quality` | Multiple pages: `<stem>-images.zip`; single page: `<stem>-page-<number>.png` / `.jpg` |
| `extract` | pdf | `pages` (required) | `<stem>-pages.pdf` |
| `merge` | ≥ 2 PDFs | — | `merged.pdf` |

Legacy `task=office2pdf|office2typ|pdf2docx|pdf2img|pdf_extract|pdf_merge` parameters remain supported. `GET /api/capabilities` exposes formats, routes, options, OCR availability, concurrency and limits as JSON.

## Build & Run

Requires a stable Rust toolchain (edition 2021). The first build compiles Typst and takes a while.

On macOS, OCR for scanned PDFs uses the system Swift / Vision framework (requires Xcode Command Line Tools for `swiftc`). Without `swiftc`, the project still builds; scanned PDFs fall back to embedded page images.

```bash
cargo build --release
./target/release/docconv-cli docx2pdf fixtures/sample.docx /tmp/sample.pdf
```

Run without arguments to print all subcommands. Errors are written in Chinese and exit with a non-zero status.

## Local Web UI

```bash
./target/debug/docconv-cli serve
# custom port / don't open a browser
./target/debug/docconv-cli serve --port 8080 --no-open
```

The UI is a drop-first workbench with zero external network requests (icons are an inline SVG sprite, PDF.js is bundled):

- **Drop anywhere** to add files; types (`DOCX/XLSX/PPTX/PDF/TYP`) are detected automatically and the recommended target is selected. A global drag overlay guides the drop.
- **8 quick-start preset cards** for the common goals: PDF, Typst source, Word, PNG, JPG, extract pages, merge PDFs, plus a hint card.
- **Workbench** shows the file list (with ordering for merge), only the route cards valid for every selected file (invalid ones are disabled with reasons), contextual options (Word layout, image DPI / quality / page ranges, required pages for extract) and stage/percentage progress.
- **Batch conversion** with up to 2 concurrent requests in the browser, per-file progress/cancel/retry, and client-side ZIP packaging (`docconv-batch-<timestamp>.zip`) when more than one file is converted. Total selection size is capped at 300 MB.
- **Preview workspace** opens after conversion (and from history):
  - PDF: PDF.js canvas rendering with real thumbnails (up to 30 pages), page navigation (buttons and arrow keys), zoom 50%–200% and fit;
  - Typst: line-numbered read-only source with one-click copy;
  - Other formats (Word/Excel/PowerPoint, single images / image archives): a result card with size, duration, options and download.
- **History** stored in IndexedDB (`docconv-history/entries`, up to 24 entries), grouped by day, re-openable/downloadable/deletable, compatible with records written by older versions.
- **Light/dark theme** follows the system and can be toggled manually; responsive layout with a history drawer on narrow screens; keyboard shortcuts (`⌘/Ctrl+Enter` convert, `Esc` close modal).

### Security model

The server binds `127.0.0.1` only and hardens the local HTTP surface:

- **Host validation** (`127.0.0.1:<port>` / `localhost:<port>`) against DNS rebinding;
- **Origin validation** for `POST` requests, no CORS headers;
- **Per-process session token** (`GET /api/session`, sent as `X-Docconv-Token`, constant-time comparison); the UI refreshes it once on `403`;
- **Concurrency semaphore** (`DOCCONV_MAX_CONCURRENCY=1..=16`, default `available_parallelism().clamp(2, 4)`), queue wait timeout 300 s → `503`;
- **300 MB request cap** → `413`, request header limits, socket timeouts, `nosniff` / `no-referrer` / `X-Frame-Options: DENY`;
- **Temporary work dirs** created under the user cache directory with `0700` permissions (`DOCCONV_CACHE_DIR` overrides) and removed on `Drop`;
- **OCR subprocess** has a timeout (default 180 s, `DOCCONV_OCR_TIMEOUT_SECS`) and drains stdout/stderr on separate threads.

See [SECURITY.md](SECURITY.md) for details.

## Desktop App (Tauri 2)

The desktop app in `src-tauri/` starts the same embedded HTTP server in the background (port `17878`, falling back to an OS-assigned port if occupied) and loads `http://127.0.0.1:{port}/?desktop=1` in a native window. The UI, PDF.js preview, conversion logic and IndexedDB history are identical to the browser version, with no separate frontend build step.

In desktop mode, clicking a download triggers the Tauri `save_result` command, which opens the native save dialog (defaulting to the Downloads directory with the filename prefilled) and writes the file from Rust.

Prerequisites: stable Rust, Node.js 20+ (only for `@tauri-apps/cli`), Xcode Command Line Tools on macOS.

```bash
npm install
npm run desktop:dev      # compile and open the desktop window
npm run desktop:build    # package installers for the current platform
```

Artifacts are written to `target/release/bundle/`:

- macOS: `macos/docconv.app`, `dmg/docconv_*.dmg`
- Windows: `msi/docconv_*.msi`, `nsis/docconv_*_x64-setup.exe`

## Use as a Library

```rust
use std::path::Path;

let pdf = docconv_core::convert::docx_to_pdf(Path::new("input.docx"))?;
std::fs::write("output.pdf", pdf)?;

let markup = docconv_core::convert::pptx_to_markup(Path::new("deck.pptx"))?;
let merged = docconv_core::pdf::merge(&[pdf1.as_slice(), pdf2.as_slice()])?;
let pages = docconv_core::pdf::extract_pages(&pdf, "1-3,-1")?;

// Target-based pipeline used by the web server
let opts = docconv_core::pipeline::ConvertOptions::default();
let output = docconv_core::pipeline::convert_bytes("input.docx", &bytes, "pdf", &opts)?;
```

Core modules:

- `convert`: file/byte-level entry points for PDF / Typst / DOCX conversion.
- `pipeline`: target-based route registry, options, capabilities JSON and conversion dispatch.
- `ir`: intermediate document model (paragraphs, tables, slides, headers/footers, numbering).
- `docx` / `xlsx` / `pptx`: parsers and DOCX writer.
- `pdf`: text extraction and layout reconstruction, merge, page extraction, rasterization (`pdf::images`, pure Rust via hayro), optional macOS Vision OCR.
- `render`: IR → Typst markup → PDF compilation with embedded font fallback.
- `ooxml`: OOXML package/XML reading, theme colors and unit conversion.
- `workdir`: `0700` temporary directories under the cache directory with automatic cleanup.

More documentation:

- [Architecture](docs/ARCHITECTURE.md)
- [Adding a converter](docs/ADDING-A-CONVERTER.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)
- [Changelog](CHANGELOG.md)
- [Third-party notices](THIRD-PARTY-NOTICES.md)

## Testing

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --check crates/docconv-cli/web/app.js
```

CI runs clippy, all workspace tests and the JS syntax check on Linux and macOS.

`crates/docconv-core/tests/fixtures.rs` contains end-to-end regressions using the samples in `fixtures/`:

- `sample.docx` / `rich.docx`: basic layout, tables, lists, images, formulas;
- `sample.xlsx`: date/currency/percentage formats, fills, merged cells, hidden sheets;
- `sample.pptx`: background colors, paragraph-level default fonts, tables, multiple slides.

Unit tests cover number formats, page range parsing, Form XObject text extraction, DOCX write/read round-trips, image rasterization (DPI/format validation, 300 DPI dimensions, PNG/JPEG signatures, multi-page ZIP) and pipeline routing; server tests cover capabilities, Host/Origin/token rejections, a live conversion and oversized uploads.

## Known Limitations

- Excel formulas are not evaluated; only cached values are shown.
- PDF → DOCX `editable` mode is heuristic layout reconstruction from text coordinates and font sizes; it does not preserve original images, vector graphics or complex columns. Use `visual` (web UI default) to embed each page as a high-resolution image for exact visual fidelity (text not editable).
- Typst output targets general layout; complex SmartArt, charts and animations are ignored or degraded to text/tables.
- XLSX page setup and print areas are mapped only partially; cross-page table pagination is handled by Typst.

## License

[MIT](LICENSE). Third-party dependencies, bundled PDF.js and embedded fonts retain their own licenses; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
