//! Bridge between the Tokio multi-thread runtime and GPUI's foreground executor.

use gpui_kit::{App, Global};
use pianku_app::AppCore;
use std::sync::Arc;
use tokio::runtime::Runtime;

/// Process-wide backend runtime stored as a GPUI `Global`.
pub struct UiRuntime {
    tokio: Runtime,
    core: Arc<AppCore>,
}

impl Global for UiRuntime {}

impl UiRuntime {
    pub fn init(cx: &mut App) -> anyhow::Result<Arc<AppCore>> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("pianku-bg")
            .enable_all()
            .build()?;

        let core = AppCore::bootstrap(tokio.handle())?;
        cx.set_global(Self {
            tokio,
            core: Arc::clone(&core),
        });
        Ok(core)
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn core(&self) -> &Arc<AppCore> {
        &self.core
    }

    pub fn handle(&self) -> &tokio::runtime::Handle {
        self.tokio.handle()
    }
}
