use serde::{Deserialize, Serialize};

/// Top-level navigation destinations in the main window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MainTab {
    #[default]
    Library,
    Actresses,
    Downloads,
    Uploads,
    Cloud,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavGroup {
    Browse,
    Transfer,
    System,
}

impl MainTab {
    pub const ALL: [Self; 6] = [
        Self::Library,
        Self::Actresses,
        Self::Downloads,
        Self::Uploads,
        Self::Cloud,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Library => "影片库",
            Self::Actresses => "演员",
            Self::Downloads => "下载",
            Self::Uploads => "上传",
            Self::Cloud => "网盘管理",
            Self::Settings => "设置",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Library => "浏览便携硬盘中的影片、封面、标签与个人标记",
            Self::Actresses => "追踪演员收集进度、头像与合作关系",
            Self::Downloads => "管理 m3u8 远端下载队列与油猴脚本推送",
            Self::Uploads => "监控 Google Drive 分片续传队列",
            Self::Cloud => "浏览云端已备份影片并支持在线流式播放",
            Self::Settings => "外观主题、片库路径、FFmpeg 编码器与服务配置",
        }
    }

    pub fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Library => "Ctrl+1",
            Self::Actresses => "Ctrl+2",
            Self::Downloads => "Ctrl+3",
            Self::Uploads => "Ctrl+4",
            Self::Cloud => "Ctrl+5",
            Self::Settings => "Ctrl+6",
        }
    }

    pub fn group(self) -> NavGroup {
        match self {
            Self::Library | Self::Actresses => NavGroup::Browse,
            Self::Downloads | Self::Uploads | Self::Cloud => NavGroup::Transfer,
            Self::Settings => NavGroup::System,
        }
    }
}
