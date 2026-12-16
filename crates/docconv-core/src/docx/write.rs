//! 中间文档模型 → DOCX。
//!
//! 支持段落、字符格式、分页符、表格、页眉页脚、超链接；
//! 扫描件 PDF 还会把整页图片和 OCR 文本一起写入。数学标记暂不输出。

use std::io::Cursor;

use docx_rs::{
    AlignmentType, BorderType, BreakType, Caps, Document, Docx, Footer, Header, HeightRule,
    Hyperlink, HyperlinkType, LineSpacing as DocxLineSpacing, LineSpacingType, PageMargin,
    PageSize, Paragraph, ParagraphBorder, ParagraphBorderPosition, ParagraphBorders, Pic, Run,
    RunFonts, Shading, SpecialIndentType, Table as DocxTable, TableBorders, TableCell,
    TableCellBorder, TableCellBorderPosition, TableCellBorders, TableLayoutType, TableRow,
    VAlignType, VMergeType, VertAlign as DocxVertAlign, VertAlignType, WidthType,
};

use crate::error::{Error, Result};
use crate::ir::*;

/// 1pt = 20 twips。
fn twips(pt: f32) -> i32 {
    (pt * 20.0).round() as i32
}

fn hex_color(color: Rgb) -> String {
    color.to_hex().trim_start_matches('#').to_uppercase()
}

pub fn flow_to_docx(doc: &FlowDoc) -> Result<Vec<u8>> {
    let mut document = Document::new()
        .page_size(PageSize::new().size(
            twips(doc.page.width_pt).max(1) as u32,
            twips(doc.page.height_pt).max(1) as u32,
        ))
        .page_margin(PageMargin {
            top: twips(doc.page.margin_top_pt),
            left: twips(doc.page.margin_left_pt),
            bottom: twips(doc.page.margin_bottom_pt),
            right: twips(doc.page.margin_right_pt),
            header: twips(doc.page.header_pt),
            footer: twips(doc.page.footer_pt),
            gutter: 0,
        });

    for element in block_elements(&doc.blocks) {
        document = match element {
            DocElement::Paragraph(paragraph) => document.add_paragraph(*paragraph),
            DocElement::Table(table) => document.add_table(*table),
        };
    }

    let mut writer = Docx::new().document(document);
    if !doc.header.is_empty() {
        let mut header = Header::new();
        for element in block_elements(&doc.header) {
            header = match element {
                DocElement::Paragraph(paragraph) => header.add_paragraph(*paragraph),
                DocElement::Table(table) => header.add_table(*table),
            };
        }
        writer = writer.header(header);
    }
    if !doc.footer.is_empty() {
        let mut footer = Footer::new();
        for element in block_elements(&doc.footer) {
            footer = match element {
                DocElement::Paragraph(paragraph) => footer.add_paragraph(*paragraph),
                DocElement::Table(table) => footer.add_table(*table),
            };
        }
        writer = writer.footer(footer);
    }

    let mut out = Cursor::new(Vec::new());
    writer
        .pack(&mut out)
        .map_err(|err| Error::Other(format!("写入 Word 文档失败：{err}")))?;
    Ok(out.into_inner())
}

