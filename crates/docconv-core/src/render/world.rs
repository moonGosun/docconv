use std::path::PathBuf;
use std::sync::OnceLock;

use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World, WorldExt};
use typst_kit::fonts::FontStore;
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;

use crate::error::{Error, Result};

/// 随文档一起送进排版引擎的二进制资源（图片等）。
pub struct Asset {
    /// 在 Typst 源码里引用的路径，例如 `img/0.png`。
    pub path: String,
    pub data: Vec<u8>,
}

static FONTS: OnceLock<FontStore> = OnceLock::new();

/// 系统字体只扫描一次，后续转换复用。
fn fonts() -> &'static FontStore {
    FONTS.get_or_init(|| {
        let mut store = FontStore::new();
        // 内嵌字体提供数学符号与西文兜底，系统字体负责中文。
        store.extend(typst_kit::fonts::embedded());
        store.extend(typst_kit::fonts::system());
        store
    })
}

/// 系统里是否装有某个字体族。
pub fn font_available(family: &str) -> bool {
    fonts().book().contains_family(family)
}

fn main_id() -> FileId {
    let vpath = VirtualPath::new("main.typ").expect("main.typ 是合法的虚拟路径");
    RootedPath::new(VirtualRoot::Project, vpath).intern()
}

struct DocWorld {
    library: LazyHash<Library>,
    main: FileId,
    source: Source,
    assets: Vec<(VirtualPath, Bytes)>,
}

impl World for DocWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        fonts().book()
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main {
            Ok(self.source.clone())
        } else {
            Err(FileError::NotFound(PathBuf::from(
                id.vpath().get_with_slash(),
            )))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main {
            return Ok(Bytes::from_string(self.source.text().to_string()));
        }

        let wanted = id.vpath().get_with_slash();
        self.assets
            .iter()
            .find(|(path, _)| path.get_with_slash() == wanted)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| FileError::NotFound(PathBuf::from(wanted)))
    }

    fn font(&self, index: usize) -> Option<Font> {
        fonts().font(index)
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/// 把 Typst 标记编译成 PDF。
pub fn compile_to_pdf(markup: &str, assets: Vec<Asset>) -> Result<Vec<u8>> {
    let main = main_id();
    let assets = assets
        .into_iter()
        .map(|asset| {
            let path = VirtualPath::new(&asset.path)
                .map_err(|err| Error::Other(format!("非法的资源路径 {}：{err}", asset.path)))?;
            Ok((path, Bytes::new(asset.data)))
        })
        .collect::<Result<Vec<_>>>()?;

    let world = DocWorld {
        library: LazyHash::new(Library::default()),
        main,
        source: Source::new(main, markup.to_string()),
        assets,
    };

    let warned = typst::compile::<PagedDocument>(&world);
    // 排版引擎的警告意味着有内容被丢弃（例如段落里出现块级元素），必须让调用方看见。
    for warning in warned.warnings.iter() {
        eprintln!("排版警告：{}", describe(&world, std::iter::once(warning)));
    }
    let document = warned
        .output
        .map_err(|errors| Error::Typeset(describe(&world, errors.iter())))?;

    let pdf = typst_pdf::pdf(&document, &PdfOptions::default())
        .map_err(|errors| Error::Typeset(describe(&world, errors.iter())))?;
    super::ensure_pdf(pdf)
}

fn describe<'a>(
    world: &DocWorld,
    errors: impl IntoIterator<Item = &'a SourceDiagnostic>,
) -> String {
    errors
        .into_iter()
        .map(|diag| {
            let mut message = diag.message.to_string();
            if let Some(range) = world.range(diag.span) {
                let lines = world.source.lines();
                if let Some((line, column)) = lines.byte_to_line_column(range.start) {
                    let excerpt = lines
                        .line_to_range(line)
                        .and_then(|range| world.source.text().get(range))
                        .unwrap_or_default()
                        .trim();
                    message = format!(
                        "第 {} 行第 {} 列：{message}｜源码片段：{excerpt}",
                        line + 1,
                        column + 1
                    );
                }
            }

            let hints: Vec<&str> = diag.hints.iter().map(|hint| hint.v.as_str()).collect();
            if hints.is_empty() {
                message
            } else {
                format!("{message}（提示：{}）", hints.join("；"))
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}
