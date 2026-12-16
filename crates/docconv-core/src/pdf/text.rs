//! PDF 文本提取：按内容流里的定位指令还原每个文字片段的位置与样式，
//! 再按位置拼成行与段落，落成流式文档模型（PDF → Word 用）。
//!
//! 坐标沿用 PDF 用户空间（原点左下、y 向上），页面若带 `/Rotate`，
//! 文字在未旋转的空间里本来就是横排的，所以排序不受影响，只有页面尺寸要交换。

use std::cmp::Ordering;
use std::collections::HashMap;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId};

use crate::error::{Error, Result};
use crate::ir::*;
use crate::pdf::inherited;

/// 一个文字片段：同一字体、从同一位置开始。
#[derive(Debug, Clone)]
pub struct TextRun {
    pub x: f32,
    pub y: f32,
    pub end_x: f32,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<Rgb>,
    pub font: Option<String>,
    /// 字宽是否都来自字体宽度表；缺宽度时拼行不按间距补空格。
    pub measured: bool,
    pub text: String,
}

/// 一页里提取出的全部文字片段。
#[derive(Debug, Clone, Default)]
pub struct PageText {
    pub width: f32,
    pub height: f32,
    pub runs: Vec<TextRun>,
}

/// 提取 PDF 每一页的文字片段。
pub fn extract(data: &[u8]) -> Result<Vec<PageText>> {
    let doc = Document::load_mem(data).map_err(|err| Error::Pdf(format!("无法解析 PDF：{err}")))?;
    doc.get_pages()
        .into_values()
        .map(|page_id| extract_page(&doc, page_id))
        .collect()
}

// ---------------------------------------------------------------- 矩阵

