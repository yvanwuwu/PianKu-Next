# PianKu-Next

基于 **Rust + GPUI (`gpui-kit 1.0`)** 全面重构的下一代跨平台便携桌面影片库。完全脱离 WebView / Tauri / React，原生 GPU 120FPS 渲染，同时 **100% 兼容现有移动硬盘 `.library/` 数据格式与本机 `settings.json`**。

## 架构分层

```text
PianKu-Next/
├── design/
│   └── tokens.json            # W3C Design Tokens（清爽浅色 A / 柔和暗色 C）
├── userscript/                # 油猴脚本（Jable / MissAV 嗅探与一键推送）
├── deploy/                    # 远端 m3u8-server 部署脚本与示例配置
└── crates/
    ├── m3u8-protocol/         # 客户端 ↔ 远端 m3u8 节点协议类型
    ├── m3u8-server/           # 独立远端 m3u8 下载服务（pianku-m3u8-server）
    ├── pianku-core/           # 片库扫描、原子 JSON、FFmpeg/剪辑、GDrive、钥匙串、日志
    ├── pianku-media/          # 本机随机端口 Range 流媒体与图片/云端代理服务
    ├── pianku-downloader/     # m3u8 队列、Hysteria2 隧道拉取、混流、本机鉴权推送服务
    ├── pianku-app/            # UI 无关应用层：查询/演员引擎、JobRegistry、EventBus、AppCore
    └── pianku-ui/             # GPUI 原生桌面客户端（bin: pianku）
```

## 已完成阶段（全部 8 阶段）

- [x] **阶段 1**：Workspace 工程化、Design Tokens 主题映射（浅色 A / 暗色 C / 跟随系统）、Tokio ⇄ GPUI 异步桥接、全局快捷键与主外壳
- [x] **阶段 2**：片库扫描器、快照与写锁、原生目录选择、最近片库、损坏告警保护与增量 patch
- [x] **阶段 3**：虚拟滚动海报墙（`uniform_list` 网格 / 列表 + 小/中/大卡片）、多维筛选与 6 维度排序、右侧停靠详情面板（收藏/已看/定稿/5 星评分/封面更换/元数据编辑弹窗）
- [x] **阶段 4**：演员收集进度页（状态筛选、头像、资料编辑、合并别名、单体/合演拆分）+ 独立「硬盘整理预览」窗口
- [x] **阶段 5**：独立深色「播放与无损剪辑工作台」窗口（可视化时间轴、极速直切与智能关键帧硬编、片段分组/合并、剔除区间、确认替换主体与回收站）
- [x] **阶段 6**：m3u8 下载队列（SSE/轮询进度、暂停/恢复/重试/取消、新增任务弹窗、油猴配对 Token/脚本一键复制、远端健康与日志）+ 独立「任务管理器」三栏窗口
- [x] **阶段 7**：Google Drive 64MiB 流式分片断点续传队列 + 云盘在线流式播放与远端对账管理
- [x] **阶段 8**：多标签设置页（片库与空间、FFmpeg 硬件编码与回收站、下载与油猴、GDrive OAuth）+ GitHub Actions 三平台 CI

## 常用命令

```bash
cargo run -p pianku-ui
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```
