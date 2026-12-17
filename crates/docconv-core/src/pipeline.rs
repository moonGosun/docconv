//! 转换管线：格式能力注册表、能力清单与按「目标格式」的统一转换入口。
//!
//! 参考 Filee 的转换图思路：调用方只需要表达「把文件转成什么」，由这里决定
//! 走哪条转换链（例如 Office → PNG 会先排版成 PDF 再光栅化），并统一输出
//! 文件名与 MIME 类型。Web 服务与 CLI 共用同一套规则。

use std::path::Path;

use serde_json::{json, Value};

use crate::convert;
use crate::error::{Error, Result};
use crate::pdf::images::{PdfImageFormat, PdfImageOptions, images_to_zip, pdf_to_images};

/// 单次请求允许的最大文件总大小（字节）。
pub const MAX_UPLOAD_BYTES: u64 = 300 * 1024 * 1024;

const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

/// PDF → Word 的输出方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// 每页整页高清图写入 Word，版式与 PDF 一致，文字不可编辑。
    Visual,
    /// 按版面分析重排文字与表格，生成可编辑内容。
    Editable,
}

impl Layout {
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "visual" => Ok(Self::Visual),
            "editable" | "" => Ok(Self::Editable),
            other => Err(Error::Other(format!(
                "版式参数无效：{other}（支持 visual / editable）"
            ))),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Visual => "visual",
            Self::Editable => "editable",
        }
    }
}

/// 每次转换的选项，按目标格式取用其中相关的字段。
#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub layout: Layout,
    pub pages: Option<String>,
    pub dpi: f32,
    pub quality: u8,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            layout: Layout::Editable,
            pages: None,
            dpi: 300.0,
            quality: 92,
        }
    }
}

/// 一次转换的输出。
#[derive(Debug, Clone)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub content_type: &'static str,
}

/// 一条转换能力声明：`from` 里的任意来源格式都可以转到 `id`。
#[derive(Debug, Clone, Copy)]
pub struct RouteSpec {
    pub id: &'static str,
    pub from: &'static [&'static str],
    pub label: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub steps: &'static [&'static str],
    pub options: &'static [&'static str],
    pub min_files: usize,
}

/// 全部转换能力（顺序即 UI 展示优先级）。
pub const ROUTES: &[RouteSpec] = &[
    RouteSpec {
        id: "pdf",
        from: &["docx", "xlsx", "pptx", "typ"],
        label: "PDF",
        title: "转为 PDF",
        desc: "Typst 排版输出高质量 PDF，标题、表格、图片与公式原样保留。",
        steps: &["解析文档", "Typst 排版", "输出 PDF"],
        options: &[],
        min_files: 1,
    },
    RouteSpec {
        id: "typ",
        from: &["docx", "xlsx", "pptx"],
        label: "Typst",
        title: "转为 Typst 源码",
        desc: "生成可编辑、可版本管理的 .typ 源文件，方便二次排版。",
        steps: &["解析文档", "生成 Typst 标记"],
        options: &[],
        min_files: 1,
    },
    RouteSpec {
        id: "docx",
        from: &["pdf"],
        label: "Word",
        title: "转为 Word",
        desc: "原样还原版式，或重排为可编辑文字与表格。",
        steps: &["分析 PDF 版面", "重建 Word 文档"],
        options: &["layout"],
        min_files: 1,
    },
    RouteSpec {
        id: "png",
        from: &["pdf", "docx", "xlsx", "pptx", "typ"],
        label: "PNG",
        title: "导出 PNG 图片",
        desc: "每页渲染为高清无损 PNG，单页直接输出图片，多页自动打包为 ZIP。",
        steps: &["解析内容", "渲染页面", "单页输出图片 / 多页打包 ZIP"],
        options: &["pages", "dpi", "quality"],
        min_files: 1,
    },
    RouteSpec {
        id: "jpg",
        from: &["pdf", "docx", "xlsx", "pptx", "typ"],
        label: "JPG",
        title: "导出 JPG 图片",
        desc: "每页渲染为高清 JPG，体积更小，单页直接输出图片，多页自动打包为 ZIP。",
        steps: &["解析内容", "渲染页面", "单页输出图片 / 多页打包 ZIP"],
        options: &["pages", "dpi", "quality"],
        min_files: 1,
    },
    RouteSpec {
        id: "extract",
        from: &["pdf"],
        label: "抽页",
        title: "抽取 PDF 页面",
        desc: "按页码范围导出为新 PDF，支持 1-3,5、3-、-2 等写法。",
        steps: &["解析页码范围", "抽取页面"],
        options: &["pages"],
        min_files: 1,
    },
    RouteSpec {
        id: "merge",
        from: &["pdf"],
        label: "合并",
        title: "合并 PDF",
        desc: "按文件列表顺序，把多个 PDF 合并成一个文件。",
        steps: &["读取多个 PDF", "按顺序合并"],
        options: &[],
        min_files: 2,
    },
];