type Matrix = [f32; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[derive(Clone, Copy, Debug)]
struct ClipBox {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

impl ClipBox {
    /// Form XObject 的 `/BBox` 在表单自己的坐标系里；按当前 CTM 映射到页面坐标。
    fn from_bbox(bbox: [f32; 4], ctm: Matrix) -> Self {
        let mut left = f32::INFINITY;
        let mut bottom = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut top = f32::NEG_INFINITY;
        for (x, y) in [
            (bbox[0], bbox[1]),
            (bbox[2], bbox[1]),
            (bbox[0], bbox[3]),
            (bbox[2], bbox[3]),
        ] {
            let px = ctm[0] * x + ctm[2] * y + ctm[4];
            let py = ctm[1] * x + ctm[3] * y + ctm[5];
            left = left.min(px);
            right = right.max(px);
            bottom = bottom.min(py);
            top = top.max(py);
        }
        Self {
            left,
            bottom,
            right,
            top,
        }
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let out = Self {
            left: self.left.max(other.left),
            bottom: self.bottom.max(other.bottom),
            right: self.right.min(other.right),
            top: self.top.min(other.top),
        };
        (out.left <= out.right && out.bottom <= out.top).then_some(out)
    }

    fn contains_text(self, left: f32, right: f32, bottom: f32, top: f32) -> bool {
        right >= self.left && left <= self.right && top >= self.bottom && bottom <= self.top
    }
}

/// 先应用 `n`、再应用 `m`。
fn then(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn translate(tx: f32, ty: f32) -> Matrix {
    [1.0, 0.0, 0.0, 1.0, tx, ty]
}

fn scale_of(m: Matrix) -> f32 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

fn matrix(operands: &[Object]) -> Option<Matrix> {
    if operands.len() < 6 {
        return None;
    }
    let mut out = [0.0; 6];
    for (slot, operand) in out.iter_mut().zip(operands) {
        *slot = operand.as_float().ok()?;
    }
    Some(out)
}

fn bbox_array(object: Option<&Object>) -> Option<[f32; 4]> {
    let array = object?.as_array().ok()?;
    if array.len() < 4 {
        return None;
    }
    let mut out = [0.0; 4];
    for (slot, operand) in out.iter_mut().zip(array) {
        *slot = operand.as_float().ok()?;
    }
    Some(out)
}

fn num(operand: Option<&Object>) -> f32 {
    operand
        .and_then(|object| object.as_float().ok())
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------- 字体

struct FontInfo<'a> {
    encoding: Encoding<'a>,
    widths: Widths,
    two_byte: bool,
    bold: bool,
    italic: bool,
    family: Option<String>,
}

#[derive(Default)]
struct Widths {
    map: HashMap<u32, f32>,
    default: f32,
    /// 默认宽度是否来自字体表（`/DW`、`/MissingWidth`）。
    default_known: bool,
}

impl Widths {
    /// 字宽（1/1000 字形单位）以及它是否来自字体表。
    fn width(&self, code: u32) -> (f32, bool) {
        match self.map.get(&code) {
            Some(width) => (*width, true),
            None => (self.default, self.default_known),
        }
    }
}

fn descendant_font<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a Dictionary> {
    font.get_deref(b"DescendantFonts", doc)
        .ok()?
        .as_array()
        .ok()?
        .first()
        .and_then(|object| doc.dereference(object).ok().map(|(_, object)| object))
        .and_then(|object| object.as_dict().ok())
}

fn font_widths(doc: &Document, font: &Dictionary) -> Widths {
    let mut widths = Widths::default();
    if let Some(cid) = descendant_font(doc, font) {
        match cid
            .get(b"DW")
            .ok()
            .and_then(|object| object.as_float().ok())
        {
            Some(default) => {
                widths.default = default;
                widths.default_known = true;
            }
            None => widths.default = 1000.0,
        }
        if let Some(array) = cid
            .get_deref(b"W", doc)
            .ok()
            .and_then(|object| object.as_array().ok())
        {
            parse_cid_widths(array, &mut widths.map);
        }
        return widths;
    }

    let first = font
        .get(b"FirstChar")
        .ok()
        .and_then(|object| object.as_i64().ok())
        .unwrap_or(0) as u32;
    if let Some(array) = font
        .get_deref(b"Widths", doc)
        .ok()
        .and_then(|object| object.as_array().ok())
    {
        for (offset, value) in array.iter().enumerate() {
            if let Ok(width) = value.as_float() {
                widths.map.insert(first + offset as u32, width);
            }
        }
    }
    if let Some(descriptor) = descriptor(doc, font) {
        if let Ok(missing) = descriptor
            .get(b"MissingWidth")
            .and_then(|object| object.as_float())
        {
            widths.default = missing;
            widths.default_known = true;
        }
    }
    // Type3 的宽度以字形空间为单位，要按 FontMatrix 折算成 1/1000 单位。
    if let Some(scale) = font
        .get(b"FontMatrix")
        .ok()
        .and_then(|object| object.as_array().ok())
        .and_then(|array| array.first())
        .and_then(|object| object.as_float().ok())
    {
        let factor = scale * 1000.0;
        for width in widths.map.values_mut() {
            *width *= factor;
        }
        widths.default *= factor;
    }
    widths
}

/// `/W` 数组：`c [w1 w2 …]` 或 `c_first c_last w` 两种写法交替出现。
fn parse_cid_widths(array: &[Object], map: &mut HashMap<u32, f32>) {
    let mut index = 0;
    while index + 1 < array.len() {
        let Some(first) = array[index].as_i64().ok() else {
            break;
        };
        match &array[index + 1] {
            Object::Array(list) => {
                for (offset, value) in list.iter().enumerate() {
                    if let Ok(width) = value.as_float() {
                        map.insert(first as u32 + offset as u32, width);
                    }
                }
                index += 2;
            }
            other => {
                let (Some(last), Some(width)) = (
                    other.as_i64().ok(),
                    array
                        .get(index + 2)
                        .and_then(|object| object.as_float().ok()),
                ) else {
                    break;
                };
                for code in first..=last {
                    map.insert(code as u32, width);
                }
                index += 3;
            }
        }
    }
}

fn descriptor<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a Dictionary> {
    font.get_deref(b"FontDescriptor", doc)
        .ok()
        .and_then(|object| object.as_dict().ok())
        .or_else(|| {
            descendant_font(doc, font)?
                .get_deref(b"FontDescriptor", doc)
                .ok()?
                .as_dict()
                .ok()
        })
}

/// 粗体、斜体与字体族名。子集字体名形如 `ABCDEF+SourceHanSans-Bold`。
fn font_style(doc: &Document, font: &Dictionary) -> (bool, bool, Option<String>) {
    let base = font
        .get(b"BaseFont")
        .ok()
        .and_then(|object| object.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .unwrap_or_default();
    let name = base.rsplit('+').next().unwrap_or(&base).to_string();
    let lower = name.to_lowercase();
    let mut bold = lower.contains("bold") || lower.contains("black") || lower.contains("heavy");
    let mut italic = lower.contains("italic") || lower.contains("oblique");

    if let Some(descriptor) = descriptor(doc, font) {
        if let Ok(angle) = descriptor
            .get(b"ItalicAngle")
            .and_then(|object| object.as_float())
        {
            italic |= angle != 0.0;
        }
        if let Ok(stem) = descriptor
            .get(b"StemV")
            .and_then(|object| object.as_float())
        {
            bold |= stem >= 120.0;
        }
        if let Ok(flags) = descriptor.get(b"Flags").and_then(|object| object.as_i64()) {
            italic |= flags & (1 << 6) != 0;
            bold |= flags & (1 << 18) != 0;
        }
    }

    let family = family_name(&name);
    (bold, italic, (!family.is_empty()).then_some(family))
}

fn family_name(name: &str) -> String {
    const STYLE_SUFFIXES: [&str; 10] = [
        "-BoldItalic",
        "-Bold",
        "-Italic",
        "-Oblique",
        "-Regular",
        "-Light",
        "-Medium",
        "-Semibold",
        "-Black",
        "-Heavy",
    ];
    STYLE_SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name)
        .to_string()
}

// ---------------------------------------------------------------- 内容流

struct ResourceScope<'a> {
    fonts: HashMap<Vec<u8>, FontInfo<'a>>,
    xobjects: HashMap<Vec<u8>, ObjectId>,
}

impl<'a> ResourceScope<'a> {
    fn from_resources(doc: &'a Document, resources: Option<&'a Dictionary>) -> Self {
        let mut scope = ResourceScope {
            fonts: HashMap::new(),
            xobjects: HashMap::new(),
        };
        let Some(resources) = resources else {
            return scope;
        };
        if let Some(fonts) = resources
            .get_deref(b"Font", doc)
            .ok()
            .and_then(|object| object.as_dict().ok())
        {
            for (name, value) in fonts.iter() {
                let Ok(id) = value.as_reference() else {
                    continue;
                };
                let Ok(font) = doc.get_dictionary(id) else {
                    continue;
                };
                if let Ok(encoding) = font.get_font_encoding(doc) {
                    let two_byte = font.get(b"Subtype").and_then(Object::as_name).ok()
                        == Some(b"Type0".as_slice());
                    let (bold, italic, family) = font_style(doc, font);
                    scope.fonts.insert(
                        name.clone(),
                        FontInfo {
                            encoding,
                            widths: font_widths(doc, font),
                            two_byte,
                            bold,
                            italic,
                            family,
                        },
                    );
                }
            }
        }
        if let Some(xobjects) = resources
            .get_deref(b"XObject", doc)
            .ok()
            .and_then(|object| object.as_dict().ok())
        {
            for (name, value) in xobjects.iter() {
                if let Ok(id) = value.as_reference() {
                    scope.xobjects.insert(name.clone(), id);
                }
            }
        }
        scope
    }
}

#[derive(Clone)]
struct SavedState {
    ctm: Matrix,
    clip: Option<ClipBox>,
    tm: Matrix,
    tlm: Matrix,
    font: Option<Vec<u8>>,
    size: f32,
    char_space: f32,
    word_space: f32,
    horiz: f32,
    leading: f32,
    rise: f32,
    color: Option<Rgb>,
}

struct Extractor<'a> {
    doc: &'a Document,
    scopes: Vec<ResourceScope<'a>>,
    xobject_stack: Vec<ObjectId>,
    ctm: Matrix,
    clip: Option<ClipBox>,
    stack: Vec<SavedState>,
    tm: Matrix,
    tlm: Matrix,
    font: Option<Vec<u8>>,
    size: f32,
    char_space: f32,
    word_space: f32,
    horiz: f32,
    leading: f32,
    rise: f32,
    color: Option<Rgb>,
    runs: Vec<TextRun>,
}

impl<'a> Extractor<'a> {
    fn apply(&mut self, operation: &Operation) {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "q" => self.stack.push(self.saved()),
            "Q" => {
                if let Some(state) = self.stack.pop() {
                    self.restore(state);
                }
            }
            "cm" => {
                if let Some(m) = matrix(operands) {
                    self.ctm = then(m, self.ctm);
                }
            }
            "BT" => {
                self.tm = IDENTITY;
                self.tlm = IDENTITY;
            }
            "Tf" => {
                self.font = operands
                    .first()
                    .and_then(|object| object.as_name().ok())
                    .map(|name| name.to_vec());
                if let Some(size) = operands.get(1).and_then(|object| object.as_float().ok()) {
                    self.size = size;
                }
            }
            "Td" | "TD" => {
                let tx = num(operands.first());
                let ty = num(operands.get(1));
                if operation.operator == "TD" {
                    self.leading = -ty;
                }
                self.tlm = then(translate(tx, ty), self.tlm);
                self.tm = self.tlm;
            }
            "Tm" => {
                if let Some(m) = matrix(operands) {
                    self.tm = m;
                    self.tlm = m;
                }
            }
            "T*" => self.next_line(),
            "Tc" => self.char_space = num(operands.first()),
            "Tw" => self.word_space = num(operands.first()),
            "Tz" => self.horiz = num(operands.first()) / 100.0,
            "TL" => self.leading = num(operands.first()),
            "Ts" => self.rise = num(operands.first()),
            "Tj" => {
                if let Some(bytes) = operands.first().and_then(|object| object.as_str().ok()) {
                    self.show(bytes);
                }
            }
            "'" => {
                self.next_line();
                if let Some(bytes) = operands.first().and_then(|object| object.as_str().ok()) {
                    self.show(bytes);
                }
            }
            "\"" => {
                self.word_space = num(operands.first());
                self.char_space = num(operands.get(1));
                self.next_line();
                if let Some(bytes) = operands.get(2).and_then(|object| object.as_str().ok()) {
                    self.show(bytes);
                }
            }
            "TJ" => {
                let Some(array) = operands.first().and_then(|object| object.as_array().ok()) else {
                    return;
                };
                for item in array {
                    match item {
                        Object::String(bytes, _) => self.show(bytes),
                        other => {
                            if let Ok(shift) = other.as_float() {
                                self.shift(-shift / 1000.0 * self.size * self.horiz);
                            }
                        }
                    }
                }
            }
            "rg" | "g" | "k" | "sc" | "scn" => self.set_color(operands),
            "Do" => {
                let target = operands
                    .first()
                    .and_then(|object| object.as_name().ok())
                    .and_then(|name| {
                        self.scopes
                            .last()
                            .and_then(|scope| scope.xobjects.get(name).copied())
                    });
                if let Some(id) = target {
                    self.run_xobject(id);
                }
            }
            _ => {}
        }
    }

    fn saved(&self) -> SavedState {
        SavedState {
            ctm: self.ctm,
            clip: self.clip,
            tm: self.tm,
            tlm: self.tlm,
            font: self.font.clone(),
            size: self.size,
            char_space: self.char_space,
            word_space: self.word_space,
            horiz: self.horiz,
            leading: self.leading,
            rise: self.rise,
            color: self.color,
        }
    }

    fn restore(&mut self, state: SavedState) {
        self.ctm = state.ctm;
        self.clip = state.clip;
        self.tm = state.tm;
        self.tlm = state.tlm;
        self.font = state.font;
        self.size = state.size;
        self.char_space = state.char_space;
        self.word_space = state.word_space;
        self.horiz = state.horiz;
        self.leading = state.leading;
        self.rise = state.rise;
        self.color = state.color;
    }

    /// 执行 Form XObject 的内容流。表单有自己的坐标系、资源与绘制状态，
    /// 结束后要恢复外层状态；递归过深或出现循环引用时直接跳过。
    fn run_xobject(&mut self, id: ObjectId) {
        if self.xobject_stack.contains(&id) || self.xobject_stack.len() >= 12 {
            return;
        }
        let doc = self.doc;
        let Ok(Object::Stream(stream)) = doc.get_object(id) else {
            return;
        };
        if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form".as_slice()) {
            return;
        }
        let Ok(data) = stream.decompressed_content() else {
            return;
        };
        let Ok(content) = Content::decode(&data) else {
            return;
        };
        let form_matrix = stream
            .dict
            .get(b"Matrix")
            .ok()
            .and_then(|object| object.as_array().ok())
            .and_then(|array| {
                if array.len() < 6 {
                    return None;
                }
                let mut out = [0.0; 6];
                for (slot, operand) in out.iter_mut().zip(array) {
                    *slot = operand.as_float().ok()?;
                }
                Some(out)
            });
        let resources = stream
            .dict
            .get_deref(b"Resources", doc)
            .ok()
            .and_then(|object| object.as_dict().ok());
        let pushed_scope = match resources {
            Some(resources) => {
                let scope = ResourceScope::from_resources(doc, Some(resources));
                if scope.fonts.is_empty() && scope.xobjects.is_empty() {
                    false
                } else {
                    self.scopes.push(scope);
                    true
                }
            }
            None => false,
        };

        self.xobject_stack.push(id);
        let saved = self.saved();
        if let Some(m) = form_matrix {
            self.ctm = then(m, self.ctm);
        }
        // 表单内容会被裁剪到自己的 /BBox（PDF 规范）。嵌套表单取裁剪框交集。
        // 有些 PDF 把一个完整旧版面藏在小 BBox 的表单里，文本提取若不尊重这个
        // 裁剪框，就会把这些不可见文字混入正文。
        if let Some(bbox) = bbox_array(stream.dict.get(b"BBox").ok()) {
            let clip = ClipBox::from_bbox(bbox, self.ctm);
            self.clip = Some(match self.clip {
                Some(current) => match current.intersect(clip) {
                    Some(clipped) => clipped,
                    None => {
                        self.restore(saved);
                        self.xobject_stack.pop();
                        if pushed_scope {
                            self.scopes.pop();
                        }
                        return;
                    }
                },
                None => clip,
            });
        }
        for operation in &content.operations {
            self.apply(operation);
        }
        self.restore(saved);
        self.xobject_stack.pop();
        if pushed_scope {
            self.scopes.pop();
        }
    }

    fn next_line(&mut self) {
        self.tlm = then(translate(0.0, -self.leading), self.tlm);
        self.tm = self.tlm;
    }

    fn shift(&mut self, tx: f32) {
        self.tm = then(translate(tx, 0.0), self.tm);
    }

    /// 当前文字原点（设备坐标）。
    fn origin(&self) -> (f32, f32) {
        let trm = then(
            [self.size * self.horiz, 0.0, 0.0, self.size, 0.0, self.rise],
            then(self.tm, self.ctm),
        );
        (trm[4], trm[5])
    }

    fn show(&mut self, bytes: &[u8]) {
        let Some(name) = self.font.clone() else {
            return;
        };
        let Some(font) = self.scopes.last().and_then(|scope| scope.fonts.get(&name)) else {
            return;
        };

        let text = font
            .encoding
            .bytes_to_string(bytes)
            .unwrap_or_else(|_| bytes.iter().map(|byte| *byte as char).collect());
        let mut advance = 0.0;
        let mut measured = true;
        for code in codes(font.two_byte, bytes) {
            let (width, known) = font.widths.width(code);
            measured &= known;
            let word = if !font.two_byte && code == 32 {
                self.word_space
            } else {
                0.0
            };
            advance += (width / 1000.0 * self.size + self.char_space + word) * self.horiz;
        }
        let (bold, italic, family) = (font.bold, font.italic, font.family.clone());

        let (x, y) = self.origin();
        let size = self.size * scale_of(then(self.tm, self.ctm));
        self.shift(advance);
        let (end_x, _) = self.origin();

        let left = x.min(end_x);
        let right = x.max(end_x);
        let visible = self
            .clip
            .is_none_or(|clip| clip.contains_text(left, right, y - 0.25 * size, y + 1.05 * size));
        if visible && !text.trim().is_empty() {
            self.runs.push(TextRun {
                x,
                y,
                end_x,
                size,
                bold,
                italic,
                color: self.color,
                font: family,
                measured,
                text,
            });
        }
    }

    fn set_color(&mut self, operands: &[Object]) {
        let numbers: Vec<f32> = operands
            .iter()
            .filter_map(|object| object.as_float().ok())
            .collect();
        self.color = match numbers.as_slice() {
            [gray] => Some(Rgb {
                r: to_byte(*gray),
                g: to_byte(*gray),
                b: to_byte(*gray),
            }),
            [r, g, b] => Some(Rgb {
                r: to_byte(*r),
                g: to_byte(*g),
                b: to_byte(*b),
            }),
            [c, m, y, k] => Some(Rgb {
                r: to_byte((1.0 - c) * (1.0 - k)),
                g: to_byte((1.0 - m) * (1.0 - k)),
                b: to_byte((1.0 - y) * (1.0 - k)),
            }),
            _ => self.color,
        };
    }
}

