//! 转换入口：源文档 → 中间模型 → Typst 标记 → PDF。

use std::path::Path;

use crate::error::Result;
use crate::ir::{AssetData, FlowDoc};
use crate::render::{compile_to_pdf, flow_to_markup, flows_to_markup, slide_to_markup, Asset};

/// 排版一份流式文档（Word / Excel）。
pub fn flow_to_pdf(doc: &FlowDoc, assets: &[AssetData]) -> Result<Vec<u8>> {
    let markup = flow_to_markup(doc, assets);
    compile_to_pdf(&markup, to_render_assets(assets))
}

/// 排版多份流式文档（Excel 的多个工作表）。
pub fn flows_to_pdf(docs: &[FlowDoc], assets: &[AssetData]) -> Result<Vec<u8>> {
    let markup = flows_to_markup(docs, assets);
    compile_to_pdf(&markup, to_render_assets(assets))
}

fn to_render_assets(assets: &[AssetData]) -> Vec<Asset> {
    assets
        .iter()
        .map(|asset| Asset {
            path: asset.path.clone(),
            data: asset.data.clone(),
        })
        .collect()
}

/// Word → PDF。
pub fn docx_to_pdf(path: &Path) -> Result<Vec<u8>> {
    let docx = crate::docx::parse(path)?;
    flow_to_pdf(&docx.doc, &docx.assets)
}

/// Word 字节 → PDF（Web 服务与管线使用，不落临时文件）。
pub fn docx_bytes_to_pdf(data: Vec<u8>) -> Result<Vec<u8>> {
    let docx = crate::docx::parse_bytes(data)?;
    flow_to_pdf(&docx.doc, &docx.assets)
}

/// Word → Typst 标记（排查排版问题时用）。
pub fn docx_to_markup(path: &Path) -> Result<String> {
    let docx = crate::docx::parse(path)?;
    Ok(flow_to_markup(&docx.doc, &docx.assets))
}

/// Word 字节 → Typst 标记。
pub fn docx_bytes_to_markup(data: Vec<u8>) -> Result<String> {
    let docx = crate::docx::parse_bytes(data)?;
    Ok(flow_to_markup(&docx.doc, &docx.assets))
}

/// Excel → PDF，每个工作表从新的一页开始。
pub fn xlsx_to_pdf(path: &Path) -> Result<Vec<u8>> {
    let xlsx = crate::xlsx::parse(path)?;
    flows_to_pdf(&xlsx.sheets, &xlsx.assets)
}

/// Excel 字节 → PDF。
pub fn xlsx_bytes_to_pdf(data: Vec<u8>) -> Result<Vec<u8>> {
    let xlsx = crate::xlsx::parse_bytes(data)?;
    flows_to_pdf(&xlsx.sheets, &xlsx.assets)
}

/// Excel → Typst 标记。
pub fn xlsx_to_markup(path: &Path) -> Result<String> {
    let xlsx = crate::xlsx::parse(path)?;
    Ok(flows_to_markup(&xlsx.sheets, &xlsx.assets))
}

/// Excel 字节 → Typst 标记。
pub fn xlsx_bytes_to_markup(data: Vec<u8>) -> Result<String> {
    let xlsx = crate::xlsx::parse_bytes(data)?;
    Ok(flows_to_markup(&xlsx.sheets, &xlsx.assets))
}

/// PowerPoint → PDF，每张幻灯片一页。
pub fn pptx_to_pdf(path: &Path) -> Result<Vec<u8>> {
    let pptx = crate::pptx::parse(path)?;
    let markup = slide_to_markup(&pptx.doc, &pptx.assets);
    compile_to_pdf(&markup, to_render_assets(&pptx.assets))
}

/// PowerPoint 字节 → PDF。
pub fn pptx_bytes_to_pdf(data: Vec<u8>) -> Result<Vec<u8>> {
    let pptx = crate::pptx::parse_bytes(data)?;
    let markup = slide_to_markup(&pptx.doc, &pptx.assets);
    compile_to_pdf(&markup, to_render_assets(&pptx.assets))
}

/// PowerPoint → Typst 标记。
pub fn pptx_to_markup(path: &Path) -> Result<String> {
    let pptx = crate::pptx::parse(path)?;
    Ok(slide_to_markup(&pptx.doc, &pptx.assets))
}

/// PowerPoint 字节 → Typst 标记。
pub fn pptx_bytes_to_markup(data: Vec<u8>) -> Result<String> {
    let pptx = crate::pptx::parse_bytes(data)?;
    Ok(slide_to_markup(&pptx.doc, &pptx.assets))
}

/// PDF → Word：普通 PDF 提取文本并重建段落与字符格式；扫描件自动做 OCR、检测表格并重建可编辑的 Word 表格。
pub fn pdf_to_docx(path: &Path) -> Result<Vec<u8>> {
    let data = std::fs::read(path)?;
    pdf_bytes_to_docx(&data)
}

pub fn pdf_bytes_to_docx(data: &[u8]) -> Result<Vec<u8>> {
    let pages = crate::pdf::text::extract(data)?;
    let has_text = pages
        .iter()
        .any(|page| page.runs.iter().any(|run| !run.text.trim().is_empty()));
    if has_text {
        return crate::docx::write::flow_to_docx(&crate::pdf::text::pages_to_flow(&pages));
    }

    scanned_pdf_to_docx(data)
}

/// PDF → Word 的“原样还原”：逐页高清渲染后，把整页图铺满原始纸张大小。
///
/// 图文位置、图片、表格线、颜色与 PDF 渲染结果一致，但不生成可编辑文字。
pub fn pdf_bytes_to_visual_docx(data: &[u8]) -> Result<Vec<u8>> {
    let options = crate::pdf::images::PdfImageOptions {
        dpi: 200.0,
        format: crate::pdf::images::PdfImageFormat::Png,
        quality: 92,
        pages: None,
    };
    let images = crate::pdf::images::pdf_to_images(data, &options)?;
    crate::docx::write::visual_pdf_to_docx(&images)
}

/// 没有可提取文字的扫描件：优先本地 OCR 并重建文字/表格；OCR 不可用时至少嵌入页面图片，不再输出空白文档。
fn scanned_pdf_to_docx(data: &[u8]) -> Result<Vec<u8>> {
    #[cfg(docconv_ocr_swift)]
    if crate::pdf::ocr::available() {
        match crate::pdf::ocr::recognize_pdf(data) {
            Ok(ocr_pages) if !ocr_pages.is_empty() => {
                let flow = crate::pdf::ocr_layout::pages_to_flow(&ocr_pages);
                if flow
                    .blocks
                    .iter()
                    .any(|block| !matches!(block, crate::ir::Block::PageBreak))
                {
                    return crate::docx::write::flow_to_docx(&flow);
                }
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("[docconv] OCR 不可用，改为仅嵌入页面图片：{err}");
            }
        }
    }

    let images = crate::pdf::raster::extract_page_images(data)?;
    if images.is_empty() {
        return Err(crate::error::Error::Pdf(
            "PDF 中没有可提取的文字或页面图片".into(),
        ));
    }
    crate::docx::write::scanned_pdf_to_docx(&images, None)
}
