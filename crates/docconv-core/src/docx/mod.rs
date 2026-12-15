//! DOCX 解析：把 Word 文档读成中间文档模型。

pub mod write;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::error::{Error, Result};
use crate::ir::*;
use crate::ooxml::theme::{themed_attr_color, word_color, Theme};
use crate::ooxml::{toggle, units::*, Node, Package};

pub struct Docx {
    pub doc: FlowDoc,
    pub assets: Vec<AssetData>,
}

pub fn parse(path: &Path) -> Result<Docx> {
    let package = Package::open(path)?;
    parse_package(package)
}

pub fn parse_bytes(data: Vec<u8>) -> Result<Docx> {
    parse_package(Package::from_bytes(data)?)
}

fn parse_package(package: Package) -> Result<Docx> {
    let mut parser = Parser::new(package)?;
    let document = parser
        .package
        .read_xml("word/document.xml")?
        .ok_or(Error::Invalid("Word 文档（缺少 word/document.xml）"))?;
    let body = document
        .child("body")
        .ok_or(Error::Invalid("Word 文档（缺少 w:body）"))?;

    let blocks = parser.parse_blocks(body);
    let page = parser.page.unwrap_or_else(PageSetup::a4);
    let header = std::mem::take(&mut parser.header);
    let footer = std::mem::take(&mut parser.footer);

    Ok(Docx {
        doc: FlowDoc {
            page,
            blocks,
            header,
            footer,
            default_run: parser.styles.default_run.to_ir(),
            default_para: parser.styles.default_para.to_ir(),
            numbering: parser.numbering.to_defs(),
        },
        assets: parser.assets,
    })
}

// ---------------------------------------------------------------- 原始属性

/// 带 `Option` 的属性层：沿样式链逐层覆盖，最后再落成具体值。
#[derive(Debug, Clone, Default)]
struct RawPara {
    align: Option<Align>,
    indent_left: Option<f32>,
    indent_right: Option<f32>,
    first_line: Option<f32>,
    space_before: Option<f32>,
    space_after: Option<f32>,
    line_spacing: Option<LineSpacing>,
    outline_level: Option<u8>,
    numbering: Option<NumberingRef>,
    keep_next: Option<bool>,
    page_break_before: Option<bool>,
    shading: Option<Rgb>,
    left_border: Option<Border>,
}

macro_rules! overlay {
    ($target:ident, $source:ident, $($field:ident),+ $(,)?) => {
        $( if $source.$field.is_some() { $target.$field = $source.$field.clone(); } )+
    };
}

impl RawPara {
    fn apply(&mut self, over: &RawPara) {
        overlay!(
            self,
            over,
            align,
            indent_left,
            indent_right,
            first_line,
            space_before,
            space_after,
            line_spacing,
            outline_level,
            numbering,
            keep_next,
            page_break_before,
            shading,
            left_border,
        );
    }

