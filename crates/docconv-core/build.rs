use std::path::{Path, PathBuf};
use std::process::Command;

fn build_ocr_helper(out_dir: &Path) -> bool {
    let source = Path::new("src/pdf/ocr_vision.swift");
    if !source.exists() {
        return false;
    }
    let binary = out_dir.join("docconv-ocr");
    if let (Ok(bin_time), Ok(src_time)) = (
        std::fs::metadata(&binary).and_then(|meta| meta.modified()),
        std::fs::metadata(source).and_then(|meta| meta.modified()),
    ) {
        if bin_time >= src_time {
            return true;
        }
    }
    for compiler in ["swiftc", "/usr/bin/swiftc"] {
        let status = Command::new(compiler)
            .arg("-O")
            .arg(source)
            .arg("-o")
            .arg(&binary)
            .status();
        if matches!(status, Ok(status) if status.success()) {
            return true;
        }
    }
    false
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(docconv_ocr_swift)");
    println!("cargo:rerun-if-changed=src/pdf/ocr_vision.swift");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out_dir = match std::env::var("OUT_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => return,
    };
    if build_ocr_helper(&out_dir) {
        println!("cargo:rustc-cfg=docconv_ocr_swift");
    }
}
