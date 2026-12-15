//! PPTX 解析：把演示文稿读成绝对定位的幻灯片模型。
//!
//! 形状坐标来自 `a:xfrm`；占位符没有坐标时沿版式、母版逐级回退。
//! 文字样式沿「母版 txStyles → 版式 lstStyle → 形状 lstStyle → 段落 → 文字」叠加。

use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::ir::*;
use crate::ooxml::{parse_color, toggle, units::emu_to_pt, Node, Package};

pub struct Pptx {
    pub doc: SlideDoc,
    pub assets: Vec<AssetData>,
}

pub fn parse(path: &Path) -> Result<Pptx> {
    parse_package(Package::open(path)?)
}

pub fn parse_bytes(data: Vec<u8>) -> Result<Pptx> {
    parse_package(Package::from_bytes(data)?)
}

fn parse_package(mut package: Package) -> Result<Pptx> {
    let presentation = package
        .read_xml("ppt/presentation.xml")?
        .ok_or(Error::Invalid(
            "PowerPoint 演示文稿（缺少 ppt/presentation.xml）",
        ))?;
    let rels: HashMap<String, String> = package
        .relationships("ppt/_rels/presentation.xml.rels")?
        .into_iter()
        .map(|(id, target)| (id, resolve_part("ppt", &target)))
        .collect();

    let page = match presentation.child("sldSz") {
        Some(node) => PageSetup {
            width_pt: node.attr("cx").and_then(parse_f64).map_or(720.0, emu_to_pt),
            height_pt: node.attr("cy").and_then(parse_f64).map_or(540.0, emu_to_pt),
            ..PageSetup::default()
        },
        None => PageSetup {
            width_pt: 720.0,
            height_pt: 540.0,
            ..PageSetup::default()
        },
    };

    let theme = match package
        .names()
        .into_iter()
        .find(|name| name.starts_with("ppt/theme/"))
    {
        Some(name) => package
            .read_xml(&name)?
            .map(|root| Theme::parse(&root))
            .unwrap_or_default(),
        None => Theme::default(),
    };

    let slide_parts: Vec<String> = presentation
        .child("sldIdLst")
        .map(|node| {
            node.children_named("sldId")
                .filter_map(|slide| {
                    let id = slide.attr("r:id")?;
                    rels.get(id).cloned()
                })
                .collect()
        })
        .unwrap_or_default();

    let mut ctx = Context {
        theme,
        assets: Vec::new(),
        numbering: NumberingDefs::default(),
        next_num_id: 1,
    };

    let mut slides = Vec::new();
    for part in &slide_parts {
        let Some(xml) = package.read_xml(part)? else {
            continue;
        };
        let slide_rels: HashMap<String, String> = package
            .relationships(&rels_part(part))?
            .into_iter()
            .map(|(id, target)| (id, resolve_part(parent_of(part), &target)))
            .collect();
        let ancestors = load_ancestors(&mut package, &slide_rels, &ctx.theme)?;
        let slide = ctx.parse_slide(&mut package, &xml, &slide_rels, ancestors.as_ref())?;
        slides.push(slide);
    }

    if slides.is_empty() {
        return Err(Error::Invalid("PowerPoint 演示文稿（没有可转换的幻灯片）"));
    }

    let default_run = ctx.theme.default_run();
    Ok(Pptx {
        doc: SlideDoc {
            page,
            slides,
            default_run,
            numbering: ctx.numbering,
        },
        assets: ctx.assets,
    })
}

fn parse_f64(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok()
}