fn codes(two_byte: bool, bytes: &[u8]) -> Vec<u32> {
    if two_byte {
        bytes
            .chunks(2)
            .map(|chunk| {
                if chunk.len() == 2 {
                    ((chunk[0] as u32) << 8) | chunk[1] as u32
                } else {
                    chunk[0] as u32
                }
            })
            .collect()
    } else {
        bytes.iter().map(|byte| *byte as u32).collect()
    }
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn extract_page(doc: &Document, page_id: ObjectId) -> Result<PageText> {
    let (mut width, mut height) = page_size(doc, page_id);

    let (direct, referenced) = doc
        .get_page_resources(page_id)
        .map_err(|err| Error::Pdf(format!("读取页面资源失败：{err}")))?;
    let mut scope = ResourceScope {
        fonts: HashMap::new(),
        xobjects: HashMap::new(),
    };
    let mut resource_dicts: Vec<&Dictionary> = Vec::new();
    if let Some(direct) = direct {
        resource_dicts.push(direct);
    }
    for id in referenced {
        if let Ok(resources) = doc.get_dictionary(id) {
            resource_dicts.push(resources);
        }
    }
    for resources in resource_dicts {
        let part = ResourceScope::from_resources(doc, Some(resources));
        for (name, font) in part.fonts {
            scope.fonts.entry(name).or_insert(font);
        }
        for (name, xobject) in part.xobjects {
            scope.xobjects.entry(name).or_insert(xobject);
        }
    }

    let data = doc.get_page_content(page_id);
    let content =
        Content::decode(&data).map_err(|err| Error::Pdf(format!("页面内容解析失败：{err}")))?;
    let mut extractor = Extractor {
        doc,
        scopes: vec![scope],
        xobject_stack: Vec::new(),
        ctm: IDENTITY,
        clip: None,
        stack: Vec::new(),
        tm: IDENTITY,
        tlm: IDENTITY,
        font: None,
        size: 0.0,
        char_space: 0.0,
        word_space: 0.0,
        horiz: 1.0,
        leading: 0.0,
        rise: 0.0,
        color: None,
        runs: Vec::new(),
    };
    for operation in &content.operations {
        extractor.apply(operation);
    }

    // 旋转过的页面显示尺寸要交换；文字顺序在未旋转的空间里本来就是对的。
    let rotate = inherited(doc, page_id, b"Rotate")
        .and_then(|object| object.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    if rotate == 90 || rotate == 270 {
        std::mem::swap(&mut width, &mut height);
    }

    Ok(PageText {
        width,
        height,
        runs: extractor.runs,
    })
}

fn page_size(doc: &Document, page_id: ObjectId) -> (f32, f32) {
    let box_numbers = inherited(doc, page_id, b"MediaBox")
        .and_then(|object| object.as_array().ok().cloned())
        .map(|array| {
            array
                .iter()
                .filter_map(|object| object.as_float().ok())
                .collect::<Vec<f32>>()
        });
    match box_numbers.as_deref() {
        Some([x0, y0, x1, y1]) => ((x1 - x0).abs(), (y1 - y0).abs()),
        _ => (595.28, 841.89),
    }
}

// ---------------------------------------------------------------- 版式还原

struct Line {
    y: f32,
    size: f32,
    first_x: f32,
    end_x: f32,
    runs: Vec<TextRun>,
}

struct PageLayout {
    blocks: Vec<Block>,
    content_left: f32,
    content_right: f32,
    content_top: f32,
    content_bottom: f32,
    body_size: f32,
}

/// 把提取出的页面文字拼成流式文档。
pub fn pages_to_flow(pages: &[PageText]) -> FlowDoc {
    let layouts: Vec<PageLayout> = pages.iter().map(layout_page).collect();
    let mut blocks = Vec::new();
    for (index, layout) in layouts.iter().enumerate() {
        if index > 0 {
            blocks.push(Block::PageBreak);
        }
        if layout.blocks.is_empty() {
            // 纯图片页也要占一页。
            blocks.push(Block::Para(Para {
                props: ParaProps::default(),
                inlines: Vec::new(),
            }));
        } else {
            blocks.extend(layout.blocks.iter().cloned());
        }
    }

    let body_size = layouts
        .first()
        .map(|layout| layout.body_size)
        .unwrap_or(11.0);
    FlowDoc {
        page: page_setup(pages, &layouts),
        blocks,
        header: Vec::new(),
        footer: Vec::new(),
        default_run: RunProps {
            size_pt: Some(body_size),
            ..RunProps::default()
        },
        default_para: ParaProps::default(),
        numbering: NumberingDefs::default(),
    }
}

fn layout_page(page: &PageText) -> PageLayout {
    let lines = build_lines(page);
    let Some(top) = lines.first() else {
        return PageLayout {
            blocks: Vec::new(),
            content_left: 0.0,
            content_right: page.width,
            content_top: page.height,
            content_bottom: 0.0,
            body_size: 11.0,
        };
    };
    let content_top = top.y + 0.8 * top.size;
    let content_bottom = lines
        .last()
        .map(|line| line.y - 0.25 * line.size)
        .unwrap_or(0.0);

    let mut first_xs: Vec<f32> = lines.iter().map(|line| line.first_x).collect();
    let mut sizes: Vec<f32> = lines.iter().map(|line| line.size).collect();
    let mut gaps: Vec<f32> = lines
        .windows(2)
        .map(|pair| pair[0].y - pair[1].y)
        .filter(|gap| *gap > 0.0)
        .collect();
    let content_left = median(&mut first_xs).unwrap_or(0.0);
    let content_right = lines.iter().map(|line| line.end_x).fold(f32::MIN, f32::max);
    let body_size = median(&mut sizes).unwrap_or(11.0);
    let pitch = median(&mut gaps).unwrap_or(0.0);

    let groups = group_lines(lines, content_right, pitch);
    let mut blocks = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let space_after = groups
            .get(index + 1)
            .map(|next| {
                let gap = group.last().map(|line| line.y).unwrap_or(0.0)
                    - next.first().map(|line| line.y).unwrap_or(0.0);
                (gap - pitch).clamp(0.0, 36.0)
            })
            .unwrap_or(0.0);
        blocks.push(Block::Para(group_to_para(
            group,
            content_left,
            content_right,
            body_size,
            pitch,
            space_after,
        )));
    }

    PageLayout {
        blocks,
        content_left,
        content_right,
        content_top,
        content_bottom,
        body_size,
    }
}

fn build_lines(page: &PageText) -> Vec<Line> {
    let mut runs: Vec<&TextRun> = page
        .runs
        .iter()
        .filter(|run| !run.text.trim().is_empty())
        .collect();
    runs.sort_by(|a, b| {
        b.y.partial_cmp(&a.y)
            .unwrap_or(Ordering::Equal)
            .then(a.x.partial_cmp(&b.x).unwrap_or(Ordering::Equal))
    });

    let mut lines: Vec<Line> = Vec::new();
    for run in runs {
        let tolerance = 0.5 * run.size;
        let same_line = lines
            .last()
            .is_some_and(|line| (line.y - run.y).abs() <= tolerance.max(0.5 * line.size));
        if same_line {
            let line = lines.last_mut().expect("checked above");
            line.size = line.size.max(run.size);
            line.first_x = line.first_x.min(run.x);
            line.end_x = line.end_x.max(run.end_x);
            line.runs.push(run.clone());
        } else {
            lines.push(Line {
                y: run.y,
                size: run.size,
                first_x: run.x,
                end_x: run.end_x,
                runs: vec![run.clone()],
            });
        }
    }
    for line in &mut lines {
        line.runs
            .sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(Ordering::Equal));
    }
    lines
}

