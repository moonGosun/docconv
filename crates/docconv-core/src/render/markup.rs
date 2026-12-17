//! 中间文档模型 → Typst 标记。
//!
//! 文本一律以字符串字面量输出（`#"…"`），这样 Word 里的特殊字符、
//! 连续空格和直引号都能原样保留，只有 `\` 与 `"` 需要转义。

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::ir::*;

use super::world::font_available;

/// 文档指定的字体都不在系统里时，退到这些中文字体。
const CJK_FALLBACKS: &[&str] = &[
    "PingFang SC",
    "Hiragino Sans GB",
    "Heiti SC",
    "Songti SC",
    "Microsoft YaHei",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "SimSun",
];

/// Word 单元格默认左右边距约 0.19cm。
const CELL_INSET_X: f32 = 5.4;
const CELL_INSET_Y: f32 = 3.0;

/// 把一份流式文档排成 Typst 标记。
pub fn flow_to_markup(doc: &FlowDoc, assets: &[AssetData]) -> String {
    let mut renderer = Renderer::new(doc, assets);
    renderer.page_setup();
    renderer.text_setup();
    renderer.body();
    renderer.out
}

/// 把多份流式文档拼成一份标记（Excel 的每个工作表一份）。
///
/// 文字设置取第一份，页面设置逐份切换，工作表之间强制分页。
pub fn flows_to_markup(docs: &[FlowDoc], assets: &[AssetData]) -> String {
    let mut out = String::new();
    for (index, doc) in docs.iter().enumerate() {
        let mut renderer = Renderer::new(doc, assets);
        if index == 0 {
            renderer.text_setup();
        } else {
            out.push_str("#pagebreak(weak: false)\n\n");
        }
        renderer.page_setup();
        renderer.body();
        out.push_str(&renderer.out);
    }
    out
}

/// 页面与文字设置（幻灯片自己拼形状，页眉页脚在这里统一输出）。
pub fn preamble(doc: &FlowDoc, assets: &[AssetData]) -> String {
    let mut renderer = Renderer::new(doc, assets);
    renderer.page_setup();
    renderer.text_setup();
    renderer.out
}

/// 只渲染若干块，不带页面与文字设置（幻灯片里的形状用）。
///
/// `line_pad_em` 给每个段落块补上下留白：中文字体的行高度量常小于字形高度，
/// 不补的话相邻段落的字形会互相压住。
pub fn blocks_to_markup(
    doc: &FlowDoc,
    assets: &[AssetData],
    blocks: &[Block],
    line_pad_em: f32,
) -> String {
    let mut renderer = Renderer::new(doc, assets);
    renderer.line_pad_em = line_pad_em;
    for block in blocks {
        let markup = renderer.block(block);
        renderer.out.push_str(&markup);
    }
    renderer.out
}

struct Renderer<'a> {
    doc: &'a FlowDoc,
    assets: &'a [AssetData],
    out: String,
    /// (numId, 层级) → 当前序号。
    counters: HashMap<(u32, u8), u32>,
    /// 表格嵌套深度；表格里不能分页。
    in_table: u32,
    base_size: f32,
    default_fonts: Vec<String>,
    line_pad_em: f32,
}

impl<'a> Renderer<'a> {
    fn new(doc: &'a FlowDoc, assets: &'a [AssetData]) -> Self {
        Self {
            doc,
            assets,
            out: String::new(),
            counters: HashMap::new(),
            in_table: 0,
            base_size: doc.default_run.size_pt.unwrap_or(11.0),
            default_fonts: font_list(&doc.default_run),
            line_pad_em: 0.0,
        }
    }