/// 把相对目标（`../media/image1.png`）按所在目录解析成包内路径。
fn resolve_part(base: &str, target: &str) -> String {
    if target.starts_with('/') {
        return target.trim_start_matches('/').to_owned();
    }
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for segment in target.split('/') {
        match segment {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn parent_of(part: &str) -> &str {
    part.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn rels_part(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((parent, name)) => format!("{parent}/_rels/{name}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

// ---------------------------------------------------------------- 主题

#[derive(Debug, Default)]
struct Theme {
    colors: HashMap<String, Rgb>,
    major_font: Option<String>,
    minor_font: Option<String>,
    major_ea: Option<String>,
    minor_ea: Option<String>,
}

impl Theme {
    fn parse(root: &Node) -> Self {
        let mut theme = Self::default();
        let Some(elements) = root.child("themeElements") else {
            return theme;
        };

        if let Some(scheme) = elements.child("clrScheme") {
            for entry in &scheme.children {
                let color = entry
                    .child("srgbClr")
                    .and_then(|node| node.attr("val"))
                    .and_then(parse_color)
                    .or_else(|| {
                        entry
                            .child("sysClr")
                            .and_then(|node| node.attr("lastClr"))
                            .and_then(parse_color)
                    });
                if let Some(color) = color {
                    theme.colors.insert(entry.name.clone(), color);
                }
            }
        }

        if let Some(scheme) = elements.child("fontScheme") {
            let font = |group: &str, kind: &str| {
                scheme
                    .path(&[group, kind])
                    .and_then(|node| node.attr("typeface"))
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
            };
            theme.major_font = font("majorFont", "latin");
            theme.minor_font = font("minorFont", "latin");
            theme.major_ea = font("majorFont", "ea");
            theme.minor_ea = font("minorFont", "ea");
        }
        theme
    }

    fn scheme_color(&self, name: &str) -> Option<Rgb> {
        // 主题里的 dk1/lt1 在版式里常写成 tx1/bg1。
        let alias = match name {
            "tx1" => "dk1",
            "tx2" => "dk2",
            "bg1" => "lt1",
            "bg2" => "lt2",
            other => other,
        };
        self.colors.get(alias).copied()
    }

    fn default_run(&self) -> RunProps {
        RunProps {
            size_pt: Some(18.0),
            font: self.minor_font.clone(),
            east_asian_font: self.minor_ea.clone(),
            ..RunProps::default()
        }
    }

    /// 主题字体引用（`+mj-lt`、`+mn-ea`…）换成实际字体名。
    fn resolve_font(&self, name: &str) -> Option<String> {
        match name {
            "+mj-lt" => self.major_font.clone(),
            "+mj-ea" => self.major_ea.clone(),
            "+mn-lt" => self.minor_font.clone(),
            "+mn-ea" => self.minor_ea.clone(),
            other => Some(other.to_owned()),
        }
    }
}

/// 解析 `a:srgbClr` / `a:schemeClr` / `a:sysClr` 及其明暗修饰。
fn color_node(node: &Node, theme: &Theme) -> Option<Rgb> {
    let base = match node.name.as_str() {
        "srgbClr" => node.attr("val").and_then(parse_color),
        "schemeClr" => node.attr("val").and_then(|name| theme.scheme_color(name)),
        "sysClr" => node
            .attr("lastClr")
            .and_then(parse_color)
            .or_else(|| node.attr("val").and_then(parse_color)),
        _ => None,
    }?;
    Some(apply_modifiers(base, node))
}

fn apply_modifiers(mut color: Rgb, node: &Node) -> Rgb {
    for child in &node.children {
        let Some(value) = child.attr("val").and_then(parse_f64) else {
            continue;
        };
        let value = value as f32 / 100_000.0;
        match child.name.as_str() {
            "tint" => {
                color = Rgb {
                    r: lerp(255.0, color.r as f32, value),
                    g: lerp(255.0, color.g as f32, value),
                    b: lerp(255.0, color.b as f32, value),
                }
            }
            "shade" => {
                color = Rgb {
                    r: (color.r as f32 * value) as u8,
                    g: (color.g as f32 * value) as u8,
                    b: (color.b as f32 * value) as u8,
                }
            }
            "lumMod" | "lumOff" => {
                let (hue, saturation, mut lightness) = rgb_to_hsl(color);
                if child.name == "lumMod" {
                    lightness *= value;
                } else {
                    lightness += value;
                }
                color = hsl_to_rgb(hue, saturation, lightness.clamp(0.0, 1.0));
            }
            _ => {}
        }
    }
    color
}

fn lerp(from: f32, to: f32, t: f32) -> u8 {
    (from + (to - from) * t).clamp(0.0, 255.0) as u8
}

fn rgb_to_hsl(color: Rgb) -> (f32, f32, f32) {
    let r = color.r as f32 / 255.0;
    let g = color.g as f32 / 255.0;
    let b = color.b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, lightness);
    }
    let delta = max - min;
    let saturation = if lightness > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let hue = if (max - r).abs() < f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (hue / 6.0, saturation, lightness)
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> Rgb {
    if saturation.abs() < f32::EPSILON {
        let value = (lightness * 255.0) as u8;
        return Rgb {
            r: value,
            g: value,
            b: value,
        };
    }
    let q = if lightness < 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let p = 2.0 * lightness - q;
    let channel = |offset: f32| {
        let t = (hue + offset).rem_euclid(1.0);
        let value = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (value * 255.0).clamp(0.0, 255.0) as u8
    };
    Rgb {
        r: channel(1.0 / 3.0),
        g: channel(0.0),
        b: channel(-1.0 / 3.0),
    }
}

/// 容器里的纯色填充。
fn solid_fill(container: Option<&Node>, theme: &Theme) -> Option<Rgb> {
    let fill = container?.child("solidFill")?;
    fill.children
        .first()
        .and_then(|node| color_node(node, theme))
}

fn stroke_of(line: Option<&Node>, theme: &Theme) -> Option<Border> {
    let line = line?;
    if line.child("noFill").is_some() {
        return None;
    }
    Some(Border {
        width_pt: line
            .attr("w")
            .and_then(parse_f64)
            .map_or(0.75, emu_to_pt)
            .max(0.25),
        color: solid_fill(Some(line), theme).unwrap_or_default(),
    })
}

fn line_stroke(container: Option<&Node>, theme: &Theme) -> Option<Border> {
    stroke_of(container?.child("ln"), theme)
}

// ---------------------------------------------------------------- 文字样式

#[derive(Debug, Clone, Default)]
struct RawRun {
    size_pt: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<Rgb>,
    font: Option<String>,
    east_asian_font: Option<String>,
}

impl RawRun {
    fn parse(node: &Node, theme: &Theme) -> Self {
        let typeface = |kind: &str| {
            node.child(kind)
                .and_then(|child| child.attr("typeface"))
                .filter(|name| !name.is_empty())
                .and_then(|name| theme.resolve_font(name))
        };
        Self {
            size_pt: node
                .attr("sz")
                .and_then(parse_f64)
                .map(|value| (value / 100.0) as f32),
            bold: toggle(node.child("b")).or_else(|| attr_toggle(node, "b")),
            italic: toggle(node.child("i")).or_else(|| attr_toggle(node, "i")),
            underline: node
                .child("u")
                .map(|child| child.attr("val") != Some("none")),
            strike: node
                .child("strike")
                .map(|child| child.attr("val") != Some("noStrike")),
            color: solid_fill(Some(node), theme),
            font: typeface("latin"),
            east_asian_font: typeface("ea"),
        }
    }

    fn overlay(&mut self, over: &RawRun) {
        if over.size_pt.is_some() {
            self.size_pt = over.size_pt;
        }
        if over.bold.is_some() {
            self.bold = over.bold;
        }
        if over.italic.is_some() {
            self.italic = over.italic;
        }
        if over.underline.is_some() {
            self.underline = over.underline;
        }
        if over.strike.is_some() {
            self.strike = over.strike;
        }
        if over.color.is_some() {
            self.color = over.color;
        }
        if over.font.is_some() {
            self.font = over.font.clone();
        }
        if over.east_asian_font.is_some() {
            self.east_asian_font = over.east_asian_font.clone();
        }
    }

    fn to_ir(&self, default: &RunProps) -> RunProps {
        RunProps {
            bold: self.bold.unwrap_or(default.bold),
            italic: self.italic.unwrap_or(default.italic),
            underline: self.underline.unwrap_or(default.underline),
            strike: self.strike.unwrap_or(default.strike),
            color: self.color.or(default.color),
            size_pt: self.size_pt.or(default.size_pt),
            font: self.font.clone().or_else(|| default.font.clone()),
            east_asian_font: self
                .east_asian_font
                .clone()
                .or_else(|| default.east_asian_font.clone()),
            ..RunProps::default()
        }
    }
}

fn attr_toggle(node: &Node, key: &str) -> Option<bool> {
    node.attr(key).map(|value| value != "0" && value != "false")
}

#[derive(Debug, Clone)]
enum Bullet {
    None,
    Char(String),
    Number { format: NumberFormat, text: String },
}

#[derive(Debug, Clone, Default)]
struct RawPara {
    align: Option<Align>,
    indent_left_pt: Option<f32>,
    /// 正数是首行缩进，负数是悬挂缩进。
    first_line_pt: Option<f32>,
    space_before_pt: Option<f32>,
    line_spacing: Option<LineSpacing>,
    bullet: Option<Bullet>,
}

impl RawPara {
    fn parse(node: &Node) -> Self {
        let mut raw = Self {
            align: node.attr("algn").and_then(parse_align),
            indent_left_pt: node.attr("marL").and_then(parse_f64).map(emu_to_pt),
            first_line_pt: node.attr("indent").and_then(parse_f64).map(emu_to_pt),
            ..Self::default()
        };

        for child in &node.children {
            match child.name.as_str() {
                "lnSpc" => {
                    if let Some(percent) = child.child("spcPct").and_then(|node| node.attr("val")) {
                        if let Some(value) = parse_f64(percent) {
                            raw.line_spacing =
                                Some(LineSpacing::Multiple((value / 100_000.0) as f32));
                        }
                    } else if let Some(points) =
                        child.child("spcPts").and_then(|node| node.attr("val"))
                    {
                        if let Some(value) = parse_f64(points) {
                            raw.line_spacing = Some(LineSpacing::Exact((value / 100.0) as f32));
                        }
                    }
                }
                "spcBef" => {
                    if let Some(points) = child.child("spcPts").and_then(|node| node.attr("val")) {
                        if let Some(value) = parse_f64(points) {
                            raw.space_before_pt = Some((value / 100.0) as f32);
                        }
                    }
                }
                "buNone" => raw.bullet = Some(Bullet::None),
                "buChar" => {
                    raw.bullet = Some(Bullet::Char(child.attr("char").unwrap_or("•").to_owned()));
                }
                "buAutoNum" => {
                    let (format, text) = auto_number(child.attr("type").unwrap_or("arabicPeriod"));
                    raw.bullet = Some(Bullet::Number {
                        format,
                        text: text.to_owned(),
                    });
                }
                _ => {}
            }
        }
        raw
    }

    fn overlay(&mut self, over: &RawPara) {
        if over.align.is_some() {
            self.align = over.align;
        }
        if over.indent_left_pt.is_some() {
            self.indent_left_pt = over.indent_left_pt;
        }
        if over.first_line_pt.is_some() {
            self.first_line_pt = over.first_line_pt;
        }
        if over.space_before_pt.is_some() {
            self.space_before_pt = over.space_before_pt;
        }
        if over.line_spacing.is_some() {
            self.line_spacing = over.line_spacing;
        }
        if over.bullet.is_some() {
            self.bullet = over.bullet.clone();
        }
    }
}

fn parse_align(value: &str) -> Option<Align> {
    match value {
        "l" => Some(Align::Left),
        "ctr" => Some(Align::Center),
        "r" => Some(Align::Right),
        "just" => Some(Align::Justify),
        _ => None,
    }
}

fn auto_number(kind: &str) -> (NumberFormat, &'static str) {
    match kind {
        "arabicParenR" => (NumberFormat::Decimal, "%1)"),
        "arabicParenBoth" => (NumberFormat::Decimal, "(%1)"),
        "arabicPlain" => (NumberFormat::Decimal, "%1"),
        "romanUcPeriod" => (NumberFormat::UpperRoman, "%1."),
        "romanUcParenR" => (NumberFormat::UpperRoman, "%1)"),
        "romanLcPeriod" => (NumberFormat::LowerRoman, "%1."),
        "romanLcParenR" => (NumberFormat::LowerRoman, "%1)"),
        "alphaUcPeriod" => (NumberFormat::UpperLetter, "%1."),
        "alphaUcParenR" => (NumberFormat::UpperLetter, "%1)"),
        "alphaLcPeriod" => (NumberFormat::LowerLetter, "%1."),
        "alphaLcParenR" => (NumberFormat::LowerLetter, "%1)"),
        _ => (NumberFormat::Decimal, "%1."),
    }
}

/// 某一层级的段落与文字默认值。
#[derive(Debug, Clone, Default)]
struct LevelStyle {
    para: RawPara,
    run: RawRun,
}

/// `lstStyle` 或母版 `txStyles` 里的一组层级样式。
#[derive(Debug, Clone, Default)]
struct TextStyles {
    levels: Vec<LevelStyle>,
}

impl TextStyles {
    fn parse(node: &Node, theme: &Theme) -> Self {
        let mut styles = Self::default();
        for child in &node.children {
            let index = match child.name.as_str() {
                "defPPr" => 0,
                name => match name
                    .strip_prefix("lvl")
                    .and_then(|rest| rest.strip_suffix("pPr"))
                {
                    Some(level) => level.parse::<usize>().unwrap_or(1).saturating_sub(1),
                    None => continue,
                },
            };
            if styles.levels.len() <= index {
                styles.levels.resize(index + 1, LevelStyle::default());
            }
            let level = &mut styles.levels[index];
            level.para.overlay(&RawPara::parse(child));
            if let Some(rpr) = child.child("defRPr") {
                level.run.overlay(&RawRun::parse(rpr, theme));
            }
        }
        styles
    }

    fn level(&self, index: usize) -> LevelStyle {
        // 高层级没有定义时沿用最近的低层级。
        self.levels
            .get(index)
            .or_else(|| self.levels.last())
            .cloned()
            .unwrap_or_default()
    }

    fn overlay(&mut self, over: &TextStyles) {
        for (index, level) in over.levels.iter().enumerate() {
            if self.levels.len() <= index {
                self.levels.resize(index + 1, LevelStyle::default());
            }
            self.levels[index].para.overlay(&level.para);
            self.levels[index].run.overlay(&level.run);
        }
    }
}

// ---------------------------------------------------------------- 占位符与母版

#[derive(Debug, Clone, Copy, Default)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

fn rect_from(xfrm: &Node) -> Option<Rect> {
    let off = xfrm.child("off")?;
    let ext = xfrm.child("ext")?;
    Some(Rect {
        x: off.attr("x").and_then(parse_f64).map_or(0.0, emu_to_pt),
        y: off.attr("y").and_then(parse_f64).map_or(0.0, emu_to_pt),
        w: ext.attr("cx").and_then(parse_f64).map_or(0.0, emu_to_pt),
        h: ext.attr("cy").and_then(parse_f64).map_or(0.0, emu_to_pt),
    })
}

struct Placeholder {
    kind: Option<String>,
    idx: Option<String>,
    rect: Option<Rect>,
    styles: TextStyles,
}

fn placeholders(sp_tree: Option<&Node>, theme: &Theme) -> Vec<Placeholder> {
    let Some(tree) = sp_tree else {
        return Vec::new();
    };
    tree.children
        .iter()
        .filter(|node| node.name == "sp")
        .filter_map(|shape| {
            let ph = shape.path(&["nvSpPr", "nvPr", "ph"])?;
            Some(Placeholder {
                kind: ph.attr("type").map(str::to_owned),
                idx: ph.attr("idx").map(str::to_owned),
                rect: shape.path(&["spPr", "xfrm"]).and_then(rect_from),
                styles: shape
                    .path(&["txBody", "lstStyle"])
                    .map(|node| TextStyles::parse(node, theme))
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// 母版里三种文字样式：标题、正文、其他。
struct MasterStyles {
    title: TextStyles,
    body: TextStyles,
    other: TextStyles,
}

impl MasterStyles {
    fn parse(master: Option<&Node>, theme: &Theme) -> Self {
        let styles = master.and_then(|node| node.child("txStyles"));
        let parse = |name: &str| {
            styles
                .and_then(|node| node.child(name))
                .map(|node| TextStyles::parse(node, theme))
                .unwrap_or_default()
        };
        Self {
            title: parse("titleStyle"),
            body: parse("bodyStyle"),
            other: parse("otherStyle"),
        }
    }

    fn for_kind(&self, kind: Option<&str>) -> &TextStyles {
        match kind {
            Some("title") | Some("ctrTitle") => &self.title,
            Some("body") | Some("subTitle") | Some("obj") | Some("outline") => &self.body,
            _ => &self.other,
        }
    }
}

struct Ancestors {
    layout_placeholders: Vec<Placeholder>,
    master_placeholders: Vec<Placeholder>,
    master_styles: MasterStyles,
    layout_tree: Option<Node>,
    master_tree: Option<Node>,
    layout_root: Option<Node>,
    master_root: Option<Node>,
    layout_rels: HashMap<String, String>,
    master_rels: HashMap<String, String>,
    layout_show_master: bool,
}

fn load_ancestors(
    package: &mut Package,
    slide_rels: &HashMap<String, String>,
    theme: &Theme,
) -> Result<Option<Ancestors>> {
    let Some(layout_part) = slide_rels
        .values()
        .find(|target| target.contains("slideLayout"))
    else {
        return Ok(None);
    };
    let layout = package.read_xml(layout_part)?;
    let layout_rels: HashMap<String, String> = package
        .relationships(&rels_part(layout_part))?
        .into_iter()
        .map(|(id, target)| (id, resolve_part(parent_of(layout_part), &target)))
        .collect();
    let master_part = layout_rels
        .values()
        .find(|target| target.contains("slideMaster"))
        .cloned();
    let master = match &master_part {
        Some(part) => package.read_xml(part)?,
        None => None,
    };
    let master_rels = match &master_part {
        Some(part) => package
            .relationships(&rels_part(part))?
            .into_iter()
            .map(|(id, target)| (id, resolve_part(parent_of(part), &target)))
            .collect(),
        None => HashMap::new(),
    };

    let layout_show_master = layout
        .as_ref()
        .and_then(|node| node.attr("showMasterSp"))
        .is_none_or(|value| value != "0" && value != "false");
    Ok(Some(Ancestors {
        layout_placeholders: placeholders(
            layout
                .as_ref()
                .and_then(|node| node.path(&["cSld", "spTree"])),
            theme,
        ),
        master_placeholders: placeholders(
            master
                .as_ref()
                .and_then(|node| node.path(&["cSld", "spTree"])),
            theme,
        ),
        master_styles: MasterStyles::parse(master.as_ref(), theme),
        layout_tree: layout
            .as_ref()
            .and_then(|node| node.path(&["cSld", "spTree"]))
            .cloned(),
        master_tree: master
            .as_ref()
            .and_then(|node| node.path(&["cSld", "spTree"]))
            .cloned(),
        layout_root: layout,
        master_root: master,
        layout_rels,
        master_rels,
        layout_show_master,
    }))
}

/// 幻灯片/版式/母版的纯色背景（`bgPr` 或 `bgRef`）。
fn background_of(node: &Node, theme: &Theme) -> Option<Rgb> {
    let bg = node.child("cSld")?.child("bg")?;
    if let Some(bg_pr) = bg.child("bgPr") {
        if let Some(color) = solid_fill(Some(bg_pr), theme) {
            return Some(color);
        }
    }
    let bg_ref = bg.child("bgRef")?;
    bg_ref
        .children
        .iter()
        .find_map(|child| color_node(child, theme))
}

/// 判断形状是否为占位符：版式/母版里的占位符只是模板，不在幻灯片上直接显示。
fn is_placeholder(node: &Node) -> bool {
    node.children.iter().any(|child| {
        child.name.starts_with("nv")
            && child
                .child("nvPr")
                .and_then(|nv_pr| nv_pr.child("ph"))
                .is_some()
    })
}

// ---------------------------------------------------------------- 幻灯片

/// 形状坐标到幻灯片坐标的线性变换。
#[derive(Debug, Clone, Copy)]
struct Transform {
    ox: f32,
    oy: f32,
    sx: f32,
    sy: f32,
}

impl Transform {
    const IDENTITY: Self = Self {
        ox: 0.0,
        oy: 0.0,
        sx: 1.0,
        sy: 1.0,
    };

    fn rect(&self, rect: Rect) -> Rect {
        Rect {
            x: self.ox + rect.x * self.sx,
            y: self.oy + rect.y * self.sy,
            w: rect.w * self.sx,
            h: rect.h * self.sy,
        }
    }

    /// 组合形状的子坐标系到幻灯片坐标。
    fn child(&self, xfrm: &Node) -> Self {
        let (Some(off), Some(ext)) = (xfrm.child("off"), xfrm.child("ext")) else {
            return *self;
        };
        let read = |node: Option<&Node>, key: &str, fallback: f64| {
            node.and_then(|node| node.attr(key))
                .and_then(parse_f64)
                .map_or(fallback as f32, emu_to_pt)
        };
        let off_x = read(Some(off), "x", 0.0);
        let off_y = read(Some(off), "y", 0.0);
        let ext_cx = read(Some(ext), "cx", 1.0);
        let ext_cy = read(Some(ext), "cy", 1.0);
        let ch_x = read(xfrm.child("chOff"), "x", 0.0);
        let ch_y = read(xfrm.child("chOff"), "y", 0.0);
        let ch_cx = read(xfrm.child("chExt"), "cx", 1.0).max(1.0);
        let ch_cy = read(xfrm.child("chExt"), "cy", 1.0).max(1.0);

        let sx = ext_cx / ch_cx;
        let sy = ext_cy / ch_cy;
        Self {
            ox: self.ox + (off_x - ch_x * sx) * self.sx,
            oy: self.oy + (off_y - ch_y * sy) * self.sy,
            sx: self.sx * sx,
            sy: self.sy * sy,
        }
    }
}

struct Context {
    theme: Theme,
    assets: Vec<AssetData>,
    numbering: NumberingDefs,
    next_num_id: u32,
}

impl Context {
    fn parse_slide(
        &mut self,
        package: &mut Package,
        xml: &Node,
        rels: &HashMap<String, String>,
        ancestors: Option<&Ancestors>,
    ) -> Result<Slide> {
        let c_sld = xml.child("cSld");
        let mut background = background_of(xml, &self.theme);
        if background.is_none() {
            if let Some(ancestors) = ancestors {
                if let Some(root) = &ancestors.layout_root {
                    background = background_of(root, &self.theme);
                }
                if background.is_none() {
                    if let Some(root) = &ancestors.master_root {
                        background = background_of(root, &self.theme);
                    }
                }
            }
        }

        let show_master_shapes = xml
            .attr("showMasterSp")
            .is_none_or(|value| value != "0" && value != "false");
        let mut shapes = Vec::new();
        if show_master_shapes {
            if let Some(ancestors) = ancestors {
                if ancestors.layout_show_master {
                    if let Some(tree) = &ancestors.master_tree {
                        self.parse_tree(
                            package,
                            tree,
                            &ancestors.master_rels,
                            Some(ancestors),
                            Transform::IDENTITY,
                            true,
                            &mut shapes,
                        )?;
                    }
                }
                if let Some(tree) = &ancestors.layout_tree {
                    self.parse_tree(
                        package,
                        tree,
                        &ancestors.layout_rels,
                        Some(ancestors),
                        Transform::IDENTITY,
                        true,
                        &mut shapes,
                    )?;
                }
            }
        }
        if let Some(tree) = c_sld.and_then(|node| node.child("spTree")) {
            self.parse_tree(
                package,
                tree,
                rels,
                ancestors,
                Transform::IDENTITY,
                false,
                &mut shapes,
            )?;
        }
        Ok(Slide { shapes, background })
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_tree(
        &mut self,
        package: &mut Package,
        tree: &Node,
        rels: &HashMap<String, String>,
        ancestors: Option<&Ancestors>,
        transform: Transform,
        skip_placeholders: bool,
        out: &mut Vec<Shape>,
    ) -> Result<()> {
        for node in &tree.children {
            if skip_placeholders && is_placeholder(node) {
                continue;
            }
            match node.name.as_str() {
                "sp" => {
                    if let Some(shape) = self.parse_shape(node, ancestors, transform) {
                        out.push(shape);
                    }
                }
                "pic" => {
                    if let Some(shape) =
                        self.parse_picture(package, node, rels, ancestors, transform)?
                    {
                        out.push(shape);
                    }
                }
                "graphicFrame" => {
                    if let Some(shape) = self.parse_graphic_frame(node, ancestors, transform) {
                        out.push(shape);
                    }
                }
                "grpSp" => {
                    let child = node
                        .path(&["grpSpPr", "xfrm"])
                        .map(|xfrm| transform.child(xfrm))
                        .unwrap_or(transform);
                    self.parse_tree(
                        package,
                        node,
                        rels,
                        ancestors,
                        child,
                        skip_placeholders,
                        out,
                    )?;
                }
                "cxnSp" => {
                    if let Some(shape) = self.parse_connector(node, transform) {
                        out.push(shape);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn placeholder<'n, 'a>(
        &self,
        node: &'n Node,
        ancestors: Option<&'a Ancestors>,
    ) -> Option<(&'a Placeholder, Option<&'n str>)> {
        let ph = node.path(&["nvSpPr", "nvPr", "ph"])?;
        let kind = ph.attr("type");
        let idx = ph.attr("idx");
        let ancestors = ancestors?;
        let matches = |candidate: &Placeholder| match (idx, candidate.idx.as_deref()) {
            (Some(left), Some(right)) => left == right,
            _ => kind == candidate.kind.as_deref(),
        };
        ancestors
            .layout_placeholders
            .iter()
            .find(|candidate| matches(candidate))
            .or_else(|| {
                ancestors
                    .master_placeholders
                    .iter()
                    .find(|candidate| matches(candidate))
            })
            .map(|placeholder| (placeholder, kind))
    }

    fn parse_shape(
        &mut self,
        node: &Node,
        ancestors: Option<&Ancestors>,
        transform: Transform,
    ) -> Option<Shape> {
        let placeholder = self.placeholder(node, ancestors);
        let xfrm = node.path(&["spPr", "xfrm"]);
        let rect = xfrm
            .and_then(rect_from)
            .or_else(|| placeholder.and_then(|(placeholder, _)| placeholder.rect))?;
        let rect = transform.rect(rect);
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return None;
        }

        let kind = placeholder.and_then(|(_, kind)| kind);
        let mut styles = ancestors
            .map(|ancestors| ancestors.master_styles.for_kind(kind).clone())
            .unwrap_or_default();
        if let Some((placeholder, _)) = placeholder {
            styles.overlay(&placeholder.styles);
        }
        if let Some(lst) = node.path(&["txBody", "lstStyle"]) {
            styles.overlay(&TextStyles::parse(lst, &self.theme));
        }

        let sp_pr = node.child("spPr");
        let body_pr = node.path(&["txBody", "bodyPr"]);
        let content = match node.child("txBody") {
            Some(body) => ShapeContent::Text(self.parse_text_body(body, &styles)),
            None => ShapeContent::Empty,
        };

        Some(Shape {
            x_pt: rect.x,
            y_pt: rect.y,
            width_pt: rect.w,
            height_pt: rect.h,
            fill: solid_fill(sp_pr, &self.theme),
            stroke: line_stroke(sp_pr, &self.theme),
            rotation: xfrm
                .and_then(|xfrm| xfrm.attr("rot"))
                .and_then(parse_f64)
                .map_or(0.0, |value| (value / 60_000.0) as f32),
            anchor: match body_pr.and_then(|node| node.attr("anchor")) {
                Some("ctr") => VAlign::Center,
                Some("b") => VAlign::Bottom,
                _ => VAlign::Top,
            },
            inset: body_pr.map_or_else(Insets::default, body_insets),
            content,
        })
    }

    fn parse_picture(
        &mut self,
        package: &mut Package,
        node: &Node,
        rels: &HashMap<String, String>,
        ancestors: Option<&Ancestors>,
        transform: Transform,
    ) -> Result<Option<Shape>> {
        let xfrm = node.path(&["spPr", "xfrm"]);
        let rect = xfrm
            .and_then(rect_from)
            .or_else(|| {
                self.placeholder(node, ancestors)
                    .and_then(|(placeholder, _)| placeholder.rect)
            })
            .map(|rect| transform.rect(rect));
        let (Some(rect), Some(blip)) = (rect, node.path(&["blipFill", "blip"])) else {
            return Ok(None);
        };
        let Some(part) = blip.attr("r:embed").and_then(|id| rels.get(id)) else {
            return Ok(None);
        };
        let Some(data) = package.read(part)? else {
            return Ok(None);
        };
        let extension = part.rsplit_once('.').map_or("png", |(_, ext)| ext);
        let asset = self.assets.len();
        self.assets.push(AssetData {
            path: format!("img/{asset}.{extension}"),
            data,
        });

        Ok(Some(Shape {
            x_pt: rect.x,
            y_pt: rect.y,
            width_pt: rect.w,
            height_pt: rect.h,
            fill: None,
            stroke: line_stroke(node.child("spPr"), &self.theme),
            rotation: xfrm
                .and_then(|xfrm| xfrm.attr("rot"))
                .and_then(parse_f64)
                .map_or(0.0, |value| (value / 60_000.0) as f32),
            anchor: VAlign::Top,
            inset: Insets::default(),
            content: ShapeContent::Image(ImageRef {
                asset,
                width_pt: Some(rect.w),
                height_pt: Some(rect.h),
            }),
        }))
    }

    fn parse_graphic_frame(
        &mut self,
        node: &Node,
        ancestors: Option<&Ancestors>,
        transform: Transform,
    ) -> Option<Shape> {
        let rect = node.child("xfrm").and_then(rect_from).or_else(|| {
            self.placeholder(node, ancestors)
                .and_then(|(placeholder, _)| placeholder.rect)
        })?;
        let rect = transform.rect(rect);
        let table = node.path(&["graphic", "graphicData", "tbl"])?;
        let styles = ancestors
            .map(|ancestors| ancestors.master_styles.other.clone())
            .unwrap_or_default();
        Some(Shape {
            x_pt: rect.x,
            y_pt: rect.y,
            width_pt: rect.w,
            height_pt: rect.h,
            fill: None,
            stroke: None,
            rotation: 0.0,
            anchor: VAlign::Top,
            inset: Insets::default(),
            content: ShapeContent::Table(self.parse_table(table, &styles)),
        })
    }

    fn parse_connector(&self, node: &Node, transform: Transform) -> Option<Shape> {
        let xfrm = node.path(&["spPr", "xfrm"])?;
        let rect = transform.rect(rect_from(xfrm)?);
        let stroke = line_stroke(node.child("spPr"), &self.theme)?;
        let flip_h = xfrm
            .attr("flipH")
            .is_some_and(|value| value == "1" || value == "true");
        let flip_v = xfrm
            .attr("flipV")
            .is_some_and(|value| value == "1" || value == "true");
        let (mut x1, mut y1, mut x2, mut y2) = (rect.x, rect.y, rect.x + rect.w, rect.y + rect.h);
        if flip_h {
            std::mem::swap(&mut x1, &mut x2);
        }
        if flip_v {
            std::mem::swap(&mut y1, &mut y2);
        }
        let dx = x2 - x1;
        let dy = y2 - y1;
        let length = (dx * dx + dy * dy).sqrt();
        if length < 0.01 {
            return None;
        }
        // 用细长矩形表示任意方向的线段：中心对齐包围盒中心，按线段方向旋转。
        let thickness = stroke.width_pt.max(0.25);
        let center_x = rect.x + rect.w / 2.0;
        let center_y = rect.y + rect.h / 2.0;
        let extra_rotation = xfrm
            .attr("rot")
            .and_then(parse_f64)
            .map_or(0.0, |value| (value / 60_000.0) as f32);
        Some(Shape {
            x_pt: center_x - length / 2.0,
            y_pt: center_y - thickness / 2.0,
            width_pt: length,
            height_pt: thickness,
            fill: Some(stroke.color),
            stroke: None,
            rotation: dy.atan2(dx).to_degrees() + extra_rotation,
            anchor: VAlign::Top,
            inset: Insets::default(),
            content: ShapeContent::Empty,
        })
    }

    fn parse_table(&mut self, node: &Node, styles: &TextStyles) -> Table {
        let grid: Vec<f32> = node
            .child("tblGrid")
            .map(|grid| {
                grid.children_named("gridCol")
                    .map(|col| col.attr("w").and_then(parse_f64).map_or(0.0, emu_to_pt))
                    .collect()
            })
            .unwrap_or_default();

        let rows = node
            .children_named("tr")
            .map(|row| Row {
                height_pt: row.attr("h").and_then(parse_f64).map(emu_to_pt),
                height_rule: RowHeightRule::Exact,
                is_header: false,
                cells: row
                    .children_named("tc")
                    .map(|cell| self.parse_table_cell(cell, styles))
                    .collect(),
            })
            .collect();

        Table {
            grid,
            rows,
            indent_left_pt: 0.0,
        }
    }

    fn parse_table_cell(&mut self, node: &Node, styles: &TextStyles) -> Cell {
        let props = node.child("tcPr");
        let blocks = node
            .child("txBody")
            .map(|body| self.parse_text_body(body, styles))
            .unwrap_or_default()
            .into_iter()
            .map(Block::Para)
            .collect();

        Cell {
            blocks,
            grid_span: props
                .and_then(|props| props.attr("gridSpan"))
                .and_then(parse_f64)
                .map_or(1, |value| value as u16),
            v_merge: match props.and_then(|props| props.attr("vMerge")) {
                Some("restart") => VMerge::Restart,
                Some(_) => VMerge::Continue,
                None => VMerge::None,
            },
            shading: solid_fill(props, &self.theme),
            valign: match props.and_then(|props| props.attr("anchor")) {
                Some("ctr") => VAlign::Center,
                Some("b") => VAlign::Bottom,
                _ => VAlign::Top,
            },
            borders: CellBorders {
                top: stroke_of(props.and_then(|props| props.child("lnT")), &self.theme),
                right: stroke_of(props.and_then(|props| props.child("lnR")), &self.theme),
                bottom: stroke_of(props.and_then(|props| props.child("lnB")), &self.theme),
                left: stroke_of(props.and_then(|props| props.child("lnL")), &self.theme),
            },
        }
    }

    fn parse_text_body(&mut self, body: &Node, styles: &TextStyles) -> Vec<Para> {
        let scale = body
            .path(&["bodyPr", "normAutofit", "fontScale"])
            .and_then(|node| node.attr("val"))
            .and_then(parse_f64)
            .map_or(1.0, |value| (value / 100_000.0) as f32);

        // 每个文本框一套独立的编号，列表计数不会跨形状延续。
        let num_id = self.next_num_id;
        self.next_num_id += 1;
        self.numbering.lists.insert(
            num_id,
            ListDef {
                levels: vec![LevelDef::default(); 9],
            },
        );

        let mut paras = Vec::new();
        for paragraph in body.children_named("p") {
            let p_pr = paragraph.child("pPr");
            let level = p_pr
                .and_then(|node| node.attr("lvl"))
                .and_then(parse_f64)
                .map_or(0, |value| value as usize)
                .min(8);

            let mut style = styles.level(level);
            if let Some(p_pr) = p_pr {
                style.para.overlay(&RawPara::parse(p_pr));
            }
            // 段落级 `pPr/defRPr` 是该段所有 run 的默认格式（python-pptx 等工具
            // 常通过它设置整段字体颜色与字号），run 自己的 `rPr` 再覆盖它。
            let mut para_run = style.run.clone();
            if let Some(def_rpr) = p_pr.and_then(|node| node.child("defRPr")) {
                para_run.overlay(&RawRun::parse(def_rpr, &self.theme));
            }

            let mut inlines = Vec::new();
            for child in &paragraph.children {
                match child.name.as_str() {
                    "r" | "fld" => {
                        let mut props = para_run.clone();
                        if let Some(r_pr) = child.child("rPr") {
                            props.overlay(&RawRun::parse(r_pr, &self.theme));
                        }
                        let text = child
                            .child("t")
                            .map(|node| node.text.clone())
                            .unwrap_or_default();
                        if text.is_empty() {
                            continue;
                        }
                        let mut ir = props.to_ir(&RunProps::default());
                        if (scale - 1.0).abs() > 0.01 {
                            ir.size_pt = ir.size_pt.map(|size| size * scale);
                        }
                        inlines.push(Inline::Text { text, props: ir });
                    }
                    "br" => inlines.push(Inline::LineBreak),
                    _ => {}
                }
            }

            // 空段落保留一个空格，让行高与 `endParaRPr` 的字号一致。
            if inlines.is_empty() {
                let mut props = para_run;
                if let Some(end) = paragraph.child("endParaRPr") {
                    props.overlay(&RawRun::parse(end, &self.theme));
                }
                let mut ir = props.to_ir(&RunProps::default());
                if (scale - 1.0).abs() > 0.01 {
                    ir.size_pt = ir.size_pt.map(|size| size * scale);
                }
                inlines.push(Inline::Text {
                    text: " ".to_owned(),
                    props: ir,
                });
            }

            let mut props = ParaProps {
                align: style.para.align.unwrap_or(Align::Left),
                indent_left_pt: style.para.indent_left_pt.unwrap_or(0.0),
                first_line_pt: style.para.first_line_pt.unwrap_or(0.0),
                space_before_pt: style.para.space_before_pt.unwrap_or(0.0),
                line_spacing: style.para.line_spacing,
                ..ParaProps::default()
            };

            if let Some(bullet) = &style.para.bullet {
                let (format, text) = match bullet {
                    Bullet::None => {
                        paras.push(Para { props, inlines });
                        continue;
                    }
                    Bullet::Char(text) => (NumberFormat::Bullet, text.clone()),
                    Bullet::Number { format, text } => (*format, text.clone()),
                };
                if let Some(list) = self.numbering.lists.get_mut(&num_id) {
                    if let Some(level) = list.levels.get_mut(level) {
                        level.format = format;
                        level.text = text;
                        level.start = 1;
                    }
                }
                props.numbering = Some(NumberingRef {
                    num_id,
                    level: level as u8,
                });
                if props.indent_left_pt == 0.0 && props.first_line_pt == 0.0 {
                    props.indent_left_pt = 27.0;
                    props.first_line_pt = -27.0;
                }
            }

            paras.push(Para { props, inlines });
        }
        paras
    }
}

fn body_insets(body: &Node) -> Insets {
    let read = |key: &str, fallback: f32| {
        body.attr(key)
            .and_then(parse_f64)
            .map_or(fallback, emu_to_pt)
    };
    Insets {
        left: read("lIns", 7.2),
        right: read("rIns", 7.2),
        top: read("tIns", 3.6),
        bottom: read("bIns", 3.6),
    }
}