/// 把行分成段落：行距明显变大、上一行没排满、下一行明显缩进，都算新段落。
fn group_lines(lines: Vec<Line>, content_right: f32, pitch: f32) -> Vec<Vec<Line>> {
    let break_gap = if pitch > 0.0 { 1.4 * pitch } else { f32::MAX };
    let mut groups: Vec<Vec<Line>> = Vec::new();
    for line in lines {
        let starts_paragraph = match groups.last().and_then(|group| group.last()) {
            None => true,
            Some(previous) => {
                let reference = previous.size.max(line.size);
                let gap = previous.y - line.y;
                let previous_full = previous.end_x >= content_right - 2.5 * reference;
                let indented = line.first_x - previous.first_x > 0.8 * reference;
                gap > break_gap || !previous_full || indented
            }
        };
        if starts_paragraph {
            groups.push(vec![line]);
        } else {
            groups.last_mut().expect("checked above").push(line);
        }
    }
    groups
}

fn group_to_para(
    group: &[Line],
    content_left: f32,
    content_right: f32,
    body_size: f32,
    pitch: f32,
    space_after: f32,
) -> Para {
    let size = group.iter().map(|line| line.size).fold(0.0, f32::max);
    let min_x = group
        .iter()
        .map(|line| line.first_x)
        .fold(f32::MAX, f32::min);
    let align = group_align(group, content_left, content_right);

    let mut inlines: Vec<Inline> = Vec::new();
    let mut previous_char: Option<char> = None;
    for line in group {
        for (index, run) in line.runs.iter().enumerate() {
            let first = run.text.chars().next();
            let space = if index > 0 {
                gap_needs_space(&line.runs[index - 1], run)
            } else {
                match (previous_char, first) {
                    (Some(previous), Some(next)) => join_needs_space(previous, next),
                    _ => false,
                }
            };
            let mut text = run.text.clone();
            if space {
                text.insert(0, ' ');
            }
            push_text(&mut inlines, text, run_props(run));
            previous_char = run.text.chars().last();
        }
    }

    let indented = align == Align::Left;
    let outline_level = if group.len() == 1 && size >= 1.8 * body_size {
        Some(1)
    } else if group.len() == 1 && size >= 1.35 * body_size {
        Some(2)
    } else {
        None
    };

    Para {
        props: ParaProps {
            align,
            indent_left_pt: if indented {
                (min_x - content_left).max(0.0)
            } else {
                0.0
            },
            first_line_pt: if indented {
                group[0].first_x - min_x
            } else {
                0.0
            },
            space_after_pt: space_after,
            line_spacing: (group.len() >= 2 && pitch > 0.0)
                .then(|| LineSpacing::Multiple((pitch / size).clamp(0.8, 3.0))),
            outline_level,
            ..ParaProps::default()
        },
        inlines,
    }
}

