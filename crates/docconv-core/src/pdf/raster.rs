//! PDF 页面图片提取：扫描件 PDF 没有文字时，用页面里的图片兜底。

use std::collections::HashMap;

use image::{DynamicImage, GrayImage, ImageEncoder, RgbImage};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::error::{Error, Result};
use crate::pdf::inherited;

/// 嵌入 Word 的页面图片最长边上限，兼顾清晰度与文件体积。
pub const MAX_PAGE_IMAGE_DIM: u32 = 1600;

/// 一页扫描图片（PNG 已转灰度并缩放，适合嵌入 DOCX）。
#[derive(Debug, Clone)]
pub struct ScannedImagePage {
    pub png: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    pub width_pt: f32,
    pub height_pt: f32,
}

/// 把任意可解码图片转成灰度 PNG，并按最长边限制尺寸。
pub fn normalize_image_png(bytes: &[u8], max_dim: u32) -> Result<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory(bytes)
        .map_err(|err| Error::Pdf(format!("解码页面图片失败：{err}")))?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err(Error::Pdf("页面图片尺寸为空".into()));
    }
    let resized: DynamicImage = if width.max(height) > max_dim {
        let scale = max_dim as f32 / width.max(height) as f32;
        let new_width = (width as f32 * scale).round().max(1.0) as u32;
        let new_height = (height as f32 * scale).round().max(1.0) as u32;
        image.resize(new_width, new_height, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let gray = resized.to_luma8();
    let (gray_width, gray_height) = gray.dimensions();
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    encoder
        .write_image(
            gray.as_raw(),
            gray_width,
            gray_height,
            image::ExtendedColorType::L8,
        )
        .map_err(|err| Error::Pdf(format!("编码页面图片失败：{err}")))?;
    Ok((png, gray_width, gray_height))
}

/// 为没有文字的 PDF 逐页提取最大的整页图片（支持 DCTDecode 与 FlateDecode 8 位位图）。
pub fn extract_page_images(data: &[u8]) -> Result<Vec<ScannedImagePage>> {
    let doc = Document::load_mem(data)
        .map_err(|err| Error::Pdf(format!("无法解析 PDF：{err}")))?;
    let mut pages = Vec::new();
    for page_id in doc.get_pages().into_values() {
        let (width_pt, height_pt) = page_size(&doc, page_id);
        let Some((stream, _, _)) = best_page_image(&doc, page_id)? else {
            continue;
        };
        let decoded = decode_image_stream(&stream)?;
        let (png, width_px, height_px) = normalize_image_png(&decoded, MAX_PAGE_IMAGE_DIM)?;
        pages.push(ScannedImagePage {
            png,
            width_px: width_px.max(1),
            height_px: height_px.max(1),
            width_pt,
            height_pt,
        });
    }
    Ok(pages)
}

fn page_size(doc: &Document, page_id: ObjectId) -> (f32, f32) {
    let numbers = inherited(doc, page_id, b"MediaBox")
        .and_then(|object| object.as_array().ok().cloned())
        .map(|array| {
            array
                .iter()
                .filter_map(|object| object.as_float().ok())
                .collect::<Vec<f32>>()
        });
    let (mut width, mut height) = match numbers.as_deref() {
        Some([x0, y0, x1, y1]) => ((x1 - x0).abs(), (y1 - y0).abs()),
        _ => (595.28, 841.89),
    };
    let rotate = inherited(doc, page_id, b"Rotate")
        .and_then(|object| object.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    if rotate == 90 || rotate == 270 {
        std::mem::swap(&mut width, &mut height);
    }
    (width, height)
}

fn best_page_image(doc: &Document, page_id: ObjectId) -> Result<Option<(Stream, u32, u32)>> {
    let (direct, referenced) = doc
        .get_page_resources(page_id)
        .map_err(|err| Error::Pdf(format!("读取页面资源失败：{err}")))?;
    let mut dicts: Vec<&Dictionary> = Vec::new();
    if let Some(dict) = direct {
        dicts.push(dict);
    }
    for id in referenced {
        if let Ok(dict) = doc.get_dictionary(id) {
            dicts.push(dict);
        }
    }
    let mut best: Option<(Stream, u32, u32)> = None;
    let mut seen: HashMap<ObjectId, ()> = HashMap::new();
    for resources in dicts {
        let Some(xobjects) = resources
            .get_deref(b"XObject", doc)
            .ok()
            .and_then(|object| object.as_dict().ok())
        else {
            continue;
        };
        for (_name, value) in xobjects.iter() {
            let id = match value.as_reference() {
                Ok(id) => id,
                Err(_) => continue,
            };
            if seen.insert(id, ()).is_some() {
                continue;
            }
            let Ok(object) = doc.get_object(id) else {
                continue;
            };
            let Ok(stream) = object.as_stream() else {
                continue;
            };
            if stream
                .dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .ok()
                != Some(b"Image".as_slice())
            {
                continue;
            }
            let width = stream
                .dict
                .get(b"Width")
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let height = stream
                .dict
                .get(b"Height")
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            if width == 0 || height == 0 {
                continue;
            }
            let area = width as u64 * height as u64;
            let replace = best
                .as_ref()
                .map(|(_, old_w, old_h)| area > *old_w as u64 * *old_h as u64)
                .unwrap_or(true);
            if replace {
                best = Some((stream.clone(), width, height));
            }
        }
    }
    Ok(best)
}

#[allow(clippy::chunks_exact_to_as_chunks)]
fn decode_image_stream(stream: &Stream) -> Result<Vec<u8>> {
    let filters: Vec<Vec<u8>> = match stream.dict.get(b"Filter") {
        Ok(Object::Name(name)) => vec![name.clone()],
        Ok(Object::Array(array)) => array
            .iter()
            .filter_map(|object| object.as_name().ok().map(|name| name.to_vec()))
            .collect(),
        _ => Vec::new(),
    };
    let last_filter = filters.last().map(|name| name.as_slice());
    if matches!(last_filter, Some(b"DCTDecode") | Some(b"DCT")) {
        return Ok(stream.content.clone());
    }
    if matches!(last_filter, Some(b"JPXDecode")) {
        return Err(Error::Pdf("暂不支持 JPEG2000 页面图片".into()));
    }
    let width = stream
        .dict
        .get(b"Width")
        .and_then(Object::as_i64)
        .unwrap_or(0) as u32;
    let height = stream
        .dict
        .get(b"Height")
        .and_then(Object::as_i64)
        .unwrap_or(0) as u32;
    let bits = stream
        .dict
        .get(b"BitsPerComponent")
        .and_then(Object::as_i64)
        .unwrap_or(8);
    if bits != 8 {
        return Err(Error::Pdf(format!("暂不支持 {bits} 位页面图片")));
    }
    let plain = if filters.is_empty() {
        stream.content.clone()
    } else {
        stream
            .decompressed_content()
            .map_err(|err| Error::Pdf(format!("解压页面图片失败：{err}")))?
    };
    let pixels = width as usize * height as usize;
    if plain.len() == pixels * 3 {
        let rgb = RgbImage::from_raw(width, height, plain)
            .ok_or_else(|| Error::Pdf("构建 RGB 页面图片失败".into()))?;
        return encode_png(DynamicImage::ImageRgb8(rgb));
    }
    if plain.len() == pixels {
        let gray = GrayImage::from_raw(width, height, plain)
            .ok_or_else(|| Error::Pdf("构建灰度页面图片失败".into()))?;
        return encode_png(DynamicImage::ImageLuma8(gray));
    }
    if plain.len() == pixels * 4 {
        let mut rgb = Vec::with_capacity(pixels * 3);
        for chunk in plain.chunks_exact(4) {
            let c = chunk[0] as u32;
            let m = chunk[1] as u32;
            let y = chunk[2] as u32;
            let k = chunk[3] as u32;
            let r = 255 - ((c + k).min(255));
            let g = 255 - ((m + k).min(255));
            let b = 255 - ((y + k).min(255));
            rgb.extend_from_slice(&[r as u8, g as u8, b as u8]);
        }
        let image = RgbImage::from_raw(width, height, rgb)
            .ok_or_else(|| Error::Pdf("构建 CMYK 页面图片失败".into()))?;
        return encode_png(DynamicImage::ImageRgb8(image));
    }
    Err(Error::Pdf("页面图片格式不受支持".into()))
}

fn encode_png(image: DynamicImage) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|err| Error::Pdf(format!("编码页面图片失败：{err}")))?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Stream};

    #[test]
    fn extracts_flate_rgb_image_from_pdf_page() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let image_stream = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 4,
                "Height" => 4,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
            },
            vec![200u8; 4 * 4 * 3],
        );
        let image_id = doc.add_object(image_stream);
        let content_id = doc.add_object(Stream::new(
            dictionary! {},
            b"q 100 0 0 100 10 10 cm /Im0 Do Q".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im0" => image_id },
            },
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let pages = extract_page_images(&bytes).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].width_px, 4);
        assert_eq!(pages[0].height_px, 4);
        assert_eq!(pages[0].width_pt, 200.0);
        assert_eq!(pages[0].height_pt, 300.0);
    }
}
