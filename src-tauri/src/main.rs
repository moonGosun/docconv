#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use base64::Engine as _;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;

const WINDOW_TITLE: &str = "docconv · 本地文档格式转换";
// 固定端口让 WebView 的 localStorage / IndexedDB 来源保持稳定，桌面端转换历史才能跨次启动保留。
const DESKTOP_PORT: u16 = 17878;

fn sanitize_file_name(name: &str) -> String {
    let base = std::path::Path::new(name)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("download");
    let cleaned: String = base
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 桌面端的“下载文件”不再依赖 WebView 对 blob 链接的下载支持，
/// 而是把结果交给原生保存对话框，用户明确选择保存位置后写入磁盘。
#[tauri::command]
async fn save_result(
    app: tauri::AppHandle,
    file_name: String,
    data: String,
) -> Result<Option<String>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|err| format!("下载数据无效：{err}"))?;
    let safe_name = sanitize_file_name(&file_name);
    let mut builder = app.dialog().file().set_file_name(&safe_name);
    if let Ok(download_dir) = app.path().download_dir() {
        builder = builder.set_directory(download_dir);
    }
    let Some(target) = builder.blocking_save_file() else {
        return Ok(None);
    };
    let target = target
        .into_path()
        .map_err(|err| format!("保存路径无效：{err}"))?;
    std::fs::write(&target, bytes).map_err(|err| format!("保存失败：{err}"))?;
    Ok(Some(target.display().to_string()))
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![save_result])
        .setup(|app| {
            // 复用命令行版的本地 HTTP 服务；端口被占用时退回系统分配的空闲端口，不影响本次使用。
            let port = match docconv_cli::server::start_background(DESKTOP_PORT) {
                Ok(port) => port,
                Err(_) => docconv_cli::server::start_background(0)?,
            };
            let url: tauri::Url = format!("http://127.0.0.1:{port}/?desktop=1").parse()?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(WINDOW_TITLE)
                .inner_size(1440.0, 960.0)
                .min_inner_size(1024.0, 700.0)
                .resizable(true)
                // WebView2 默认的拖放处理器会截获文件拖放，导致前端的 HTML5
                // dragover/drop 事件收不到文件。前端已自行处理拖放，因此关闭它。
                .disable_drag_drop_handler()
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("docconv 启动失败");
}
