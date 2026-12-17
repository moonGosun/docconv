//! 扫描件 OCR 结果重排：检测页面里的表格线，重建带边框的 Word 表格，
//! 并把正文统一成稳定的字号层级（标题 / 正文 / 表格内容）。

use image::GrayImage;

use crate::ir::*;
use crate::pdf::ocr::{OcrBox, OcrPageResult};
use crate::pdf::raster::ScannedImagePage;

#[derive(Debug, Clone)]
struct HLine {
    y: f32,
    x0: f32,
    x1: f32,
}

#[derive(Debug, Clone)]
struct VLine {
    x: f32,
    y0: f32,
    y1: f32,
}

#[derive(Debug, Clone)]
struct CellLayout {
    x0: f32,
    x1: f32,
    span: u16,
    boxes: Vec<usize>,
}

#[derive(Debug, Clone)]
struct BandLayout {
    y0: f32,
    y1: f32,
    cells: Vec<CellLayout>,
}

#[derive(Debug, Clone)]
struct TableLayout {
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    cols: Vec<f32>,
    rows: Vec<BandLayout>,
}

#[allow(clippy::needless_range_loop)]
fn detect_hlines(gray: &GrayImage) -> Vec<HLine> {
    let (w, h) = gray.dimensions();
    let data = gray.as_raw();
    let min_run = (w / 30).max(20) as usize;
    let mut segs: Vec<(f32, f32, f32)> = Vec::new();
    for y in 0..h {
        let row = &data[(y * w) as usize..((y + 1) * w) as usize];
        let mut start = None;
        for x in 0..=w as usize {
            let dark = x < w as usize && row[x] < 165;
            match (dark, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if x - s >= min_run {
                        segs.push((y as f32, s as f32, x as f32));
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    segs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    #[derive(Clone)]
    struct Group {
        y0: f32,
        y1: f32,
        last: f32,
        x0: f32,
        x1: f32,
        sum_y: f32,
        n: f32,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (y, x0, x1) in segs {
        let mut placed = false;
        for g in groups.iter_mut() {
            if (y - g.last).abs() <= 2.0 && !(x1 < g.x0 - 3.0 || x0 > g.x1 + 3.0) {
                g.y0 = g.y0.min(y);
                g.y1 = g.y1.max(y);
                g.last = y;
                g.x0 = g.x0.min(x0);
                g.x1 = g.x1.max(x1);
                g.sum_y += y;
                g.n += 1.0;
                placed = true;
                break;
            }
        }
        if !placed {
            groups.push(Group {
                y0: y,
                y1: y,
                last: y,
                x0,
                x1,
                sum_y: y,
                n: 1.0,
            });
        }
    }
    let mut lines: Vec<HLine> = groups
        .into_iter()
        .filter(|g| g.y1 - g.y0 <= 24.0 && g.x1 - g.x0 >= w as f32 * 0.25)
        .map(|g| HLine {
            y: g.sum_y / g.n,
            x0: g.x0,
            x1: g.x1,
        })
        .collect();
    lines.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

fn detect_vlines(gray: &GrayImage) -> Vec<VLine> {
    let (w, h) = gray.dimensions();
    let data = gray.as_raw();
    let min_run = (h / 80).max(30) as usize;
    let mut segs: Vec<(f32, f32, f32)> = Vec::new();
    for x in 0..w {
        let mut start = None;
        for y in 0..=h as usize {
            let dark = y < h as usize && data[y * w as usize + x as usize] < 165;
            match (dark, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    if y - s >= min_run {
                        segs.push((x as f32, s as f32, y as f32));
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    segs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    #[derive(Clone)]
    struct Group {
        x0: f32,
        x1: f32,
        last: f32,
        y0: f32,
        y1: f32,
        sum_x: f32,
        n: f32,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (x, y0, y1) in segs {
        let mut placed = false;
        for g in groups.iter_mut() {
            if (x - g.last).abs() <= 2.0 && !(y1 < g.y0 - 2.0 || y0 > g.y1 + 2.0) {
                g.x0 = g.x0.min(x);
                g.x1 = g.x1.max(x);
                g.last = x;
                g.y0 = g.y0.min(y0);
                g.y1 = g.y1.max(y1);
                g.sum_x += x;
                g.n += 1.0;
                placed = true;
                break;
            }
        }
        if !placed {
            groups.push(Group {
                x0: x,
                x1: x,
                last: x,
                y0,
                y1,
                sum_x: x,
                n: 1.0,
            });
        }
    }
    let mut lines: Vec<VLine> = groups
        .into_iter()
        .filter(|g| g.x1 - g.x0 <= 20.0 && g.y1 - g.y0 >= 30.0)
        .map(|g| VLine {
            x: g.sum_x / g.n,
            y0: g.y0,
            y1: g.y1,
        })
        .collect();
    lines.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

fn frame_near(vlines: &[VLine], target_x: f32, top: f32, bottom: f32) -> Option<f32> {
    let span = bottom - top;
    let margin = (span * 0.25).clamp(2.0, 20.0);
    let mut xs: Vec<f32> = vlines
        .iter()
        .filter(|v| {
            (v.x - target_x).abs() <= 25.0
                && v.y0 <= top + margin
                && v.y1 >= bottom - margin
                && v.y1 - v.y0 >= span * 0.55
        })
        .map(|v| v.x)
        .collect();
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(xs.iter().sum::<f32>() / xs.len() as f32)
}

fn cluster_positions(values: &[f32], tolerance: f32) -> Vec<f32> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<f32> = Vec::new();
    let mut group: Vec<f32> = Vec::new();
    for x in sorted {
        if let Some(last) = group.last() {
            if x - *last > tolerance {
                out.push(group.iter().sum::<f32>() / group.len() as f32);
                group.clear();
            }
        }
        group.push(x);
    }
    if !group.is_empty() {
        out.push(group.iter().sum::<f32>() / group.len() as f32);
    }
    out
}

#[allow(clippy::needless_range_loop)]
fn detect_tables(gray: &GrayImage) -> Vec<TableLayout> {
    let (w, _h) = gray.dimensions();
    let hlines = detect_hlines(gray);
    let vlines = detect_vlines(gray);
    let mut tables = Vec::new();
    let mut consumed = vec![false; hlines.len()];
    let mut i = 0;
    while i < hlines.len() {
        if consumed[i] || hlines[i].x1 - hlines[i].x0 < w as f32 * 0.3 {
            i += 1;
            continue;
        }
        let top = hlines[i].clone();
        let mut best: Option<(usize, f32, f32, HLine)> = None;
        for j in (i + 1)..hlines.len() {
            let bot = &hlines[j];
            if bot.y - top.y < 60.0 {
                continue;
            }
            if (bot.x0 - top.x0).abs() > 30.0 || (bot.x1 - top.x1).abs() > 30.0 {
                continue;
            }
            let Some(left) = frame_near(&vlines, top.x0, top.y, bot.y) else {
                continue;
            };
            let Some(right) = frame_near(&vlines, top.x1, top.y, bot.y) else {
                continue;
            };
            best = Some((j, left, right, bot.clone()));
        }
        let Some((j, left_x, right_x, bot)) = best else {
            i += 1;
            continue;
        };
        let mut ys = vec![top.y];
        for k in (i + 1)..j {
            let line = &hlines[k];
            if line.y > top.y + 6.0
                && line.y < bot.y - 6.0
                && line.x0 <= top.x0 + 30.0
                && line.x1 >= top.x1 - 30.0
            {
                ys.push(line.y);
                consumed[k] = true;
            }
        }
        ys.push(bot.y);
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut merged: Vec<f32> = Vec::new();
        for y in ys {
            if let Some(last) = merged.last_mut() {
                if (y - *last).abs() <= 6.0 {
                    *last = (*last + y) * 0.5;
                    continue;
                }
            }
            merged.push(y);
        }
        if merged.len() < 2 {
            i = j + 1;
            continue;
        }
        let top_y = merged[0];
        let bottom_y = *merged.last().unwrap();
        let mut rows: Vec<(f32, f32, Vec<f32>)> = Vec::new();
        let mut border_values: Vec<f32> = vec![left_x, right_x];
        for pair in merged.windows(2) {
            let y0 = pair[0];
            let y1 = pair[1];
            let band_h = (y1 - y0).max(1.0);
            let tol = (band_h * 0.15).clamp(4.0, 8.0);
            let mut borders = vec![left_x, right_x];
            for v in &vlines {
                if v.x <= left_x + 10.0 || v.x >= right_x - 10.0 {
                    continue;
                }
                if v.y0 <= y0 + tol
                    && v.y1 >= y1 - tol
                    && v.y1 - v.y0 >= band_h * 0.72
                {
                    borders.push(v.x);
                }
            }
            borders = cluster_positions(&borders, 10.0);
            border_values.extend(borders.iter().copied());
            rows.push((y0, y1, borders));
        }
        let cols = cluster_positions(&border_values, 12.0);
        if cols.len() < 2 {
            i = j + 1;
            continue;
        }
        let mut bands = Vec::new();
        for (y0, y1, borders) in rows {
            let mut idxs: Vec<usize> = Vec::new();
            for bx in borders {
                let mut best_i = 0;
                let mut best_d = f32::MAX;
                for (ci, cx) in cols.iter().enumerate() {
                    let d = (cx - bx).abs();
                    if d < best_d {
                        best_d = d;
                        best_i = ci;
                    }
                }
                if best_d <= 15.0 && idxs.last() != Some(&best_i) {
                    idxs.push(best_i);
                }
            }
            if idxs.len() < 2 {
                // 没有解析出列时退回整行一个单元格。
                idxs = vec![0, cols.len() - 1];
            }
            let mut cells = Vec::new();
            for pair in idxs.windows(2) {
                let a = pair[0];
                let b = pair[1];
                if b <= a {
                    continue;
                }
                cells.push(CellLayout {
                    x0: cols[a],
                    x1: cols[b],
                    span: (b - a) as u16,
                    boxes: Vec::new(),
                });
            }
            bands.push(BandLayout { y0, y1, cells });
        }
        tables.push(TableLayout {
            x0: *cols.first().unwrap(),
            x1: *cols.last().unwrap(),
            y0: top_y,
            y1: bottom_y,
            cols,
            rows: bands,
        });
        consumed[i] = true;
        consumed[j] = true;
        i = j + 1;
    }
    tables
}

fn visual_units(text: &str) -> f32 {
    let mut units = 0.0;
    for c in text.chars() {
        if c.is_whitespace() {
            units += 0.3;
        } else if c.is_ascii() {
            if c.is_ascii_alphanumeric() {
                units += 0.55;
            } else {
                units += 0.35;
            }
        } else {
            units += 1.0;
        }
    }
    units
}

fn estimate_font_size(text: &str, width_pt: f32) -> f32 {
    let units = visual_units(text).max(0.5);
    (width_pt / units).clamp(4.0, 48.0)
}

fn round_size(size: f32) -> f32 {
    (size * 2.0).round() / 2.0
}

fn body_font_size(pages: &[OcrPageResult]) -> f32 {
    let mut values = Vec::new();
    for page in pages {
        for b in &page.boxes {
            if b.top < page.height_pt * 0.065 {
                continue;
            }
            if b.top > page.height_pt * 0.92
                && b.text.trim().len() <= 3
                && b.text.trim().chars().all(|c| c.is_ascii_digit())
            {
                continue;
            }
            if visual_units(&b.text) >= 2.5 {
                let est = estimate_font_size(&b.text, b.width);
                if (7.0..=24.0).contains(&est) {
                    values.push(est);
                }
            }
        }
    }
    if values.is_empty() {
        return 11.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = values[values.len() / 2];
    round_size(median.clamp(8.0, 14.0))
}

fn join_inline(a: &str, b: &str) -> String {
    let a_end = a.chars().last();
    let b_start = b.chars().next();
    let need_space = matches!(a_end, Some(c) if c.is_ascii_alphanumeric())
        || matches!(b_start, Some(c) if c.is_ascii_alphanumeric());
    if need_space {
        format!("{a} {b}")
    } else {
        format!("{a}{b}")
    }
}

fn join_lines(a: &str, b: &str) -> String {
    let a_end = a.chars().last();
    let b_start = b.chars().next();
    let need_space = matches!(a_end, Some(c) if c.is_ascii_alphanumeric())
        && matches!(b_start, Some(c) if c.is_ascii_alphanumeric());
    if need_space {
        format!("{a} {b}")
    } else {
        format!("{a}{b}")
    }
}

#[allow(clippy::too_many_arguments)]
fn cell_paragraph(
    text_boxes: &[&OcrBox],
    cell_x0_px: f32,
    cell_x1_px: f32,
    width_pt: f32,
    image_w: f32,
    body: f32,
    bold: bool,
    heading: bool,
) -> Option<Para> {
    if text_boxes.is_empty() {
        return None;
    }
    let mut sorted: Vec<&OcrBox> = text_boxes.to_vec();
    sorted.sort_by(|a, b| {
        a.top
            .partial_cmp(&b.top)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.left
                    .partial_cmp(&b.left)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    let mut lines: Vec<Vec<&OcrBox>> = Vec::new();
    for b in sorted {
        let same = lines.last().is_some_and(|line| {
            let y0 = line
                .iter()
                .map(|x| x.top)
                .fold(f32::INFINITY, f32::min);
            let y1 = line
                .iter()
                .map(|x| x.top + x.height)
                .fold(f32::NEG_INFINITY, f32::max);
            let overlap = (y1.min(b.top + b.height) - y0.max(b.top)).max(0.0);
            overlap > 0.4 * (b.height.min(y1 - y0).max(1.0))
        });
        if same {
            lines.last_mut().unwrap().push(b);
        } else {
            lines.push(vec![b]);
        }
    }
    let mut inlines: Vec<Inline> = Vec::new();
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut sizes = Vec::new();
    for (li, line) in lines.iter_mut().enumerate() {
        line.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
        if li > 0 {
            inlines.push(Inline::LineBreak);
        }
        let mut text = String::new();
        for b in line.iter() {
            min_x = min_x.min(b.left);
            max_x = max_x.max(b.left + b.width);
            sizes.push(estimate_font_size(&b.text, b.width));
            if text.is_empty() {
                text = b.text.clone();
            } else {
                text = format!("{text} {}", b.text);
            }
        }
        let props = RunProps {
            bold,
            size_pt: Some(if heading { round_size(body * 1.15) } else { body }),
            font: Some(if heading || bold { "黑体".into() } else { "宋体".into() }),
            east_asian_font: Some(if heading || bold { "黑体".into() } else { "宋体".into() }),
            ..RunProps::default()
        };
        inlines.push(Inline::Text { text, props });
    }
    let cell_w_pt = ((cell_x1_px - cell_x0_px) * width_pt / image_w).max(1.0);
    let center_pt = (min_x + max_x) * 0.5 * width_pt / image_w;
    let cell_center = (cell_x0_px + cell_x1_px) * 0.5 * width_pt / image_w;
    let align = if (center_pt - cell_center).abs() <= cell_w_pt * 0.09 {
        Align::Center
    } else {
        Align::Left
    };
    Some(Para {
        props: ParaProps {
            align,
            line_spacing: Some(LineSpacing::Multiple(1.35)),
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            ..ParaProps::default()
        },
        inlines,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_table_block(
    table: &TableLayout,
    boxes: &[OcrBox],
    width_pt: f32,
    height_pt: f32,
    image_w: f32,
    image_h: f32,
    content_width: f32,
    body: f32,
) -> Block {
    let sy = image_h / height_pt;
    let grid_scale = content_width / (table.x1 - table.x0).max(1.0);
    let grid: Vec<f32> = table
        .cols
        .windows(2)
        .map(|pair| (pair[1] - pair[0]) * grid_scale)
        .collect();
    let line_border = Some(Border {
        width_pt: 1.0,
        color: Rgb { r: 0, g: 0, b: 0 },
    });
    let mut rows = Vec::new();
    for band in &table.rows {
        let is_title = band.cells.len() == 1;
        let all_colon = band.cells.len() > 1
            && band
                .cells
                .iter()
                .all(|c| {
                    if c.boxes.is_empty() {
                        return true;
                    }
                    let text: String = c
                        .boxes
                        .iter()
                        .map(|&i| boxes[i].text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let t = text.trim();
                    t.ends_with('：') || t.ends_with(':')
                });
        let mut cells = Vec::new();
        for (ci, cell) in band.cells.iter().enumerate() {
            let cell_boxes: Vec<&OcrBox> = cell.boxes.iter().map(|&i| &boxes[i]).collect();
            let bold = is_title || all_colon || ci % 2 == 0;
            let para = cell_paragraph(
                &cell_boxes,
                cell.x0,
                cell.x1,
                width_pt,
                image_w,
                body,
                bold,
                is_title,
            );
            let blocks = para.map(Block::Para).into_iter().collect();
            cells.push(Cell {
                blocks,
                grid_span: cell.span.max(1),
                v_merge: VMerge::None,
                shading: if is_title {
                    Some(Rgb {
                        r: 242,
                        g: 242,
                        b: 242,
                    })
                } else {
                    None
                },
                valign: VAlign::Center,
                borders: CellBorders {
                    top: line_border,
                    right: line_border,
                    bottom: line_border,
                    left: line_border,
                },
            });
        }
        let height_px = band.y1 - band.y0;
        rows.push(Row {
            cells,
            is_header: false,
            height_pt: Some((height_px / sy).max(14.0)),
            height_rule: RowHeightRule::AtLeast,
        });
    }
    Block::Table(Table {
        grid,
        rows,
        indent_left_pt: 0.0,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Starter {
    None,
    Bullet,
    Numbered,
}

fn starter_kind(text: &str) -> Starter {
    let t = text.trim_start();
    let mut chars = t.chars();
    let Some(first) = chars.next() else {
        return Starter::None;
    };
    if matches!(first, '•' | '●' | '·' | '▪' | '■' | '◆' | '◇' | '*' | '-') {
        return Starter::Bullet;
    }
    if first.is_ascii_digit() {
        let rest: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
        let next = t[rest.len()..].chars().next();
        if matches!(next, Some('.') | Some('、') | Some('．') | Some(')') | Some('）')) {
            return Starter::Numbered;
        }
    }
    Starter::None
}

#[derive(Clone)]
struct PendingPara {
    top_pt: f32,
    text: String,
    last_bottom_pt: f32,
    starter: Starter,
    bullet_count: usize,
}

impl PendingPara {
    fn into_para(self, body: f32) -> (f32, Para) {
        let (indent_left, first_line) = match self.starter {
            Starter::Bullet => (18.0, -18.0),
            Starter::Numbered => (0.0, 12.0),
            Starter::None => (0.0, 0.0),
        };
        let props = ParaProps {
            align: Align::Left,
            indent_left_pt: indent_left,
            first_line_pt: first_line,
            line_spacing: Some(LineSpacing::Multiple(1.55)),
            space_before_pt: 0.0,
            // 列表项通常是单行段落，行距不生效，需要额外段后距把条目分开；
            // 普通段落之间也留一点呼吸空间。
            space_after_pt: match self.starter {
                Starter::Bullet | Starter::Numbered => 8.0,
                Starter::None => 5.0,
            },
            ..ParaProps::default()
        };
        let run = RunProps {
            size_pt: Some(body),
            font: Some("宋体".into()),
            east_asian_font: Some("宋体".into()),
            ..RunProps::default()
        };
        (
            self.top_pt,
            Para {
                props,
                inlines: vec![Inline::Text {
                    text: self.text,
                    props: run,
                }],
            },
        )
    }
}

fn build_page(
    page: &OcrPageResult,
    tables: &[TableLayout],
    boxes: &[OcrBox],
    used: &[bool],
    body: f32,
    content_width: f32,
) -> Vec<Block> {
    let image_w = page.image.width_px.max(1) as f32;
    let image_h = page.image.height_px.max(1) as f32;
    let mut items: Vec<(f32, Block)> = Vec::new();
    for table in tables {
        let block = build_table_block(
            table,
            boxes,
            page.width_pt,
            page.height_pt,
            image_w,
            image_h,
            content_width,
            body,
        );
        items.push((
            table.y0 * page.height_pt / image_h,
            block,
        ));
    }
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| {
        boxes[a]
            .top
            .partial_cmp(&boxes[b].top)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                boxes[a]
                    .left
                    .partial_cmp(&boxes[b].left)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    let mut pending: Option<PendingPara> = None;
    let flush = |pending: &mut Option<PendingPara>, items: &mut Vec<(f32, Block)>| {
        if let Some(p) = pending.take() {
            let (top, para) = p.into_para(body);
            items.push((top, Block::Para(para)));
        }
    };
    for &idx in &order {
        if used[idx] {
            continue;
        }
        let b = &boxes[idx];
        if b.top < page.height_pt * 0.065 {
            continue;
        }
        let t = b.text.trim();
        if t.is_empty() {
            continue;
        }
        if b.top > page.height_pt * 0.92
            && t.len() <= 3
            && t.chars().all(|c| c.is_ascii_digit())
        {
            continue;
        }
        let est = estimate_font_size(t, b.width);
        if est > body * 1.25 {
            flush(&mut pending, &mut items);
            let centered = ((b.left + b.width * 0.5) - page.width_pt * 0.5).abs()
                <= page.width_pt * 0.06
                && b.width >= page.width_pt * 0.25;
            let size = round_size(est.min(body * 1.6).max(body * 1.2));
            let spacing_before = if est > body * 1.45 { 4.0 } else { 8.0 };
            let props = ParaProps {
                align: if centered { Align::Center } else { Align::Left },
                line_spacing: Some(LineSpacing::Multiple(1.25)),
                space_before_pt: spacing_before,
                space_after_pt: if est > body * 1.45 { 8.0 } else { 6.0 },
                ..ParaProps::default()
            };
            let run = RunProps {
                bold: true,
                size_pt: Some(size),
                font: Some("黑体".into()),
                east_asian_font: Some("黑体".into()),
                ..RunProps::default()
            };
            items.push((
                b.top,
                Block::Para(Para {
                    props,
                    inlines: vec![Inline::Text {
                        text: t.to_string(),
                        props: run,
                    }],
                }),
            ));
            continue;
        }
        let starter = starter_kind(t);
        let continue_prev = pending.as_ref().is_some_and(|p| {
            starter == Starter::None
                && (b.top - p.last_bottom_pt).abs() <= body * 2.8
                && b.top >= p.last_bottom_pt - body * 0.6
        });
        if continue_prev {
            if let Some(p) = pending.as_mut() {
                p.text = if p.starter == Starter::Bullet || p.bullet_count > 0 {
                    join_inline(&p.text, t)
                } else {
                    join_lines(&p.text, t)
                };
                p.last_bottom_pt = p.last_bottom_pt.max(b.top + b.height);
                p.bullet_count += 1;
            }
        } else {
            flush(&mut pending, &mut items);
            pending = Some(PendingPara {
                top_pt: b.top,
                text: t.to_string(),
                last_bottom_pt: b.top + b.height,
                starter,
                bullet_count: 0,
            });
        }
    }
    flush(&mut pending, &mut items);
    items.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    items.into_iter().map(|(_, block)| block).collect()
}

/// 把多页 OCR 结果重排成流式文档：表格还原成真正的 Word 表格，正文统一字号。
pub fn pages_to_flow(pages: &[OcrPageResult]) -> FlowDoc {
    if pages.is_empty() {
        return FlowDoc::default();
    }
    let body = body_font_size(pages);
    let mut page_tables: Vec<Vec<TableLayout>> = Vec::with_capacity(pages.len());
    let mut used: Vec<Vec<bool>> = Vec::with_capacity(pages.len());

    for page in pages {
        let gray = image::load_from_memory(&page.image.png)
            .ok()
            .map(|img| img.to_luma8());
        let mut tables = gray.as_ref().map(detect_tables).unwrap_or_default();
        let sx = page.image.width_px.max(1) as f32 / page.width_pt;
        let sy = page.image.height_px.max(1) as f32 / page.height_pt;
        let mut page_used = vec![false; page.boxes.len()];
        for table in &mut tables {
            for (bi, b) in page.boxes.iter().enumerate() {
                if page_used[bi] {
                    continue;
                }
                let cx = (b.left + b.width * 0.5) * sx;
                let cy = (b.top + b.height * 0.5) * sy;
                if cx < table.x0 - 4.0
                    || cx > table.x1 + 4.0
                    || cy < table.y0 - 4.0
                    || cy > table.y1 + 4.0
                {
                    continue;
                }
                let Some(row_idx) = table
                    .rows
                    .iter()
                    .position(|r| cy >= r.y0 - 3.0 && cy <= r.y1 + 3.0)
                else {
                    continue;
                };
                let cells = &mut table.rows[row_idx].cells;
                let cell_idx = cells
                    .iter()
                    .position(|c| cx >= c.x0 - 4.0 && cx <= c.x1 + 4.0)
                    .or_else(|| {
                        cells
                            .iter()
                            .enumerate()
                            .min_by(|(_, a), (_, b)| {
                                let da = (cx - (a.x0 + a.x1) * 0.5).abs();
                                let db = (cx - (b.x0 + b.x1) * 0.5).abs();
                                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .map(|(i, _)| i)
                    });
                if let Some(ci) = cell_idx {
                    cells[ci].boxes.push(bi);
                    page_used[bi] = true;
                }
            }
        }
        page_tables.push(tables);
        used.push(page_used);
    }

    let first_table = page_tables
        .iter()
        .flat_map(|tables| tables.iter())
        .next();
    let first_page = &pages[0];
    let mut page_setup = PageSetup {
        width_pt: first_page.width_pt,
        height_pt: first_page.height_pt,
        margin_top_pt: 45.0,
        margin_bottom_pt: 40.0,
        margin_left_pt: 56.0,
        margin_right_pt: 56.0,
        header_pt: 24.0,
        footer_pt: 24.0,
    };
    if let Some(t) = first_table {
        let sx = first_page.width_pt / first_page.image.width_px.max(1) as f32;
        let left = (t.x0 * sx).clamp(24.0, first_page.width_pt * 0.4);
        let right =
            (first_page.width_pt - t.x1 * sx).clamp(24.0, first_page.width_pt * 0.4);
        page_setup.margin_left_pt = left;
        page_setup.margin_right_pt = right;
    }
    let content_width = page_setup.content_width_pt();
    let mut blocks: Vec<Block> = Vec::new();
    for (pi, page) in pages.iter().enumerate() {
        let page_blocks = build_page(
            page,
            &page_tables[pi],
            &page.boxes,
            &used[pi],
            body,
            content_width,
        );
        blocks.extend(page_blocks);
        if pi + 1 < pages.len() {
            blocks.push(Block::PageBreak);
        }
    }
    FlowDoc {
        page: page_setup,
        blocks,
        header: Vec::new(),
        footer: Vec::new(),
        default_run: RunProps::default(),
        default_para: ParaProps::default(),
        numbering: NumberingDefs::default(),
    }
}

/// 给图片类文档做兜底时也保留当前图片类型（便于外部调用者按需扩展）。
#[allow(dead_code)]
fn _keep_image_type(_: &ScannedImagePage) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::ocr::OcrBox;
    use std::io::Cursor;

    fn png_of(gray: &GrayImage) -> Vec<u8> {
        let mut png = Vec::new();
        gray.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn draw_rect(gray: &mut GrayImage, x0: u32, y0: u32, x1: u32, y1: u32, dark: u8) {
        for x in x0..=x1 {
            gray.put_pixel(x, y0, image::Luma([dark]));
            gray.put_pixel(x, y1, image::Luma([dark]));
        }
        for y in y0..=y1 {
            gray.put_pixel(x0, y, image::Luma([dark]));
            gray.put_pixel(x1, y, image::Luma([dark]));
        }
    }

    #[test]
    fn detects_table_grid_from_image_lines() {
        let mut gray = GrayImage::from_pixel(500, 700, image::Luma([255u8]));
        // 外框 + 两条横线 + 一条竖线，构成 3 行 2 列表格。
        draw_rect(&mut gray, 50, 60, 450, 360, 0);
        for y in [160, 260] {
            for x in 50..=450 {
                gray.put_pixel(x, y, image::Luma([0]));
            }
        }
        for y in 60..=360 {
            gray.put_pixel(250, y, image::Luma([0]));
        }
        let tables = detect_tables(&gray);
        assert_eq!(tables.len(), 1, "should detect one table: {tables:?}");
        let table = &tables[0];
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.cols.len(), 3);
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(table.rows[0].cells[0].span, 1);
    }

    #[test]
    fn maps_ocr_boxes_to_table_cells_and_paragraphs() {
        let mut gray = GrayImage::from_pixel(500, 700, image::Luma([255u8]));
        draw_rect(&mut gray, 50, 120, 450, 320, 0);
        for x in 50..=450 {
            gray.put_pixel(x, 220, image::Luma([0]));
        }
        for y in 120..=320 {
            gray.put_pixel(250, y, image::Luma([0]));
        }
        let png = png_of(&gray);
        let image = ScannedImagePage {
            png,
            width_px: 500,
            height_px: 700,
            width_pt: 200.0,
            height_pt: 280.0,
        };
        let mk = |text: &str, left: f32, top: f32, width: f32, height: f32| OcrBox {
            text: text.into(),
            left,
            top,
            width,
            height,
        };
        let page = OcrPageResult {
            width_pt: 200.0,
            height_pt: 280.0,
            boxes: vec![
                mk("标题", 60.0, 19.0, 80.0, 14.0),
                mk("姓名", 25.0, 55.0, 30.0, 10.0),
                mk("张三", 110.0, 55.0, 30.0, 10.0),
                mk("说明文字", 25.0, 100.0, 60.0, 10.0),
                mk("正文第一行", 25.0, 170.0, 100.0, 10.0),
            ],
            image,
        };
        let flow = pages_to_flow(&[page]);
        assert!(matches!(flow.blocks.first(), Some(Block::Para(_))));
        let table = flow
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Table(t) => Some(t),
                _ => None,
            })
            .expect("table block");
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].cells.len(), 2);
        let cell_text = |cell: &Cell| {
            cell.blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Para(p) => Some(
                        p.inlines
                            .iter()
                            .filter_map(|i| match i {
                                Inline::Text { text, .. } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect::<String>()
        };
        assert!(cell_text(&table.rows[0].cells[0]).contains("姓名"));
        assert!(cell_text(&table.rows[0].cells[1]).contains("张三"));
        assert!(cell_text(&table.rows[1].cells[0]).contains("说明文字"));
        assert!(flow.blocks.iter().any(|b| matches!(b, Block::Para(_))));
    }
}
