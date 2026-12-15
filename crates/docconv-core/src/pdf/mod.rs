//! PDF 读写：文本提取（PDF → Word）、合并与抽取页面。

pub mod images;
pub mod ocr;
pub mod ocr_layout;
pub mod raster;
pub mod text;

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::error::{Error, Result};

fn load(data: &[u8]) -> Result<Document> {
    Document::load_mem(data).map_err(|err| Error::Pdf(format!("无法解析 PDF：{err}")))
}

fn save(doc: &mut Document) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|err| Error::Pdf(format!("写入 PDF 失败：{err}")))?;
    Ok(out)
}

/// 页数。
pub fn page_count(data: &[u8]) -> Result<usize> {
    Ok(load(data)?.get_pages().len())
}

/// 合并多个 PDF，按给定顺序拼接。
pub fn merge(files: &[&[u8]]) -> Result<Vec<u8>> {
    let mut sources = Vec::with_capacity(files.len());
    for data in files {
        let doc = load(data)?;
        let all = doc.get_pages().len();
        sources.push((doc, (0..all).collect()));
    }
    save(&mut assemble(sources)?)
}

/// 抽取 `spec` 指定的页面（页码从 1 起，写法如 `1-3,5`），返回新 PDF。
pub fn extract_pages(data: &[u8], spec: &str) -> Result<Vec<u8>> {
    let doc = load(data)?;
    let wanted = parse_page_spec(spec, doc.get_pages().len())?;
    save(&mut assemble(vec![(doc, wanted)])?)
}

/// 解析页码表达式，返回从 0 起的页下标。
pub fn parse_page_spec(spec: &str, total: usize) -> Result<Vec<usize>> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (start, end) = match part.split_once('-') {
            Some((first, last)) => {
                // `3-` 表示从第 3 页到末页，`-3` 表示第 1 页到第 3 页。
                let start = if first.trim().is_empty() {
                    0
                } else {
                    parse_page(first, total)?
                };
                let end = if last.trim().is_empty() {
                    total.saturating_sub(1)
                } else {
                    parse_page(last, total)?
                };
                (start, end)
            }
            None => {
                let page = parse_page(part, total)?;
                (page, page)
            }
        };
        if start > end {
            return Err(Error::Pdf(format!("页码范围无效：{part}")));
        }
        out.extend(start..=end);
    }
    if out.is_empty() {
        return Err(Error::Pdf("没有选中任何页面".into()));
    }
    Ok(out)
}

fn parse_page(text: &str, total: usize) -> Result<usize> {
    let page: usize = text
        .trim()
        .parse()
        .map_err(|_| Error::Pdf(format!("页码无效：{text}")))?;
    if page == 0 || page > total {
        return Err(Error::Pdf(format!("页码超出范围：{text}（共 {total} 页）")));
    }
    Ok(page - 1)
}

/// 把若干文档里选中的页面（从 0 起的下标）拼成一份新文档。
fn assemble(sources: Vec<(Document, Vec<usize>)>) -> Result<Document> {
    let mut out = Document::with_version("1.7");
    let pages_id = out.new_object_id();
    let catalog_id = out.new_object_id();
    let mut next_id = out.max_id + 1;
    let mut kids = Vec::new();

    for (mut doc, wanted) in sources {
        // 合并后的页面树只有一层，继承来的页面属性必须先落到页面自身。
        for page_id in doc.get_pages().into_values() {
            let page = materialize_page(&doc, page_id)?;
            doc.objects.insert(page_id, Object::Dictionary(page));
        }
        doc.renumber_objects_with(next_id);
        next_id = doc.max_id + 1;

        let remapped: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let selected: Vec<ObjectId> = wanted
            .iter()
            .filter_map(|index| remapped.get(*index).copied())
            .collect();
        for (id, object) in doc.objects {
            out.objects.insert(id, object);
        }
        for page_id in selected {
            if let Some(Object::Dictionary(page)) = out.objects.get_mut(&page_id) {
                page.set("Parent", Object::Reference(pages_id));
            }
            kids.push(Object::Reference(page_id));
        }
    }

    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Kids", Object::Array(kids.clone()));
    pages.set("Count", Object::Integer(kids.len() as i64));
    out.objects.insert(pages_id, Object::Dictionary(pages));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    out.objects.insert(catalog_id, Object::Dictionary(catalog));

    out.trailer.set("Root", Object::Reference(catalog_id));
    out.max_id = next_id - 1;
    out.prune_objects();
    Ok(out)
}

fn materialize_page(doc: &Document, page_id: ObjectId) -> Result<Dictionary> {
    let mut page = doc
        .get_dictionary(page_id)
        .map_err(|err| Error::Pdf(format!("页面对象无效：{err}")))?
        .clone();
    let media = inherited(doc, page_id, b"MediaBox")
        .ok_or_else(|| Error::Pdf("页面缺少 MediaBox".into()))?;
    page.set("MediaBox", media.clone());
    page.set(
        "CropBox",
        inherited(doc, page_id, b"CropBox").unwrap_or(media),
    );
    page.set(
        "Resources",
        inherited(doc, page_id, b"Resources").unwrap_or(Object::Dictionary(Dictionary::new())),
    );
    page.set(
        "Rotate",
        inherited(doc, page_id, b"Rotate").unwrap_or(Object::Integer(0)),
    );
    Ok(page)
}

/// 沿页面树向上找继承来的属性。
pub(crate) fn inherited(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut current = page_id;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(current) {
            return None;
        }
        let node = doc.get_dictionary(current).ok()?;
        if let Ok(value) = node.get(key) {
            if let Ok((_, object)) = doc.dereference(value) {
                if !object.is_null() {
                    return Some(object.clone());
                }
            }
        }
        current = node.get(b"Parent").and_then(Object::as_reference).ok()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_spec_accepts_ranges_and_open_ends() {
        assert_eq!(parse_page_spec("1-2,4", 5).unwrap(), vec![0, 1, 3]);
        assert_eq!(parse_page_spec("3-", 5).unwrap(), vec![2, 3, 4]);
        assert_eq!(parse_page_spec("-2", 5).unwrap(), vec![0, 1]);
        assert_eq!(parse_page_spec("2", 5).unwrap(), vec![1]);
    }

    #[test]
    fn page_spec_rejects_bad_input() {
        assert!(parse_page_spec("", 5).is_err());
        assert!(parse_page_spec("0", 5).is_err());
        assert!(parse_page_spec("6", 5).is_err());
        assert!(parse_page_spec("4-2", 5).is_err());
        assert!(parse_page_spec("1-x", 5).is_err());
    }
}
