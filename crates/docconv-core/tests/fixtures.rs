//! 使用 fixtures 目录里的真实 Office 样例做端到端回归。

use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

#[test]
fn xlsx_fixture_formats_theme_styles_and_hides_sheets() {
    let markup = docconv_core::convert::xlsx_to_markup(&fixture("sample.xlsx"))
        .expect("xlsx 应可转换为 Typst");
    assert!(markup.contains("2026-01-05"), "日期格式未生效：{markup}");
    assert!(markup.contains("¥1,234.50"), "货币格式未生效");
    assert!(markup.contains("18.5%"), "百分比格式未生效");
    assert!(markup.contains("rgb(\"#1f4e78\")"), "主题/填充色丢失");
    assert!(
        markup.contains("可见的第二个工作表"),
        "第二个可见工作表丢失"
    );
    assert!(!markup.contains("隐藏页"), "隐藏工作表不应输出");
    assert!(!markup.contains("不应出现"), "隐藏工作表内容不应输出");
}

#[test]
fn pptx_fixture_reads_backgrounds_paragraph_defaults_and_tables() {
    let markup = docconv_core::convert::pptx_to_markup(&fixture("sample.pptx"))
        .expect("pptx 应可转换为 Typst");
    assert!(markup.contains("rgb(\"#102a43\")"), "页面背景色丢失");
    assert!(markup.contains("rgb(\"#f5f7fa\")"), "第二页背景色丢失");
    assert!(
        markup.contains("fill: rgb(\"#ffffff\"), size: 36pt"),
        "段落级默认字体颜色/字号未继承"
    );
    assert!(markup.contains("LED 筒灯：1,200 套"));
    assert!(markup.contains("¥56,000"));
    assert_eq!(markup.matches("#pagebreak(weak: false)").count(), 1);
}

#[test]
fn docx_fixture_converts_to_non_empty_pdf() {
    let pdf =
        docconv_core::convert::docx_to_pdf(&fixture("sample.docx")).expect("docx 应可转换为 PDF");
    assert!(pdf.starts_with(b"%PDF-"), "输出不是 PDF");
    assert!(pdf.len() > 1024);
    assert_eq!(docconv_core::pdf::page_count(&pdf).unwrap(), 1);
}

#[test]
fn pdf_fixture_renders_high_resolution_images() {
    use docconv_core::pdf::images::{
        PdfImageFormat, PdfImageOptions, pdf_to_images, pdf_to_images_zip,
    };

    let pdf = docconv_core::convert::docx_to_pdf(&fixture("sample.docx")).unwrap();
    let options = PdfImageOptions {
        dpi: 300.0,
        format: PdfImageFormat::Png,
        quality: 92,
        pages: None,
    };
    let images = pdf_to_images(&pdf, &options).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].page_number, 1);
    assert!(images[0].width_px >= 2400, "300 DPI 宽度不足");
    assert!(images[0].height_px >= 3400, "300 DPI 高度不足");
    assert!(images[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let jpeg_options = PdfImageOptions {
        format: PdfImageFormat::Jpeg,
        ..options.clone()
    };
    let jpeg = pdf_to_images(&pdf, &jpeg_options).unwrap();
    assert!(jpeg[0].bytes.starts_with(&[0xFF, 0xD8]));

    let zip = pdf_to_images_zip(&pdf, &options, "sample").unwrap();
    assert!(zip.starts_with(b"PK"));
}

#[test]
fn visual_pdf_to_docx_embeds_pages_at_original_page_size() {
    let pdf = docconv_core::convert::docx_to_pdf(&fixture("sample.docx")).unwrap();
    let pages = docconv_core::pdf::text::extract(&pdf).unwrap();
    let docx = docconv_core::convert::pdf_bytes_to_visual_docx(&pdf).unwrap();
    assert!(docx.starts_with(b"PK"));

    let parsed = docconv_core::docx::parse_bytes(docx).expect("视觉还原 DOCX 应可解析");
    assert_eq!(parsed.doc.blocks.len(), 1, "每页应只有一个整页图片段落");
    assert_eq!(parsed.assets.len(), 1, "应嵌入一张整页图片");
    assert!(
        (parsed.doc.page.width_pt - pages[0].width).abs() < 0.1,
        "页面宽度应与原 PDF 一致"
    );
    assert!(
        (parsed.doc.page.height_pt - pages[0].height).abs() < 0.1,
        "页面高度应与原 PDF 一致"
    );

    let back_to_pdf =
        docconv_core::convert::flow_to_pdf(&parsed.doc, &parsed.assets).unwrap();
    assert_eq!(docconv_core::pdf::page_count(&back_to_pdf).unwrap(), 1);
}
