//! 内置本地 Web 界面：一个零依赖的 HTTP 服务，把转换能力提供给浏览器。
//!
//! 安全约定（仅监听 `127.0.0.1`，并额外做应用层防护）：
//! - 校验 `Host` 头，阻止 DNS 重绑定访问；
//! - `POST /api/convert` 校验 `Origin`（若存在）与会话令牌 `X-Docconv-Token`，
//!   令牌由同源 `GET /api/session` 下发且不返回 CORS 头，跨站脚本无法读取；
//! - 限制并发转换数与请求体大小（300 MB），上传内容只在内存中处理。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use docconv_core::pipeline::{self, ConvertOptions, Layout, Output, MAX_UPLOAD_BYTES};
use serde_json::json;

const INDEX: &str = include_str!("../web/index.html");
const STYLE: &str = include_str!("../web/style.css");
const SCRIPT: &str = include_str!("../web/app.js");
const PDFJS: &[u8] = include_bytes!("../web/vendor/pdf.mjs");
const PDFJS_WORKER: &[u8] = include_bytes!("../web/vendor/pdf.worker.mjs");
const MAX_BODY: usize = MAX_UPLOAD_BYTES as usize;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 100;
const QUEUE_WAIT: Duration = Duration::from_secs(300);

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
    let port = listener.local_addr().map(|addr| addr.port()).unwrap_or(0);
    let state = Arc::new(ServerState::new(port));
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    if let Err(err) = handle_connection(stream, &state) {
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

struct ServerState {
    port: u16,
    token: String,
    limit: usize,
    active: Mutex<usize>,
    available: Condvar,
}

impl ServerState {
    fn new(port: u16) -> Self {
        let limit = std::env::var("DOCCONV_MAX_CONCURRENCY")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| (1..=16).contains(value))
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|value| value.get())
                    .unwrap_or(2)
                    .clamp(2, 4)
            });
        Self {
            port,
            token: random_token(),
            limit,
            active: Mutex::new(0),
            available: Condvar::new(),
        }
    }

    fn acquire(&self) -> Result<Permit<'_>, ()> {
        let deadline = Instant::now() + QUEUE_WAIT;
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *active >= self.limit {
            let now = Instant::now();
            if now >= deadline {
                return Err(());
            }
            let (guard, _) = self
                .available
                .wait_timeout(active, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active = guard;
        }
        *active += 1;
        Ok(Permit { state: self })
    }
}

struct Permit<'a> {
    state: &'a ServerState,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut active = self
            .state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *active = active.saturating_sub(1);
        self.state.available.notify_one();
    }
}