fn group_align(group: &[Line], content_left: f32, content_right: f32) -> Align {
    let min_x = group
        .iter()
        .map(|line| line.first_x)
        .fold(f32::MAX, f32::min);
    let max_end = group.iter().map(|line| line.end_x).fold(f32::MIN, f32::max);
    let min_right_gap = group
        .iter()
        .map(|line| content_right - line.end_x)
        .fold(f32::MAX, f32::min);
    let left_gap = min_x - content_left;
    let width = (content_right - content_left).max(1.0);

    if left_gap > 6.0
        && min_right_gap > 6.0
        && (left_gap - (content_right - max_end)).abs() < 0.12 * width
    {
        Align::Center
    } else if min_right_gap < 6.0 && left_gap > 18.0 {
        Align::Right
    } else {
        Align::Left
    }
}

fn run_props(run: &TextRun) -> RunProps {
    RunProps {
        bold: run.bold,
        italic: run.italic,
        // Word 页面是白底，原 PDF 里放在深色背景上的白字/浅色字如果照搬
        // 颜色，会在白底上直接消失。只保留白底上可读的颜色，其余用默认正文色。
        color: run
            .color
            .filter(|color| *color != Rgb::default() && is_readable_on_white(*color)),
        size_pt: Some(run.size),
        font: run.font.clone(),
        ..RunProps::default()
    }
}

