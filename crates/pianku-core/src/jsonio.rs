//! Safe JSON persistence helpers shared by every module that touches `.library/*.json`
//! or local state files.
//!
//! Rule: a file that exists but cannot be read or parsed is **never** silently replaced by
//! defaults on a write path. Previously `load_json_or_default` returned `Default` on any
//! error, so the next save overwrote a temporarily unreadable or corrupt `user.json` with
//! an empty one and wiped every favorite, clip and mark.

use crate::logger::log_error;
use anyhow::{Context, anyhow};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{ErrorKind, Write};
use std::path::Path;

/// Load a JSON file for a read-modify-write cycle.
///
/// - File does not exist → `Ok(T::default())` (first use is normal).
/// - File exists but cannot be read, is empty, or fails to parse → `Err`, so the caller
///   aborts **before** writing anything back. The original file is left untouched.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> anyhow::Result<T> {
    load_or_else(path, T::default)
}

/// Same as [`load_or_default`] but with a custom value for a missing file.
pub fn load_or_else<T: DeserializeOwned>(
    path: &Path,
    missing: impl FnOnce() -> T,
) -> anyhow::Result<T> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(missing()),
        Err(e) => {
            return Err(anyhow!(e)).with_context(|| {
                format!(
                    "无法读取 {}，为防止覆盖已有数据，本次操作已取消",
                    path.display()
                )
            });
        }
    };
    if raw.trim().is_empty() {
        return Err(anyhow!(
            "{} 是空文件（可能写入时被中断），为防止覆盖已有数据，本次操作已取消",
            path.display()
        ));
    }
    serde_json::from_str::<T>(&raw).with_context(|| {
        format!(
            "{} 格式损坏，为防止覆盖已有数据，本次操作已取消；请检查或从备份恢复该文件",
            path.display()
        )
    })
}

/// Load a JSON file for **read-only** use (display, previews). On failure the error is
/// logged and pushed to `warnings` so the UI can surface it, and defaults are returned.
/// Never use the result of this function as the base for a write.
pub fn load_for_display<T: DeserializeOwned + Default>(
    path: &Path,
    warnings: &mut Vec<String>,
) -> T {
    match load_or_default(path) {
        Ok(v) => v,
        Err(e) => {
            let msg = format!("{e:#}");
            log_error("library", &msg);
            warnings.push(msg);
            T::default()
        }
    }
}

/// Load a settings-style file where starting from defaults is acceptable, but the user's
/// file must not be silently lost: if it exists and cannot be parsed, it is renamed to
/// `<name>.corrupt-<unix-ts>` (kept for manual recovery), the problem is logged, and
/// defaults are returned. Returns `None` when the file does not exist.
pub fn load_or_quarantine<T: DeserializeOwned>(path: &Path) -> Option<T> {
    match load_or_else(path, || None) {
        Ok(v) => v,
        Err(e) => {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default();
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".corrupt-{ts}"));
            let moved = path.with_file_name(name);
            let _ = std::fs::rename(path, &moved);
            log_error(
                "config",
                format!(
                    "{e:#}；原文件已保留为 {}，本次使用默认设置",
                    moved.display()
                ),
            );
            None
        }
    }
}

/// Atomically replace `path` with the pretty-printed JSON of `value`:
/// write to `*.json.tmp`, fsync it, rename over the target, then fsync the directory
/// (on Unix) so the rename itself survives a power loss or a yanked external drive.
pub fn atomic_write<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_impl(path, value, false)
}

/// Like [`atomic_write`] but the file is readable by the current user only (0600 on Unix)
/// from the moment it is created. Used for local credential files.
pub fn atomic_write_private<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_impl(path, value, true)
}

fn write_impl<T: Serialize + ?Sized>(path: &Path, value: &T, private: bool) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("无法创建目录 {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("无法写入 {}", tmp.display()))?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("无法替换 {}", path.display()))?;
    #[cfg(unix)]
    if let Some(dir) = path.parent().and_then(|p| std::fs::File::open(p).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    type Data = BTreeMap<String, u32>;

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pianku-jsonio-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_file_yields_default() {
        let d = tmpdir("missing");
        let v: Data = load_or_default(&d.join("nope.json")).unwrap();
        assert!(v.is_empty());
    }

    #[test]
    fn corrupt_file_is_an_error_and_left_untouched() {
        let d = tmpdir("corrupt");
        let p = d.join("user.json");
        std::fs::write(&p, "{ \"a\": 1, ").unwrap();
        assert!(load_or_default::<Data>(&p).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ \"a\": 1, ");
    }

    #[test]
    fn empty_file_is_an_error() {
        let d = tmpdir("empty");
        let p = d.join("user.json");
        std::fs::write(&p, "  \n").unwrap();
        assert!(load_or_default::<Data>(&p).is_err());
    }

    #[test]
    fn display_load_collects_warning() {
        let d = tmpdir("display");
        let p = d.join("user.json");
        std::fs::write(&p, "not json").unwrap();
        let mut w = Vec::new();
        let v: Data = load_for_display(&p, &mut w);
        assert!(v.is_empty());
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn quarantine_keeps_corrupt_file() {
        let d = tmpdir("quarantine");
        let p = d.join("config.json");
        std::fs::write(&p, "{oops").unwrap();
        let v: Option<Data> = load_or_quarantine(&p);
        assert!(v.is_none());
        assert!(!p.exists());
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().collect();
        assert_eq!(kept.len(), 1);
        assert!(
            kept[0]
                .file_name()
                .to_string_lossy()
                .starts_with("config.json.corrupt-")
        );
    }

    #[test]
    fn atomic_write_roundtrip() {
        let d = tmpdir("write");
        let p = d.join("sub").join("x.json");
        let mut m = Data::new();
        m.insert("k".into(), 7);
        atomic_write(&p, &m).unwrap();
        let back: Data = load_or_default(&p).unwrap();
        assert_eq!(back, m);
        assert!(!p.with_extension("json.tmp").exists());
    }
}
