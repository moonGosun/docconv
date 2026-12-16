//! 内置本地 Web 界面：一个零依赖的 HTTP 服务，把转换能力提供给浏览器。

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use docconv_core::convert;
use docconv_core::pdf;

const INDEX: &str = include_str!("../web/index.html");
const STYLE: &str = include_str!("../web/style.css");
const SCRIPT: &str = include_str!("../web/app.js");
const PDFJS: &[u8] = include_bytes!("../web/vendor/pdf.mjs");
const PDFJS_WORKER: &[u8] = include_bytes!("../web/vendor/pdf.worker.mjs");
const MAX_BODY: usize = 300 * 1024 * 1024;

pub fn serve(args: &[String]) -> docconv_core::Result<()> {
    let mut port: u16 = 7878;
    let mut open_browser = true;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--port" | "-p" => {
                let value = iter.next().ok_or_else(|| {
                    docconv_core::Error::Other(
                        "用法：docconv-cli serve [--port 7878] [--no-open]".into(),
                    )
                })?;
                port = value
                    .parse()
                    .map_err(|_| docconv_core::Error::Other(format!("端口无效：{value}")))?;
            }
            "--no-open" => open_browser = false,
            other => {
                return Err(docconv_core::Error::Other(format!(
                    "未知参数：{other}\n用法：docconv-cli serve [--port 7878] [--no-open]"
                )))
            }
        }
    }

    let (listener, actual_port) = bind(port)?;
    let url = format!("http://127.0.0.1:{actual_port}");
    println!("格式转换工具 Web 界面已启动：{url}");
    println!("按 Ctrl+C 停止服务。");
    if open_browser {
        open_url(&url);
    }

    serve_listener(listener);
    Ok(())
}

/// 在 `127.0.0.1` 上绑定端口（`0` 表示由系统分配空闲端口）。
pub fn bind(port: u16) -> std::io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let actual_port = listener.local_addr()?.port();
    Ok((listener, actual_port))
}

/// 在后台线程里运行 HTTP 服务，供 Tauri 桌面端调用。
pub fn start_background(port: u16) -> std::io::Result<u16> {
    let (listener, actual_port) = bind(port)?;
    std::thread::spawn(move || serve_listener(listener));
    Ok(actual_port)
}

/// 接受连接直到进程退出。
pub fn serve_listener(listener: TcpListener) {
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                std::thread::spawn(move || {
                    if let Err(err) = handle_connection(stream) {
                        eprintln!("请求处理失败：{err}");
                    }
                });
            }
            Err(err) => eprintln!("连接失败：{err}"),
        }
    }
}

fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let command = ("open", vec![url]);
    #[cfg(target_os = "windows")]
    let command = ("cmd", vec!["/C", "start", "", url]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let command = ("xdg-open", vec![url]);
    let _ = std::process::Command::new(command.0)
        .args(command.1)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

struct HttpRequest {
    method: String,
    target: String,
    body: Vec<u8>,
}

fn handle_connection(mut stream: TcpStream) -> std::io::Result<()> {
    let reader_stream = stream.try_clone()?;
    let mut reader = BufReader::new(reader_stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(usize::MAX);
            }
        }
    }
    if content_length > MAX_BODY {
        return write_response(
            &mut stream,
            413,
            "text/plain; charset=utf-8",
            &[("Cache-Control".into(), "no-store".into())],
            "文件过大，单次请求上限为 300 MB。".as_bytes(),
        );
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }
    let request = HttpRequest {
        method,
        target,
        body,
    };
    let response = dispatch(&request);
    write_response(
        &mut stream,
        response.status,
        response.content_type,
        &response.headers,
        &response.body,
    )
}

struct HttpResponse {
    status: u16,
    content_type: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
}

