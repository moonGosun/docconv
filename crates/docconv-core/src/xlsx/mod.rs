//! XLSX 解析：把 Excel 工作簿读成「每个工作表一份流式文档」。
//!
//! 单元格样式（字体、填充、边框、数字格式、对齐）来自 `xl/styles.xml`，
//! 合并单元格、列宽、行高、页面设置来自各工作表自身。
//! 嵌入图片暂不还原。

use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::ir::*;
use crate::ooxml::theme::{color_node, default_indexed_palette, Theme};
use crate::ooxml::{toggle, Node, Package};

mod numfmt;

pub struct Xlsx {
    /// 按工作簿里的顺序，每个工作表一份文档。
    pub sheets: Vec<FlowDoc>,
    pub assets: Vec<AssetData>,
}

pub fn parse(path: &Path) -> Result<Xlsx> {
    parse_package(Package::open(path)?)
}

pub fn parse_bytes(data: Vec<u8>) -> Result<Xlsx> {
    parse_package(Package::from_bytes(data)?)
}

fn parse_package(mut package: Package) -> Result<Xlsx> {
    let workbook = package
        .read_xml("xl/workbook.xml")?
        .ok_or(Error::Invalid("Excel 工作簿（缺少 xl/workbook.xml）"))?;
    let date1904 = workbook
        .path(&["workbookPr"])
        .and_then(|node| node.attr("date1904"))
        .is_some_and(|value| value == "1" || value == "true");

    let rels: HashMap<String, String> = package
        .relationships("xl/_rels/workbook.xml.rels")?
        .into_iter()
        .collect();
    let theme = package
        .names()
        .into_iter()
        .filter(|name| name.starts_with("xl/theme/") && name.ends_with(".xml"))
        .min()
        .and_then(|name| package.read_xml(&name).ok().flatten())
        .map(|root| Theme::parse(&root))
        .unwrap_or_default();
    let styles = match package.read_xml("xl/styles.xml")? {
        Some(root) => Styles::parse(&root, &theme),
        None => Styles::new(theme),
    };
    let shared = match package.read_xml("xl/sharedStrings.xml")? {
        Some(root) => parse_shared_strings(&root, &styles.theme, &styles.palette),
        None => Vec::new(),
    };

    let targets: Vec<String> = workbook
        .child("sheets")
        .map(|node| {
            node.children_named("sheet")
                .filter_map(|sheet| {
                    if sheet
                        .attr("state")
                        .is_some_and(|state| matches!(state, "hidden" | "veryHidden"))
                    {
                        return None;
                    }
                    let id = sheet.attr("r:id")?;
                    rels.get(id).map(|target| normalize_target(target))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut sheets = Vec::new();
    for target in targets {
        let Some(xml) = package.read_xml(&target)? else {
            continue;
        };
        if let Some(doc) = build_sheet(&xml, &shared, &styles, date1904) {
            sheets.push(doc);
        }
    }

    if sheets.is_empty() {
        return Err(Error::Invalid("Excel 工作簿（没有可转换的工作表）"));
    }
    Ok(Xlsx {
        sheets,
        assets: Vec::new(),
    })
}

fn normalize_target(target: &str) -> String {
    let target = target.trim_start_matches('/');
    if target.starts_with("xl/") {
        target.to_owned()
    } else {
        format!("xl/{target}")
    }
}

// ---------------------------------------------------------------- 样式

#[derive(Debug, Clone, Default)]
struct FontDef {
    size_pt: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<Rgb>,
    name: Option<String>,
}

impl FontDef {
    fn parse(node: &Node, theme: &Theme, palette: &[Rgb]) -> Self {
        let scheme = node.child("scheme").and_then(|child| child.val());
        let name = node
            .child("name")
            .or_else(|| node.child("rFont"))
            .and_then(|child| child.val())
            .map(|name| {
                if name.starts_with('+') {
                    theme.resolve_font(name).unwrap_or_else(|| name.to_owned())
                } else if scheme.is_some_and(|scheme| scheme == "major" || scheme == "minor") {
                    let key = if scheme == Some("major") {
                        "+mj-lt"
                    } else {
                        "+mn-lt"
                    };
                    theme.resolve_font(key).unwrap_or_else(|| name.to_owned())
                } else {
                    name.to_owned()
                }
            });
        Self {
            size_pt: node
                .child("sz")
                .and_then(|child| child.val())
                .and_then(|value| value.parse::<f32>().ok()),
            bold: toggle(node.child("b")),
            italic: toggle(node.child("i")),
            underline: node.child("u").map(|child| child.val() != Some("none")),
            strike: toggle(node.child("strike")),
            color: node
                .child("color")
                .and_then(|child| color_node(child, theme, palette)),
            name,
        }
    }

    fn to_ir(&self) -> RunProps {
        RunProps {
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            strike: self.strike.unwrap_or(false),
            color: self.color,
            size_pt: self.size_pt,
            font: self.name.clone(),
            ..RunProps::default()
        }
    }
}

fn border_of(node: Option<&Node>, theme: &Theme, palette: &[Rgb]) -> Option<Border> {
    let node = node?;
    let style = node.attr("style")?;
    let width_pt = match style {
        "hair" => 0.25,
        "thin" => 0.75,
        "medium" => 1.5,
        "thick" => 2.25,
        "double" => 1.5,
        _ => 0.75,
    };
    Some(Border {
        width_pt,
        color: node
            .child("color")
            .and_then(|child| color_node(child, theme, palette))
            .unwrap_or(Rgb { r: 0, g: 0, b: 0 }),
    })
}

#[derive(Debug, Clone, Default)]
struct CellXf {
    font: usize,
    fill: usize,
    border: usize,
    num_fmt: String,
    horizontal: Option<String>,
    vertical: Option<String>,
}

#[derive(Debug)]
struct Styles {
    theme: Theme,
    palette: Vec<Rgb>,
    num_fmts: HashMap<u32, String>,
    fonts: Vec<FontDef>,
    fills: Vec<Option<Rgb>>,
    borders: Vec<CellBorders>,
    cell_xfs: Vec<CellXf>,
}

impl Styles {
    fn new(theme: Theme) -> Self {
        Self {
            theme,
            palette: default_indexed_palette(),
            num_fmts: HashMap::new(),
            fonts: Vec::new(),
            fills: Vec::new(),
            borders: Vec::new(),
            cell_xfs: Vec::new(),
        }
    }

    fn parse(root: &Node, theme: &Theme) -> Self {
        let mut styles = Self::new(theme.clone());
        let theme = styles.theme.clone();
        let palette = styles.palette.clone();

        if let Some(node) = root.child("numFmts") {
            for fmt in node.children_named("numFmt") {
                if let (Some(id), Some(code)) = (fmt.attr("numFmtId"), fmt.attr("formatCode")) {
                    if let Ok(id) = id.parse::<u32>() {
                        styles.num_fmts.insert(id, code.to_owned());
                    }
                }
            }
        }

        if let Some(node) = root.child("fonts") {
            styles.fonts = node
                .children_named("font")
                .map(|font| FontDef::parse(font, &theme, &palette))
                .collect();
        }
        if let Some(node) = root.child("fills") {
            styles.fills = node
                .children_named("fill")
                .map(|fill| {
                    let pattern = fill.child("patternFill")?;
                    if pattern.attr("patternType") != Some("solid") {
                        return None;
                    }
                    pattern
                        .child("fgColor")
                        .and_then(|color| color_node(color, &theme, &palette))
                })
                .collect();
        }
        if let Some(node) = root.child("borders") {
            styles.borders = node
                .children_named("border")
                .map(|border| CellBorders {
                    top: border_of(border.child("top"), &theme, &palette),
                    right: border_of(border.child("right"), &theme, &palette),
                    bottom: border_of(border.child("bottom"), &theme, &palette),
                    left: border_of(border.child("left"), &theme, &palette),
                })
                .collect();
        }
        if let Some(node) = root.child("cellXfs") {
            let num_fmts = styles.num_fmts.clone();
            styles.cell_xfs = node
                .children_named("xf")
                .map(|xf| {
                    let num_fmt_id = xf
                        .attr("numFmtId")
                        .and_then(|value| value.parse::<u32>().ok())
                        .unwrap_or(0);
                    let alignment = xf.child("alignment");
                    CellXf {
                        font: index_attr(xf, "fontId"),
                        fill: index_attr(xf, "fillId"),
                        border: index_attr(xf, "borderId"),
                        num_fmt: num_fmts
                            .get(&num_fmt_id)
                            .cloned()
                            .or_else(|| numfmt::builtin_code(num_fmt_id).map(str::to_owned))
                            .unwrap_or_else(|| "General".to_owned()),
                        horizontal: alignment
                            .and_then(|node| node.attr("horizontal"))
                            .map(str::to_owned),
                        vertical: alignment
                            .and_then(|node| node.attr("vertical"))
                            .map(str::to_owned),
                    }
                })
                .collect();
        }

        styles
    }

    fn default_font(&self) -> FontDef {
        self.fonts.first().cloned().unwrap_or_default()
    }
}

fn index_attr(node: &Node, key: &str) -> usize {
    node.attr(key)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
}

// ---------------------------------------------------------------- 文本

#[derive(Debug, Clone, Default)]
struct RichRun {
    text: String,
    font: Option<FontDef>,
}

/// `si` 与 `is` 的结构相同：要么一个 `t`，要么若干 `r`。
fn rich_runs(node: &Node, theme: &Theme, palette: &[Rgb]) -> Vec<RichRun> {
    if let Some(text) = node.child("t") {
        return vec![RichRun {
            text: text.text.clone(),
            font: None,
        }];
    }
    node.children_named("r")
        .map(|run| RichRun {
            text: run
                .child("t")
                .map(|text| text.text.clone())
                .unwrap_or_default(),
            font: run
                .child("rPr")
                .map(|properties| FontDef::parse(properties, theme, palette)),
        })
        .collect()
}

fn parse_shared_strings(root: &Node, theme: &Theme, palette: &[Rgb]) -> Vec<Vec<RichRun>> {
    root.children_named("si")
        .map(|item| rich_runs(item, theme, palette))
        .collect()
}

// ---------------------------------------------------------------- 工作表

enum CellValue {
    Empty,
    Text(Vec<RichRun>),
    Number(f64),
    Bool(bool),
    Error(String),
}

struct CellSource {
    value: CellValue,
    style: usize,
}

struct RowInfo {
    height_pt: Option<f32>,
    hidden: bool,
}

#[derive(Default)]
struct SheetData {
    cells: HashMap<(u32, u32), CellSource>,
    rows: HashMap<u32, RowInfo>,
    col_widths: HashMap<u32, (f64, bool)>,
    merges: Vec<(u32, u32, u32, u32)>,
    default_row_height: f32,
    default_col_width: f64,
    page: PageSetup,
}

fn parse_sheet(xml: &Node, shared: &[Vec<RichRun>], theme: &Theme, palette: &[Rgb]) -> SheetData {
    let mut sheet = SheetData {
        default_row_height: 15.0,
        default_col_width: 8.38,
        page: PageSetup::a4(),
        ..SheetData::default()
    };

    if let Some(node) = xml.child("sheetFormatPr") {
        if let Some(height) = node.attr("defaultRowHeight").and_then(parse_f64) {
            sheet.default_row_height = height as f32;
        }
        if let Some(width) = node.attr("defaultColWidth").and_then(parse_f64) {
            sheet.default_col_width = width;
        }
    }

    if let Some(node) = xml.child("cols") {
        for col in node.children_named("col") {
            let min = col.attr("min").and_then(parse_f64).unwrap_or(1.0) as u32;
            let max = col.attr("max").and_then(parse_f64).unwrap_or(min as f64) as u32;
            let width = col.attr("width").and_then(parse_f64);
            let hidden = col.attr("hidden").is_some_and(|value| value != "0");
            for index in min..=max.max(min) {
                let entry = sheet.col_widths.entry(index - 1).or_insert((0.0, false));
                if let Some(width) = width {
                    entry.0 = width;
                }
                entry.1 = hidden;
            }
        }
    }

    if let Some(node) = xml.child("mergeCells") {
        for merge in node.children_named("mergeCell") {
            let Some(reference) = merge.attr("ref") else {
                continue;
            };
            let Some((start, end)) = reference.split_once(':') else {
                continue;
            };
            if let (Some((row1, col1)), Some((row2, col2))) = (parse_ref(start), parse_ref(end)) {
                sheet.merges.push((
                    row1.min(row2),
                    col1.min(col2),
                    row1.max(row2),
                    col1.max(col2),
                ));
            }
        }
    }

    if let Some(node) = xml.child("sheetData") {
        let mut row_index = 0;
        for row in node.children_named("row") {
            row_index = row
                .attr("r")
                .and_then(parse_f64)
                .map_or(row_index + 1, |value| value as u32)
                .saturating_sub(1);
            sheet.rows.insert(
                row_index,
                RowInfo {
                    height_pt: row
                        .attr("ht")
                        .and_then(parse_f64)
                        .filter(|_| row.attr("customHeight").is_some_and(|value| value != "0"))
                        .map(|height| height as f32),
                    hidden: row.attr("hidden").is_some_and(|value| value != "0"),
                },
            );

            let mut col_index = 0;
            for cell in row.children_named("c") {
                let (row, col) = match cell.attr("r").and_then(parse_ref) {
                    Some((row, col)) => (row, col),
                    None => (row_index, col_index),
                };
                col_index = col + 1;
                sheet
                    .cells
                    .insert((row, col), parse_cell(cell, shared, theme, palette));
            }
        }
    }

    sheet.page = parse_page_setup(xml);
    sheet
}

fn parse_cell(cell: &Node, shared: &[Vec<RichRun>], theme: &Theme, palette: &[Rgb]) -> CellSource {
    let style = cell.attr("s").and_then(parse_f64).unwrap_or(0.0) as usize;
    let raw = cell.child("v").map(|node| node.text.as_str()).unwrap_or("");
    let value = match cell.attr("t").unwrap_or("n") {
        "s" => raw
            .parse::<usize>()
            .ok()
            .and_then(|index| shared.get(index))
            .map(|runs| CellValue::Text(runs.clone()))
            .unwrap_or(CellValue::Empty),
        "inlineStr" => cell
            .child("is")
            .map(|node| CellValue::Text(rich_runs(node, theme, palette)))
            .unwrap_or(CellValue::Empty),
        "str" => CellValue::Text(vec![RichRun {
            text: raw.to_owned(),
            font: None,
        }]),
        "b" => CellValue::Bool(raw == "1"),
        "e" => CellValue::Error(raw.to_owned()),
        _ => match raw.parse::<f64>() {
            Ok(value) => CellValue::Number(value),
            Err(_) => CellValue::Empty,
        },
    };
    CellSource { value, style }
}

fn parse_page_setup(xml: &Node) -> PageSetup {
    let mut page = PageSetup::a4();
    if let Some(node) = xml.child("pageSetup") {
        let (width, height) =
            paper_size(node.attr("paperSize").and_then(parse_f64).unwrap_or(9.0) as u32);
        let landscape = node.attr("orientation") == Some("landscape");
        page.width_pt = if landscape { height } else { width };
        page.height_pt = if landscape { width } else { height };
    }
    if let Some(node) = xml.child("pageMargins") {
        let inches = |key: &str, fallback: f32| {
            node.attr(key)
                .and_then(parse_f64)
                .map_or(fallback, |value| value as f32 * 72.0)
        };
        page.margin_left_pt = inches("left", page.margin_left_pt);
        page.margin_right_pt = inches("right", page.margin_right_pt);
        page.margin_top_pt = inches("top", page.margin_top_pt);
        page.margin_bottom_pt = inches("bottom", page.margin_bottom_pt);
        page.header_pt = inches("header", page.header_pt);
        page.footer_pt = inches("footer", page.footer_pt);
    }
    page
}

/// 常见纸张尺寸（pt）。
fn paper_size(id: u32) -> (f32, f32) {
    match id {
        1 => (612.0, 792.0),
        3 => (792.0, 1224.0),
        5 => (612.0, 1008.0),
        7 => (522.0, 756.0),
        8 => (841.89, 1190.55),
        11 => (419.53, 595.28),
        12 => (708.66, 1000.63),
        13 => (498.9, 708.66),
        _ => (595.28, 841.89),
    }
}

fn parse_f64(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok()
}

/// `A1` → (行, 列)，都从 0 开始。
fn parse_ref(reference: &str) -> Option<(u32, u32)> {
    let mut column = 0u32;
    let mut row = 0u32;
    let mut seen_column = false;
    for ch in reference.chars() {
        match ch {
            '$' => {}
            'A'..='Z' | 'a'..='z' => {
                seen_column = true;
                column = column * 26 + (ch.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
            }
            '0'..='9' if seen_column => {
                row = row * 10 + (ch as u32 - '0' as u32);
            }
            _ => return None,
        }
    }
    if !seen_column || row == 0 {
        return None;
    }
    Some((row - 1, column - 1))
}

/// Excel 列宽以默认字体下 `0` 的个数为单位。
fn column_width_pt(width: f64) -> f32 {
    ((width * 7.0 + 5.0).round() * 0.75) as f32
}

fn build_sheet(
    xml: &Node,
    shared: &[Vec<RichRun>],
    styles: &Styles,
    date1904: bool,
) -> Option<FlowDoc> {
    let sheet = parse_sheet(xml, shared, &styles.theme, &styles.palette);

    let max_row = sheet
        .cells
        .keys()
        .map(|(row, _)| *row)
        .chain(sheet.merges.iter().map(|merge| merge.2))
        .max()?;
    let max_col = sheet
        .cells
        .keys()
        .map(|(_, col)| *col)
        .chain(sheet.merges.iter().map(|merge| merge.3))
        .max()?;

    // 隐藏列不参与排版。
    let visible: Vec<u32> = (0..=max_col)
        .filter(|col| !sheet.col_widths.get(col).is_some_and(|(_, hidden)| *hidden))
        .collect();
    let index_of: HashMap<u32, usize> = visible
        .iter()
        .enumerate()
        .map(|(index, col)| (*col, index))
        .collect();

    let grid: Vec<f32> = visible
        .iter()
        .map(|col| {
            let width = sheet
                .col_widths
                .get(col)
                .map(|(width, _)| *width)
                .filter(|width| *width > 0.0)
                .unwrap_or(sheet.default_col_width);
            column_width_pt(width)
        })
        .collect();

    let mut rows = Vec::new();
    for row_index in 0..=max_row {
        let info = sheet.rows.get(&row_index);
        if info.is_some_and(|info| info.hidden) {
            continue;
        }

        let mut cells: Vec<(usize, Cell)> = Vec::new();
        let mut covered = vec![false; visible.len()];

        for (row1, col1, row2, col2) in &sheet.merges {
            if *row1 > row_index || row_index > *row2 {
                continue;
            }
            let Some(start) = index_of.get(col1).copied() else {
                continue;
            };
            let span = (*col1..=*col2)
                .filter_map(|col| index_of.get(&col))
                .count()
                .max(1);
            for offset in 0..span {
                if start + offset < covered.len() {
                    covered[start + offset] = true;
                }
            }

            let source = sheet.cells.get(&(*row1, *col1));
            let cell = if *row1 == row_index {
                build_cell(source, styles, date1904, span, VMerge::Restart)
            } else {
                build_cell(source, styles, date1904, span, VMerge::Continue)
            };
            cells.push((start, cell));
        }

        for (index, col) in visible.iter().enumerate() {
            if covered[index] {
                continue;
            }
            let source = sheet.cells.get(&(row_index, *col));
            cells.push((index, build_cell(source, styles, date1904, 1, VMerge::None)));
        }
        cells.sort_by_key(|(start, _)| *start);

        let has_content = cells.iter().any(|(_, cell)| {
            cell.blocks.iter().any(|block| match block {
                Block::Para(para) => !para.is_empty(),
                _ => true,
            })
        });
        let height_pt = match info.and_then(|info| info.height_pt) {
            Some(height) => Some(height),
            // 空行在 Excel 里仍占默认行高。
            None if !has_content => Some(sheet.default_row_height),
            None => None,
        };

        rows.push(Row {
            cells: cells.into_iter().map(|(_, cell)| cell).collect(),
            is_header: false,
            height_pt,
            height_rule: if height_pt.is_some() {
                RowHeightRule::Exact
            } else {
                RowHeightRule::Auto
            },
        });
    }

    if rows.is_empty() || grid.is_empty() {
        return None;
    }

    let default_font = styles.default_font();
    Some(FlowDoc {
        page: sheet.page,
        blocks: vec![Block::Table(Table {
            grid,
            rows,
            indent_left_pt: 0.0,
        })],
        header: Vec::new(),
        footer: Vec::new(),
        default_run: default_font.to_ir(),
        default_para: ParaProps::default(),
        numbering: NumberingDefs::default(),
    })
}

fn build_cell(
    source: Option<&CellSource>,
    styles: &Styles,
    date1904: bool,
    grid_span: usize,
    v_merge: VMerge,
) -> Cell {
    let xf = source
        .and_then(|source| styles.cell_xfs.get(source.style))
        .cloned()
        .unwrap_or_default();
    let font = styles.fonts.get(xf.font).cloned().unwrap_or_default();

    let (inlines, kind) = match source.map(|source| &source.value) {
        Some(CellValue::Text(runs)) => (
            runs.iter()
                .filter(|run| !run.text.is_empty())
                .map(|run| Inline::Text {
                    text: run.text.clone(),
                    props: merge_font(&font, run.font.as_ref()),
                })
                .collect::<Vec<_>>(),
            Align::Left,
        ),
        Some(CellValue::Number(value)) => {
            let text = numfmt::format_value(*value, &xf.num_fmt, date1904);
            (text_inlines(&font, text), Align::Right)
        }
        Some(CellValue::Bool(value)) => (
            text_inlines(&font, if *value { "TRUE" } else { "FALSE" }.to_owned()),
            Align::Center,
        ),
        Some(CellValue::Error(text)) => (text_inlines(&font, text.clone()), Align::Left),
        Some(CellValue::Empty) | None => (Vec::new(), Align::Left),
    };

    // 常规对齐：数字靠右，布尔值居中，文本靠左。
    let align = match xf.horizontal.as_deref() {
        Some("left") => Align::Left,
        Some("center") | Some("centerContinuous") | Some("distributed") => Align::Center,
        Some("right") => Align::Right,
        Some("justify") => Align::Justify,
        _ => kind,
    };

    let valign = match xf.vertical.as_deref() {
        Some("top") => VAlign::Top,
        Some("center") => VAlign::Center,
        // Excel 默认底对齐。
        _ => VAlign::Bottom,
    };

    let blocks = if inlines.is_empty() {
        Vec::new()
    } else {
        vec![Block::Para(Para {
            props: ParaProps {
                align,
                ..ParaProps::default()
            },
            inlines,
        })]
    };

    Cell {
        blocks,
        grid_span: grid_span as u16,
        v_merge,
        shading: styles.fills.get(xf.fill).copied().flatten(),
        valign,
        borders: styles.borders.get(xf.border).copied().unwrap_or_default(),
    }
}

fn text_inlines(font: &FontDef, text: String) -> Vec<Inline> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![Inline::Text {
        text,
        props: font.to_ir(),
    }]
}

/// 单元格字体上叠加富文本片段自己的格式。
fn merge_font(base: &FontDef, over: Option<&FontDef>) -> RunProps {
    let mut props = base.to_ir();
    if let Some(over) = over {
        if let Some(size) = over.size_pt {
            props.size_pt = Some(size);
        }
        if let Some(bold) = over.bold {
            props.bold = bold;
        }
        if let Some(italic) = over.italic {
            props.italic = italic;
        }
        if let Some(underline) = over.underline {
            props.underline = underline;
        }
        if let Some(strike) = over.strike {
            props.strike = strike;
        }
        if let Some(color) = over.color {
            props.color = Some(color);
        }
        if let Some(name) = &over.name {
            props.font = Some(name.clone());
        }
    }
    props
}
