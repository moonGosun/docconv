use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("无法读取文件：{0}")]
    Io(#[from] std::io::Error),

    #[error("不支持的文件格式：{0}")]
    Unsupported(String),

    #[error("文件已损坏，或不是有效的 {0}")]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_error_display_does_not_duplicate_document_word() {
        assert_eq!(
            Error::Invalid("Office 文档（zip 结构无效）").to_string(),
            "文件已损坏，或不是有效的 Office 文档（zip 结构无效）"
        );
        assert_eq!(
            Error::Invalid("Word 文档（缺少 word/document.xml）").to_string(),
            "文件已损坏，或不是有效的 Word 文档（缺少 word/document.xml）"
        );
        assert_eq!(
            Error::Invalid("Excel 工作簿（没有可转换的工作表）").to_string(),
            "文件已损坏，或不是有效的 Excel 工作簿（没有可转换的工作表）"
        );
        assert_eq!(
            Error::Invalid("PowerPoint 演示文稿（没有可转换的幻灯片）").to_string(),
            "文件已损坏，或不是有效的 PowerPoint 演示文稿（没有可转换的幻灯片）"
        );
    }
}