/// 按 id 查找一条转换能力。
pub fn route(id: &str) -> Option<&'static RouteSpec> {
    ROUTES.iter().find(|spec| spec.id == id)
}

/// 取文件扩展名（小写，不含点）。
pub fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// 取不含扩展名的文件名主体，空则回退为 `output`。
pub fn file_stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("output")
        .to_owned()
}

/// 判断某个来源扩展名能否转到指定目标。
pub fn supports(from_ext: &str, target: &str) -> bool {
    route(target).is_some_and(|spec| spec.from.contains(&from_ext))
}

/// 给出一组文件当前可用的转换目标（所有文件都支持的目标才可用）。
pub fn available_routes(exts: &[String], file_count: usize) -> Vec<&'static RouteSpec> {
    if exts.is_empty() {
        return Vec::new();
    }
    ROUTES
        .iter()
        .filter(|spec| {
            file_count >= spec.min_files
                && exts
                    .iter()
                    .all(|ext| spec.from.contains(&ext.as_str()))
        })
        .collect()
}

/// 统一转换入口：按目标格式把单份文件字节转换为输出。
///
/// `merge` 需要多份文件，由 [`merge_pdfs`] 处理。
pub fn convert_bytes(
    source_name: &str,
    data: &[u8],
    target: &str,
    options: &ConvertOptions,
) -> Result<Output> {
    let spec = route(target)
        .ok_or_else(|| Error::Unsupported(format!("未知的转换目标：{target}")))?;
    if spec.min_files > 1 {
        return Err(Error::Other("PDF 合并至少需要 2 个文件。".into()));
    }
    let ext = ext_of(source_name);
    if !spec.from.contains(&ext.as_str()) {
        return Err(unsupported(&ext, spec));
    }
    let stem = file_stem(source_name);

    match target {
        "pdf" => {
            let bytes = to_pdf(&ext, data)?;
            Ok(Output {
                bytes,
                filename: format!("{stem}.pdf"),
                content_type: "application/pdf",
            })
        }
        "typ" => {
            let markup = match ext.as_str() {
                "docx" => convert::docx_bytes_to_markup(data.to_vec())?,
                "xlsx" => convert::xlsx_bytes_to_markup(data.to_vec())?,
                "pptx" => convert::pptx_bytes_to_markup(data.to_vec())?,
                _ => unreachable!("路由表已校验来源格式"),
            };
            Ok(Output {
                bytes: markup.into_bytes(),
                filename: format!("{stem}.typ"),
                content_type: "text/plain; charset=utf-8",
            })
        }
        "docx" => {
            let bytes = match options.layout {
                Layout::Visual => convert::pdf_bytes_to_visual_docx(data)?,
                Layout::Editable => convert::pdf_bytes_to_docx(data)?,
            };
            Ok(Output {
                bytes,
                filename: format!("{stem}.docx"),
                content_type: DOCX_MIME,
            })
        }
        "png" | "jpg" => {
            let pdf = to_pdf(&ext, data)?;
            let format = if target == "jpg" {
                PdfImageFormat::Jpeg
            } else {
                PdfImageFormat::Png
            };
            let image_options = PdfImageOptions {
                dpi: options.dpi,
                format,
                quality: options.quality,
                pages: options
                    .pages
                    .clone()
                    .filter(|spec| !spec.trim().is_empty()),
            };
            let images = pdf_to_images(&pdf, &image_options)?;
            if images.len() == 1 {
                let image = &images[0];
                let extension = format.extension();
                Ok(Output {
                    bytes: image.bytes.clone(),
                    filename: format!(
                        "{stem}-page-{:0>3}.{extension}",
                        image.page_number
                    ),
                    content_type: match format {
                        PdfImageFormat::Png => "image/png",
                        PdfImageFormat::Jpeg => "image/jpeg",
                    },
                })
            } else {
                Ok(Output {
                    bytes: images_to_zip(&images, &stem)?,
                    filename: format!("{stem}-images.zip"),
                    content_type: "application/zip",
                })
            }
        }
        "extract" => {
            let pages = options
                .pages
                .as_deref()
                .map(str::trim)
                .filter(|spec| !spec.is_empty())
                .ok_or_else(|| Error::Other("请提供要抽取的页码，例如 1-3,5。".into()))?;
            let bytes = crate::pdf::extract_pages(data, pages)?;
            Ok(Output {
                bytes,
                filename: format!("{stem}-pages.pdf"),
                content_type: "application/pdf",
            })
        }
        "merge" => Err(Error::Other("PDF 合并至少需要 2 个文件。".into())),
        _ => Err(Error::Unsupported(format!("未知的转换目标：{target}"))),
    }
}

