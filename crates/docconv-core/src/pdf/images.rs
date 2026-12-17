//! PDF 页面高清光栅化：把 PDF 的每一页渲染为 PNG / JPEG 图片。

use std::io::{Cursor, Write};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings, render};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::{Error, Result};

/// 支持的图片格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfImageFormat {
    Png,
    Jpeg,
}

impl PdfImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            other => Err(Error::Other(format!(
                "不支持的图片格式：{other}（支持 png / jpg）"
            ))),
        }
    }
}

/// PDF 转图片选项。
#[derive(Debug, Clone)]
pub struct PdfImageOptions {
    /// 渲染分辨率（每英寸点数）。默认 300 DPI，最高 600 DPI。
    pub dpi: f32,
    pub format: PdfImageFormat,
    /// JPEG 质量（1-100），PNG 不使用。
    pub quality: u8,
    /// 页码表达式，如 `1-3,5`；留空或 `None` 表示全部页面。
    pub pages: Option<String>,
}

impl Default for PdfImageOptions {
    fn default() -> Self {
        Self {
            dpi: 300.0,
            format: PdfImageFormat::Png,
            quality: 92,
            pages: None,
        }
    }
}

/// 一页渲染后的图片。
#[derive(Debug, Clone)]
pub struct PdfPageImage {
    /// 原 PDF 中的页码（从 1 起）。
    pub page_number: usize,
    pub width_px: u32,
    pub height_px: u32,
    /// 页面在 PDF 中的显示尺寸（pt），用于原样嵌入 Word 时还原纸张大小。
    pub width_pt: f32,
    pub height_pt: f32,
    pub format: PdfImageFormat,
    pub bytes: Vec<u8>,
}

/// 单页最大像素数（避免 600 DPI 或超大图纸耗尽内存）。
const MAX_PIXELS: u64 = 100_000_000;
const MAX_DPI: f32 = 600.0;
const MIN_DPI: f32 = 36.0;

/// 把 PDF 页面渲染为高清图片。
pub fn pdf_to_images(data: &[u8], options: &PdfImageOptions) -> Result<Vec<PdfPageImage>> {
    if !options.dpi.is_finite() || !(MIN_DPI..=MAX_DPI).contains(&options.dpi) {
        return Err(Error::Other(format!(
            "分辨率需在 {MIN_DPI:.0}–{MAX_DPI:.0} DPI 之间"
        )));
    }
    if !(1..=100).contains(&options.quality) {
        return Err(Error::Other("图片质量需在 1–100 之间".into()));
    }

    let pdf = Pdf::new(data.to_vec())
        .map_err(|err| Error::Pdf(format!("无法解析 PDF：{err:?}")))?;
    let pages = pdf.pages();
    let total = pages.len();
    if total == 0 {
        return Err(Error::Pdf("PDF 中没有页面".into()));
    }
    let selected: Vec<usize> = match options.pages.as_deref().map(str::trim) {
        None | Some("") => (0..total).collect(),
        Some(spec) => crate::pdf::parse_page_spec(spec, total)?,
    };

    let scale = options.dpi / 72.0;
    let interpreter_settings = InterpreterSettings::default();
    let cache = RenderCache::new();
    let mut out = Vec::with_capacity(selected.len());

    for page_index in selected {
        let page = &pages[page_index];
        let (width_pt, height_pt) = page.render_dimensions();
        let width = (width_pt as f64 * scale as f64).floor();
        let height = (height_pt as f64 * scale as f64).floor();
        if width < 1.0 || height < 1.0 {
            return Err(Error::Pdf("页面尺寸无效，无法渲染图片".into()));
        }
        if width > u16::MAX as f64 || height > u16::MAX as f64 {
            return Err(Error::Pdf(format!(
                "第 {} 页在 {:.0} DPI 下尺寸过大，请降低分辨率",
                page_index + 1,
                options.dpi
            )));
        }
        if width as u64 * height as u64 > MAX_PIXELS {
            return Err(Error::Pdf(format!(
                "第 {} 页在 {:.0} DPI 下超过 1 亿像素，请降低分辨率或缩小页面",
                page_index + 1,
                options.dpi
            )));
        }

        let pixmap = render(
            page,
            &cache,
            &interpreter_settings,
            &RenderSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
                ..Default::default()
            },
        );
        let width_px = pixmap.width() as u32;
        let height_px = pixmap.height() as u32;
        let pixels = pixmap.take_unpremultiplied();
        let mut rgb = Vec::with_capacity(pixels.len() * 3);
        for pixel in pixels {
            rgb.extend_from_slice(&[pixel.r, pixel.g, pixel.b]);
        }

        let mut encoded = Vec::new();
        match options.format {
            PdfImageFormat::Png => {
                PngEncoder::new_with_quality(
                    &mut encoded,
                    CompressionType::Default,
                    FilterType::Adaptive,
                )
                .write_image(
                    &rgb,
                    width_px,
                    height_px,
                    ExtendedColorType::Rgb8,
                )
                .map_err(|err| Error::Other(format!("PNG 编码失败：{err}")))?;
            }
            PdfImageFormat::Jpeg => {
                JpegEncoder::new_with_quality(&mut encoded, options.quality)
                    .write_image(
                        &rgb,
                        width_px,
                        height_px,
                        ExtendedColorType::Rgb8,
                    )
                    .map_err(|err| Error::Other(format!("JPEG 编码失败：{err}")))?;
            }
        }

        out.push(PdfPageImage {
            page_number: page_index + 1,
            width_px,
            height_px,
            width_pt,
            height_pt,
            format: options.format,
            bytes: encoded,
        });
    }
    Ok(out)
}

/// 把已渲染的页面图片打包为 ZIP（无额外压缩，图片本身已压缩）。
pub fn images_to_zip(images: &[PdfPageImage], stem: &str) -> Result<Vec<u8>> {
    let stem = sanitize_stem(stem);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let file_options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for image in images {
        let name = format!(
            "{stem}-page-{:0>3}.{}",
            image.page_number,
            image.format.extension()
        );
        writer
            .start_file(name, file_options)
            .map_err(|err| Error::Other(format!("创建 ZIP 失败：{err}")))?;
        writer
            .write_all(&image.bytes)
            .map_err(|err| Error::Other(format!("写入 ZIP 失败：{err}")))?;
    }
    let cursor = writer
        .finish()
        .map_err(|err| Error::Other(format!("生成 ZIP 失败：{err}")))?;
    Ok(cursor.into_inner())
}

/// 把 PDF 页面渲染成图片并打包为 ZIP（无额外压缩，图片本身已压缩）。
pub fn pdf_to_images_zip(data: &[u8], options: &PdfImageOptions, stem: &str) -> Result<Vec<u8>> {
    let images = pdf_to_images(data, options)?;
    images_to_zip(&images, stem)
}

fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "output".into()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_dpi_and_quality() {
        let options = PdfImageOptions {
            dpi: 1200.0,
            ..Default::default()
        };
        assert!(pdf_to_images(b"not a pdf", &options).is_err());
        let options = PdfImageOptions {
            quality: 0,
            ..Default::default()
        };
        assert!(pdf_to_images(b"not a pdf", &options).is_err());
    }

    #[test]
    fn parses_image_formats() {
        assert_eq!(PdfImageFormat::parse("PNG").unwrap(), PdfImageFormat::Png);
        assert_eq!(PdfImageFormat::parse("jpg").unwrap(), PdfImageFormat::Jpeg);
        assert_eq!(
            PdfImageFormat::parse("jpeg").unwrap(),
            PdfImageFormat::Jpeg
        );
        assert!(PdfImageFormat::parse("webp").is_err());
    }
}
