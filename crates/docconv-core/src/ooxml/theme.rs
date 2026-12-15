//! OOXML 主题（`theme1.xml`）：颜色方案与字体方案。
//!
//! Word 的主题色引用（`w:color w:themeColor="accent1"`）和 Excel 的
//! `fgColor theme="4"` 都指向同一份 `clrScheme`。

use std::collections::HashMap;

use super::{parse_color, Node};
use crate::ir::Rgb;

#[derive(Debug, Clone, Default)]
pub struct Theme {
    pub colors: HashMap<String, Rgb>,
    pub major_font: Option<String>,
    pub minor_font: Option<String>,
    pub major_ea: Option<String>,
    pub minor_ea: Option<String>,
}

impl Theme {
    pub fn parse(root: &Node) -> Self {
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

    /// 按方案名取色，主题里的 dk1/lt1 在别处常写成 tx1/bg1。
    pub fn scheme_color(&self, name: &str) -> Option<Rgb> {
        let key = match name {
            "tx1" => "dk1",
            "tx2" => "dk2",
            "bg1" => "lt1",
            "bg2" => "lt2",
            "dk1" => "dk1",
            "dk2" => "dk2",
            "lt1" => "lt1",
            "lt2" => "lt2",
            other => other,
        };
        self.colors.get(key).copied().or_else(|| {
            // Word 文档里也常见 `background1` / `text1` 这类别名。
            let alias = match name {
                "background1" => "lt1",
                "text1" => "dk1",
                "background2" => "lt2",
                "text2" => "dk2",
                _ => return None,
            };
            self.colors.get(alias).copied()
        })
    }

    /// SpreadsheetML 用数字下标引用主题色：0=lt1、1=dk1、2=lt2、3=dk2、
    /// 4..=9=accent1..accent6、10=hlink、11=folHlink、12.. 为后续扩展位。
    pub fn indexed_theme_color(&self, index: u32) -> Option<Rgb> {
        const NAMES: [&str; 12] = [
            "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ];
        NAMES
            .get(index as usize)
            .and_then(|name| self.colors.get(*name).copied())
    }

    /// 主题字体引用（`+mj-lt`、`+mn-ea`…）换成实际字体名。
    pub fn resolve_font(&self, name: &str) -> Option<String> {
        match name {
            "+mj-lt" => self.major_font.clone(),
            "+mj-ea" => self.major_ea.clone(),
            "+mn-lt" => self.minor_font.clone(),
            "+mn-ea" => self.minor_ea.clone(),
            other => Some(other.to_owned()),
        }
    }
}

/// 主题色修饰：`tint` 与白色混合，`shade` 与黑色混合。
/// DrawingML 的 tint/shade 既可能是 0..=1 的小数，也可能是十万分比整数。
pub fn apply_tint_shade(color: Rgb, tint: Option<f32>, shade: Option<f32>) -> Rgb {
    let mut out = color;
    if let Some(tint) = tint {
        let t = normalize_modifier(tint);
        out = Rgb {
            r: lerp(255.0, out.r as f32, t),
            g: lerp(255.0, out.g as f32, t),
            b: lerp(255.0, out.b as f32, t),
        };
    }
    if let Some(shade) = shade {
        let s = normalize_modifier(shade);
        out = Rgb {
            r: (out.r as f32 * s).clamp(0.0, 255.0) as u8,
            g: (out.g as f32 * s).clamp(0.0, 255.0) as u8,
            b: (out.b as f32 * s).clamp(0.0, 255.0) as u8,
        };
    }
    out
}

fn normalize_modifier(value: f32) -> f32 {
    if value > 1.0 {
        (value / 100_000.0).clamp(0.0, 1.0)
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn lerp(from: f32, to: f32, t: f32) -> u8 {
    (from + (to - from) * t).clamp(0.0, 255.0) as u8
}

/// Excel 默认索引调色板（索引 0..=65）。
pub fn default_indexed_palette() -> Vec<Rgb> {
    const PALETTE: [u32; 66] = [
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000,
        0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000,
        0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC,
        0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF,
        0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF,
        0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600,
        0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
        0x333333, 0x000000, 0xFFFFFF,
    ];
    PALETTE
        .iter()
        .map(|rgb| Rgb {
            r: (rgb >> 16) as u8,
            g: (rgb >> 8) as u8,
            b: *rgb as u8,
        })
        .collect()
}

/// SpreadsheetML 的颜色节点：`<color rgb=.../>`、`<fgColor theme=... tint=.../>`、
/// `<color indexed=.../>` 或 `auto`。
pub fn color_node(node: &Node, theme: &Theme, palette: &[Rgb]) -> Option<Rgb> {
    if let Some(rgb) = node.attr("rgb").and_then(parse_color) {
        return Some(rgb);
    }
    if let Some(index) = node
        .attr("theme")
        .and_then(|value| value.parse::<u32>().ok())
    {
        let base = theme.indexed_theme_color(index)?;
        let tint = node
            .attr("tint")
            .and_then(|value| value.parse::<f32>().ok());
        return Some(apply_tint_shade(base, tint, None));
    }
    if let Some(index) = node
        .attr("indexed")
        .and_then(|value| value.parse::<usize>().ok())
    {
        // 64/65 是系统前景色/背景色，多数阅读器映射成黑/白。
        if let Some(color) = palette.get(index) {
            return Some(*color);
        }
        return Some(if index == 65 {
            Rgb {
                r: 255,
                g: 255,
                b: 255,
            }
        } else {
            Rgb::default()
        });
    }
    if node
        .attr("auto")
        .is_some_and(|value| value != "0" && value != "false")
    {
        return Some(Rgb::default());
    }
    None
}

/// Word 的颜色属性组合：`w:color w:val="..." w:themeColor="..." w:themeTint="..."`。
pub fn word_color(node: &Node, theme: &Theme) -> Option<Rgb> {
    // Word 的 themeTint/themeShade 是十六进制字节（如 `80` 表示 50%）。
    let modifier = |key: &str| {
        node.attr(key)
            .and_then(|value| u32::from_str_radix(value.trim(), 16).ok())
            .map(|value| value as f32 / 255.0)
    };
    if let Some(base) = node
        .attr("themeColor")
        .and_then(|name| theme.scheme_color(name))
    {
        return Some(apply_tint_shade(
            base,
            modifier("themeTint"),
            modifier("themeShade"),
        ));
    }
    let base = node.attr("val").and_then(parse_color)?;
    Some(apply_tint_shade(
        base,
        modifier("themeTint"),
        modifier("themeShade"),
    ))
}

/// 带独立主题属性名的颜色（如边框的 `w:themeColor`、底纹的 `w:themeFill`）。
pub fn themed_attr_color(
    node: &Node,
    theme: &Theme,
    theme_key: &str,
    tint_key: &str,
    shade_key: &str,
    fallback_key: &str,
) -> Option<Rgb> {
    let modifier = |key: &str| {
        node.attr(key)
            .and_then(|value| u32::from_str_radix(value.trim(), 16).ok())
            .map(|value| value as f32 / 255.0)
    };
    if let Some(base) = node
        .attr(theme_key)
        .and_then(|name| theme.scheme_color(name))
    {
        return Some(apply_tint_shade(
            base,
            modifier(tint_key),
            modifier(shade_key),
        ));
    }
    node.attr(fallback_key)
        .and_then(parse_color)
        .map(|base| apply_tint_shade(base, modifier(tint_key), modifier(shade_key)))
}
