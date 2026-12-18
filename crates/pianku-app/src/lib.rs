//! UI-agnostic application layer for PianKu-Next.
//!
//! Owns every business operation, query, background job, media server, download pipeline,
//! and incremental event stream. Any UI frontend (GPUI, CLI, future skins) simply renders
//! state and invokes methods on [`AppCore`].

pub mod actresses;
pub mod events;
pub mod jobs;
pub mod query;
pub mod route;
pub mod service;

pub use events::{AppEvent, EventBus, ToastLevel};
pub use jobs::{JobId, JobInfo, JobKind, JobRegistry, JobStatus};
pub use route::{MainTab, NavGroup};
pub use service::AppCore;
