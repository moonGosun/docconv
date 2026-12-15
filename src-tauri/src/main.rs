#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::{WebviewUrl, WebviewWindowBuilder};

const WINDOW_TITLE: &str = "docconv · 本地文档格式转换";
// 固定端口让 WebView 的 localStorage / IndexedDB 来源保持稳定，桌面端转换历史才能跨次启动保留。
const DESKTOP_PORT: u16 = 17878;

fn main() {
    tauri::Builder::default()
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
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("docconv 启动失败");
}
