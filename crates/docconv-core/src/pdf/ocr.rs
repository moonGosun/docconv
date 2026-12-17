//! 扫描件 PDF 的本地 OCR：macOS 上用 Vision 框架识别中英文，输出页面图片与文字行。
//!
//! 真正的识别逻辑在 `ocr_vision.swift`（由 build.rs 编译进二进制）；
//! 其他平台没有内置 OCR 时退回 `raster` 的整页图片嵌入。

#[cfg(docconv_ocr_swift)]
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::pdf::raster::ScannedImagePage;
#[cfg(docconv_ocr_swift)]
use crate::pdf::raster::{normalize_image_png, MAX_PAGE_IMAGE_DIM};

#[cfg(docconv_ocr_swift)]
const OCR_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/docconv-ocr"));

#[cfg(docconv_ocr_swift)]
#[derive(Deserialize)]
struct OcrOutput {
    pages: Vec<OcrPageRaw>,
}

#[cfg(docconv_ocr_swift)]
#[derive(Deserialize)]
struct OcrPageRaw {
    width: f32,
    height: f32,
    image: String,
    #[serde(default)]
    lines: Vec<OcrLine>,
}

#[cfg(docconv_ocr_swift)]
#[derive(Deserialize)]
struct OcrLine {
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// 识别出的一行文字及其在页面上的位置（单位 pt，原点在左上角）。
#[derive(Debug, Clone)]
pub struct OcrBox {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 一页扫描件的 OCR 结果：原始文字框 + 嵌入 Word 用的页面图片。
#[derive(Debug, Clone)]
pub struct OcrPageResult {
    pub width_pt: f32,
    pub height_pt: f32,
    pub boxes: Vec<OcrBox>,
    pub image: ScannedImagePage,
}

pub fn available() -> bool {
    cfg!(docconv_ocr_swift)
}

/// 用本地 Vision OCR 识别扫描 PDF，同时返回每页渲染出的图片。
#[cfg(docconv_ocr_swift)]
pub fn recognize_pdf(data: &[u8]) -> Result<Vec<OcrPageResult>> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let dir = crate::workdir::WorkDir::new("ocr")
        .map_err(|err| Error::Pdf(format!("创建临时目录失败：{err}")))?;
    let input = dir.path().join("input.pdf");
    fs::write(&input, data)?;
    let out_dir = dir.path().join("out");
    let helper = dir.path().join("docconv-ocr");
    fs::write(&helper, OCR_BIN)?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))?;

    // OCR 助手会把整页图片以 base64 写到 stdout，必须并发读取管道，
    // 否则管道写满后子进程会阻塞；同时限制最长运行时间，避免损坏的 PDF 拖死服务。
    let timeout = std::env::var("DOCCONV_OCR_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(180);
    let mut child = Command::new(&helper)
        .arg(&input)
        .arg(&out_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| Error::Pdf(format!("无法启动本地 OCR 引擎：{err}")))?;
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| Error::Pdf("无法读取 OCR 输出".into()))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| Error::Pdf("无法读取 OCR 错误输出".into()))?;
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout_pipe, &mut buf);
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr_pipe, &mut buf);
        buf
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_reader.join();
                    let _ = stderr_reader.join();
                    return Err(Error::Pdf(format!(
                        "本地 OCR 识别超时（超过 {timeout} 秒），已终止"
                    )));
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(Error::Pdf(format!("等待本地 OCR 引擎失败：{err}")));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        return Err(Error::Pdf(format!(
            "本地 OCR 识别失败：{}",
            stderr.trim().chars().take(300).collect::<String>()
        )));
    }
    let parsed: OcrOutput = serde_json::from_slice(&stdout)
        .map_err(|err| Error::Pdf(format!("解析 OCR 结果失败：{err}")))?;

    let mut pages = Vec::with_capacity(parsed.pages.len());
    for raw in parsed.pages {
        let width = raw.width.max(1.0);
        let height = raw.height.max(1.0);
        let image_bytes = fs::read(out_dir.join(&raw.image))
            .map_err(|err| Error::Pdf(format!("读取 OCR 页面图片失败：{err}")))?;
        let (png, width_px, height_px) = normalize_image_png(&image_bytes, MAX_PAGE_IMAGE_DIM)?;

        let mut boxes = Vec::new();
        for line in raw.lines {
            let text = line.text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            boxes.push(OcrBox {
                text,
                left: line.x * width,
                top: (1.0 - line.y - line.h) * height,
                width: (line.w * width).max(1.0),
                height: (line.h * height).max(1.0),
            });
        }
        pages.push(OcrPageResult {
            width_pt: width,
            height_pt: height,
            boxes,
            image: ScannedImagePage {
                png,
                width_px,
                height_px,
                width_pt: raw.width,
                height_pt: raw.height,
            },
        });
    }
    Ok(pages)
}

#[cfg(not(docconv_ocr_swift))]
pub fn recognize_pdf(_data: &[u8]) -> Result<Vec<OcrPageResult>> {
    Err(Error::Pdf("当前平台没有内置 OCR 引擎".into()))
}