/// PDF → DOCX 的“原样还原”：每页用一张高清渲染图铺满原始纸张大小。
///
/// 页面边距、页眉页脚全部置零，图片尺寸使用 PDF 页面在 72 DPI 下的 pt 尺寸换算成 EMU，
/// 因此 Word 中看到的版式、图文、线条和颜色与 PDF 渲染结果一致，但文字不可编辑。
pub fn visual_pdf_to_docx(images: &[crate::pdf::images::PdfPageImage]) -> Result<Vec<u8>> {
    let Some(first) = images.first() else {
        return Err(Error::Pdf("PDF 中没有页面".into()));
    };

    let mut document = Document::new()
        .page_size(PageSize::new().size(
            twips(first.width_pt).max(1) as u32,
            twips(first.height_pt).max(1) as u32,
        ))
        .page_margin(PageMargin {
            top: 0,
            left: 0,
            bottom: 0,
            right: 0,
            header: 0,
            footer: 0,
            gutter: 0,
        });

    for (index, image) in images.iter().enumerate() {
        if image.width_px == 0 || image.height_px == 0 {
            continue;
        }
        let width_emu = (image.width_pt * 12700.0).round().max(1.0) as u32;
        let height_emu = (image.height_pt * 12700.0).round().max(1.0) as u32;
        let pic = Pic::new_with_dimensions(image.bytes.clone(), image.width_px, image.height_px)
            .size(width_emu, height_emu);
        let mut paragraph = Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(
                DocxLineSpacing::new()
                    .before(0)
                    .after(0)
                    .line_rule(LineSpacingType::Auto)
                    .line(240),
            )
            .add_run(Run::new().add_image(pic));
        if index > 0 {
            paragraph = paragraph.page_break_before(true);
        }
        document = document.add_paragraph(paragraph);
    }

    let mut out = Cursor::new(Vec::new());
    Docx::new()
        .document(document)
        .pack(&mut out)
        .map_err(|err| Error::Other(format!("写入 Word 文档失败：{err}")))?;
    Ok(out.into_inner())
}

/// 扫描件 PDF → DOCX：先按页嵌入原扫描图片（保留签名、勾选框和版面），
/// 可选在末尾附上 OCR 识别出的可编辑文本。
pub fn scanned_pdf_to_docx(
    images: &[crate::pdf::raster::ScannedImagePage],
    text_flow: Option<&FlowDoc>,
) -> Result<Vec<u8>> {
    let page = text_flow
        .map(|flow| flow.page.clone())
        .unwrap_or_else(PageSetup::a4);
    let mut document = Document::new()
        .page_size(PageSize::new().size(
            twips(page.width_pt).max(1) as u32,
            twips(page.height_pt).max(1) as u32,
        ))
        .page_margin(PageMargin {
            top: twips(page.margin_top_pt),
            left: twips(page.margin_left_pt),
            bottom: twips(page.margin_bottom_pt),
            right: twips(page.margin_right_pt),
            header: twips(page.header_pt),
            footer: twips(page.footer_pt),
            gutter: 0,
        });

    let content_width = (page.width_pt - page.margin_left_pt - page.margin_right_pt).max(1.0);
    let content_height = (page.height_pt - page.margin_top_pt - page.margin_bottom_pt).max(1.0);
    for (index, image) in images.iter().enumerate() {
        if image.width_px == 0 || image.height_px == 0 {
            continue;
        }
        let width_pt = if image.width_pt > 0.0 {
            image.width_pt
        } else {
            image.width_px as f32
        };
        let height_pt = if image.height_pt > 0.0 {
            image.height_pt
        } else {
            image.height_px as f32
        };
        let scale = (content_width / width_pt)
            .min(content_height * 0.96 / height_pt)
            .max(0.01);
        let pic = Pic::new_with_dimensions(
            image.png.clone(),
            image.width_px,
            image.height_px,
        )
        .size(
            (width_pt * scale * 12700.0).round().max(1.0) as u32,
            (height_pt * scale * 12700.0).round().max(1.0) as u32,
        );
        let mut paragraph = Paragraph::new()
            .align(AlignmentType::Center)
            .add_run(Run::new().add_image(pic));
        if index > 0 {
            paragraph = paragraph.page_break_before(true);
        }
        document = document.add_paragraph(paragraph);
    }

    if let Some(flow) = text_flow {
        if blocks_have_text(&flow.blocks) {
            document = document.add_paragraph(
                Paragraph::new()
                    .page_break_before(true)
                    .add_run(
                        Run::new()
                            .add_text("扫描件识别文本（可编辑）")
                            .bold()
                            .size(24),
                    ),
            );
            for element in block_elements(&flow.blocks) {
                document = match element {
                    DocElement::Paragraph(paragraph) => document.add_paragraph(*paragraph),
                    DocElement::Table(table) => document.add_table(*table),
                };
            }
        }
    }

    let mut out = Cursor::new(Vec::new());
    Docx::new()
        .document(document)
        .pack(&mut out)
        .map_err(|err| Error::Other(format!("写入 Word 文档失败：{err}")))?;
    Ok(out.into_inner())
}

