mod markup;
mod slides;
mod world;

pub use markup::{flow_to_markup, flows_to_markup};
pub use slides::slide_to_markup;
pub use world::{compile_to_pdf, font_available, Asset};

use crate::error::{Error, Result};

/// 断言编译产物非空，并返回 PDF 字节。
pub(crate) fn ensure_pdf(pdf: Vec<u8>) -> Result<Vec<u8>> {
    if pdf.is_empty() {
        return Err(Error::Typeset("排版引擎返回了空文档".into()));
    }
    Ok(pdf)
}