/// 生成 32 字节（64 位十六进制）的随机会话令牌。
fn random_token() -> String {
    let mut bytes = [0u8; 32];
    let mut filled = false;
    #[cfg(unix)]
    {
        use std::io::Read as _;
        if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
            filled = file.read_exact(&mut bytes).is_ok();
        }
    }
    if !filled {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mut seed = Vec::with_capacity(32);
        for round in 0..4u64 {
            let state = RandomState::new();
            let mut hasher = state.build_hasher();
            hasher.write_u64(round);
            let word = hasher.finish() as u128
                ^ nanos.rotate_left((round as u32 * 13) % 127)
                ^ pid.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            seed.extend_from_slice(&word.to_le_bytes());
        }
        bytes.copy_from_slice(&seed[..32]);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct HttpRequest {
    method: String,
    target: String,
}

fn handle_connection(mut stream: TcpStream, state: &ServerState) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
    let reader_stream = stream.try_clone()?;
    let mut reader = BufReader::new(reader_stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    if request_line.len() > 8192 {
        return send_plain(&mut stream, 400, "请求行过长。");
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();
    if !target.starts_with('/') {
        return send_plain(&mut stream, 400, "请求路径无效。");
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut header_bytes = 0usize;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        header_bytes += read;
        if header_bytes > MAX_HEADER_BYTES || headers.len() >= MAX_HEADERS {
            return send_plain(&mut stream, 400, "请求头过大。");
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };

    if !host_allowed(header("host"), state.port) {
        return send_plain(&mut stream, 403, "拒绝访问：Host 校验失败。");
    }

    let request = HttpRequest { method, target };
    if request.method == "GET" {
        let response = dispatch_get(&request.target, state);
        return write_response(&mut stream, &response);
    }
    if request.method != "POST" {
        return send_plain(&mut stream, 405, "不支持的请求方法。");
    }

    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    if path != "/api/convert" {
        return send_plain(&mut stream, 404, "接口不存在。");
    }
    if !origin_allowed(header("origin"), state.port) {
        return send_plain(&mut stream, 403, "拒绝访问：请求来源不受信任。");
    }
    if !tokens_match(&state.token, header("x-docconv-token")) {
        return send_plain(
            &mut stream,
            403,
            "拒绝访问：缺少或无效的会话令牌，请刷新页面后重试。",
        );
    }
    let content_length = match header("content-length")
        .and_then(|value| value.trim().parse::<usize>().ok())
    {
        Some(length) => length,
        None => return send_plain(&mut stream, 411, "缺少有效的 Content-Length。"),
    };
    if content_length > MAX_BODY {
        return send_plain(&mut stream, 413, "文件过大，单次请求上限为 300 MB。");
    }
    let _permit = match state.acquire() {
        Ok(permit) => permit,
        Err(()) => return send_plain(&mut stream, 503, "当前转换任务较多，请稍后重试。"),
    };
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        if let Err(err) = reader.read_exact(&mut body) {
            return send_plain(&mut stream, 400, &format!("读取请求内容失败：{err}"));
        }
    }
    let response = match convert_request(query, &body) {
        Ok(output) => HttpResponse::new(200, output.content_type, output.bytes)
            .with_header(
                "Content-Disposition",
                format!(
                    "attachment; filename*=UTF-8''{}",
                    percent_encode(&output.filename)
                ),
            )
            .with_header("Cache-Control", "no-store"),
        Err((status, message)) => HttpResponse::text(status, message),
    };
    drop(_permit);
    write_response(&mut stream, &response)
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

    fn text(status: u16, body: impl Into<String>) -> Self {
        Self::new(status, "text/plain; charset=utf-8", body.into()).with_header(
            "Cache-Control",
            "no-store",
        )
    }

    fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
}

fn send_plain(stream: &mut TcpStream, status: u16, message: &str) -> std::io::Result<()> {
    write_response(stream, &HttpResponse::text(status, message))
}

fn dispatch_get(target: &str, state: &ServerState) -> HttpResponse {
    let (path, _query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/" | "/index.html" => HttpResponse::new(200, "text/html; charset=utf-8", INDEX)
            .with_header("Cache-Control", "no-cache"),
        "/style.css" => HttpResponse::new(200, "text/css; charset=utf-8", STYLE)
            .with_header("Cache-Control", "no-cache"),
        "/app.js" => HttpResponse::new(200, "application/javascript; charset=utf-8", SCRIPT)
            .with_header("Cache-Control", "no-cache"),
        "/vendor/pdf.mjs" => HttpResponse::new(
            200,
            "application/javascript; charset=utf-8",
            PDFJS.to_vec(),
        )
        .with_header("Cache-Control", "public, max-age=3600"),
        "/vendor/pdf.worker.mjs" => HttpResponse::new(
            200,
            "application/javascript; charset=utf-8",
            PDFJS_WORKER.to_vec(),
        )
        .with_header("Cache-Control", "public, max-age=3600"),
        "/favicon.ico" => HttpResponse::new(204, "image/x-icon", Vec::new()),
        "/api/capabilities" => {
            let mut caps = pipeline::capabilities_json();
            if let Some(object) = caps.as_object_mut() {
                object.insert("concurrency".into(), json!(state.limit));
                object.insert("platform".into(), json!(std::env::consts::OS));
                object.insert("arch".into(), json!(std::env::consts::ARCH));
                object.insert("maxBodyBytes".into(), json!(MAX_BODY));
            }
            HttpResponse::new(200, "application/json; charset=utf-8", caps.to_string())
                .with_header("Cache-Control", "no-store")
        }
        "/api/session" => HttpResponse::new(
            200,
            "application/json; charset=utf-8",
            json!({ "token": state.token }).to_string(),
        )
        .with_header("Cache-Control", "no-store"),
        _ => HttpResponse::text(404, "页面不存在"),
    }
}

fn write_response(stream: &mut TcpStream, response: &HttpResponse) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n",
        response.status,
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)?;
    stream.flush()
}

fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host.map(str::trim) else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    host.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
        || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
        || (port == 80
            && (host.eq_ignore_ascii_case("127.0.0.1")
                || host.eq_ignore_ascii_case("localhost")))
}

fn origin_allowed(origin: Option<&str>, port: u16) -> bool {
    match origin {
        None => true,
        Some(value) => {
            let value = value.trim();
            value.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}"))
                || value.eq_ignore_ascii_case(&format!("http://localhost:{port}"))
        }
    }
}

fn tokens_match(expected: &str, provided: Option<&str>) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let expected = expected.as_bytes();
    let provided = provided.as_bytes();
    if expected.len() != provided.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in expected.iter().zip(provided) {
        diff |= left ^ right;
    }
    diff == 0
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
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

fn convert_request(query: &str, body: &[u8]) -> Result<Output, (u16, String)> {
    let params = parse_query(query);
    let files = parse_uploads(body).map_err(|message| (422, message))?;
    let task = params.get("task").map(String::as_str).unwrap_or("");
    let target = match params
        .get("target")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(target) => target.to_ascii_lowercase(),
        None => match task {
            "office2pdf" => "pdf".to_owned(),
            "office2typ" => "typ".to_owned(),
            "pdf2docx" => "docx".to_owned(),
            "pdf2img" => match params
                .get("format")
                .map(|value| value.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("jpg") | Some("jpeg") => "jpg".to_owned(),
                _ => "png".to_owned(),
            },
            "pdf_extract" => "extract".to_owned(),
            "pdf_merge" => "merge".to_owned(),
            "" => return Err((422, "缺少转换目标参数。".into())),
            other => return Err((422, format!("未知的转换任务：{other}"))),
        },
    };
    if pipeline::route(&target).is_none() {
        return Err((422, format!("未知的转换目标：{target}")));
    }
    let layout = match params.get("layout").map(String::as_str).unwrap_or("") {
        "" => Layout::Editable,
        value => Layout::parse(value).map_err(|err| (422, err.to_string()))?,
    };
    let dpi = match params
        .get("dpi")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        Some(value) => value
            .parse::<f32>()
            .map_err(|_| (422, "分辨率参数无效。".to_owned()))?,
        None => 300.0,
    };
    let quality = match params
        .get("quality")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        Some(value) => value
            .parse::<u8>()
            .map_err(|_| (422, "图片质量参数无效。".to_owned()))?,
        None => 92,
    };
    let pages = params
        .get("pages")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let options = ConvertOptions {
        layout,
        pages,
        dpi,
        quality,
    };
    let output = if target == "merge" {
        pipeline::merge_pdfs(&files)
    } else {
        let (name, data) = &files[0];
        pipeline::convert_bytes(name, data, &target, &options)
    }
    .map_err(|err| (422, err.to_string()))?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> Vec<u8> {
        let path: PathBuf = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name);
        std::fs::read(path).expect("读取 fixture 失败")
    }

    fn upload_frame(name: &str, data: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        let name = name.as_bytes();
        frame.extend_from_slice(&(name.len() as u32).to_le_bytes());
        frame.extend_from_slice(name);
        frame.extend_from_slice(&(data.len() as u64).to_le_bytes());
        frame.extend_from_slice(data);
        frame
    }

    fn spawn_test_server() -> u16 {
        let (listener, port) = bind(0).expect("绑定测试端口");
        std::thread::spawn(move || serve_listener(listener));
        port
    }

    fn raw_http(port: u16, request: &str) -> (u16, Vec<u8>) {
        raw_http_with_body(port, request, &[])
    }

    fn raw_http_with_body(port: u16, head: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接测试服务");
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
        let mut buffer = Vec::new();
        stream.read_to_end(&mut buffer).unwrap();
        let text = String::from_utf8_lossy(&buffer);
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        let body = buffer
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|index| buffer[index + 4..].to_vec())
            .unwrap_or_default();
        (status, body)
    }

    fn session_token(port: u16) -> String {
        let (status, body) = raw_http(
            port,
            &format!("GET /api/session HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(status, 200);
        let text = String::from_utf8(body).unwrap();
        text.split("\"token\":\"").nth(1).unwrap().split('"').next().unwrap().to_owned()
    }

    #[test]
    fn host_and_origin_rules_reject_untrusted_sources() {
        assert!(host_allowed(Some("127.0.0.1:7878"), 7878));
        assert!(host_allowed(Some("localhost:7878"), 7878));
        assert!(host_allowed(Some("LOCALHOST:7878"), 7878));
        assert!(!host_allowed(Some("127.0.0.1:9999"), 7878));
        assert!(!host_allowed(Some("evil.example:7878"), 7878));
        assert!(!host_allowed(None, 7878));

        assert!(origin_allowed(Some("http://127.0.0.1:7878"), 7878));
        assert!(origin_allowed(Some("http://localhost:7878"), 7878));
        assert!(origin_allowed(None, 7878));
        assert!(!origin_allowed(Some("https://evil.example"), 7878));
        assert!(!origin_allowed(Some("http://127.0.0.1:9999"), 7878));
        assert!(!origin_allowed(Some("null"), 7878));
    }

    #[test]
    fn token_comparison_requires_exact_match() {
        assert!(tokens_match("abc123", Some("abc123")));
        assert!(!tokens_match("abc123", Some("abc124")));
        assert!(!tokens_match("abc123", Some("abc")));
        assert!(!tokens_match("abc123", None));
        assert_eq!(random_token().len(), 64);
    }

    #[test]
    fn legacy_task_parameters_use_new_pipeline() {
        let payload = upload_frame("sample.docx", &fixture("sample.docx"));
        let output = convert_request("task=office2pdf", &payload).expect("旧任务名仍可用");
        assert!(output.bytes.starts_with(b"%PDF-"));
        assert_eq!(output.filename, "sample.pdf");

        let output = convert_request("task=office2typ", &payload).expect("转 Typst");
        assert_eq!(output.filename, "sample.typ");

        let output = convert_request("target=typ", &payload).expect("新 target 参数");
        assert_eq!(output.filename, "sample.typ");

        assert!(convert_request("", &payload).is_err());
        assert!(convert_request("task=bogus", &payload).is_err());
        assert!(convert_request("target=pdf&layout=bogus", &payload).is_err());
        assert!(convert_request("target=docx", &payload).is_err());
        assert!(convert_request("target=extract&pages=1", &payload).is_err());
        assert!(convert_request("target=merge", &payload).is_err());
    }

    #[test]
    fn http_server_enforces_security_and_serves_conversions() {
        let port = spawn_test_server();

        let (status, body) = raw_http(
            port,
            &format!("GET /api/capabilities HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(status, 200);
        let caps = String::from_utf8(body).unwrap();
        assert!(caps.contains("\"routes\""));
        assert!(caps.contains("\"concurrency\""));
        assert!(caps.contains("\"maxUploadBytes\":314572800"));

        let (status, _) = raw_http(
            port,
            &format!("GET / HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(status, 403, "非本机 Host 应被拒绝");

        let token = session_token(port);
        let payload = upload_frame("sample.docx", &fixture("sample.docx"));
        let head = |extra: &str| {
            format!(
                "POST /api/convert?target=pdf HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                payload.len()
            )
        };

        let (status, _) = raw_http_with_body(port, &head(""), &payload);
        assert_eq!(status, 403, "缺少令牌应被拒绝");

        let (status, _) = raw_http_with_body(
            port,
            &head(&format!(
                "Origin: https://evil.example\r\nX-Docconv-Token: {token}\r\n"
            )),
            &payload,
        );
        assert_eq!(status, 403, "跨站 Origin 应被拒绝");

        let (status, body) = raw_http_with_body(
            port,
            &head(&format!(
                "Origin: http://127.0.0.1:{port}\r\nX-Docconv-Token: {token}\r\n"
            )),
            &payload,
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(body.starts_with(b"%PDF-"));

        let (status, _) = raw_http_with_body(
            port,
            &format!(
                "POST /api/convert?target=pdf HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Docconv-Token: {token}\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\n"
            ),
            &[],
        );
        assert_eq!(status, 413, "超过上限应返回 413");
    }
}
