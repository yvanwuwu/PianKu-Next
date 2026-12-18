use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use http_range_header::parse_range_header;
use std::io::SeekFrom;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

const STREAM_BUF_SIZE: usize = 256 * 1024;

/// Stream a local file with full HTTP Range (206 Partial Content) support.
pub async fn serve_file_with_range(
    path: &Path,
    headers: &HeaderMap,
    head_only: bool,
) -> Result<Response, (StatusCode, String)> {
    let meta = tokio::fs::metadata(path).await.map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            format!(
                "File not found: {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
        )
    })?;

    if !meta.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Target is not a regular file".into(),
        ));
    }

    let total_size = meta.len();
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "download.bin".to_string());

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        filename.replace('"', "_")
    )) {
        resp_headers.insert(header::CONTENT_DISPOSITION, cd);
    }

    // Check Range header
    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if total_size == 0 {
            return Err((
                StatusCode::RANGE_NOT_SATISFIABLE,
                "Cannot satisfy range on empty file".into(),
            ));
        }

        let parsed = parse_range_header(range_val).map_err(|_| {
            (
                StatusCode::RANGE_NOT_SATISFIABLE,
                "Invalid Range header".into(),
            )
        })?;

        let validated = parsed.validate(total_size).map_err(|_| {
            (
                StatusCode::RANGE_NOT_SATISFIABLE,
                "Range out of bounds".into(),
            )
        })?;

        let range = validated
            .first()
            .ok_or((StatusCode::RANGE_NOT_SATISFIABLE, "Empty range".into()))?;
        let start = *range.start();
        let end = *range.end();
        let length = end - start + 1;

        resp_headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}")).unwrap(),
        );
        resp_headers.insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&length.to_string()).unwrap(),
        );

        if head_only {
            return Ok((StatusCode::PARTIAL_CONTENT, resp_headers, Body::empty()).into_response());
        }

        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        file.seek(SeekFrom::Start(start))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let limited = file.take(length);
        let stream = ReaderStream::with_capacity(limited, STREAM_BUF_SIZE);
        let body = Body::from_stream(stream);

        return Ok((StatusCode::PARTIAL_CONTENT, resp_headers, body).into_response());
    }

    // Full file response (200 OK)
    resp_headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&total_size.to_string()).unwrap(),
    );

    if head_only {
        return Ok((StatusCode::OK, resp_headers, Body::empty()).into_response());
    }

    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let stream = ReaderStream::with_capacity(file, STREAM_BUF_SIZE);
    let body = Body::from_stream(stream);

    Ok((StatusCode::OK, resp_headers, body).into_response())
}
