//! 安全的工作目录：在用户缓存目录下创建权限为 0700 的独立任务目录，
//! 离开作用域时自动递归清理，转换失败或取消也不会残留中间文件。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};

static WORK_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 缓存根目录（可用 `DOCCONV_CACHE_DIR` 覆盖）。
pub fn cache_root() -> PathBuf {
    if let Some(custom) = std::env::var_os("DOCCONV_CACHE_DIR") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Caches/docconv");
        }
    } else if cfg!(target_os = "windows") {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("docconv").join("cache");
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("docconv");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".cache").join("docconv");
        }
    }
    std::env::temp_dir().join("docconv-cache")
}

/// 创建一个随作用域清理的隔离任务目录。
pub struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    /// 在缓存目录下创建唯一任务目录（Unix 下权限为 0700）。
    pub fn new(prefix: &str) -> Result<Self> {
        let root = cache_root();
        ensure_private_dir(&root)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let counter = WORK_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!(
            "{prefix}-{}-{nanos}-{counter}",
            std::process::id()
        ));
        ensure_private_dir(&path)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| Error::Other(format!("设置目录权限失败：{err}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workdir_is_created_and_cleaned_up() {
        let dir = WorkDir::new("test").expect("创建工作目录");
        let path = dir.path().to_path_buf();
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        std::fs::write(path.join("probe.txt"), b"ok").unwrap();
        drop(dir);
        assert!(!path.exists(), "任务目录应在释放时被清理");
    }
}
