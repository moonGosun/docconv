//! 幻灯片模型 → Typst 标记。
//!
//! 每张幻灯片一页，形状用 `place` 绝对定位；文字块内部复用流式渲染器，
//! 这样段落、编号、图片的排版规则与 Word / Excel 保持一致。

use std::fmt::Write as _;

use crate::ir::*;

use super::markup::{blocks_to_markup, num, preamble, rgb};

/// 每个段落块上下补的留白（em）。幻灯片字号大，不补的话相邻段落的字形会压住。
const LINE_PAD_EM: f32 = 0.15;

/// 把一份演示文稿排成 Typst 标记。
pub fn slide_to_markup(doc: &SlideDoc, assets: &[AssetData]) -> String {
    let base = FlowDoc {
        page: doc.page,
        blocks: Vec::new(),
        header: Vec::new(),
        footer: Vec::new(),
        default_run: doc.default_run.clone(),
        default_para: ParaProps::default(),
        numbering: doc.numbering.clone(),
    };

    let mut out = preamble(&base, assets);
    for (index, slide) in doc.slides.iter().enumerate() {
        if index > 0 {
            out.push_str("#pagebreak(weak: false)\n\n");
        }
        if let Some(background) = slide.background {
            let _ = writeln!(
                out,
                "#place(top + left, dx: 0pt, dy: 0pt, rect(width: {}pt, height: {}pt, fill: {}, stroke: none))",
                num(doc.page.width_pt),
                num(doc.page.height_pt),
                rgb(background),
            );
            out.push('\n');
        }
        if slide.shapes.is_empty() {
            // 没有任何内容时也要占一页。
            out.push_str(
                "#place(top + left, dx: 0pt, dy: 0pt, block(width: 1pt, height: 1pt)[])\n\n",
            );
        }
        for shape in &slide.shapes {
            out.push_str(&shape_markup(shape, doc, assets));
        }
    }
    out
}

fn shape_markup(shape: &Shape, doc: &SlideDoc, assets: &[AssetData]) -> String {
    let flow = FlowDoc {
        page: PageSetup {
            width_pt: shape.width_pt,
            height_pt: shape.height_pt,
            ..PageSetup::default()
        },
        blocks: Vec::new(),
        header: Vec::new(),
        footer: Vec::new(),
        default_run: doc.default_run.clone(),
        default_para: ParaProps::default(),
        numbering: doc.numbering.clone(),
    };

    let blocks: Vec<Block> = match &shape.content {
        ShapeContent::Text(paras) => paras.iter().cloned().map(Block::Para).collect(),
        ShapeContent::Table(table) => vec![Block::Table(table.clone())],
        ShapeContent::Image(image) => vec![Block::Para(Para {
            props: ParaProps::default(),
            inlines: vec![Inline::Image(image.clone())],
        })],
        ShapeContent::Empty => Vec::new(),
    };
    let inner = blocks_to_markup(&flow, assets, &blocks, LINE_PAD_EM);

    let mut args = vec![
        format!("width: {}pt", num(shape.width_pt)),
        format!("height: {}pt", num(shape.height_pt)),
    ];
    if let Some(fill) = shape.fill {
        args.push(format!("fill: {}", rgb(fill)));
    }
    if let Some(stroke) = shape.stroke {
        args.push(format!(
            "stroke: {}pt + {}",
            num(stroke.width_pt),
            rgb(stroke.color)
        ));
    }
    args.push(format!(
        "inset: (left: {}pt, right: {}pt, top: {}pt, bottom: {}pt)",
        num(shape.inset.left),
        num(shape.inset.right),
        num(shape.inset.top),
        num(shape.inset.bottom),
    ));

    let anchor = match shape.anchor {
        VAlign::Top => "top",
        VAlign::Center => "horizon",
        VAlign::Bottom => "bottom",
    };

    let body = if inner.trim().is_empty() {
        format!("block({})[]", args.join(", "))
    } else {
        format!(
            "block({})[\n#align({anchor})[\n{inner}]\n]",
            args.join(", ")
        )
    };
    let body = if shape.rotation.abs() > 0.01 {
        format!("rotate({}deg, {body})", num(shape.rotation))
    } else {
        body
    };

    format!(
        "#place(top + left, dx: {}pt, dy: {}pt, {body})\n\n",
        num(shape.x_pt),
        num(shape.y_pt),
    )
}
