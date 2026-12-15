use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("无法读取文件：{0}")]
    Io(#[from] std::io::Error),

    #[error("不支持的文件格式：{0}")]
    Unsupported(String),

    #[error("文件已损坏，或不是有效的 {0} 文档")]
    Invalid(&'static str),

    #[error("XML 解析失败：{0}")]
    Xml(String),

    #[error("排版失败：{0}")]
    Typeset(String),

    #[error("PDF 处理失败：{0}")]
    Pdf(String),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;
