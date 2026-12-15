//! 与具体输入格式无关的中间文档模型。
//!
//! DOCX/XLSX/PPTX 各自解析成这套模型，再由 `render` 统一排版成 PDF。

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PageSetup {
    pub width_pt: f32,
    pub height_pt: f32,
    pub margin_top_pt: f32,
    pub margin_right_pt: f32,
    pub margin_bottom_pt: f32,
    pub margin_left_pt: f32,
    pub header_pt: f32,
    pub footer_pt: f32,
}

impl PageSetup {
    /// A4 纵向，2.54cm 页边距。
    pub fn a4() -> Self {
        Self {
            width_pt: 595.28,
            height_pt: 841.89,
            margin_top_pt: 72.0,
            margin_right_pt: 72.0,
            margin_bottom_pt: 72.0,
            margin_left_pt: 72.0,
            header_pt: 36.0,
            footer_pt: 36.0,
        }
    }

    pub fn content_width_pt(&self) -> f32 {
        (self.width_pt - self.margin_left_pt - self.margin_right_pt).max(1.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum LineSpacing {
    /// 行距倍数，1.0 为单倍。
    Multiple(f32),
    /// 固定行高。
    Exact(f32),
    /// 最小行高。
    AtLeast(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VertAlign {
    Superscript,
    Subscript,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub width_pt: f32,
    pub color: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NumberingRef {
    pub num_id: u32,
    pub level: u8,
}

#[derive(Debug, Clone, Default)]
pub struct ParaProps {
    pub align: Align,
    pub indent_left_pt: f32,
    pub indent_right_pt: f32,
    /// 正数为首行缩进，负数为悬挂缩进。
    pub first_line_pt: f32,
    pub space_before_pt: f32,
    pub space_after_pt: f32,
    pub line_spacing: Option<LineSpacing>,
    /// 1..=9，对应 Word 的大纲级别；用于生成 PDF 书签。
    pub outline_level: Option<u8>,
    pub numbering: Option<NumberingRef>,
    pub keep_next: bool,
    pub page_break_before: bool,
    pub shading: Option<Rgb>,
    pub left_border: Option<Border>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunProps {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub caps: bool,
    pub small_caps: bool,
    pub color: Option<Rgb>,
    pub highlight: Option<Rgb>,
    pub size_pt: Option<f32>,
    pub font: Option<String>,
    pub east_asian_font: Option<String>,
    pub vert_align: Option<VertAlign>,
    pub link: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImageRef {
    /// 在资源表里的下标。
    pub asset: usize,
    pub width_pt: Option<f32>,
    pub height_pt: Option<f32>,
}

#[derive(Debug, Clone)]
pub enum Inline {
    Text {
        text: String,
        props: RunProps,
    },
    /// Typst 数学标记（不含两侧的 `$`）。
    Math(String),
    LineBreak,
    PageBreak,
    Tab,
    Image(ImageRef),
}

#[derive(Debug, Clone)]
pub struct Para {
    pub props: ParaProps,
    pub inlines: Vec<Inline>,
}

impl Para {
    pub fn is_empty(&self) -> bool {
        self.inlines
            .iter()
            .all(|inline| matches!(inline, Inline::Text { text, .. } if text.trim().is_empty()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VMerge {
    #[default]
    None,
    Restart,
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub grid_span: u16,
    pub v_merge: VMerge,
    pub shading: Option<Rgb>,
    pub valign: VAlign,
    pub borders: CellBorders,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CellBorders {
    pub top: Option<Border>,
    pub right: Option<Border>,
    pub bottom: Option<Border>,
    pub left: Option<Border>,
}

impl CellBorders {
    pub fn is_empty(&self) -> bool {
        self.top.is_none() && self.right.is_none() && self.bottom.is_none() && self.left.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub is_header: bool,
    pub height_pt: Option<f32>,
    /// Word 的 `trHeight/@hRule`：Excel/PPTX 的固定行高是 Exact，
    /// 扫描件重建表格用 AtLeast，普通 Word 行默认 Auto。
    pub height_rule: RowHeightRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowHeightRule {
    #[default]
    Auto,
    AtLeast,
    Exact,
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    /// 各列宽度（pt）。
    pub grid: Vec<f32>,
    pub rows: Vec<Row>,
    pub indent_left_pt: f32,
}

#[derive(Debug, Clone)]
pub enum Block {
    Para(Para),
    Table(Table),
    PageBreak,
}

/// 流式文档（Word / Excel）。
#[derive(Debug, Clone, Default)]
pub struct FlowDoc {
    pub page: PageSetup,
    pub blocks: Vec<Block>,
    /// 页眉内容（Word 的 header 部件），按页重复排版。
    pub header: Vec<Block>,
    /// 页脚内容（Word 的 footer 部件），按页重复排版。
    pub footer: Vec<Block>,
    pub default_run: RunProps,
    pub default_para: ParaProps,
    pub numbering: NumberingDefs,
}

/// 列表编号定义。
#[derive(Debug, Clone, Default)]
pub struct NumberingDefs {
    pub lists: std::collections::HashMap<u32, ListDef>,
}

#[derive(Debug, Clone, Default)]
pub struct ListDef {
    pub levels: Vec<LevelDef>,
}

#[derive(Debug, Clone, Default)]
pub struct LevelDef {
    pub format: NumberFormat,
    /// 例如 `%1.`、`%1.%2`。
    pub text: String,
    pub start: u32,
    pub indent_left_pt: f32,
    pub hanging_pt: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NumberFormat {
    #[default]
    Decimal,
    UpperRoman,
    LowerRoman,
    UpperLetter,
    LowerLetter,
    Bullet,
    None,
}

/// 绝对定位的幻灯片（PPT）。
#[derive(Debug, Clone, Default)]
pub struct SlideDoc {
    pub page: PageSetup,
    pub slides: Vec<Slide>,
    pub default_run: RunProps,
    pub numbering: NumberingDefs,
}

#[derive(Debug, Clone, Default)]
pub struct Slide {
    pub shapes: Vec<Shape>,
    pub background: Option<Rgb>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Insets {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone)]
pub struct Shape {
    pub x_pt: f32,
    pub y_pt: f32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub fill: Option<Rgb>,
    pub stroke: Option<Border>,
    /// 顺时针旋转角度（度）。
    pub rotation: f32,
    /// 文字在形状里的垂直对齐。
    pub anchor: VAlign,
    pub inset: Insets,
    pub content: ShapeContent,
}

#[derive(Debug, Clone)]
pub enum ShapeContent {
    Text(Vec<Para>),
    Table(Table),
    Image(ImageRef),
    Empty,
}

/// 随文档携带的二进制资源。
#[derive(Debug, Clone)]
pub struct AssetData {
    /// 引用路径，例如 `img/0.png`。
    pub path: String,
    pub data: Vec<u8>,
}