/// 按顺序合并多个 PDF。
pub fn merge_pdfs(files: &[(String, Vec<u8>)]) -> Result<Output> {
    if files.len() < 2 {
        return Err(Error::Other("PDF 合并至少需要 2 个文件。".into()));
    }
    for (name, _) in files {
        if ext_of(name) != "pdf" {
            return Err(Error::Unsupported(format!(
                "PDF 合并仅支持 .pdf 文件：{name}"
            )));
        }
    }
    let refs: Vec<&[u8]> = files.iter().map(|(_, data)| data.as_slice()).collect();
    let bytes = crate::pdf::merge(&refs)?;
    Ok(Output {
        bytes,
        filename: "merged.pdf".to_owned(),
        content_type: "application/pdf",
    })
}

/// 把任意受支持的来源转成 PDF 字节（供多步链路复用）。
fn to_pdf(ext: &str, data: &[u8]) -> Result<Vec<u8>> {
    match ext {
        "docx" => convert::docx_bytes_to_pdf(data.to_vec()),
        "xlsx" => convert::xlsx_bytes_to_pdf(data.to_vec()),
        "pptx" => convert::pptx_bytes_to_pdf(data.to_vec()),
        "pdf" => Ok(data.to_vec()),
        "typ" => {
            let markup = std::str::from_utf8(data)
                .map_err(|_| Error::Unsupported("Typst 源文件不是有效的 UTF-8 文本".into()))?;
            crate::render::compile_to_pdf(markup, Vec::new())
        }
        other => Err(Error::Unsupported(format!("不支持的文件类型：.{other}"))),
    }
}

fn unsupported(ext: &str, spec: &RouteSpec) -> Error {
    if ext.is_empty() {
        Error::Unsupported("无法识别文件类型：文件名缺少扩展名".into())
    } else {
        Error::Unsupported(format!(
            "不支持的文件类型 .{ext}（{} 仅支持 .{}）",
            spec.title,
            spec.from.join(" / .")
        ))
    }
}

