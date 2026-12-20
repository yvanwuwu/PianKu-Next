# PianKu-Next 后续规划记录

## 待所有基础功能完善后执行：零外部依赖内嵌方案

由于片库视频均为 m3u8 转封的标准 MP4（H.264 + AAC），待剪辑页、片库交互、下载/上传/网盘/设置等所有基础功能完善后，统一升级为免外部 DLL/二进制的内嵌方案：

1. **内置播放器免 `libmpv` 依赖（保留 `libmpv` 作为可选兜底）**
   - **Windows**：接入系统原生 `IMFMediaEngine`（Win10/11 内置硬解、音频、音画同步、Seek、倍速），彻底去掉 `libmpv-2.dll` 依赖。
   - **macOS**：接入系统原生 `AVPlayer` + `AVPlayerItemVideoOutput`，零外部 `.dylib` 依赖。
   - **Linux**：继续使用 `libmpv.so.2`（或 GStreamer 回退）。
2. **FFmpeg 内嵌化**
   - 将剪辑、预览抽帧、封装等 FFmpeg 能力改为内嵌集成（如静态/裁剪链接或自动内置释放方案），消除手动放置 `ffmpeg.exe` / `ffprobe.exe` 的门槛，并兼顾安装包体积。
