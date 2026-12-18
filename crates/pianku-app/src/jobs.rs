//! Background job registry supporting both async tasks and blocking FFmpeg `JobCtl` renders.

use crate::events::{AppEvent, EventBus};
use pianku_core::ffmpeg::JobCtl;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub type JobId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Scan,
    Download,
    Upload,
    Clip,
    Organize,
    System,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scan => "扫描",
            Self::Download => "下载",
            Self::Upload => "上传",
            Self::Clip => "剪辑",
            Self::Organize => "整理",
            Self::System => "系统",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Completed,
    Cancelled,
    Failed,
}

impl JobStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: JobId,
    pub kind: JobKind,
    pub code: String,
    pub title: String,
    pub progress: f32,
    pub detail: String,
    pub status: JobStatus,
}

struct JobEntry {
    info: JobInfo,
    cancel: CancellationToken,
    ff_cancel: Option<Arc<AtomicBool>>,
}

/// Thread-safe registry of running and recent background jobs.
pub struct JobRegistry {
    entries: Mutex<HashMap<JobId, JobEntry>>,
    order: Mutex<Vec<JobId>>,
    events: EventBus,
}

impl JobRegistry {
    pub fn new(events: EventBus) -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            events,
        })
    }

    /// Registers a new running async job and returns its ID + cancellation token.
    pub fn start(
        &self,
        kind: JobKind,
        title: impl Into<String>,
        code: impl Into<String>,
    ) -> (JobId, CancellationToken) {
        let id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let info = JobInfo {
            id: id.clone(),
            kind,
            code: code.into(),
            title: title.into(),
            progress: 0.0,
            detail: "准备中…".into(),
            status: JobStatus::Running,
        };

        self.insert_entry(id.clone(), info, cancel.clone(), None);
        (id, cancel)
    }

    /// Runs a blocking FFmpeg/clipper job on Tokio's blocking pool with live `JobCtl`
    /// progress & cancellation bridged directly into the registry.
    pub async fn run_ffmpeg<T, F>(
        self: &Arc<Self>,
        kind: JobKind,
        title: impl Into<String>,
        code: impl Into<String>,
        f: F,
    ) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&JobCtl) -> anyhow::Result<T> + Send + 'static,
    {
        let id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let title_s = title.into();
        let code_s = code.into();

        let reg_weak = Arc::downgrade(self);
        let id_prog = id.clone();
        let ff_cancel = Arc::new(AtomicBool::new(false));
        let ctl = JobCtl::new(Arc::clone(&ff_cancel), move |frac| {
            if let Some(reg) = reg_weak.upgrade() {
                let pct = (frac.clamp(0.0, 1.0) * 100.0).round() as u32;
                reg.update_progress(&id_prog, frac as f32, format!("处理中 {pct}%"));
            }
        });

        let info = JobInfo {
            id: id.clone(),
            kind,
            code: code_s,
            title: title_s,
            progress: 0.0,
            detail: "启动 FFmpeg…".into(),
            status: JobStatus::Running,
        };
        self.insert_entry(id.clone(), info, cancel, Some(ff_cancel));

        let ctl_run = ctl.clone();
        let result = tokio::task::spawn_blocking(move || f(&ctl_run)).await;

        match result {
            Ok(Ok(val)) => {
                self.finish(&id, "已完成");
                Ok(val)
            }
            Ok(Err(err)) => {
                if ctl.is_cancelled() {
                    self.set_terminal(&id, JobStatus::Cancelled, 0.0, "已取消".into());
                } else {
                    self.fail(&id, err.to_string());
                }
                Err(err)
            }
            Err(join_err) => {
                let msg = format!("后台任务异常退出: {join_err}");
                self.fail(&id, &msg);
                Err(anyhow::anyhow!(msg))
            }
        }
    }

    fn insert_entry(
        &self,
        id: JobId,
        info: JobInfo,
        cancel: CancellationToken,
        ff_cancel: Option<Arc<AtomicBool>>,
    ) {
        {
            let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            entries.insert(
                id.clone(),
                JobEntry {
                    info: info.clone(),
                    cancel,
                    ff_cancel,
                },
            );
        }
        {
            let mut order = self.order.lock().unwrap_or_else(|p| p.into_inner());
            order.insert(0, id);
        }
        self.events.emit(AppEvent::JobUpdated(info));
    }

    pub fn update_progress(&self, id: &str, progress: f32, detail: impl Into<String>) {
        let updated = {
            let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            entries.get_mut(id).and_then(|entry| {
                if entry.info.status.is_terminal() {
                    return None;
                }
                entry.info.progress = progress.clamp(0.0, 1.0);
                entry.info.detail = detail.into();
                Some(entry.info.clone())
            })
        };

        if let Some(info) = updated {
            self.events.emit(AppEvent::JobUpdated(info));
        }
    }

    pub fn finish(&self, id: &str, detail: impl Into<String>) {
        self.set_terminal(id, JobStatus::Completed, 1.0, detail.into());
    }

    pub fn fail(&self, id: &str, detail: impl Into<String>) {
        self.set_terminal(id, JobStatus::Failed, 0.0, detail.into());
    }

    pub fn cancel(&self, id: &str) -> bool {
        let updated = {
            let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            entries.get_mut(id).and_then(|entry| {
                if entry.info.status.is_terminal() {
                    return None;
                }
                entry.cancel.cancel();
                if let Some(flag) = &entry.ff_cancel {
                    flag.store(true, Ordering::Relaxed);
                }
                entry.info.status = JobStatus::Cancelled;
                entry.info.detail = "已取消".into();
                Some(entry.info.clone())
            })
        };

        if let Some(info) = updated {
            self.events.emit(AppEvent::JobUpdated(info));
            true
        } else {
            false
        }
    }

    pub fn clear_finished(&self) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut order = self.order.lock().unwrap_or_else(|p| p.into_inner());
        entries.retain(|_, e| !e.info.status.is_terminal());
        order.retain(|id| entries.contains_key(id));
    }

    pub fn list(&self) -> Vec<JobInfo> {
        let order = self.order.lock().unwrap_or_else(|p| p.into_inner());
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        order
            .iter()
            .filter_map(|id| entries.get(id).map(|e| e.info.clone()))
            .collect()
    }

    pub fn active_count(&self) -> usize {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        entries
            .values()
            .filter(|e| e.info.status == JobStatus::Running)
            .count()
    }

    fn set_terminal(&self, id: &str, status: JobStatus, progress: f32, detail: String) {
        let updated = {
            let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            entries.get_mut(id).and_then(|entry| {
                if entry.info.status.is_terminal() {
                    return None;
                }
                entry.info.status = status;
                if matches!(status, JobStatus::Completed) {
                    entry.info.progress = progress;
                }
                entry.info.detail = detail;
                Some(entry.info.clone())
            })
        };

        if let Some(info) = updated {
            self.events.emit(AppEvent::JobUpdated(info));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_lifecycle_and_cancellation() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let jobs = JobRegistry::new(bus);

        let (id, token) = jobs.start(JobKind::Scan, "扫描测试片库", "");
        assert_eq!(jobs.active_count(), 1);
        assert!(!token.is_cancelled());

        jobs.update_progress(&id, 0.5, "已读取 50%");
        assert!(jobs.cancel(&id));
        assert!(token.is_cancelled());
        assert_eq!(jobs.active_count(), 0);

        assert!(matches!(rx.try_recv(), Ok(AppEvent::JobUpdated(_))));
        assert!(matches!(rx.try_recv(), Ok(AppEvent::JobUpdated(_))));
        assert!(matches!(
            rx.try_recv(),
            Ok(AppEvent::JobUpdated(info)) if info.status == JobStatus::Cancelled
        ));
    }
}