fn blocks_have_text(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Para(para) => !para.inlines.is_empty(),
        Block::Table(table) => table
            .rows
            .iter()
            .any(|row| row.cells.iter().any(|cell| blocks_have_text(&cell.blocks))),
        Block::PageBreak => false,
    })
}

enum DocElement {
    Paragraph(Box<Paragraph>),
    Table(Box<DocxTable>),
}

/// 把块序列转换为 docx-rs 元素；分页符写成下一段的“段前分页”，避免多出空段落。
fn block_elements(blocks: &[Block]) -> Vec<DocElement> {
    let mut elements = Vec::new();
    let mut page_break_before = false;
    for block in blocks {
        match block {
            Block::Para(para) => {
                let mut paragraph = para_to_docx(para);
                if page_break_before {
                    paragraph = paragraph.page_break_before(true);
                    page_break_before = false;
                }
                elements.push(DocElement::Paragraph(Box::new(paragraph)));
            }
            Block::Table(table) => {
                if page_break_before {
                    elements.push(DocElement::Paragraph(Box::new(
                        Paragraph::new().page_break_before(true),
                    )));
                    page_break_before = false;
                }
                elements.push(DocElement::Table(Box::new(table_to_docx(table))));
            }
            Block::PageBreak => page_break_before = true,
        }
    }
    if page_break_before {
        elements.push(DocElement::Paragraph(Box::new(
            Paragraph::new().add_run(Run::new().add_break(BreakType::Page)),
        )));
    }
    elements
}

fn para_to_docx(para: &Para) -> Paragraph {
    let props = &para.props;
    let mut paragraph = Paragraph::new().align(match props.align {
        Align::Left => AlignmentType::Left,
        Align::Center => AlignmentType::Center,
        Align::Right => AlignmentType::Right,
        Align::Justify => AlignmentType::Both,
    });

    let special = if props.first_line_pt > 0.0 {
        Some(SpecialIndentType::FirstLine(twips(props.first_line_pt)))
    } else if props.first_line_pt < 0.0 {
        Some(SpecialIndentType::Hanging(-twips(props.first_line_pt)))
    } else {
        None
    };
    if props.indent_left_pt > 0.0 || props.indent_right_pt > 0.0 || special.is_some() {
        paragraph = paragraph.indent(
            Some(twips(props.indent_left_pt)),
            special,
            Some(twips(props.indent_right_pt)),
            None,
        );
    }

    let mut spacing = DocxLineSpacing::new()
        .before(twips(props.space_before_pt).max(0) as u32)
        .after(twips(props.space_after_pt).max(0) as u32);
    if let Some(line_spacing) = props.line_spacing {
        spacing = match line_spacing {
            LineSpacing::Multiple(multiple) => spacing
                .line_rule(LineSpacingType::Auto)
                .line((multiple * 240.0).round() as i32),
            LineSpacing::Exact(pt) => spacing.line_rule(LineSpacingType::Exact).line(twips(pt)),
            LineSpacing::AtLeast(pt) => spacing.line_rule(LineSpacingType::AtLeast).line(twips(pt)),
        };
    }
    paragraph = paragraph.line_spacing(spacing);

    if let Some(level) = props.outline_level {
        paragraph = paragraph.outline_lvl((level.saturating_sub(1)) as usize);
    }
    if props.keep_next {
        paragraph = paragraph.keep_next(true);
    }
    if props.page_break_before {
        paragraph = paragraph.page_break_before(true);
    }
    if let Some(shading) = props.shading {
        paragraph.property.shading = Some(Shading::new().fill(hex_color(shading)));
    }
    if let Some(border) = props.left_border {
        let border = ParagraphBorder::new(ParagraphBorderPosition::Left)
            .val(BorderType::Single)
            .size((border.width_pt * 8.0).round().max(1.0) as usize)
            .space(4)
            .color(hex_color(border.color));
        paragraph.property.borders = Some(ParagraphBorders::new().set(border));
    }

    for inline in &para.inlines {
        match inline {
            Inline::Text { text, props } => {
                if !text.is_empty() {
                    let run = run_to_docx(text, props);
                    let link = props.link.as_deref().filter(|link| !link.is_empty());
                    paragraph = match link {
                        Some(url) => paragraph.add_hyperlink(
                            Hyperlink::new(url, HyperlinkType::External).add_run(run),
                        ),
                        None => paragraph.add_run(run),
                    };
                }
            }
            Inline::LineBreak => {
                paragraph = paragraph.add_run(Run::new().add_break(BreakType::TextWrapping))
            }
            Inline::PageBreak => {
                paragraph = paragraph.add_run(Run::new().add_break(BreakType::Page))
            }
            Inline::Tab => paragraph = paragraph.add_run(Run::new().add_tab()),
            Inline::Math(_) | Inline::Image(_) => {}
        }
    }
    paragraph
}

