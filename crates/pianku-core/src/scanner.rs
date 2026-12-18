use crate::model::CatalogVideoEntry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "m4v", "webm", "ts"];

#[derive(Debug, Default, Clone)]
pub struct FileIndex {
    /// Uppercase code prefix (e.g. "MBDD-2064", "21STARS-399") -> absolute path
    pub by_code: HashMap<String, PathBuf>,
    /// Exact lowercase filename -> absolute path
    pub by_filename: HashMap<String, PathBuf>,
}

fn is_video_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Extract leading code token like `MBDD-2064` or `21STARS-399` from a filename stem.
fn extract_leading_code(stem: &str) -> Option<String> {
    let first = stem.split_whitespace().next()?;
    let trimmed = first.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
    if trimmed.contains('-') && trimmed.len() >= 4 && trimmed.len() <= 24 {
        let up = trimmed.to_ascii_uppercase();
        if up.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Some(up);
        }
    }
    None
}

impl FileIndex {
    pub fn scan(root: &Path, ignored_dirs: &[String]) -> Self {
        let mut idx = Self::default();
        if !root.is_dir() {
            return idx;
        }
        let ignored: HashSet<String> = ignored_dirs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();

        let Ok(entries) = std::fs::read_dir(root) else {
            return idx;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if name.eq_ignore_ascii_case("clips")
                    || ignored.contains(&name.to_ascii_lowercase())
                {
                    continue;
                }
                Self::walk_dir(&path, 0, &mut idx);
            } else if path.is_file() && is_video_file(&path) {
                idx.insert_file(&path);
            }
        }
        idx
    }

    fn walk_dir(dir: &Path, depth: usize, idx: &mut Self) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if name.eq_ignore_ascii_case("clips") {
                    continue;
                }
                Self::walk_dir(&path, depth + 1, idx);
            } else if path.is_file() && is_video_file(&path) {
                idx.insert_file(&path);
            }
        }
    }

    fn insert_file(&mut self, path: &Path) {
        if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
            self.by_filename
                .entry(fname.to_ascii_lowercase())
                .or_insert_with(|| path.to_path_buf());
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Some(code) = extract_leading_code(stem)
        {
            self.by_code
                .entry(code)
                .or_insert_with(|| path.to_path_buf());
        }
    }
}

/// Resolve a catalog video entry to an actual file on disk under `library_root`.
pub fn resolve_video_path(
    library_root: &Path,
    video: &CatalogVideoEntry,
    custom_paths: &BTreeMap<String, String>,
    index: &FileIndex,
) -> Option<PathBuf> {
    let code_upper = video.code.trim().to_ascii_uppercase();

    // 1. User manual relocation binding
    if let Some(rel_or_abs) = custom_paths.get(&code_upper) {
        let p = PathBuf::from(rel_or_abs);
        let candidate = if p.is_absolute() {
            p
        } else {
            library_root.join(rel_or_abs.replace('/', std::path::MAIN_SEPARATOR_STR))
        };
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // 2. Standard layout: {library_root}/{actress}/{filename}
    if !video.filename.is_empty() {
        if !video.actress.is_empty() {
            let p = library_root.join(&video.actress).join(&video.filename);
            if p.is_file() {
                return Some(p);
            }
        }
        // 3. Original credited_as folder (if actress was renamed/merged)
        if !video.credited_as.is_empty() && video.credited_as != video.actress {
            let p = library_root.join(&video.credited_as).join(&video.filename);
            if p.is_file() {
                return Some(p);
            }
        }
        // 4. Directly in root
        let p = library_root.join(&video.filename);
        if p.is_file() {
            return Some(p);
        }
        // 5. Exact filename anywhere in scanned library
        if let Some(found) = index.by_filename.get(&video.filename.to_ascii_lowercase())
            && found.is_file()
        {
            return Some(found.clone());
        }
    }

    // 6. Fallback by leading video code
    if let Some(found) = index.by_code.get(&code_upper)
        && found.is_file()
    {
        return Some(found.clone());
    }

    None
}
