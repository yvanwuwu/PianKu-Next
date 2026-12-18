use axum::http::HeaderValue;
use axum::{
    Router,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use std::path::{Component, Path};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tokio_util::io::ReaderStream;
use tower_http::cors::{AllowOrigin, CorsLayer};

pub use pianku_core::media::MediaRegistry;

#[derive(Clone)]
pub struct MediaServerState {
    pub token: String,
    pub registry: Arc<RwLock<MediaRegistry>>,
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
    source: Option<String>,
    file_id: Option<String>,
}

fn video_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "ts" => "video/mp2t",
        _ => "application/octet-stream",
    }
}

fn image_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

fn parse_range(range_header: &str, file_size: u64) -> Option<(u64, u64)> {
    let s = range_header.trim().strip_prefix("bytes=")?;
    let first = s.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;

    if file_size == 0 {
        return None;
    }

    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = file_size.saturating_sub(suffix);
        Some((start, file_size - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        if start >= file_size {
            return None;
        }
        let end = if end_s.is_empty() {
            file_size - 1
        } else {
            end_s.parse::<u64>().ok()?.min(file_size - 1)
        };
        if start > end {
            return None;
        }
        Some((start, end))
    }
}

async fn stream_file_range(path: &Path, headers: &HeaderMap) -> Response {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(meta) = file.metadata().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let file_size = meta.len();
    let mime = video_mime(path);

    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let Some((start, end)) = parse_range(range_val, file_size) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{file_size}"))],
            )
                .into_response();
        };
        let chunk_len = end - start + 1;
        if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        let stream = ReaderStream::with_capacity(file.take(chunk_len), 256 * 1024);
        let body = Body::from_stream(stream);
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, chunk_len)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{file_size}"),
            )
            .body(body)
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let stream = ReaderStream::with_capacity(file, 256 * 1024);
    let body = Body::from_stream(stream);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, file_size)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn normalize_gdrive_range(raw: Option<&str>) -> Option<String> {
    const CHUNK_BYTES: u64 = 4 * 1024 * 1024;
    let r = raw?.trim();
    let spec = r.strip_prefix("bytes=")?;
    if let Some(start_s) = spec.strip_suffix('-')
        && !start_s.is_empty()
        && !start_s.contains(',')
        && let Ok(start) = start_s.parse::<u64>()
    {
        let end = start.saturating_add(CHUNK_BYTES - 1);
        return Some(format!("bytes={start}-{end}"));
    }
    Some(r.to_string())
}