fn table_to_docx(table: &Table) -> DocxTable {
    let rows: Vec<TableRow> = table
        .rows
        .iter()
        .map(|row| row_to_docx(row, &table.grid))
        .collect();
    let mut out = DocxTable::new(rows).set_borders(TableBorders::with_empty());
    if !table.grid.is_empty() {
        let grid: Vec<usize> = table
            .grid
            .iter()
            .map(|width| twips(*width).max(1) as usize)
            .collect();
        let total: usize = grid.iter().sum();
        out = out
            .set_grid(grid)
            .width(total, WidthType::Dxa)
            .layout(TableLayoutType::Fixed);
    }
    if table.indent_left_pt > 0.0 {
        out = out.indent(twips(table.indent_left_pt));
    }
    out
}

fn row_to_docx(row: &Row, grid: &[f32]) -> TableRow {
    let mut column = 0usize;
    let cells: Vec<TableCell> = row
        .cells
        .iter()
        .map(|cell| {
            let span = cell.grid_span.max(1) as usize;
            let docx_cell = cell_to_docx(cell, grid, column, span);
            column += span;
            docx_cell
        })
        .collect();
    let mut out = TableRow::new(cells);
    if let Some(height) = row.height_pt {
        let rule = match row.height_rule {
            RowHeightRule::Auto => HeightRule::Auto,
            RowHeightRule::AtLeast => HeightRule::AtLeast,
            RowHeightRule::Exact => HeightRule::Exact,
        };
        out = out
            .row_height(twips(height).max(0) as f32)
            .height_rule(rule);
    }
    // docx-rs 0.4 的 TableRowProperty 没有 tblHeader（重复表头）字段，is_header 暂不写出。
    let _ = row.is_header;
    out
}

fn cell_to_docx(cell: &Cell, grid: &[f32], column: usize, span: usize) -> TableCell {
    let mut out = TableCell::new();
    for element in block_elements(&cell.blocks) {
        out = match element {
            DocElement::Paragraph(paragraph) => out.add_paragraph(*paragraph),
            DocElement::Table(table) => out.add_table(*table),
        };
    }
    if out.children.is_empty() {
        out = out.add_paragraph(Paragraph::new());
    }
    if span > 1 {
        out = out.grid_span(span);
    }
    if !grid.is_empty() {
        let width: f32 = grid.iter().skip(column).take(span).copied().sum::<f32>();
        if width > 0.0 {
            out = out.width(twips(width).max(1) as usize, WidthType::Dxa);
        }
    }
    out = match cell.v_merge {
        VMerge::None => out,
        VMerge::Restart => out.vertical_merge(VMergeType::Restart),
        VMerge::Continue => out.vertical_merge(VMergeType::Continue),
    };
    if let Some(shading) = cell.shading {
        out = out.shading(Shading::new().fill(hex_color(shading)));
    }
    out = out.vertical_align(match cell.valign {
        VAlign::Top => VAlignType::Top,
        VAlign::Center => VAlignType::Center,
        VAlign::Bottom => VAlignType::Bottom,
    });
    if !cell.borders.is_empty() {
        let mut borders = TableCellBorders::with_empty();
        for (border, position) in [
            (cell.borders.top, TableCellBorderPosition::Top),
            (cell.borders.right, TableCellBorderPosition::Right),
            (cell.borders.bottom, TableCellBorderPosition::Bottom),
            (cell.borders.left, TableCellBorderPosition::Left),
        ] {
            if let Some(border) = border {
                borders = borders.set(
                    TableCellBorder::new(position)
                        .color(hex_color(border.color))
                        .size((border.width_pt * 8.0).round().max(1.0) as usize)
                        .border_type(BorderType::Single),
                );
            }
        }
        out = out.set_borders(borders);
    }
    out
}