fn dispatch(request: &HttpRequest) -> HttpResponse {
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    if request.method == "GET" {
        return match path {
            "/" | "/index.html" => HttpResponse::new(200, "text/html; charset=utf-8", INDEX),
            "/style.css" => HttpResponse::new(200, "text/css; charset=utf-8", STYLE),
            "/app.js" => HttpResponse::new(200, "application/javascript; charset=utf-8", SCRIPT),
            "/vendor/pdf.mjs" => HttpResponse::new(
                200,
                "application/javascript; charset=utf-8",
                PDFJS.to_vec(),
            ),
            "/vendor/pdf.worker.mjs" => HttpResponse::new(
                200,
                "application/javascript; charset=utf-8",
                PDFJS_WORKER.to_vec(),
            ),
            "/favicon.ico" => HttpResponse::new(204, "image/x-icon", Vec::new()),
            _ => HttpResponse::new(404, "text/plain; charset=utf-8", "页面不存在"),
        };
    }
    if request.method != "POST" || path != "/api/convert" {
        return HttpResponse::new(404, "text/plain; charset=utf-8", "接口不存在");
    }

    let params = parse_query(query);
    let task = params.get("task").map(String::as_str).unwrap_or("");
    let pages = params.get("pages").map(String::as_str).unwrap_or("");
    let dpi = params.get("dpi").map(String::as_str).unwrap_or("");
    let format = params.get("format").map(String::as_str).unwrap_or("");
    let quality = params.get("quality").map(String::as_str).unwrap_or("");
    let layout = params.get("layout").map(String::as_str).unwrap_or("");
    match convert_request(task, pages, dpi, format, quality, layout, &request.body) {
        Ok((bytes, filename, content_type)) => HttpResponse::new(200, content_type, bytes)
            .with_header(
                "Content-Disposition",
                format!("attachment; filename*=UTF-8''{}", percent_encode(&filename)),
            )
            .with_header("Cache-Control", "no-store"),
        Err(message) => HttpResponse::new(422, "text/plain; charset=utf-8", message),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        404 => "Not Found",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn parse_query(query: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(key), percent_decode(value));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        let safe = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 上传帧格式：[u32 名称长度][名称 UTF-8][u64 数据长度][文件字节]，可连续多帧。
fn parse_uploads(body: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if body.is_empty() {
        return Err("没有收到文件内容。".into());
    }
    let mut files = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        if pos + 4 > body.len() {
            return Err("上传数据格式不完整。".into());
        }
        let name_len = u32::from_le_bytes(body[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if name_len == 0 || name_len > 1024 || pos + name_len > body.len() {
            return Err("上传文件名无效。".into());
        }
        let name = String::from_utf8_lossy(&body[pos..pos + name_len]).into_owned();
        pos += name_len;
        if pos + 8 > body.len() {
            return Err("上传数据格式不完整。".into());
        }
        let data_len = u64::from_le_bytes(body[pos..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if data_len > MAX_BODY || pos + data_len > body.len() {
            return Err("上传文件大小无效。".into());
        }
        files.push((name, body[pos..pos + data_len].to_vec()));
        pos += data_len;
    }
    if files.is_empty() {
        return Err("没有收到文件内容。".into());
    }
    Ok(files)
}

fn convert_request(
    task: &str,
    pages: &str,
    dpi: &str,
    format: &str,
    quality: &str,
    layout: &str,
    body: &[u8],
) -> Result<(Vec<u8>, String, &'static str), String> {
    let files = parse_uploads(body)?;
    match task {
        "office2pdf" | "office2typ" => {
            let (name, data) = &files[0];
            let ext = Path::new(name)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if !matches!(ext.as_str(), "docx" | "xlsx" | "pptx") {
                return Err("仅支持 .docx / .xlsx / .pptx 文件。".into());
            }
            let temp = temp_file(&ext, data);
            let result = match (task, ext.as_str()) {
                ("office2pdf", "docx") => convert::docx_to_pdf(&temp.path)
                    .map(|bytes| (bytes, format!("{}.pdf", file_stem(name)), "application/pdf")),
                ("office2pdf", "xlsx") => convert::xlsx_to_pdf(&temp.path)
                    .map(|bytes| (bytes, format!("{}.pdf", file_stem(name)), "application/pdf")),
                ("office2pdf", "pptx") => convert::pptx_to_pdf(&temp.path)
                    .map(|bytes| (bytes, format!("{}.pdf", file_stem(name)), "application/pdf")),
                ("office2typ", "docx") => convert::docx_to_markup(&temp.path).map(|text| {
                    (
                        text.into_bytes(),
                        format!("{}.typ", file_stem(name)),
                        "text/plain; charset=utf-8",
                    )
                }),
                ("office2typ", "xlsx") => convert::xlsx_to_markup(&temp.path).map(|text| {
                    (
                        text.into_bytes(),
                        format!("{}.typ", file_stem(name)),
                        "text/plain; charset=utf-8",
                    )
                }),
                ("office2typ", "pptx") => convert::pptx_to_markup(&temp.path).map(|text| {
                    (
                        text.into_bytes(),
                        format!("{}.typ", file_stem(name)),
                        "text/plain; charset=utf-8",
                    )
                }),
                _ => unreachable!(),
            };
            result.map_err(|err| err.to_string())
        }
        "pdf2docx" => {
            let (name, data) = &files[0];
            let bytes = match layout.trim() {
                "" | "editable" => convert::pdf_bytes_to_docx(data),
                "visual" => convert::pdf_bytes_to_visual_docx(data),
                _ => return Err("PDF 转 Word 的版式参数无效。".into()),
            }
            .map_err(|err| err.to_string())?;
            Ok((
                bytes,
                format!("{}.docx", file_stem(name)),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ))
        }
        "pdf2img" => {
            let (name, data) = &files[0];
            let ext = Path::new(name)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if ext != "pdf" {
                return Err("仅支持 .pdf 文件。".into());
            }
            let dpi = if dpi.trim().is_empty() {
                300.0
            } else {
                dpi.trim()
                    .parse::<f32>()
                    .map_err(|_| "分辨率参数无效。".to_owned())?
            };
            let quality = if quality.trim().is_empty() {
                92
            } else {
                quality
                    .trim()
                    .parse::<u8>()
                    .map_err(|_| "图片质量参数无效。".to_owned())?
            };
            let options = pdf::images::PdfImageOptions {
                dpi,
                format: pdf::images::PdfImageFormat::parse(format).map_err(|err| err.to_string())?,
                quality,
                pages: if pages.trim().is_empty() {
                    None
                } else {
                    Some(pages.trim().to_owned())
                },
            };
            let bytes = pdf::images::pdf_to_images_zip(data, &options, &file_stem(name))
                .map_err(|err| err.to_string())?;
            Ok((
                bytes,
                format!("{}-images.zip", file_stem(name)),
                "application/zip",
            ))
        }
        "pdf_extract" => {
            if pages.trim().is_empty() {
                return Err("请提供要抽取的页码，例如 1-3,5。".into());
            }
            let (name, data) = &files[0];
            let bytes = pdf::extract_pages(data, pages).map_err(|err| err.to_string())?;
            Ok((
                bytes,
                format!("{}-pages.pdf", file_stem(name)),
                "application/pdf",
            ))
        }
        "pdf_merge" => {
            if files.len() < 2 {
                return Err("PDF 合并至少需要 2 个文件。".into());
            }
            let refs: Vec<&[u8]> = files.iter().map(|(_, data)| data.as_slice()).collect();
            let bytes = pdf::merge(&refs).map_err(|err| err.to_string())?;
            Ok((bytes, "merged.pdf".to_owned(), "application/pdf"))
        }
        _ => Err("未知的转换任务。".into()),
    }
}

fn file_stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("output")
        .to_owned()
}

struct TempFile {
    path: PathBuf,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_file(ext: &str, data: &[u8]) -> TempFile {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "docconv-web-{}-{nanos}-{counter}.{ext}",
        std::process::id()
    ));
    fs::write(&path, data).expect("写入临时文件失败");
    TempFile { path }
}
