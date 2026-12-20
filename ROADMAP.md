# PianKu-Next 内嵌零依赖进度记录

## 已完成 ✅
1. **纯 Rust 内置 Hysteria 2 客户端**（`crates/pianku-downloader/src/hy2.rs`）
   - `quinn` + `h3` + `rustls` 全平台内置，消除 `hysteria.exe`；
   - 配置已合并进 `data/settings.json` 并支持设置页热重载与 `AddrInUse` 防冲突检测。
2. **零 DLL 原生内置播放器**（`crates/pianku-ui/src/mf_player.rs` + `mpv_player.rs`）
   - Windows 优先使用系统内置 `IMFMediaEngine` + D3D11 BGRA 帧直出 `RenderImage`，完全不需要 `libmpv-2.dll`；
   - 保留 `libmpv` 作为全平台兜底（Linux / 非 MP4 格式）。
3. **纯 Rust MP4 元信息探测 & 免 FFmpeg 悬停预览**（`crates/pianku-core/src/ffmpeg.rs` + `crates/pianku-ui/src/preview.rs`）
   - MP4 片长探测直接解析 `moov/mvhd`（<0.2ms），无需 `ffprobe.exe`；
   - Windows 悬停视频预览在无 `ffmpeg.exe` 时自动回退到原生 `MfPlayer` 解码。

## 后续可选增强
- **macOS 原生 `AVPlayer` 后端**：与 Windows `IMFMediaEngine` 对等，实现 macOS 零 `libmpv.2.dylib`。
- **剪辑器纯 Rust / 裁剪静态 FFmpeg 内嵌**：当前剪辑导出/精切仍可指向任意系统或自定义 `ffmpeg`（亦支持放在 `data/cache/bin/ffmpeg`）；后续可接入纯 Rust MP4 无损直切或裁剪静态 FFmpeg 编译，实现剪辑也完全免外部二进制。
