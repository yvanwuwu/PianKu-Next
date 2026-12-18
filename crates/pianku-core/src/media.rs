use std::collections::HashMap;
use std::path::PathBuf;

/// What the local media server may serve: resolved local video paths and cloud file ids
/// for the currently open library. Rebuilt with every library snapshot.
#[derive(Debug, Default)]
pub struct MediaRegistry {
    pub library_root: Option<PathBuf>,
    pub video_paths: HashMap<String, PathBuf>,
    /// Cloud-archived videos: UPPER code -> Google Drive file_id
    pub cloud_file_ids: HashMap<String, String>,
}