fn is_readable_on_white(color: Rgb) -> bool {
    fn linear(channel: u8) -> f32 {
        let value = channel as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    let luminance = 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
    // WCAG AA 的正文对比度下限；达不到的浅色字改走 Word 默认文字颜色。
    1.05 / (luminance + 0.05) >= 4.5
}

fn push_text(inlines: &mut Vec<Inline>, text: String, props: RunProps) {
    if let Some(Inline::Text {
        text: last,
        props: last_props,
    }) = inlines.last_mut()
    {
        if *last_props == props {
            last.push_str(&text);
            return;
        }
    }
    inlines.push(Inline::Text { text, props });
}

/// 同一行里相邻两个片段之间是否该补空格。
fn gap_needs_space(previous: &TextRun, next: &TextRun) -> bool {
    if !previous.measured || !next.measured {
        return false;
    }
    let (Some(a), Some(b)) = (previous.text.chars().last(), next.text.chars().next()) else {
        return false;
    };
    if a.is_whitespace() || b.is_whitespace() {
        return false;
    }
    next.x - previous.end_x > 0.2 * next.size
}

/// 段落里换行处是否该补空格（PDF 排版时把换行处的空格吃掉了）。
fn join_needs_space(previous: char, next: char) -> bool {
    !previous.is_whitespace()
        && !next.is_whitespace()
        && previous != '-'
        && !is_cjk(previous)
        && !is_cjk(next)
        && previous.is_alphanumeric()
        && next.is_alphanumeric()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

fn median(values: &mut [f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    Some(values[values.len() / 2])
}

fn page_setup(pages: &[PageText], layouts: &[PageLayout]) -> PageSetup {
    let Some(first) = pages.first() else {
        return PageSetup::a4();
    };
    if layouts.is_empty() {
        return PageSetup {
            width_pt: first.width,
            height_pt: first.height,
            ..PageSetup::a4()
        };
    }

    let left = layouts
        .iter()
        .map(|layout| layout.content_left)
        .fold(f32::MAX, f32::min);
    let right = layouts
        .iter()
        .map(|layout| layout.content_right)
        .fold(f32::MIN, f32::max);
    let top = layouts
        .iter()
        .map(|layout| layout.content_top)
        .fold(f32::MIN, f32::max);
    let bottom = layouts
        .iter()
        .map(|layout| layout.content_bottom)
        .fold(f32::MAX, f32::min);

    PageSetup {
        width_pt: first.width,
        height_pt: first.height,
        margin_left_pt: clamp_margin(left - 4.0, first.width),
        margin_right_pt: clamp_margin(first.width - right - 4.0, first.width),
        margin_top_pt: clamp_margin(first.height - top - 4.0, first.height),
        margin_bottom_pt: clamp_margin(bottom - 4.0, first.height),
        header_pt: 18.0,
        footer_pt: 18.0,
    }
}

fn clamp_margin(value: f32, extent: f32) -> f32 {
    value.clamp(18.0, extent * 0.3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Stream};

    fn sample_pdf() -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        let inner_stream = concat!(
            "BT /Fx 12 Tf 10 30 Td (Inside inner) Tj ET\n",
            "BT /Fx 12 Tf 300 30 Td (Outside outer) Tj ET"
        )
        .as_bytes()
        .to_vec();
        let inner_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 400.into(), 400.into()],
                "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()],
                "Length" => inner_stream.len() as i64,
                "Resources" => dictionary! {
                    "Font" => dictionary! { "Fx" => font_id }
                },
            },
            inner_stream,
        ));
        let form_stream = concat!(
            "BT /Fx 12 Tf 10 20 Td (Inside form) Tj ET\n",
            "BT /Fx 12 Tf 250 20 Td (Outside form) Tj ET\n",
            "q 1 0 0 1 0 0 cm /Inner Do Q"
        )
        .as_bytes()
        .to_vec();
        let form_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
                "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()],
                "Length" => form_stream.len() as i64,
                "Resources" => dictionary! {
                    "Font" => dictionary! { "Fx" => font_id },
                    "XObject" => dictionary! { "Inner" => inner_id }
                },
            },
            form_stream,
        ));
        let content_stream =
            b"BT /F1 12 Tf 72 720 Td (Hello) Tj ET\nq 1 0 0 1 100 50 cm /Fm1 Do Q".to_vec();
        let content_id = doc.add_object(Stream::new(
            dictionary! { "Length" => content_stream.len() as i64 },
            content_stream,
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
                "XObject" => dictionary! { "Fm1" => form_id },
            },
            "Contents" => content_id,
        });
        let pages = dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        };
        doc.objects.insert(pages_id, Object::Dictionary(pages));
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", Object::Reference(catalog_id));
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn extracts_page_text_and_form_xobject() {
        let pages = extract(&sample_pdf()).unwrap();
        assert_eq!(pages.len(), 1);
        let runs = &pages[0].runs;
        let hello = runs
            .iter()
            .find(|run| run.text == "Hello")
            .expect("缺少页面正文");
        assert!((hello.x - 72.0).abs() < 0.5 && (hello.y - 720.0).abs() < 0.5);
        let inner = runs
            .iter()
            .find(|run| run.text == "Inside form")
            .expect("缺少表单 XObject 文字");
        assert!((inner.x - 110.0).abs() < 0.5 && (inner.y - 70.0).abs() < 0.5);
        assert!((inner.size - 12.0).abs() < 0.1);
        assert!(runs.iter().all(|run| run.text != "Outside form"));
        let nested = runs
            .iter()
            .find(|run| run.text == "Inside inner")
            .expect("缺少嵌套表单中仍在裁剪区域内的文字");
        assert!((nested.x - 110.0).abs() < 0.5 && (nested.y - 80.0).abs() < 0.5);
        assert!(runs.iter().all(|run| run.text != "Outside outer"));
    }

    #[test]
    fn light_text_color_becomes_default_and_cjk_column_gap_gets_space() {
        assert!(!is_readable_on_white(Rgb {
            r: 0xff,
            g: 0xff,
            b: 0xff
        }));
        assert!(!is_readable_on_white(Rgb {
            r: 0x80,
            g: 0xc9,
            b: 0xd6
        }));
        assert!(is_readable_on_white(Rgb {
            r: 0x06,
            g: 0x63,
            b: 0x8f
        }));

        let previous = TextRun {
            x: 50.0,
            y: 440.0,
            end_x: 84.0,
            size: 8.5,
            bold: false,
            italic: false,
            color: None,
            font: None,
            measured: true,
            text: "输入电压".into(),
        };
        let next = TextRun {
            x: 180.0,
            end_x: 273.5,
            text: "最大总电流（见参数表）".into(),
            ..previous.clone()
        };
        assert!(gap_needs_space(&previous, &next));
    }
}