    fn page_setup(&mut self) {
        let header = if self.doc.header.is_empty() {
            None
        } else {
            Some(blocks_to_markup(
                self.doc,
                self.assets,
                &self.doc.header,
                0.0,
            ))
        };
        let footer = if self.doc.footer.is_empty() {
            None
        } else {
            Some(blocks_to_markup(
                self.doc,
                self.assets,
                &self.doc.footer,
                0.0,
            ))
        };
        let page = self.doc.page;
        let mut args = vec![
            format!("width: {}pt", num(page.width_pt)),
            format!("height: {}pt", num(page.height_pt)),
            format!(
                "margin: (top: {}pt, right: {}pt, bottom: {}pt, left: {}pt)",
                num(page.margin_top_pt),
                num(page.margin_right_pt),
                num(page.margin_bottom_pt),
                num(page.margin_left_pt),
            ),
        ];
        if let Some(markup) = header
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            args.push(format!("header: [{markup}]"));
        }
        if let Some(markup) = footer
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            args.push(format!("footer: [{markup}]"));
        }
        let _ = writeln!(self.out, "#set page({})", args.join(", "));
    }

    fn text_setup(&mut self) {
        let mut fonts = self.default_fonts.clone();
        if fonts.is_empty() {
            if let Some(fallback) = CJK_FALLBACKS.iter().find(|name| font_available(name)) {
                fonts.push((*fallback).to_owned());
            }
        }

        let mut args = vec![
            format!("size: {}pt", num(self.base_size)),
            "lang: \"zh\"".to_owned(),
        ];
        if !fonts.is_empty() {
            args.push(format!("font: ({})", font_array(&fonts)));
        }
        let _ = writeln!(self.out, "#set text({})", args.join(", "));
        // 标题的上下间距改由外层 block 控制，否则书签会失效。
        let _ = writeln!(self.out, "#show heading: set block(above: 0pt, below: 0pt)");
        self.out.push('\n');
    }

    fn body(&mut self) {
        for block in &self.doc.blocks {
            let markup = self.block(block);
            self.out.push_str(&markup);
        }
    }

    // ------------------------------------------------------------ 块

    fn block(&mut self, block: &Block) -> String {
        let markup = match block {
            Block::Para(para) => self.para(para),
            Block::Table(table) => self.table(table),
            Block::PageBreak => {
                if self.in_table > 0 {
                    String::new()
                } else {
                    "#pagebreak(weak: true)".to_owned()
                }
            }
        };
        // 块之间必须空一行，否则 Typst 会把它们并进同一个段落，间距与对齐都会失效。
        let trimmed = markup.trim_end();
        if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}\n\n")
        }
    }

    fn para(&mut self, para: &Para) -> String {
        let segments = split_page_breaks(&para.inlines);
        let mut pieces = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 && self.in_table == 0 {
                pieces.push("#pagebreak(weak: true)".to_owned());
            }
            // 分页切出来的空片段不占位置。
            if segment.is_empty() && segments.len() > 1 {
                continue;
            }
            let markup = self.para_segment(para, segment, index == 0);
            if !markup.trim().is_empty() {
                pieces.push(markup.trim_end().to_owned());
            }
        }
        pieces.join("\n\n")
    }

    fn para_segment(&mut self, para: &Para, inlines: &[Inline], first: bool) -> String {
        let props = &para.props;
        let mut out = String::new();
        if first && props.page_break_before && self.in_table == 0 {
            out.push_str("#pagebreak(weak: true)\n\n");
        }

        let body = self.inlines(inlines);
        let marker = self.marker(props);
        let size = self.para_size(inlines);

        if body.is_empty() && marker.is_none() {
            // Word 的空段落占一行高度。
            let height = line_height(props.line_spacing, size);
            let _ = writeln!(
                out,
                "#block(above: {}pt, below: {}pt, height: {}pt)[]",
                num(props.space_before_pt),
                num(props.space_after_pt),
                num(height),
            );
            return out;
        }

        let mut content = String::new();
        if let Some((text, hanging)) = marker {
            let marker_props = inlines
                .iter()
                .find_map(|inline| match inline {
                    Inline::Text { props, .. } => Some(props.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let mut marker_body = String::new();
            push_text(&mut marker_body, &text);
            let marker = self.wrap_run(&marker_props, marker_body);
            if hanging > 0.0 {
                // 编号比悬挂宽度宽时把正文整体右推，而不是让编号压住正文。
                let _ = write!(
                    content,
                    "#context {{ let m = [{}]; box(width: calc.max({}pt, measure(m).width + {}pt))[#m] }}",
                    marker,
                    num(hanging),
                    num(size * 0.35),
                );
            } else {
                content.push_str(&marker);
                content.push_str("#h(0.6em)");
            }
        }
        content.push_str(&body);

        let mut block_args = vec![
            // 默认宽度是内容宽度，底纹与对齐都要求撑满版心。
            "width: 100%".to_owned(),
            format!("above: {}pt", num(props.space_before_pt)),
            format!("below: {}pt", num(props.space_after_pt)),
        ];
        // 悬挂缩进把首行拉回左侧，正缩进交给 par 的 first-line-indent。
        let inset_left = props.indent_left_pt + props.first_line_pt.min(0.0);
        let pad = size * self.line_pad_em;
        if inset_left > 0.0 || props.indent_right_pt > 0.0 || pad > 0.0 {
            block_args.push(format!(
                "inset: (left: {}pt, right: {}pt, top: {}pt, bottom: {}pt)",
                num(inset_left),
                num(props.indent_right_pt),
                num(pad),
                num(pad),
            ));
        }
        if let Some(color) = props.shading {
            block_args.push(format!("fill: {}", rgb(color)));
        }
        if let Some(border) = props.left_border {
            block_args.push(format!(
                "stroke: (left: {}pt + {})",
                num(border.width_pt),
                rgb(border.color),
            ));
        }

        let inner = match props.outline_level {
            // 标题必须保留 heading 元素，PDF 才会生成书签。
            Some(level) => self.align(props.align, format!("#heading(level: {level})[{content}]")),
            None => {
                let mut par_args = Vec::new();
                if let Some(em) = leading_em(props.line_spacing, size) {
                    par_args.push(format!("leading: {}em", num(em)));
                }
                if props.first_line_pt > 0.0 {
                    par_args.push(format!("first-line-indent: {}pt", num(props.first_line_pt)));
                } else if props.first_line_pt < 0.0 {
                    par_args.push(format!("hanging-indent: {}pt", num(-props.first_line_pt)));
                }
                if props.align == Align::Justify {
                    par_args.push("justify: true".to_owned());
                }
                let par = format!("#par({})[{content}]", par_args.join(", "));
                self.align(props.align, par)
            }
        };

        let _ = writeln!(out, "#block({})[{}]", block_args.join(", "), inner);
        out
    }

    fn align(&self, align: Align, content: String) -> String {
        match align {
            Align::Left | Align::Justify => content,
            Align::Center => format!("#align(center)[{content}]"),
            Align::Right => format!("#align(right)[{content}]"),
        }
    }

    // ------------------------------------------------------------ 行内

    fn inlines(&self, inlines: &[Inline]) -> String {
        let mut out = String::new();
        let mut pending: Option<(RunProps, String)> = None;

        for inline in inlines {
            match inline {
                Inline::Text { text, props } => {
                    let same = pending
                        .as_ref()
                        .is_some_and(|(current, _)| current == props);
                    if same {
                        if let Some((_, body)) = pending.as_mut() {
                            push_text(body, text);
                        }
                    } else {
                        if let Some((props, body)) = pending.take() {
                            out.push_str(&self.wrap_run(&props, body));
                        }
                        let mut body = String::new();
                        push_text(&mut body, text);
                        pending = Some((props.clone(), body));
                    }
                }
                other => {
                    if let Some((props, body)) = pending.take() {
                        out.push_str(&self.wrap_run(&props, body));
                    }
                    out.push_str(&self.other_inline(other));
                }
            }
        }
        if let Some((props, body)) = pending.take() {
            out.push_str(&self.wrap_run(&props, body));
        }
        out
    }

    fn other_inline(&self, inline: &Inline) -> String {
        match inline {
            Inline::LineBreak => "#linebreak()".to_owned(),
            Inline::Tab => "#h(2em)".to_owned(),
            Inline::Image(image) => self.image(image),
            Inline::Math(source) => format!("${source}$"),
            // 分页符在 para() 里已经切段处理。
            Inline::PageBreak | Inline::Text { .. } => String::new(),
        }
    }

    fn wrap_run(&self, props: &RunProps, body: String) -> String {
        if body.is_empty() {
            return body;
        }
        let mut out = body;

        let args = self.text_args(props);
        if !args.is_empty() {
            out = format!("#text({args})[{out}]");
        }
        if props.underline {
            out = format!("#underline[{out}]");
        }
        if props.strike {
            out = format!("#strike[{out}]");
        }
        if let Some(color) = props.highlight {
            out = format!("#highlight(fill: {})[{out}]", rgb(color));
        }
        match props.vert_align {
            Some(VertAlign::Superscript) => out = format!("#super[{out}]"),
            Some(VertAlign::Subscript) => out = format!("#sub[{out}]"),
            None => {}
        }
        if props.caps {
            out = format!("#upper[{out}]");
        }
        if props.small_caps {
            out = format!("#smallcaps[{out}]");
        }
        if let Some(link) = &props.link {
            out = format!("#link({})[{out}]", quote(link));
        }
        out
    }

    /// 只输出与文档默认不同的属性，标记更短。
    fn text_args(&self, props: &RunProps) -> String {
        let default = &self.doc.default_run;
        let mut args = Vec::new();

        if props.bold != default.bold {
            args.push(format!(
                "weight: \"{}\"",
                if props.bold { "bold" } else { "regular" }
            ));
        }
        if props.italic != default.italic {
            args.push(format!(
                "style: \"{}\"",
                if props.italic { "italic" } else { "normal" }
            ));
        }
        if props.color != default.color {
            args.push(format!("fill: {}", rgb(props.color.unwrap_or_default())));
        }
        if props.size_pt != default.size_pt {
            if let Some(size) = props.size_pt {
                args.push(format!("size: {}pt", num(size)));
            }
        }
        if props.font != default.font || props.east_asian_font != default.east_asian_font {
            let fonts = font_list(props);
            if !fonts.is_empty() && fonts != self.default_fonts {
                args.push(format!("font: {}", font_array(&fonts)));
            }
        }
        args.join(", ")
    }

    fn image(&self, image: &ImageRef) -> String {
        let Some(asset) = self.assets.get(image.asset) else {
            return String::new();
        };
        let max_width = self.doc.page.content_width_pt();
        let mut args = vec![quote(&asset.path)];
        match (image.width_pt, image.height_pt) {
            (Some(width), Some(height)) => {
                let scale = if width > max_width {
                    max_width / width
                } else {
                    1.0
                };
                args.push(format!("width: {}pt", num(width * scale)));
                args.push(format!("height: {}pt", num(height * scale)));
                args.push("fit: \"stretch\"".to_owned());
            }
            (Some(width), None) => args.push(format!("width: {}pt", num(width.min(max_width)))),
            (None, Some(height)) => args.push(format!("height: {}pt", num(height))),
            (None, None) => args.push("width: 100%".to_owned()),
        }
        format!("#box(image({}))", args.join(", "))
    }

    fn para_size(&self, inlines: &[Inline]) -> f32 {
        inlines
            .iter()
            .filter_map(|inline| match inline {
                Inline::Text { props, .. } => props.size_pt,
                _ => None,
            })
            .max_by(|a, b| a.total_cmp(b))
            .unwrap_or(self.base_size)
    }

    // ------------------------------------------------------------ 编号

    /// 返回列表项的 (编号文本, 悬挂宽度)。
    fn marker(&mut self, props: &ParaProps) -> Option<(String, f32)> {
        let reference = props.numbering?;
        let doc = self.doc;
        let list = doc.numbering.lists.get(&reference.num_id)?;
        let level = list.levels.get(reference.level as usize)?;

        // 进入更浅的层级时，深层级的计数作废。
        self.counters
            .retain(|(num_id, depth), _| *num_id != reference.num_id || *depth <= reference.level);
        let counter = self
            .counters
            .entry((reference.num_id, reference.level))
            .or_insert(level.start);
        let value = *counter;
        *counter = value + 1;

        let text = match level.format {
            NumberFormat::Bullet => bullet_char(&level.text),
            _ => self.level_text(level, list, reference, value),
        };
        if text.trim().is_empty() {
            return None;
        }
        Some((text, (-props.first_line_pt).max(0.0)))
    }

    /// 把 `lvlText` 里的 `%1`、`%2` 换成对应层级的当前序号。
    fn level_text(
        &self,
        level: &LevelDef,
        list: &ListDef,
        reference: NumberingRef,
        current: u32,
    ) -> String {
        let chars: Vec<char> = level.text.chars().collect();
        let mut out = String::new();
        let mut index = 0;
        while index < chars.len() {
            let next = chars.get(index + 1).copied();
            match next {
                Some(digit) if chars[index] == '%' && digit.is_ascii_digit() && digit != '0' => {
                    let level_index = (digit as u8 - b'1') as usize;
                    let value = if level_index == reference.level as usize {
                        current
                    } else {
                        self.counters
                            .get(&(reference.num_id, level_index as u8))
                            .copied()
                            .unwrap_or_else(|| {
                                list.levels.get(level_index).map(|l| l.start).unwrap_or(1)
                            })
                    };
                    let format = list
                        .levels
                        .get(level_index)
                        .map(|l| l.format)
                        .unwrap_or(NumberFormat::Decimal);
                    out.push_str(&format_number(value, format));
                    index += 2;
                }
                _ => {
                    out.push(chars[index]);
                    index += 1;
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ 表格

    fn table(&mut self, table: &Table) -> String {
        let content_width = (self.doc.page.content_width_pt() - table.indent_left_pt).max(36.0);
        let mut args = Vec::new();
        let widths = columns(table, content_width);
        match widths.as_deref() {
            Some(widths) => args.push(format!(
                "columns: ({})",
                widths
                    .iter()
                    .map(|width| format!("{}pt", num(*width)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            None => args.push(format!("columns: {}", column_count(table))),
        }
        args.push(format!(
            "inset: (x: {}pt, y: {}pt)",
            num(CELL_INSET_X),
            num(CELL_INSET_Y)
        ));
        // 表格默认会给没有边框的单元格画黑色竖线，必须显式关掉。
        args.push("stroke: none".to_owned());
        if table.rows.iter().any(|row| row.height_pt.is_some()) {
            let count = column_count(table);
            let frame_widths = widths.unwrap_or_else(|| {
                vec![content_width / count as f32; count]
            });
            let rows = table
                .rows
                .iter()
                .map(|row| match (row.height_pt, row.height_rule) {
                    // Typst 的固定行高会让超出的文字直接溢出，和下一行重叠。
                    // 最小行高（Word 的 atLeast）在内容放不下时退回 auto，
                    // 放得下时仍保留指定高度（例如签名栏的空白行）。
                    (Some(height), RowHeightRule::AtLeast) => {
                        let needed = self.estimate_row_height(row, &frame_widths, count);
                        if needed > height + 0.5 {
                            "auto".to_owned()
                        } else {
                            format!("{}pt", num(height))
                        }
                    }
                    (Some(height), RowHeightRule::Exact) => format!("{}pt", num(height)),
                    _ => "auto".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            args.push(format!("rows: ({rows})"));
        }

        self.in_table += 1;
        let starts = column_starts(table);
        let mut header = Vec::new();
        let mut children = Vec::new();
        let mut leading = true;
        for (row_index, row) in table.rows.iter().enumerate() {
            let cells = self.row_cells(table, row, row_index, &starts);
            if leading && row.is_header {
                header.extend(cells);
            } else {
                leading = false;
                children.extend(cells);
            }
        }
        self.in_table -= 1;

        if !header.is_empty() {
            children.insert(0, format!("table.header({})", header.join(", ")));
        }
        let markup = format!("#table({}, {})", args.join(", "), children.join(", "));

        let mut out = String::new();
        if table.indent_left_pt > 0.0 {
            let _ = writeln!(
                out,
                "#block(inset: (left: {}pt))[{markup}]",
                num(table.indent_left_pt)
            );
        } else {
            let _ = writeln!(out, "{markup}");
        }
        out
    }

    /// 估算表格一行内容排版后的最小高度（含单元格内边距与段落间距）。
    /// 只用于判断固定行高是否会溢出，宁可估大一点也不要让文字重叠。
    fn estimate_row_height(&self, row: &Row, widths: &[f32], column_count: usize) -> f32 {
        let mut best: f32 = 0.0;
        let mut column = 0usize;
        for cell in &row.cells {
            let span = cell.grid_span.max(1) as usize;
            let available = widths
                .iter()
                .skip(column)
                .take(span)
                .copied()
                .sum::<f32>()
                - CELL_INSET_X * 2.0;
            column = (column + span).min(column_count.max(1));
            if cell.v_merge == VMerge::Continue {
                continue;
            }
            let available = available.max(12.0);
            for block in &cell.blocks {
                match block {
                    Block::Para(para) => {
                        let size = self.para_size(&para.inlines);
                        let lines = count_wrapped_lines(
                            &para.inlines,
                            size,
                            self.base_size,
                            available,
                        );
                        let height = para.props.space_before_pt
                            + para.props.space_after_pt
                            + lines as f32 * line_height(para.props.line_spacing, size)
                            + CELL_INSET_Y * 2.0;
                        best = best.max(height);
                    }
                    Block::Table(nested) => {
                        let nested_height = nested
                            .rows
                            .iter()
                            .map(|child| {
                                self.estimate_row_height(child, widths, column_count)
                            })
                            .sum::<f32>();
                        best = best.max(nested_height + CELL_INSET_Y * 2.0);
                    }
                    Block::PageBreak => {}
                }
            }
        }
        best
    }

    fn row_cells(
        &mut self,
        table: &Table,
        row: &Row,
        row_index: usize,
        starts: &[Vec<usize>],
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (index, cell) in row.cells.iter().enumerate() {
            // 被上方单元格合并掉的格子不出内容。
            if cell.v_merge == VMerge::Continue {
                continue;
            }

            let mut args = Vec::new();
            let colspan = cell.grid_span.max(1);
            if colspan > 1 {
                args.push(format!("colspan: {colspan}"));
            }
            if cell.v_merge == VMerge::Restart {
                let span = rowspan(table, starts, row_index, starts[row_index][index]);
                if span > 1 {
                    args.push(format!("rowspan: {span}"));
                }
            }
            if let Some(color) = cell.shading {
                args.push(format!("fill: {}", rgb(color)));
            }
            match cell.valign {
                VAlign::Top => {}
                VAlign::Center => args.push("align: horizon".to_owned()),
                VAlign::Bottom => args.push("align: bottom".to_owned()),
            }
            if let Some(stroke) = stroke_dict(&cell.borders) {
                args.push(format!("stroke: {stroke}"));
            }

            let content = self.cell_content(cell);
            if args.is_empty() {
                out.push(format!("[{content}]"));
            } else {
                out.push(format!("table.cell({})[{content}]", args.join(", ")));
            }
        }
        out
    }

    fn cell_content(&mut self, cell: &Cell) -> String {
        let mut out = String::new();
        for block in &cell.blocks {
            out.push_str(&self.block(block));
        }
        out
    }
}

// ---------------------------------------------------------------- 表格辅助

/// 每一行里各单元格起始的网格列。
fn column_starts(table: &Table) -> Vec<Vec<usize>> {
    table
        .rows
        .iter()
        .map(|row| {
            let mut column = 0;
            row.cells
                .iter()
                .map(|cell| {
                    let start = column;
                    column += cell.grid_span.max(1) as usize;
                    start
                })
                .collect()
        })
        .collect()
}

/// 纵向合并单元格要跨几行。
fn rowspan(table: &Table, starts: &[Vec<usize>], row_index: usize, column: usize) -> usize {
    let mut span = 1;
    for next in row_index + 1..table.rows.len() {
        let row = &table.rows[next];
        let mut continues = false;
        for (index, cell) in row.cells.iter().enumerate() {
            let start = starts[next][index];
            if start <= column && column < start + cell.grid_span.max(1) as usize {
                continues = cell.v_merge == VMerge::Continue;
                break;
            }
        }
        if !continues {
            break;
        }
        span += 1;
    }
    span
}

fn column_count(table: &Table) -> usize {
    table
        .rows
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| cell.grid_span.max(1) as usize)
                .sum::<usize>()
        })
        .max()
        .unwrap_or(1)
        .max(1)
}

/// 列宽；网格缺失或超出版心时返回 `None`，交给 Typst 自动分列。
fn columns(table: &Table, content_width: f32) -> Option<Vec<f32>> {
    if table.grid.is_empty() {
        return None;
    }
    let count = column_count(table).max(table.grid.len());
    let mut widths = table.grid.clone();
    if widths.iter().any(|width| *width <= 0.0) {
        widths = vec![content_width / count as f32; count];
    }
    widths.resize(count, content_width / count as f32);

    let total: f32 = widths.iter().sum();
    if total > content_width {
        let scale = content_width / total;
        for width in widths.iter_mut() {
            *width *= scale;
        }
    }
    Some(widths)
}

fn stroke_dict(borders: &CellBorders) -> Option<String> {
    if borders.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for (side, border) in [
        ("top", borders.top),
        ("right", borders.right),
        ("bottom", borders.bottom),
        ("left", borders.left),
    ] {
        if let Some(border) = border {
            parts.push(format!(
                "{side}: {}pt + {}",
                num(border.width_pt),
                rgb(border.color)
            ));
        }
    }
    Some(format!("({})", parts.join(", ")))
}

// ---------------------------------------------------------------- 文本与数值

/// 文本片段按换行、制表符切开，中间插排版指令。
fn push_text(out: &mut String, text: &str) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut rest = normalized.as_str();
    while let Some(index) = rest.find(['\n', '\t']) {
        push_literal(out, &rest[..index]);
        match rest[index..].chars().next() {
            Some('\n') => out.push_str("#linebreak()"),
            _ => out.push_str("#h(2em)"),
        }
        rest = &rest[index + 1..];
    }
    push_literal(out, rest);
}

fn push_literal(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    // 必须用代码表达式而不是内容块：`#f[a]` 后面再跟 `[b]` 会被当成 f 的第二个参数。
    out.push_str("#\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn quote(text: &str) -> String {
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

/// 长度最多保留两位小数。
pub(crate) fn num(value: f32) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let mut text = format!("{rounded}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

pub(crate) fn rgb(color: Rgb) -> String {
    format!("rgb(\"{}\")", color.to_hex())
}

/// 只保留系统里装了的字体，缺失的交给 Typst 回退。
fn font_list(props: &RunProps) -> Vec<String> {
    let mut names: Vec<&str> = Vec::new();
    for name in [props.font.as_deref(), props.east_asian_font.as_deref()]
        .into_iter()
        .flatten()
    {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
        .into_iter()
        .filter(|name| font_available(name))
        .map(str::to_owned)
        .collect()
}

fn font_array(fonts: &[String]) -> String {
    let quoted: Vec<String> = fonts.iter().map(|font| quote(font)).collect();
    format!("({})", quoted.join(", "))
}

/// 行高（基线到基线）的近似值。
fn line_height(spacing: Option<LineSpacing>, size: f32) -> f32 {
    match spacing {
        None => size * 1.32,
        Some(LineSpacing::Multiple(factor)) => size * 1.32 * factor,
        Some(LineSpacing::Exact(pt)) | Some(LineSpacing::AtLeast(pt)) => pt.max(size * 1.2),
    }
}

/// 估算段落换行后的行数（包含显式换行）；用于表格最小行高判断。
fn count_wrapped_lines(
    inlines: &[Inline],
    size: f32,
    base_size: f32,
    available: f32,
) -> usize {
    let mut lines = 1usize;
    let mut width = 0.0f32;
    for inline in inlines {
        match inline {
            Inline::Text { text, props } => {
                let font_size = props.size_pt.unwrap_or(base_size);
                for (index, part) in text.split('\n').enumerate() {
                    if index > 0 {
                        lines += 1;
                        width = 0.0;
                    }
                    for ch in part.chars() {
                        width += char_width_em(ch) * font_size;
                        while width > available && width > 0.0 {
                            lines += 1;
                            width -= available;
                        }
                    }
                }
            }
            Inline::Math(math) => {
                width += math.chars().count() as f32 * size * 0.5;
                while width > available && width > 0.0 {
                    lines += 1;
                    width -= available;
                }
            }
            Inline::LineBreak | Inline::PageBreak => {
                lines += 1;
                width = 0.0;
            }
            Inline::Tab => {
                width += size * 2.0;
            }
            Inline::Image(image) => {
                let height = image
                    .height_pt
                    .unwrap_or_else(|| image.width_pt.unwrap_or(size * 4.0));
                lines = lines.max(1);
                width += image.width_pt.unwrap_or(height);
                if width > available {
                    lines += 1;
                    width = 0.0;
                }
            }
        }
    }
    lines.max(1)
}

fn char_width_em(ch: char) -> f32 {
    match ch {
        ' ' => 0.3,
        '\t' => 2.0,
        c if c.is_ascii_digit() => 0.56,
        c if c.is_ascii_uppercase() => 0.66,
        c if c.is_ascii() => 0.52,
        c if ('\u{2E80}'..='\u{9FFF}').contains(&c)
            || ('\u{F900}'..='\u{FAFF}').contains(&c)
            || ('\u{FF00}'..='\u{FFEF}').contains(&c) =>
        {
            1.0
        }
        _ => 0.85,
    }
}

/// Typst 的 leading 是行间额外空隙，字面高度约占 1.2em。
fn leading_em(spacing: Option<LineSpacing>, size: f32) -> Option<f32> {
    let em = (line_height(spacing, size) - size * 1.2) / size;
    (em > 0.01).then_some(em)
}

fn format_number(value: u32, format: NumberFormat) -> String {
    match format {
        NumberFormat::Decimal => value.to_string(),
        NumberFormat::UpperRoman => roman(value).to_uppercase(),
        NumberFormat::LowerRoman => roman(value),
        NumberFormat::UpperLetter => letters(value).to_uppercase(),
        NumberFormat::LowerLetter => letters(value),
        NumberFormat::Bullet => "•".to_owned(),
        NumberFormat::None => String::new(),
    }
}

fn roman(mut value: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (unit, symbol) in TABLE {
        while value >= unit {
            out.push_str(symbol);
            value -= unit;
        }
    }
    out
}

fn letters(mut value: u32) -> String {
    let mut out = String::new();
    while value > 0 {
        let index = (value - 1) % 26;
        out.insert(0, (b'a' + index as u8) as char);
        value = (value - 1) / 26;
    }
    out
}

/// Word 的项目符号常落在 Symbol 字体的私用区。
fn bullet_char(text: &str) -> String {
    let Some(ch) = text.chars().find(|ch| !ch.is_whitespace()) else {
        return "•".to_owned();
    };
    match ch {
        '\u{F0B7}' | '\u{2022}' => "•".to_owned(),
        '\u{F0A7}' | '\u{25AA}' => "▪".to_owned(),
        '\u{F0FC}' | '\u{2713}' => "✓".to_owned(),
        '\u{F0D8}' => "➢".to_owned(),
        ch if ('\u{F000}'..='\u{F0FF}').contains(&ch) || ch.is_control() => "•".to_owned(),
        ch => ch.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_doc(text: &str, height: f32, rule: RowHeightRule) -> FlowDoc {
        FlowDoc {
            page: PageSetup::a4(),
            blocks: vec![Block::Table(Table {
                grid: vec![70.0],
                rows: vec![Row {
                    cells: vec![Cell {
                        blocks: vec![Block::Para(Para {
                            props: ParaProps {
                                line_spacing: Some(LineSpacing::Multiple(1.2)),
                                ..ParaProps::default()
                            },
                            inlines: vec![Inline::Text {
                                text: text.to_owned(),
                                props: RunProps {
                                    size_pt: Some(12.0),
                                    ..RunProps::default()
                                },
                            }],
                        })],
                        ..Cell::default()
                    }],
                    height_pt: Some(height),
                    height_rule: rule,
                    ..Row::default()
                }],
                indent_left_pt: 0.0,
            })],
            ..FlowDoc::default()
        }
    }

    #[test]
    fn overflowing_at_least_row_falls_back_to_auto() {
        let markup = flow_to_markup(
            &table_doc("设备标准物资类别代号与名称和参考指南", 24.0, RowHeightRule::AtLeast),
            &[],
        );
        assert!(markup.contains("rows: (auto)"), "{markup}");
    }

    #[test]
    fn at_least_row_keeps_height_when_content_fits() {
        let markup = flow_to_markup(
            &table_doc("签名", 90.0, RowHeightRule::AtLeast),
            &[],
        );
        assert!(markup.contains("rows: (90pt)"), "{markup}");
    }

    #[test]
    fn exact_row_stays_fixed() {
        let markup = flow_to_markup(
            &table_doc("设备标准物资类别代号与名称和参考指南", 24.0, RowHeightRule::Exact),
            &[],
        );
        assert!(markup.contains("rows: (24pt)"), "{markup}");
    }
}

#[allow(clippy::items_after_test_module)]
fn split_page_breaks(inlines: &[Inline]) -> Vec<Vec<Inline>> {
    let mut segments: Vec<Vec<Inline>> = vec![Vec::new()];
    for inline in inlines {
        match inline {
            Inline::PageBreak => segments.push(Vec::new()),
            other => segments
                .last_mut()
                .expect("至少有一个片段")
                .push(other.clone()),
        }
    }
    segments
}
