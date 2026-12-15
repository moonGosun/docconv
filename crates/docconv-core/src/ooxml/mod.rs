//! OOXML 公共设施：包（zip）读取、XML 树、单位换算。

use std::io::{Cursor, Read};
use std::path::Path;

use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use zip::ZipArchive;

use crate::error::{Error, Result};

pub mod theme;

/// 一个 OOXML 包（docx/xlsx/pptx 本质都是 zip）。
pub struct Package {
    archive: ZipArchive<Cursor<Vec<u8>>>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let data = std::fs::read(path)?;
        Self::from_bytes(data)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let archive = ZipArchive::new(Cursor::new(data))
            .map_err(|_| Error::Invalid("Office 文档（zip 结构无效）"))?;
        Ok(Self { archive })
    }

    /// 读取包内的一个部件；不存在时返回 `None`。
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.archive.by_name(name) {
            Ok(mut entry) => {
                let mut buf = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut buf)?;
                Ok(Some(buf))
            }
            Err(zip::result::ZipError::FileNotFound) => Ok(None),
            Err(err) => Err(Error::Other(format!("读取部件 {name} 失败：{err}"))),
        }
    }

    /// 读取并解析一个 XML 部件。
    pub fn read_xml(&mut self, name: &str) -> Result<Option<Node>> {
        match self.read(name)? {
            Some(bytes) => Ok(Some(parse_xml(&bytes)?)),
            None => Ok(None),
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.archive
            .file_names()
            .filter_map(|name| name.ok())
            .map(|name| name.into_owned())
            .collect()
    }

    /// 解析关系表，返回 (关系 id, 目标路径)。
    pub fn relationships(&mut self, rels_part: &str) -> Result<Vec<(String, String)>> {
        Ok(self
            .relationships_with_mode(rels_part)?
            .into_iter()
            .map(|(id, target, _)| (id, target))
            .collect())
    }

    /// 解析关系表，返回 (关系 id, 目标, 是否为外部链接)。
    pub fn relationships_with_mode(
        &mut self,
        rels_part: &str,
    ) -> Result<Vec<(String, String, bool)>> {
        let Some(root) = self.read_xml(rels_part)? else {
            return Ok(Vec::new());
        };
        Ok(root
            .children_named("Relationship")
            .filter_map(|rel| {
                let id = rel.attr("Id")?.to_owned();
                let target = rel.attr("Target")?.to_owned();
                let external = rel.attr("TargetMode") == Some("External");
                Some((id, target, external))
            })
            .collect())
    }
}

/// 极简 XML 树。OOXML 的命名空间前缀被丢弃，只保留本地名。
#[derive(Debug, Default, Clone)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    /// 读取形如 `w:val="..."` 的属性值。
    pub fn val(&self) -> Option<&str> {
        self.attr("val")
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |child| child.name == name)
    }

    /// 沿路径逐层取子节点，例如 `path(&["pPr", "ind"])`。
    pub fn path(&self, names: &[&str]) -> Option<&Node> {
        let mut node = self;
        for name in names {
            node = node.child(name)?;
        }
        Some(node)
    }

    /// 递归收集所有同名后代节点。
    pub fn descendants<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for child in &self.children {
            if child.name == name {
                out.push(child);
            }
            child.descendants(name, out);
        }
    }
}

fn local_name(raw: &str) -> String {
    match raw.rsplit_once(':') {
        Some((_, local)) => local.to_owned(),
        None => raw.to_owned(),
    }
}

/// 解析 `&name;` 与 `&#123;`、`&#x1F;`。未知实体原样保留。
fn resolve_reference(reference: &str) -> String {
    if let Some(digits) = reference.strip_prefix('#') {
        let code = match digits.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => digits.parse::<u32>().ok(),
        };
        return code
            .and_then(char::from_u32)
            .map_or_else(|| format!("&{reference};"), |ch| ch.to_string());
    }
    resolve_predefined_entity(reference).map_or_else(|| format!("&{reference};"), str::to_owned)
}

fn collect_attrs(start: &BytesStart<'_>) -> Result<Vec<(String, String)>> {
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|err| Error::Xml(err.to_string()))?;
        let raw = attr.key.as_ref();
        let key = attr_key(raw);
        if key == "xmlns" || key.starts_with("xmlns") {
            continue;
        }
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| Error::Xml(err.to_string()))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(attrs)
}

/// 属性名去掉命名空间前缀；关系引用（`r:id`、`r:embed`）保留前缀，
/// 否则 `p:sldId id="256" r:id="rId2"` 里的两个属性会撞名。
fn attr_key(raw: &str) -> String {
    match raw.split_once(':') {
        Some(("r", local)) => format!("r:{local}"),
        Some((_, local)) => local.to_owned(),
        None => raw.to_owned(),
    }
}

pub fn parse_xml(bytes: &[u8]) -> Result<Node> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;

    let mut root = Node::default();
    let mut stack: Vec<Node> = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(start)) => {
                let node = Node {
                    name: local_name(start.name().as_ref()),
                    attrs: collect_attrs(&start)?,
                    ..Node::default()
                };
                stack.push(node);
            }
            Ok(Event::Empty(start)) => {
                let node = Node {
                    name: local_name(start.name().as_ref()),
                    attrs: collect_attrs(&start)?,
                    ..Node::default()
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = node,
                }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(node),
                        None => root = node,
                    }
                }
            }
            Ok(Event::Text(text)) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&text.xml10_content());
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&resolve_reference(&reference));
                }
            }
            Ok(Event::CData(cdata)) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(cdata.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => return Err(Error::Xml(err.to_string())),
        }
        buf.clear();
    }

    Ok(root)
}

/// OOXML 布尔属性：元素存在且 `w:val` 不是关闭值时为真。
pub fn toggle(node: Option<&Node>) -> Option<bool> {
    let node = node?;
    match node.val() {
        None => Some(true),
        Some("0" | "false" | "off" | "none") => Some(false),
        Some(_) => Some(true),
    }
}

pub mod units {
    /// twip（1/1440 英寸）→ pt。
    pub fn twips_to_pt(twips: f32) -> f32 {
        twips / 20.0
    }

    /// EMU（914400/英寸）→ pt。
    pub fn emu_to_pt(emu: f64) -> f32 {
        (emu / 12700.0) as f32
    }

    /// 半点 → pt。
    pub fn half_points_to_pt(value: f32) -> f32 {
        value / 2.0
    }

    /// 八分之一点（边框线宽）→ pt。
    pub fn eighth_points_to_pt(value: f32) -> f32 {
        value / 8.0
    }
}

/// 解析 `auto` 之外的颜色值：`RRGGBB`、`AARRGGBB` 或 `auto`。
pub fn parse_color(value: &str) -> Option<super::ir::Rgb> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("auto") || value.is_empty() {
        return None;
    }
    let hex = value.trim_start_matches('#');
    let (r, g, b) = match hex.len() {
        6 => (&hex[0..2], &hex[2..4], &hex[4..6]),
        8 => (&hex[2..4], &hex[4..6], &hex[6..8]),
        _ => return None,
    };
    Some(super::ir::Rgb {
        r: u8::from_str_radix(r, 16).ok()?,
        g: u8::from_str_radix(g, 16).ok()?,
        b: u8::from_str_radix(b, 16).ok()?,
    })
}