async fn stream_gdrive_range(library_root: &Path, file_id: &str, headers: &HeaderMap) -> Response {
    let raw_range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let capped_range = normalize_gdrive_range(raw_range);
    let range_val = capped_range.as_deref();
    pianku_core::logger::log_info(
        "media",
        format!(
            "cloud stream req file_id={file_id} raw_range={:?} send_range={:?}",
            raw_range, range_val
        ),
    );
    let resp = match pianku_core::gdrive::fetch_drive_range_stream(library_root, file_id, range_val)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            pianku_core::logger::log_error(
                "media",
                format!("cloud stream fetch err file_id={file_id}: {e}"),
            );
            return (
                StatusCode::BAD_GATEWAY,
                format!("Google Drive 流拉取失败: {e}"),
            )
                .into_response();
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let cl_hdr = resp
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let cr_hdr = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    pianku_core::logger::log_info(
        "media",
        format!(
            "cloud stream resp file_id={file_id} status={} cl={:?} cr={:?}",
            status, cl_hdr, cr_hdr
        ),
    );

    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        pianku_core::logger::log_error(
            "media",
            format!("cloud stream upstream error status={status} body={err_body}"),
        );
        return (status, err_body).into_response();
    }

    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes");

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|s| s.starts_with("video/"))
        .unwrap_or("video/mp4");
    builder = builder.header(header::CONTENT_TYPE, content_type);

    if let Some(cl) = cl_hdr {
        builder = builder.header(header::CONTENT_LENGTH, cl);
    }
    if let Some(cr) = cr_hdr {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }

    let body = Body::from_stream(resp.bytes_stream());
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve_video(
    State(state): State<MediaServerState>,
    AxumPath(code): AxumPath<String>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if q.token.as_deref() != Some(state.token.as_str()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let upper = code.to_ascii_uppercase();
    let (local_path, cloud_id, root) = {
        let reg = state.registry.read().await;
        (
            reg.video_paths.get(&upper).cloned(),
            reg.cloud_file_ids.get(&upper).cloned(),
            reg.library_root.clone(),
        )
    };

    let force_source = q.source.as_deref();
    let effective_cloud_id = q
        .file_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(cloud_id);

    if force_source == Some("cloud") {
        if let Some(fid) = effective_cloud_id {
            let lib_root = root.unwrap_or_default();
            return stream_gdrive_range(&lib_root, &fid, &headers).await;
        }
        return StatusCode::NOT_FOUND.into_response();
    }

    if let Some(path) = local_path
        && path.is_file()
    {
        return stream_file_range(&path, &headers).await;
    }

    if force_source != Some("local")
        && let Some(fid) = effective_cloud_id
    {
        let lib_root = root.unwrap_or_default();
        return stream_gdrive_range(&lib_root, &fid, &headers).await;
    }

    StatusCode::NOT_FOUND.into_response()
}

async fn serve_clip(
    State(state): State<MediaServerState>,
    AxumPath(rel_path): AxumPath<String>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if q.token.as_deref() != Some(state.token.as_str()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rel = Path::new(&rel_path);
    for comp in rel.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return StatusCode::BAD_REQUEST.into_response();
        }
    }
    let root = {
        let reg = state.registry.read().await;
        reg.library_root.clone()
    };
    let Some(root) = root else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let primary = root.join(rel);
    let full_path = if primary.is_file() {
        primary
    } else {
        root.join(".library").join(rel)
    };
    stream_file_range(&full_path, &headers).await
}

async fn serve_asset(
    State(state): State<MediaServerState>,
    AxumPath(rel_path): AxumPath<String>,
    Query(q): Query<TokenQuery>,
) -> Response {
    if q.token.as_deref() != Some(state.token.as_str()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    // Prevent directory traversal
    let rel = Path::new(&rel_path);
    for comp in rel.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return StatusCode::BAD_REQUEST.into_response();
        }
    }

    let root = {
        let reg = state.registry.read().await;
        reg.library_root.clone()
    };
    let Some(root) = root else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let full_path = root.join(".library").join(rel);
    let Ok(bytes) = tokio::fs::read(&full_path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = image_mime(&full_path);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// CORS only for the app's own webview origins (production on each platform + Vite dev
/// server). Other web pages get no CORS headers, so they cannot read media responses even
/// if they guessed the port; every route additionally requires the per-launch token.
fn app_only_cors() -> CorsLayer {
    const ORIGINS: [&str; 4] = [
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
        "http://localhost:1422",
    ];
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(
            ORIGINS.iter().map(|o| HeaderValue::from_static(o)),
        ))
        .allow_methods([axum::http::Method::GET, axum::http::Method::HEAD])
        .allow_headers([axum::http::header::RANGE])
        .expose_headers([
            axum::http::header::CONTENT_RANGE,
            axum::http::header::ACCEPT_RANGES,
            axum::http::header::CONTENT_LENGTH,
        ])
}

pub async fn start_media_server(
    registry: Arc<RwLock<MediaRegistry>>,
) -> anyhow::Result<(String, String)> {
    let token = uuid::Uuid::new_v4().to_string();
    let state = MediaServerState {
        token: token.clone(),
        registry,
    };

    let app = Router::new()
        .route("/video/{code}", get(serve_video))
        .route("/clip/{*rel_path}", get(serve_clip))
        .route("/asset/{*rel_path}", get(serve_asset))
        .layer(app_only_cors())
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let base_url = format!("http://127.0.0.1:{port}");

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok((base_url, token))
}
