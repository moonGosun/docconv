//! 扫描件 PDF 的本地 OCR：macOS 上用 Vision 框架识别中英文，输出页面图片与文字行。
//!
//! 真正的识别逻辑在 `ocr_vision.swift`（由 build.rs 编译进二进制）；
//! 其他平台没有内置 OCR 时退回 `raster` 的整页图片嵌入。

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::pdf::raster::{normalize_image_png, ScannedImagePage, MAX_PAGE_IMAGE_DIM};

#[cfg(docconv_ocr_swift)]
const OCR_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/docconv-ocr"));

#[derive(Deserialize)]
struct OcrOutput {
    pages: Vec<OcrPageRaw>,
}

#[derive(Deserialize)]
struct OcrPageRaw {
    width: f32,
    height: f32,
    image: String,
    #[serde(default)]
    lines: Vec<OcrLine>,
}

#[derive(Deserialize)]
struct OcrLine {
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// 识别出的一行文字及其在页面上的位置（单位 pt，原点在左上角）。
#[derive(Debug, Clone)]
pub struct OcrBox {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 一页扫描件的 OCR 结果：原始文字框 + 嵌入 Word 用的页面图片。
#[derive(Debug, Clone)]
pub struct OcrPageResult {
    pub width_pt: f32,
    pub height_pt: f32,
    pub boxes: Vec<OcrBox>,
    pub image: ScannedImagePage,
}

pub fn available() -> bool {
    cfg!(docconv_ocr_swift)
}

/// 用本地 Vision OCR 识别扫描 PDF，同时返回每页渲染出的图片。
#[cfg(docconv_ocr_swift)]
pub fn recognize_pdf(data: &[u8]) -> Result<Vec<OcrPageResult>> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let dir = tempfile::tempdir().map_err(|err| Error::Pdf(format!("创建临时目录失败：{err}")))?;
    let input = dir.path().join("input.pdf");
    fs::write(&input, data)?;
    let out_dir = dir.path().join("out");
    let helper = dir.path().join("docconv-ocr");
    fs::write(&helper, OCR_BIN)?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))?;

    let output = Command::new(&helper)
        .arg(&input)
        .arg(&out_dir)
        .output()
        .map_err(|err| Error::Pdf(format!("无法启动本地 OCR 引擎：{err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Pdf(format!(
            "本地 OCR 识别失败：{}",
            stderr.trim().chars().take(300).collect::<String>()
        )));
    }
    let parsed: OcrOutput = serde_json::from_slice(&output.stdout)
        .map_err(|err| Error::Pdf(format!("解析 OCR 结果失败：{err}")))?;

    let mut pages = Vec::with_capacity(parsed.pages.len());
    for raw in parsed.pages {
        let width = raw.width.max(1.0);
        let height = raw.height.max(1.0);
        let image_bytes = fs::read(out_dir.join(&raw.image))
            .map_err(|err| Error::Pdf(format!("读取 OCR 页面图片失败：{err}")))?;
        let (png, width_px, height_px) = normalize_image_png(&image_bytes, MAX_PAGE_IMAGE_DIM)?;

        let mut boxes = Vec::new();
        for line in raw.lines {
            let text = line.text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            boxes.push(OcrBox {
                text,
                left: line.x * width,
                top: (1.0 - line.y - line.h) * height,
                width: (line.w * width).max(1.0),
                height: (line.h * height).max(1.0),
            });
        }
        pages.push(OcrPageResult {
            width_pt: width,
            height_pt: height,
            boxes,
            image: ScannedImagePage {
                png,
                width_px,
                height_px,
                width_pt: raw.width,
                height_pt: raw.height,
            },
        });
    }
    Ok(pages)
}

#[cfg(not(docconv_ocr_swift))]
pub fn recognize_pdf(_data: &[u8]) -> Result<Vec<OcrPageResult>> {
    Err(Error::Pdf("当前平台没有内置 OCR 引擎".into()))
}