/// 生成 Web/CLI 共用的能力清单 JSON（格式、目标、选项、OCR 状态）。
pub fn capabilities_json() -> Value {
    let routes: Vec<Value> = ROUTES
        .iter()
        .map(|spec| {
            json!({
                "id": spec.id,
                "from": spec.from,
                "label": spec.label,
                "title": spec.title,
                "desc": spec.desc,
                "steps": spec.steps,
                "options": spec.options,
                "minFiles": spec.min_files,
            })
        })
        .collect();
    let ocr_available = crate::pdf::ocr::available();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "maxUploadBytes": MAX_UPLOAD_BYTES,
        "ocr": {
            "available": ocr_available,
            "engine": if cfg!(docconv_ocr_swift) { "macOS Vision" } else { "未内置" },
        },
        "formats": {
            "docx": { "label": "Word 文档", "kind": "docx" },
            "xlsx": { "label": "Excel 工作簿", "kind": "xlsx" },
            "pptx": { "label": "PowerPoint 演示文稿", "kind": "pptx" },
            "pdf": { "label": "PDF 文档", "kind": "pdf" },
            "typ": { "label": "Typst 源码", "kind": "typ" },
            "png": { "label": "PNG 图片", "kind": "png" },
            "jpg": { "label": "JPG 图片", "kind": "jpg" },
        },
        "routes": routes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> Vec<u8> {
        let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name);
        std::fs::read(path).expect("读取 fixture 失败")
    }

    #[test]
    fn routes_match_expected_source_matrix() {
        assert!(supports("docx", "pdf"));
        assert!(supports("docx", "typ"));
        assert!(supports("docx", "png"));
        assert!(supports("typ", "pdf"));
        assert!(supports("pdf", "docx"));
        assert!(supports("pdf", "extract"));
        assert!(supports("pdf", "merge"));
        assert!(!supports("pdf", "typ"));
        assert!(!supports("typ", "docx"));
        assert!(!supports("png", "pdf"));
        assert!(!supports("docx", "extract"));
    }

    #[test]
    fn available_routes_intersect_and_respect_min_files() {
        let docx = vec!["docx".to_owned()];
        let ids: Vec<_> = available_routes(&docx, 1).iter().map(|r| r.id).collect();
        assert_eq!(ids, ["pdf", "typ", "png", "jpg"]);

        let pdfs = vec!["pdf".to_owned(), "pdf".to_owned()];
        let ids: Vec<_> = available_routes(&pdfs, 2).iter().map(|r| r.id).collect();
        assert_eq!(ids, ["docx", "png", "jpg", "extract", "merge"]);

        let single_pdf = vec!["pdf".to_owned()];
        let ids: Vec<_> = available_routes(&single_pdf, 1).iter().map(|r| r.id).collect();
        assert!(!ids.contains(&"merge"));

        let mixed = vec!["docx".to_owned(), "xlsx".to_owned()];
        let ids: Vec<_> = available_routes(&mixed, 2).iter().map(|r| r.id).collect();
        assert_eq!(ids, ["pdf", "typ", "png", "jpg"]);

        assert!(available_routes(&["png".to_owned()], 1).is_empty());
        assert!(available_routes(&[], 0).is_empty());
    }

    #[test]
    fn docx_converts_to_pdf_typ_and_png_through_pdf() {
        let data = fixture("sample.docx");
        let pdf = convert_bytes("sample.docx", &data, "pdf", &ConvertOptions::default())
            .expect("docx → pdf");
        assert!(pdf.bytes.starts_with(b"%PDF-"));
        assert_eq!(pdf.filename, "sample.pdf");

        let typ = convert_bytes("sample.docx", &data, "typ", &ConvertOptions::default())
            .expect("docx → typ");
        assert_eq!(typ.filename, "sample.typ");
        assert!(!typ.bytes.is_empty());

        let options = ConvertOptions {
            dpi: 72.0,
            ..ConvertOptions::default()
        };
        let png = convert_bytes("sample.docx", &data, "png", &options).expect("docx → png");
        assert_eq!(png.filename, "sample-page-001.png");
        assert_eq!(png.content_type, "image/png");
        assert!(
            png.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "单页应直接输出 PNG"
        );
    }

    #[test]
    fn image_route_returns_single_image_or_multi_page_zip() {
        let docx = fixture("sample.docx");
        let options = ConvertOptions {
            dpi: 72.0,
            ..ConvertOptions::default()
        };
        let jpg = convert_bytes("sample.docx", &docx, "jpg", &options).expect("docx → jpg");
        assert_eq!(jpg.filename, "sample-page-001.jpg");
        assert_eq!(jpg.content_type, "image/jpeg");
        assert!(jpg.bytes.starts_with(&[0xFF, 0xD8]), "单页应直接输出 JPEG");

        let pptx = fixture("sample.pptx");
        let multi = convert_bytes("sample.pptx", &pptx, "png", &options).expect("pptx → png");
        assert_eq!(multi.filename, "sample-images.zip");
        assert_eq!(multi.content_type, "application/zip");
        assert!(multi.bytes.starts_with(b"PK"), "多页应输出 ZIP 压缩包");

        let page2 = convert_bytes(
            "sample.pptx",
            &pptx,
            "png",
            &ConvertOptions {
                pages: Some("2".into()),
                ..options
            },
        )
        .expect("pptx 第 2 页 → png");
        assert_eq!(page2.filename, "sample-page-002.png");
        assert_eq!(page2.content_type, "image/png");
        assert!(page2.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn pdf_converts_to_docx_both_layouts_and_extracts() {
        let docx = fixture("sample.docx");
        let pdf = convert_bytes("sample.docx", &docx, "pdf", &ConvertOptions::default())
            .unwrap()
            .bytes;

        for layout in [Layout::Visual, Layout::Editable] {
            let out = convert_bytes(
                "sample.pdf",
                &pdf,
                "docx",
                &ConvertOptions {
                    layout,
                    ..ConvertOptions::default()
                },
            )
            .expect("pdf → docx");
            assert_eq!(out.filename, "sample.docx");
            assert!(out.bytes.starts_with(b"PK"));
        }

        let extract = convert_bytes(
            "sample.pdf",
            &pdf,
            "extract",
            &ConvertOptions {
                pages: Some("1".into()),
                ..ConvertOptions::default()
            },
        )
        .expect("extract pages");
        assert_eq!(extract.filename, "sample-pages.pdf");
        assert!(extract.bytes.starts_with(b"%PDF-"));

        let missing = convert_bytes("sample.pdf", &pdf, "extract", &ConvertOptions::default());
        assert!(missing.is_err());
    }

    #[test]
    fn merge_and_unsupported_cases_report_errors() {
        let docx = fixture("sample.docx");
        let pdf = convert_bytes("sample.docx", &docx, "pdf", &ConvertOptions::default())
            .unwrap()
            .bytes;
        let merged = merge_pdfs(&[
            ("a.pdf".into(), pdf.clone()),
            ("b.pdf".into(), pdf.clone()),
        ])
        .expect("merge");
        assert_eq!(merged.filename, "merged.pdf");
        assert!(merged.bytes.starts_with(b"%PDF-"));

        assert!(merge_pdfs(&[("a.pdf".into(), pdf.clone())]).is_err());
        assert!(merge_pdfs(&[("a.pdf".into(), pdf.clone()), ("b.docx".into(), docx)]).is_err());

        let err = convert_bytes("photo.png", b"x", "pdf", &ConvertOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("不支持的文件类型 .png"), "{err}");
        assert!(convert_bytes("noext", b"x", "pdf", &ConvertOptions::default()).is_err());
        assert!(convert_bytes("a.pdf", &pdf, "unknown", &ConvertOptions::default()).is_err());
    }

    #[test]
    fn capabilities_json_lists_formats_routes_and_ocr() {
        let caps = capabilities_json();
        assert_eq!(caps["maxUploadBytes"], MAX_UPLOAD_BYTES);
        assert!(caps["formats"]["docx"]["label"].is_string());
        assert!(caps["ocr"]["available"].is_boolean());
        let routes = caps["routes"].as_array().unwrap();
        let ids: Vec<_> = routes.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["pdf", "typ", "docx", "png", "jpg", "extract", "merge"]);
        let docx_route = routes.iter().find(|r| r["id"] == "docx").unwrap();
        assert_eq!(docx_route["options"], json!(["layout"]));
    }

    #[test]
    fn layout_and_quality_parsing() {
        assert_eq!(Layout::parse("visual").unwrap(), Layout::Visual);
        assert_eq!(Layout::parse("").unwrap(), Layout::Editable);
        assert!(Layout::parse("bogus").is_err());

        let data = fixture("sample.docx");
        let pdf = convert_bytes("sample.docx", &data, "pdf", &ConvertOptions::default())
            .unwrap()
            .bytes;
        let bad_dpi = convert_bytes(
            "sample.pdf",
            &pdf,
            "png",
            &ConvertOptions {
                dpi: 9999.0,
                ..ConvertOptions::default()
            },
        );
        assert!(bad_dpi.is_err());
        let bad_quality = convert_bytes(
            "sample.pdf",
            &pdf,
            "jpg",
            &ConvertOptions {
                quality: 0,
                ..ConvertOptions::default()
            },
        );
        assert!(bad_quality.is_err());
    }
}