    fn to_ir(&self) -> ParaProps {
        ParaProps {
            align: self.align.unwrap_or_default(),
            indent_left_pt: self.indent_left.unwrap_or(0.0),
            indent_right_pt: self.indent_right.unwrap_or(0.0),
            first_line_pt: self.first_line.unwrap_or(0.0),
            space_before_pt: self.space_before.unwrap_or(0.0),
            space_after_pt: self.space_after.unwrap_or(0.0),
            line_spacing: self.line_spacing,
            outline_level: self.outline_level,
            numbering: self.numbering,
            keep_next: self.keep_next.unwrap_or(false),
            page_break_before: self.page_break_before.unwrap_or(false),
            shading: self.shading,
            left_border: self.left_border,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct RawRun {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    caps: Option<bool>,
    small_caps: Option<bool>,
    color: Option<Rgb>,
    highlight: Option<Rgb>,
    size_pt: Option<f32>,
    font: Option<String>,
    east_asian_font: Option<String>,
    vert_align: Option<VertAlign>,
    link: Option<String>,
}

impl RawRun {
    fn apply(&mut self, over: &RawRun) {
        overlay!(
            self,
            over,
            bold,
            italic,
            underline,
            strike,
            caps,
            small_caps,
            color,
            highlight,
            size_pt,
            font,
            east_asian_font,
            vert_align,
            link,
        );
    }

    fn to_ir(&self) -> RunProps {
        RunProps {
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            strike: self.strike.unwrap_or(false),
            caps: self.caps.unwrap_or(false),
            small_caps: self.small_caps.unwrap_or(false),
            color: self.color,
            highlight: self.highlight,
            size_pt: self.size_pt,
            font: self.font.clone(),
            east_asian_font: self.east_asian_font.clone(),
            vert_align: self.vert_align,
            link: self.link.clone(),
        }
    }
}

// ---------------------------------------------------------------- 样式表

#[derive(Debug, Default)]
struct StyleDef {
    based_on: Option<String>,
    para: RawPara,
    run: RawRun,
}

#[derive(Debug, Default)]
struct Styles {
    map: HashMap<String, StyleDef>,
    default_para: RawPara,
    default_run: RawRun,
    default_para_style: Option<String>,
}

impl Styles {
    fn parse(root: &Node, theme: &Theme) -> Self {
        let mut styles = Styles::default();

        if let Some(defaults) = root.child("docDefaults") {
            if let Some(rpr) = defaults.path(&["rPrDefault", "rPr"]) {
                parse_rpr(rpr, &mut styles.default_run, theme);
            }
            if let Some(ppr) = defaults.path(&["pPrDefault", "pPr"]) {
                parse_ppr(ppr, &mut styles.default_para, theme);
            }
        }

        for style in root.children_named("style") {
            let Some(id) = style.attr("styleId") else {
                continue;
            };
            let mut def = StyleDef {
                based_on: style
                    .child("basedOn")
                    .and_then(|node| node.val())
                    .map(str::to_owned),
                ..StyleDef::default()
            };
            if let Some(ppr) = style.child("pPr") {
                parse_ppr(ppr, &mut def.para, theme);
            }
            if let Some(rpr) = style.child("rPr") {
                parse_rpr(rpr, &mut def.run, theme);
            }

            let is_default = style
                .attr("default")
                .is_some_and(|v| v == "1" || v == "true");
            if is_default && style.attr("type").unwrap_or("paragraph") == "paragraph" {
                styles.default_para_style = Some(id.to_owned());
            }
            styles.map.insert(id.to_owned(), def);
        }

        styles
    }

    /// 从样式链根部向叶子合并，得到该样式的有效属性。
    fn resolve(&self, style_id: Option<&str>) -> (RawPara, RawRun) {
        let mut chain: Vec<&StyleDef> = Vec::new();
        let mut seen = HashSet::new();
        let mut current = style_id.or(self.default_para_style.as_deref());

        while let Some(id) = current {
            if !seen.insert(id.to_owned()) {
                break;
            }
            let Some(def) = self.map.get(id) else {
                break;
            };
            chain.push(def);
            current = def.based_on.as_deref();
        }

        let mut para = self.default_para.clone();
        let mut run = self.default_run.clone();
        for def in chain.iter().rev() {
            para.apply(&def.para);
            run.apply(&def.run);
        }
        (para, run)
    }
}

fn parse_rpr(node: &Node, out: &mut RawRun, theme: &Theme) {
    out.bold = out
        .bold
        .or(toggle(node.child("b")).or(toggle(node.child("bCs"))));
    out.italic = out
        .italic
        .or(toggle(node.child("i")).or(toggle(node.child("iCs"))));
    out.underline = out
        .underline
        .or_else(|| node.child("u").map(|u| !matches!(u.val(), Some("none"))));
    out.strike = out
        .strike
        .or(toggle(node.child("strike")).or(toggle(node.child("dstrike"))));
    out.caps = out.caps.or(toggle(node.child("caps")));
    out.small_caps = out.small_caps.or(toggle(node.child("smallCaps")));

    if let Some(color) = node
        .child("color")
        .and_then(|color| word_color(color, theme))
    {
        out.color = Some(color);
    }
    if let Some(fill) = node.child("highlight").and_then(|h| h.val()) {
        out.highlight = highlight_color(fill);
    }
    // docx-rs 用底纹（w:shd）写任意 RGB 高亮，这里读回来时也认它。
    if out.highlight.is_none() {
        if let Some(shd) = node.child("shd") {
            out.highlight = themed_attr_color(
                shd,
                theme,
                "themeFill",
                "themeFillTint",
                "themeFillShade",
                "fill",
            );
        }
    }
    if let Some(size) = node.child("sz").and_then(|s| s.val()).and_then(parse_f32) {
        out.size_pt = Some(half_points_to_pt(size));
    }
    if let Some(fonts) = node.child("rFonts") {
        let ascii = fonts
            .attr("asciiTheme")
            .or(fonts.attr("hAnsiTheme"))
            .and_then(|scheme| theme_font_name(theme, scheme))
            .or_else(|| {
                fonts
                    .attr("ascii")
                    .or(fonts.attr("hAnsi"))
                    .map(str::to_owned)
            });
        if let Some(ascii) = ascii {
            out.font = Some(ascii);
        }
        let east = fonts
            .attr("eastAsiaTheme")
            .and_then(|scheme| theme_font_name(theme, scheme))
            .or_else(|| fonts.attr("eastAsia").map(str::to_owned));
        if let Some(east) = east {
            out.east_asian_font = Some(east);
        }
    }
    out.vert_align =
        out.vert_align
            .or_else(|| match node.child("vertAlign").and_then(|v| v.val()) {
                Some("superscript") => Some(VertAlign::Superscript),
                Some("subscript") => Some(VertAlign::Subscript),
                _ => None,
            });
}

fn theme_font_name(theme: &Theme, scheme: &str) -> Option<String> {
    let key = match scheme {
        "majorHAnsi" | "majorAscii" | "majorBidi" => "+mj-lt",
        "minorHAnsi" | "minorAscii" | "minorBidi" => "+mn-lt",
        "majorEastAsia" => "+mj-ea",
        "minorEastAsia" => "+mn-ea",
        _ => return None,
    };
    theme.resolve_font(key)
}

fn parse_ppr(node: &Node, out: &mut RawPara, theme: &Theme) {
    if let Some(align) = node.child("jc").and_then(|jc| jc.val()) {
        out.align = Some(match align {
            "center" => Align::Center,
            "right" | "end" => Align::Right,
            "both" | "distribute" => Align::Justify,
            _ => Align::Left,
        });
    }

    if let Some(ind) = node.child("ind") {
        if let Some(left) = ind.attr("left").or(ind.attr("start")).and_then(parse_f32) {
            out.indent_left = Some(twips_to_pt(left));
        }
        if let Some(right) = ind.attr("right").or(ind.attr("end")).and_then(parse_f32) {
            out.indent_right = Some(twips_to_pt(right));
        }
        if let Some(first) = ind.attr("firstLine").and_then(parse_f32) {
            out.first_line = Some(twips_to_pt(first));
        } else if let Some(hanging) = ind.attr("hanging").and_then(parse_f32) {
            out.first_line = Some(-twips_to_pt(hanging));
        }
    }

    if let Some(spacing) = node.child("spacing") {
        if let Some(before) = spacing.attr("before").and_then(parse_f32) {
            out.space_before = Some(twips_to_pt(before));
        }
        if let Some(after) = spacing.attr("after").and_then(parse_f32) {
            out.space_after = Some(twips_to_pt(after));
        }
        if let Some(line) = spacing.attr("line").and_then(parse_f32) {
            let rule = spacing.attr("lineRule").unwrap_or("auto");
            out.line_spacing = Some(match rule {
                "exact" => LineSpacing::Exact(twips_to_pt(line)),
                "atLeast" => LineSpacing::AtLeast(twips_to_pt(line)),
                _ => LineSpacing::Multiple((line / 240.0).max(0.1)),
            });
        }
    }

    if let Some(level) = node
        .child("outlineLvl")
        .and_then(|l| l.val())
        .and_then(parse_f32)
    {
        out.outline_level = Some((level as u8).saturating_add(1));
    }

    if let Some(num_pr) = node.child("numPr") {
        let num_id = num_pr
            .child("numId")
            .and_then(|n| n.val())
            .and_then(parse_f32);
        let level = num_pr
            .child("ilvl")
            .and_then(|l| l.val())
            .and_then(parse_f32);
        if let Some(num_id) = num_id {
            out.numbering = Some(NumberingRef {
                num_id: num_id as u32,
                level: level.unwrap_or(0.0) as u8,
            });
        }
    }

    out.keep_next = out.keep_next.or(toggle(node.child("keepNext")));
    out.page_break_before = out
        .page_break_before
        .or(toggle(node.child("pageBreakBefore")));

    if let Some(shd) = node.child("shd") {
        if let Some(fill) = themed_attr_color(
            shd,
            theme,
            "themeFill",
            "themeFillTint",
            "themeFillShade",
            "fill",
        ) {
            out.shading = Some(fill);
        }
    }

    if let Some(borders) = node.child("pBdr") {
        if let Some(left) = borders.child("left").or(borders.child("start")) {
            if let Some(border) = parse_border(left, theme) {
                out.left_border = Some(border);
            }
        }
    }
}

fn parse_border(node: &Node, theme: &Theme) -> Option<Border> {
    let style = node.val().unwrap_or("single");
    if style == "none" || style == "nil" {
        return None;
    }
    let width = node
        .attr("sz")
        .and_then(parse_f32)
        .map(eighth_points_to_pt)
        .unwrap_or(0.5)
        .max(0.25);
    let color = themed_attr_color(
        node,
        theme,
        "themeColor",
        "themeTint",
        "themeShade",
        "color",
    )
    .unwrap_or(Rgb { r: 0, g: 0, b: 0 });
    Some(Border {
        width_pt: width,
        color,
    })
}

fn highlight_color(name: &str) -> Option<Rgb> {
    let rgb = match name {
        "yellow" => (0xFF, 0xFF, 0x00),
        "green" => (0x00, 0xFF, 0x00),
        "cyan" => (0x00, 0xFF, 0xFF),
        "magenta" => (0xFF, 0x00, 0xFF),
        "blue" => (0x00, 0x00, 0xFF),
        "red" => (0xFF, 0x00, 0x00),
        "darkBlue" => (0x00, 0x00, 0x80),
        "darkCyan" => (0x00, 0x80, 0x80),
        "darkGreen" => (0x00, 0x80, 0x00),
        "darkMagenta" => (0x80, 0x00, 0x80),
        "darkRed" => (0x80, 0x00, 0x00),
        "darkYellow" => (0x80, 0x80, 0x00),
        "darkGray" => (0x80, 0x80, 0x80),
        "lightGray" => (0xC0, 0xC0, 0xC0),
        "black" => (0x00, 0x00, 0x00),
        "white" => (0xFF, 0xFF, 0xFF),
        _ => return None,
    };
    Some(Rgb {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
    })
}

fn parse_f32(value: &str) -> Option<f32> {
    value.trim().parse().ok()
}

// ---------------------------------------------------------------- 编号

#[derive(Debug, Default)]
struct Numbering {
    /// numId → 已应用 `lvlOverride`/`startOverride` 的列表定义。
    lists: HashMap<u32, ListDef>,
}

impl Numbering {
    fn parse(root: &Node) -> Self {
        let mut numbering = Numbering::default();
        let mut abstracts: HashMap<u32, ListDef> = HashMap::new();

        for abstract_num in root.children_named("abstractNum") {
            let Some(id) = abstract_num.attr("abstractNumId").and_then(parse_f32) else {
                continue;
            };
            let mut list = ListDef::default();
            for level in abstract_num.children_named("lvl") {
                let index = level.attr("ilvl").and_then(parse_f32).unwrap_or(0.0) as usize;
                if list.levels.len() <= index {
                    list.levels.resize(index + 1, LevelDef::default());
                }
                list.levels[index] = parse_level_def(level);
            }
            abstracts.insert(id as u32, list);
        }

        for num in root.children_named("num") {
            let Some(num_id) = num.attr("numId").and_then(parse_f32) else {
                continue;
            };
            let Some(abstract_id) = num
                .child("abstractNumId")
                .and_then(|a| a.val())
                .and_then(parse_f32)
            else {
                continue;
            };
            let Some(mut list) = abstracts.get(&(abstract_id as u32)).cloned() else {
                continue;
            };
            for override_node in num.children_named("lvlOverride") {
                let Some(level) = override_node.attr("ilvl").and_then(parse_f32) else {
                    continue;
                };
                let index = level.max(0.0) as usize;
                if list.levels.len() <= index {
                    list.levels.resize(index + 1, LevelDef::default());
                }
                if let Some(level_node) = override_node.child("lvl") {
                    list.levels[index] = parse_level_def(level_node);
                    // `lvl` 与 `startOverride` 同时存在时，startOverride 优先决定起始值。
                    if let Some(start) = override_node
                        .child("startOverride")
                        .and_then(|start| start.val())
                        .and_then(parse_f32)
                    {
                        list.levels[index].start = start.max(0.0) as u32;
                    }
                } else if let Some(start) = override_node
                    .child("startOverride")
                    .and_then(|start| start.val())
                    .and_then(parse_f32)
                {
                    list.levels[index].start = start.max(0.0) as u32;
                }
            }
            numbering.lists.insert(num_id as u32, list);
        }

        numbering
    }

    fn level(&self, reference: NumberingRef) -> Option<&LevelDef> {
        let list = self.lists.get(&reference.num_id)?;
        list.levels.get(reference.level as usize)
    }

    fn to_defs(&self) -> NumberingDefs {
        NumberingDefs {
            lists: self.lists.clone(),
        }
    }
}

fn parse_level_def(level: &Node) -> LevelDef {
    let format = match level
        .child("numFmt")
        .and_then(|format| format.val())
        .unwrap_or("decimal")
    {
        "bullet" => NumberFormat::Bullet,
        "upperRoman" => NumberFormat::UpperRoman,
        "lowerRoman" => NumberFormat::LowerRoman,
        "upperLetter" => NumberFormat::UpperLetter,
        "lowerLetter" => NumberFormat::LowerLetter,
        "none" => NumberFormat::None,
        _ => NumberFormat::Decimal,
    };
    LevelDef {
        format,
        text: level
            .child("lvlText")
            .and_then(|text| text.val())
            .unwrap_or("%1.")
            .to_owned(),
        start: level
            .child("start")
            .and_then(|start| start.val())
            .and_then(parse_f32)
            .unwrap_or(1.0) as u32,
        indent_left_pt: level
            .path(&["pPr", "ind"])
            .and_then(|ind| ind.attr("left").or(ind.attr("start")))
            .and_then(parse_f32)
            .map(twips_to_pt)
            .unwrap_or(0.0),
        hanging_pt: level
            .path(&["pPr", "ind"])
            .and_then(|ind| ind.attr("hanging"))
            .and_then(parse_f32)
            .map(twips_to_pt)
            .unwrap_or(0.0),
    }
}

// ---------------------------------------------------------------- 正文

struct Parser {
    package: Package,
    theme: Theme,
    styles: Styles,
    numbering: Numbering,
    /// 关系 id → 包内路径（如 `word/media/image1.png`）。
    rels: HashMap<String, String>,
    assets: Vec<AssetData>,
    asset_index: HashMap<String, usize>,
    page: Option<PageSetup>,
    header: Vec<Block>,
    footer: Vec<Block>,
    /// 正在解析页眉/页脚部件：忽略其中的 `sectPr`，避免改动页面设置。
    in_auxiliary: bool,
}

impl Parser {
    fn new(mut package: Package) -> Result<Self> {
        let theme = package
            .read_xml("word/theme/theme1.xml")?
            .map(|root| Theme::parse(&root))
            .unwrap_or_default();
        let styles = match package.read_xml("word/styles.xml")? {
            Some(root) => Styles::parse(&root, &theme),
            None => Styles::default(),
        };
        let numbering = match package.read_xml("word/numbering.xml")? {
            Some(root) => Numbering::parse(&root),
            None => Numbering::default(),
        };

        let rels = collect_rels(&mut package, "word/document.xml")?;

        Ok(Self {
            package,
            theme,
            styles,
            numbering,
            rels,
            assets: Vec::new(),
            asset_index: HashMap::new(),
            page: None,
            header: Vec::new(),
            footer: Vec::new(),
            in_auxiliary: false,
        })
    }

    fn parse_blocks(&mut self, parent: &Node) -> Vec<Block> {
        let mut blocks = Vec::new();
        for child in &parent.children {
            match child.name.as_str() {
                "p" => {
                    if let Some(block) = self.parse_para(child) {
                        blocks.push(block);
                    }
                }
                "tbl" => blocks.push(self.parse_table(child)),
                "sdt" => {
                    if let Some(content) = child.child("sdtContent") {
                        blocks.extend(self.parse_blocks(content));
                    }
                }
                "AlternateContent" => {
                    let branch = child.child("Choice").or(child.child("Fallback"));
                    if let Some(branch) = branch {
                        blocks.extend(self.parse_blocks(branch));
                    }
                }
                "sectPr" if !self.in_auxiliary => self.parse_sect_pr(child),
                _ => {}
            }
        }
        blocks
    }

    fn parse_sect_pr(&mut self, sect: &Node) {
        let mut page = self.page.unwrap_or_else(PageSetup::a4);
        if let Some(size) = sect.child("pgSz") {
            if let Some(width) = size.attr("w").and_then(parse_f32) {
                page.width_pt = twips_to_pt(width);
            }
            if let Some(height) = size.attr("h").and_then(parse_f32) {
                page.height_pt = twips_to_pt(height);
            }
        }
        if let Some(margin) = sect.child("pgMar") {
            if let Some(value) = margin.attr("top").and_then(parse_f32) {
                page.margin_top_pt = twips_to_pt(value);
            }
            if let Some(value) = margin.attr("right").and_then(parse_f32) {
                page.margin_right_pt = twips_to_pt(value);
            }
            if let Some(value) = margin.attr("bottom").and_then(parse_f32) {
                page.margin_bottom_pt = twips_to_pt(value);
            }
            if let Some(value) = margin.attr("left").and_then(parse_f32) {
                page.margin_left_pt = twips_to_pt(value);
            }
            if let Some(value) = margin.attr("header").and_then(parse_f32) {
                page.header_pt = twips_to_pt(value);
            }
            if let Some(value) = margin.attr("footer").and_then(parse_f32) {
                page.footer_pt = twips_to_pt(value);
            }
        }
        self.page = Some(page);

        if !self.in_auxiliary {
            if let Some(part) = self.reference_part(sect, "headerReference") {
                self.header = self.parse_part_blocks(&part);
            }
            if let Some(part) = self.reference_part(sect, "footerReference") {
                self.footer = self.parse_part_blocks(&part);
            }
        }
    }

    fn reference_part(&self, sect: &Node, element: &str) -> Option<String> {
        let references: Vec<&Node> = sect.children_named(element).collect();
        let reference = references
            .iter()
            .find(|node| node.attr("type").is_none_or(|kind| kind == "default"))
            .or_else(|| references.first())?;
        let id = reference.attr("r:id").or_else(|| reference.attr("id"))?;
        self.rels.get(id).cloned()
    }

    fn parse_part_blocks(&mut self, part: &str) -> Vec<Block> {
        let Ok(Some(root)) = self.package.read_xml(part) else {
            return Vec::new();
        };
        let rels = collect_rels(&mut self.package, part).unwrap_or_default();
        let previous_rels = std::mem::replace(&mut self.rels, rels);
        let previous_auxiliary = std::mem::replace(&mut self.in_auxiliary, true);
        let blocks = self.parse_blocks(&root);
        self.in_auxiliary = previous_auxiliary;
        self.rels = previous_rels;
        blocks
    }

    fn parse_para(&mut self, node: &Node) -> Option<Block> {
        let ppr = node.child("pPr");
        if !self.in_auxiliary {
            if let Some(sect) = ppr.and_then(|ppr| ppr.child("sectPr")) {
                self.parse_sect_pr(sect);
            }
        }

        let style_id = ppr
            .and_then(|ppr| ppr.child("pStyle"))
            .and_then(|style| style.val());
        let (mut raw_para, raw_run) = self.styles.resolve(style_id);

        if let Some(ppr) = ppr {
            let mut direct = RawPara::default();
            parse_ppr(ppr, &mut direct, &self.theme);
            raw_para.apply(&direct);
        }

        // 列表层级上的缩进属于编号定义的一部分，段落没有显式缩进时采用它。
        if let Some(reference) = raw_para.numbering {
            if let Some(level) = self.numbering.level(reference) {
                if raw_para.indent_left.is_none() && level.indent_left_pt > 0.0 {
                    raw_para.indent_left = Some(level.indent_left_pt);
                }
                if raw_para.first_line.is_none() && level.hanging_pt > 0.0 {
                    raw_para.first_line = Some(-level.hanging_pt);
                }
            }
        }

        let props = raw_para.to_ir();
        let mut inlines = Vec::new();
        self.parse_inlines(node, &raw_run, None, &mut inlines);

        Some(Block::Para(Para { props, inlines }))
    }

    fn parse_inlines(
        &mut self,
        parent: &Node,
        base_run: &RawRun,
        link: Option<&str>,
        out: &mut Vec<Inline>,
    ) {
        for child in &parent.children {
            match child.name.as_str() {
                "r" => self.parse_run(child, base_run, link, out),
                "hyperlink" => {
                    let target = child
                        .attr("r:id")
                        .and_then(|id| self.rels.get(id))
                        .cloned()
                        .or_else(|| child.attr("anchor").map(|anchor| format!("#{anchor}")));
                    self.parse_inlines(child, base_run, target.as_deref(), out);
                }
                "ins" | "smartTag" | "fldSimple" | "sdtContent" => {
                    self.parse_inlines(child, base_run, link, out);
                }
                "oMath" | "oMathPara" => {
                    let source = math_source(child);
                    if !source.trim().is_empty() {
                        out.push(Inline::Math(source));
                    }
                }
                "sdt" => {
                    if let Some(content) = child.child("sdtContent") {
                        self.parse_inlines(content, base_run, link, out);
                    }
                }
                "AlternateContent" => {
                    if let Some(branch) = child.child("Choice").or(child.child("Fallback")) {
                        self.parse_inlines(branch, base_run, link, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_run(
        &mut self,
        node: &Node,
        base_run: &RawRun,
        link: Option<&str>,
        out: &mut Vec<Inline>,
    ) {
        let mut props = base_run.clone();

        if let Some(rpr) = node.child("rPr") {
            if let Some(char_style) = rpr.child("rStyle").and_then(|style| style.val()) {
                let (_, style_run) = self.styles.resolve(Some(char_style));
                props.apply(&style_run);
            }
            let mut direct = RawRun::default();
            parse_rpr(rpr, &mut direct, &self.theme);
            props.apply(&direct);
        }

        if let Some(link) = link {
            props.link = Some(link.to_owned());
        }
        let props = props.to_ir();

        for child in &node.children {
            match child.name.as_str() {
                "t" => out.push(Inline::Text {
                    text: child.text.clone(),
                    props: props.clone(),
                }),
                "br" => {
                    if child.attr("type") == Some("page") {
                        out.push(Inline::PageBreak);
                    } else {
                        out.push(Inline::LineBreak);
                    }
                }
                "tab" => out.push(Inline::Tab),
                "noBreakHyphen" => out.push(Inline::Text {
                    text: "-".into(),
                    props: props.clone(),
                }),
                "drawing" => {
                    if let Some(image) = self.parse_drawing(child) {
                        out.push(Inline::Image(image));
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_drawing(&mut self, drawing: &Node) -> Option<ImageRef> {
        let container = drawing.child("inline").or(drawing.child("anchor"))?;
        let extent = container.child("extent");
        let width_pt = extent
            .and_then(|node| node.attr("cx"))
            .and_then(|value| value.parse::<f64>().ok())
            .map(emu_to_pt);
        let height_pt = extent
            .and_then(|node| node.attr("cy"))
            .and_then(|value| value.parse::<f64>().ok())
            .map(emu_to_pt);

        let mut blips = Vec::new();
        container.descendants("blip", &mut blips);
        let embed_id = blips
            .iter()
            .find_map(|blip| blip.attr("r:embed").or(blip.attr("r:link")))?;
        let target = self.rels.get(embed_id)?.clone();

        let asset = self.load_asset(&target)?;
        Some(ImageRef {
            asset,
            width_pt,
            height_pt,
        })
    }

    /// 把包内图片登记为资源，返回资源下标（同一张图只登记一次）。
    fn load_asset(&mut self, target: &str) -> Option<usize> {
        if let Some(index) = self.asset_index.get(target) {
            return Some(*index);
        }
        let data = self.package.read(target).ok()??;
        let extension = Path::new(target)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let index = self.assets.len();
        self.assets.push(AssetData {
            path: format!("img/{index}.{extension}"),
            data,
        });
        self.asset_index.insert(target.to_owned(), index);
        Some(index)
    }

    fn parse_table(&mut self, node: &Node) -> Block {
        let mut table = Table::default();

        if let Some(props) = node.child("tblPr") {
            if let Some(indent) = props.child("tblInd").and_then(|ind| ind.attr("w")) {
                if let Some(value) = parse_f32(indent) {
                    table.indent_left_pt = twips_to_pt(value);
                }
            }
        }

        if let Some(grid) = node.child("tblGrid") {
            table.grid = grid
                .children_named("gridCol")
                .filter_map(|col| col.attr("w").and_then(parse_f32))
                .map(twips_to_pt)
                .collect();
        }

        let table_borders = node
            .child("tblPr")
            .and_then(|props| props.child("tblBorders"))
            .map(|borders| parse_borders(borders, &self.theme));

        for row_node in node.children_named("tr") {
            let mut row = Row::default();
            if let Some(props) = row_node.child("trPr") {
                row.is_header = toggle(props.child("tblHeader")).unwrap_or(false);
                if let Some(height) = props.child("trHeight") {
                    row.height_pt = height
                        .attr("val")
                        .and_then(parse_f32)
                        .map(twips_to_pt);
                    row.height_rule = match height.attr("hRule") {
                        Some("exact") => RowHeightRule::Exact,
                        Some("atLeast") | Some("atleast") => RowHeightRule::AtLeast,
                        _ => RowHeightRule::Auto,
                    };
                }
            }

            for cell_node in row_node.children_named("tc") {
                let mut cell = Cell::default();
                if let Some(props) = cell_node.child("tcPr") {
                    cell.grid_span = props
                        .child("gridSpan")
                        .and_then(|span| span.val())
                        .and_then(parse_f32)
                        .map(|value| value.max(1.0) as u16)
                        .unwrap_or(1);
                    cell.v_merge = match props.child("vMerge") {
                        None => VMerge::None,
                        Some(node) => match node.val() {
                            Some("restart") => VMerge::Restart,
                            _ => VMerge::Continue,
                        },
                    };
                    cell.shading = props.child("shd").and_then(|shd| {
                        themed_attr_color(
                            shd,
                            &self.theme,
                            "themeFill",
                            "themeFillTint",
                            "themeFillShade",
                            "fill",
                        )
                    });
                    cell.valign = match props.child("vAlign").and_then(|v| v.val()) {
                        Some("center") => VAlign::Center,
                        Some("bottom") => VAlign::Bottom,
                        _ => VAlign::Top,
                    };
                    if let Some(borders) = props.child("tcBorders") {
                        cell.borders = parse_borders(borders, &self.theme);
                    }
                }
                if cell.borders.is_empty() {
                    if let Some(borders) = table_borders {
                        cell.borders = borders;
                    }
                }

                cell.blocks = self.parse_blocks(cell_node);
                row.cells.push(cell);
            }

            table.rows.push(row);
        }

        Block::Table(table)
    }
}

fn parse_borders(node: &Node, theme: &Theme) -> CellBorders {
    CellBorders {
        top: node
            .child("top")
            .and_then(|border| parse_border(border, theme)),
        right: node
            .child("right")
            .or(node.child("end"))
            .and_then(|border| parse_border(border, theme)),
        bottom: node
            .child("bottom")
            .and_then(|border| parse_border(border, theme)),
        left: node
            .child("left")
            .or(node.child("start"))
            .and_then(|border| parse_border(border, theme)),
    }
}

/// 读取某个部件的关系：`id → 包内目标路径`。
fn collect_rels(package: &mut Package, part: &str) -> Result<HashMap<String, String>> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let rels_path = if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    };
    let mut rels = HashMap::new();
    for (id, target, external) in package.relationships_with_mode(&rels_path)? {
        // 外部关系（超链接等）的 Target 是完整 URL，不能被当成包内路径拼接。
        let resolved = if external {
            target
        } else if let Some(absolute) = target.strip_prefix('/') {
            normalize_package_path(absolute)
        } else if dir.is_empty() {
            normalize_package_path(&target)
        } else {
            normalize_package_path(&format!("{dir}/{target}"))
        };
        rels.insert(id, resolved);
    }
    Ok(rels)
}

fn normalize_package_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    segments.join("/")
}

// ---------------------------------------------------------------- 公式

/// OMML（Office Math）→ Typst 数学标记。只覆盖常见结构，未知元素退化为其中的文字。
fn math_source(node: &Node) -> String {
    let mut out = String::new();
    for child in &node.children {
        let part = math_child(child);
        if part.is_empty() {
            continue;
        }
        // 相邻片段之间留空格，否则 `m` 与 `c` 会被拼成一个标识符。
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&part);
    }
    out
}

fn math_part(node: &Node, name: &str) -> String {
    node.child(name).map(math_source).unwrap_or_default()
}

/// 给基式挂上下标；基式为空时只保留脚本，避免生成非法标记。
fn math_scripts(base: &str, sub: &str, sup: &str) -> String {
    let has_sub = !sub.trim().is_empty();
    let has_sup = !sup.trim().is_empty();
    if base.trim().is_empty() {
        return match (has_sub, has_sup) {
            (true, _) => sub.to_owned(),
            (false, true) => sup.to_owned(),
            (false, false) => String::new(),
        };
    }

    let mut out = base.to_owned();
    if has_sub {
        out.push_str(&format!("_({sub})"));
    }
    if has_sup {
        out.push_str(&format!("^({sup})"));
    }
    out
}

fn math_child(node: &Node) -> String {
    match node.name.as_str() {
        // 属性节点不带内容。
        name if name.ends_with("Pr") => String::new(),
        "r" => node
            .children_named("t")
            .map(|text| math_escape(&text.text))
            .collect(),
        "t" => math_escape(&node.text),
        "sSup" => math_scripts(&math_part(node, "e"), "", &math_part(node, "sup")),
        "sSub" => math_scripts(&math_part(node, "e"), &math_part(node, "sub"), ""),
        "sSubSup" => math_scripts(
            &math_part(node, "e"),
            &math_part(node, "sub"),
            &math_part(node, "sup"),
        ),
        "sPre" => {
            let base = math_part(node, "e");
            let scripts = math_scripts("", &math_part(node, "sub"), &math_part(node, "sup"));
            if scripts.is_empty() {
                base
            } else {
                format!("{scripts} {base}")
            }
        }
        "f" => {
            let numerator = math_part(node, "num");
            let denominator = math_part(node, "den");
            match (numerator.trim().is_empty(), denominator.trim().is_empty()) {
                (true, true) => String::new(),
                (true, false) => denominator,
                (false, true) => numerator,
                (false, false) => format!("frac({numerator}, {denominator})"),
            }
        }
        "rad" => {
            let degree = math_part(node, "deg");
            let body = math_part(node, "e");
            if body.trim().is_empty() {
                String::new()
            } else if degree.trim().is_empty() {
                format!("sqrt({body})")
            } else {
                format!("sqrt({degree}, {body})")
            }
        }
        "d" => {
            let props = node.child("dPr");
            let begin = props
                .and_then(|props| props.child("begChr"))
                .and_then(|chr| chr.val())
                .unwrap_or("(");
            let end = props
                .and_then(|props| props.child("endChr"))
                .and_then(|chr| chr.val())
                .unwrap_or(")");
            let items: Vec<String> = node.children_named("e").map(math_source).collect();
            format!(
                "{}{}{}",
                math_delimiter(begin),
                items.join(", "),
                math_delimiter(end)
            )
        }
        "nary" => {
            let operator = node
                .path(&["naryPr", "chr"])
                .and_then(|chr| chr.val())
                .unwrap_or("∑");
            let name = match operator {
                "∫" | "∬" | "∭" => "integral",
                "∏" => "product",
                _ => "sum",
            };
            let mut out = name.to_owned();
            let sub = math_part(node, "sub");
            let sup = math_part(node, "sup");
            if !sub.trim().is_empty() {
                out.push_str(&format!("_({sub})"));
            }
            if !sup.trim().is_empty() {
                out.push_str(&format!("^({sup})"));
            }
            out.push(' ');
            out.push_str(&math_part(node, "e"));
            out
        }
        "func" => {
            let name = node.child("fName").map(math_raw_text).unwrap_or_default();
            let head = math_function_head(name.trim());
            format!("{head}({})", math_part(node, "e"))
        }
        "limLow" => math_scripts(&math_part(node, "e"), &math_part(node, "lim"), ""),
        "limUpp" => math_scripts(&math_part(node, "e"), "", &math_part(node, "lim")),
        "bar" => {
            let body = math_part(node, "e");
            match node.path(&["barPr", "pos"]).and_then(|pos| pos.val()) {
                Some("bot") => format!("underline({body})"),
                _ => format!("overline({body})"),
            }
        }
        "acc" => {
            let body = math_part(node, "e");
            match node.path(&["accPr", "chr"]).and_then(|chr| chr.val()) {
                Some("̃") | Some("~") => format!("tilde({body})"),
                Some("̄") | Some("-") => format!("overline({body})"),
                _ => format!("hat({body})"),
            }
        }
        "groupChr" => {
            let body = math_part(node, "e");
            match node.path(&["groupChrPr", "chr"]).and_then(|chr| chr.val()) {
                Some("⏞") => format!("overline({body})"),
                _ => format!("underline({body})"),
            }
        }
        "m" => {
            let rows: Vec<String> = node
                .children_named("mr")
                .map(|row| {
                    row.children_named("e")
                        .map(math_source)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .collect();
            format!("mat({})", rows.join("; "))
        }
        "eqArr" => {
            let rows: Vec<String> = node.children_named("e").map(math_source).collect();
            format!("cases({})", rows.join(", "))
        }
        _ => math_source(node),
    }
}

/// 数学模式里可以直接写的字符；其余一律包成字符串字面量，避免编译失败。
fn math_safe(ch: char) -> bool {
    if ch.is_ascii_alphanumeric() || ('\u{0370}'..='\u{03FF}').contains(&ch) {
        return true;
    }
    matches!(
        ch,
        ' ' | '='
            | '+'
            | '-'
            | '/'
            | '('
            | ')'
            | '['
            | ']'
            | '|'
            | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '.'
            | '<'
            | '>'
            | '≤'
            | '≥'
            | '≠'
            | '≈'
            | '≡'
            | '±'
            | '×'
            | '÷'
            | '→'
            | '←'
            | '↔'
            | '⇒'
            | '∞'
            | '∂'
            | '∑'
            | '∏'
            | '∫'
            | '√'
            | '°'
            | '′'
            | '″'
            | '…'
            | '∈'
            | '∉'
            | '⊂'
            | '⊃'
            | '∪'
            | '∩'
            | '∧'
            | '∨'
            | '¬'
            | '∀'
            | '∃'
            | 'ℝ'
            | 'ℕ'
            | 'ℤ'
            | 'ℚ'
            | 'ℂ'
    )
}

/// Typst 预定义的运算符名，直接输出就是正体运算符。
const MATH_OPS: &[&str] = &[
    "arccos", "arcsin", "arctan", "arg", "cos", "cosh", "cot", "coth", "csc", "csch", "ctg", "deg",
    "det", "dim", "exp", "gcd", "lcm", "hom", "id", "im", "inf", "ker", "lg", "lim", "liminf",
    "limsup", "ln", "log", "max", "min", "mod", "Pr", "sec", "sech", "sin", "sinc", "sinh", "sup",
    "tan", "tanh", "tg", "tr",
];

fn math_escape(text: &str) -> String {
    let mut out = String::new();
    let mut literal = String::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_alphabetic() {
            math_flush(&mut out, &mut literal);
            word.push(ch);
        } else {
            math_flush_word(&mut out, &mut word);
            if math_safe(ch) {
                math_flush(&mut out, &mut literal);
                out.push(ch);
            } else {
                literal.push(ch);
            }
        }
    }
    math_flush_word(&mut out, &mut word);
    math_flush(&mut out, &mut literal);
    out
}

/// 连续的字母在数学模式里会被当成一个标识符，多字母必须包起来。
fn math_flush_word(out: &mut String, word: &mut String) {
    if word.is_empty() {
        return;
    }
    let text = std::mem::take(word);
    let single_safe =
        text.chars().count() == 1 && math_safe(text.chars().next().unwrap_or_default());
    if MATH_OPS.contains(&text.as_str()) || single_safe {
        out.push_str(&text);
    } else if text.chars().all(|ch| ch.is_ascii_alphabetic()) {
        out.push_str(&format!("italic({})", math_string(&text)));
    } else {
        out.push_str(&math_string(&text));
    }
}

fn math_flush(out: &mut String, literal: &mut String) {
    if literal.is_empty() {
        return;
    }
    out.push_str(&math_string(literal));
    literal.clear();
}

/// 可以直接写在数学模式里的分隔符；花括号要转义，其余原样输出。
const MATH_DELIMITERS: &[char] = &[
    '(', ')', '[', ']', '|', '‖', '⌈', '⌉', '⌊', '⌋', '⟨', '⟩', '⟦', '⟧', '⦃', '⦄',
];

fn math_delimiter(text: &str) -> String {
    match text {
        "" => String::new(),
        "{" => "\\{".to_owned(),
        "}" => "\\}".to_owned(),
        other if other.chars().all(|ch| MATH_DELIMITERS.contains(&ch)) => other.to_owned(),
        other => math_string(other),
    }
}

/// `func` 元素里的函数名，输出成可以后接括号的形式。
fn math_function_head(name: &str) -> String {
    if name.is_empty() {
        String::new()
    } else if MATH_OPS.contains(&name) {
        name.to_owned()
    } else if name.chars().count() == 1 && name.chars().all(|ch| ch.is_ascii_alphabetic()) {
        format!("italic({})", math_string(name))
    } else {
        format!("op({})", math_string(name))
    }
}

/// 收集节点及其后代的全部文字。
fn math_raw_text(node: &Node) -> String {
    let mut out = node.text.clone();
    for child in &node.children {
        out.push_str(&math_raw_text(child));
    }
    out
}

fn math_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}