fn run_to_docx(text: &str, props: &RunProps) -> Run {
    let mut run = Run::new().add_text(text);
    if props.bold {
        run = run.bold();
    }
    if props.italic {
        run = run.italic();
    }
    if props.underline {
        run = run.underline("single");
    }
    if props.strike {
        run = run.strike();
    }
    if let Some(size) = props.size_pt {
        run = run.size((size * 2.0).round().max(1.0) as usize);
    }
    if let Some(color) = props.color {
        run = run.color(hex_color(color));
    }
    if let Some(highlight) = props.highlight {
        // OOXML 的 w:highlight 只接受命名色；任意 RGB 用字符底纹近似。
        run.run_property.shading = Some(Shading::new().fill(hex_color(highlight)));
    }
    if props.caps {
        run.run_property.caps = Some(Caps::new());
    }
    // docx-rs 0.4 不支持 w:smallCaps，small_caps 暂不写出。
    if let Some(vert_align) = props.vert_align {
        let value = match vert_align {
            VertAlign::Superscript => VertAlignType::SuperScript,
            VertAlign::Subscript => VertAlignType::SubScript,
        };
        run.run_property.vert_align = Some(DocxVertAlign::new(value));
    }
    if props.font.is_some() || props.east_asian_font.is_some() {
        let mut fonts = RunFonts::new();
        if let Some(font) = &props.font {
            fonts = fonts.ascii(font.clone()).hi_ansi(font.clone());
        }
        let east_asian = props.east_asian_font.as_ref().or(props.font.as_ref());
        if let Some(font) = east_asian {
            fonts = fonts.east_asia(font.clone());
        }
        run = run.fonts(fonts);
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(text: &str) -> Para {
        Para {
            props: ParaProps::default(),
            inlines: vec![Inline::Text {
                text: text.to_owned(),
                props: RunProps::default(),
            }],
        }
    }

    fn block_text(blocks: &[Block]) -> String {
        let mut out = String::new();
        for block in blocks {
            match block {
                Block::Para(para) => {
                    for inline in &para.inlines {
                        if let Inline::Text { text, .. } = inline {
                            out.push_str(text);
                        }
                    }
                    out.push('\n');
                }
                Block::Table(table) => {
                    for row in &table.rows {
                        for cell in &row.cells {
                            out.push_str(&block_text(&cell.blocks));
                        }
                    }
                }
                Block::PageBreak => {}
            }
        }
        out
    }

    #[test]
    fn writes_header_footer_hyperlink_and_table_roundtrip() {
        let linked = RunProps {
            bold: true,
            highlight: Some(Rgb {
                r: 255,
                g: 255,
                b: 0,
            }),
            caps: true,
            vert_align: Some(VertAlign::Superscript),
            link: Some("https://example.com".into()),
            ..RunProps::default()
        };
        let doc = FlowDoc {
            page: PageSetup::a4(),
            blocks: vec![
                Block::Para(Para {
                    props: ParaProps {
                        shading: Some(Rgb {
                            r: 230,
                            g: 240,
                            b: 255,
                        }),
                        left_border: Some(Border {
                            width_pt: 1.5,
                            color: Rgb { r: 255, g: 0, b: 0 },
                        }),
                        ..ParaProps::default()
                    },
                    inlines: vec![Inline::Text {
                        text: "链接".into(),
                        props: linked.clone(),
                    }],
                }),
                Block::Table(Table {
                    grid: vec![100.0, 120.0],
                    rows: vec![Row {
                        cells: vec![
                            Cell {
                                blocks: vec![Block::Para(para("甲"))],
                                shading: Some(Rgb {
                                    r: 200,
                                    g: 220,
                                    b: 255,
                                }),
                                valign: VAlign::Center,
                                borders: CellBorders {
                                    top: Some(Border {
                                        width_pt: 0.75,
                                        color: Rgb { r: 0, g: 0, b: 0 },
                                    }),
                                    ..CellBorders::default()
                                },
                                ..Cell::default()
                            },
                            Cell {
                                blocks: vec![Block::Para(para("乙"))],
                                ..Cell::default()
                            },
                        ],
                        is_header: true,
                        height_pt: Some(28.0),
                        height_rule: RowHeightRule::AtLeast,
                    }],
                    indent_left_pt: 0.0,
                }),
            ],
            header: vec![Block::Para(para("页眉文字"))],
            footer: vec![Block::Para(para("页脚文字"))],
            default_run: RunProps::default(),
            default_para: ParaProps::default(),
            numbering: NumberingDefs::default(),
        };

        let bytes = flow_to_docx(&doc).expect("写出 DOCX");
        let parsed = crate::docx::parse_bytes(bytes).expect("重新解析 DOCX");

        assert!(block_text(&parsed.doc.header).contains("页眉文字"));
        assert!(block_text(&parsed.doc.footer).contains("页脚文字"));

        let first = match &parsed.doc.blocks[0] {
            Block::Para(para) => para,
            other => panic!("第一块应为段落，实际为 {other:?}"),
        };
        assert_eq!(
            first.props.shading,
            Some(Rgb {
                r: 230,
                g: 240,
                b: 255
            })
        );
        assert_eq!(
            first.props.left_border.map(|border| border.width_pt),
            Some(1.5)
        );
        match &first.inlines[0] {
            Inline::Text { text, props } => {
                assert_eq!(text, "链接");
                assert_eq!(props.link.as_deref(), Some("https://example.com"));
                assert!(props.bold);
                assert!(props.caps);
                assert_eq!(props.vert_align, Some(VertAlign::Superscript));
                assert_eq!(
                    props.highlight,
                    Some(Rgb {
                        r: 255,
                        g: 255,
                        b: 0
                    })
                );
            }
            other => panic!("第一段应为链接文字，实际为 {other:?}"),
        }

        let table = match &parsed.doc.blocks[1] {
            Block::Table(table) => table,
            other => panic!("第二块应为表格，实际为 {other:?}"),
        };
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(table.rows[0].height_rule, RowHeightRule::AtLeast);
        assert_eq!(table.rows[0].height_pt, Some(28.0));
        assert_eq!(table.grid.len(), 2);
        let cell = &table.rows[0].cells[0];
        assert_eq!(
            cell.shading,
            Some(Rgb {
                r: 200,
                g: 220,
                b: 255
            })
        );
        assert_eq!(cell.valign, VAlign::Center);
        assert!(cell.borders.top.is_some());
        assert!(block_text(&cell.blocks).contains("甲"));
    }

    #[test]
    fn scanned_pdf_docx_embeds_page_images_and_ocr_text() {
        use std::io::Read;

        let image = image::GrayImage::from_pixel(40, 60, image::Luma([255u8]));
        let mut png = Vec::new();
        image::DynamicImage::ImageLuma8(image)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let page = crate::pdf::raster::ScannedImagePage {
            png,
            width_px: 40,
            height_px: 60,
            width_pt: 595.28,
            height_pt: 841.89,
        };
        let flow = FlowDoc {
            page: PageSetup::a4(),
            blocks: vec![Block::Para(para("识别出的文字"))],
            ..FlowDoc::default()
        };
        let bytes = scanned_pdf_to_docx(&[page.clone(), page], Some(&flow)).unwrap();

        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert_eq!(xml.matches("<w:drawing>").count(), 2);
        assert!(xml.contains("识别出的文字"));
        assert!(xml.contains("w:pageBreakBefore"));
    }
}
