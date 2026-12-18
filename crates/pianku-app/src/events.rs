//! Incremental application event bus bridged to any UI frontend.

use crate::jobs::JobInfo;
use pianku_core::config::ThemePref;
use pianku_core::gdrive::UploadProgressPayload;
use pianku_core::model::{UserActressMeta, UserVideoMeta};
use pianku_core::store::LibrarySnapshot;
use pianku_downloader::pipeline::M3u8TaskItem;
use std::sync::Arc;
use tokio::sync::broadcast;

const CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub enum AppEvent {
    /// Theme preference changed and was persisted.
    ThemeChanged(ThemePref),
    /// Full library snapshot was rebuilt (disk scan, root switch, clip/cloud/organize mutation).
    SnapshotUpdated(Arc<LibrarySnapshot>),
    /// Incremental video user-marker update (no full disk rescan).
    VideoUserUpdated {
        code: String,
        user: Box<UserVideoMeta>,
    },
    /// Incremental actress user-marker update (no full disk rescan).
    ActressUserUpdated { name: String, user: UserActressMeta },
    /// A background job was created, updated, completed, failed, or cancelled.
    JobUpdated(JobInfo),
    /// m3u8 downloader queue snapshot changed.
    M3u8TasksUpdated(Vec<M3u8TaskItem>),
    /// Google Drive resumable upload progress update.
    UploadProgress(UploadProgressPayload),
    /// Non-blocking status/toast notification for the UI.
    Toast { level: ToastLevel, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// Multi-consumer broadcast event bus.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<AppEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { tx }
    }

    pub fn emit(&self, event: AppEvent) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.tx.subscribe()
    }
}
