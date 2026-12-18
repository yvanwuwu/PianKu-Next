//! End-to-end API tests with fake engine binaries (Unix only: they are shell scripts).
#![cfg(unix)]

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use m3u8_protocol::{JobStage, M3u8JobStatus, RemnantsResp};
use m3u8_server::{build_router, config::ServerConfig, init_state, state::AppState};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const TOKEN: &str = "test-token-123";

/// yt-dlp stand-in: writes 3000 bytes to the `-o` path; sleeps when the URL contains "slow".
const FAKE_YTDLP: &str = r#"#!/bin/sh
out=""
url=""
while [ $# -gt 0 ]; do
  if [ "$1" = "-o" ]; then out="$2"; shift; fi
  url="$1"
  shift
done
case "$url" in *slow*) sleep 2;; esac
head -c 3000 /dev/zero > "$out"
echo "[download] 100% (frag 1/1)"
"#;

/// N_m3u8DL-RE stand-in that always fails, to exercise the auto fallback.
const FAKE_RE: &str = "#!/bin/sh\necho 'ERROR: boom' >&2\nexit 3\n";

fn tmp_root(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("m3u8srv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(p.join("bin")).unwrap();
    for (file, body) in [("yt-dlp", FAKE_YTDLP), ("N_m3u8DL-RE", FAKE_RE)] {
        let f = p.join("bin").join(file);
        std::fs::write(&f, body).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

fn config(root: &Path, max_jobs: usize) -> ServerConfig {
    ServerConfig {
        api_token: TOKEN.into(),
        data_dir: root.to_path_buf(),
        max_concurrent_jobs: max_jobs,
        min_free_gb: 0.0,
        ..ServerConfig::default()
    }
}

async fn call(
    state: &Arc<AppState>,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
    extra: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-api-token", TOKEN);
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    let req = match body {
        Some(j) => b
            .header("content-type", "application/json")
            .body(Body::from(j.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = build_router(Arc::clone(state)).oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn get_status(state: &Arc<AppState>, id: &str) -> Option<M3u8JobStatus> {
    let (code, _, body) = call(state, "GET", &format!("/jobs/{id}"), None, &[]).await;
    (code == StatusCode::OK).then(|| serde_json::from_slice(&body).unwrap())
}

async fn wait_stage(state: &Arc<AppState>, id: &str, want: JobStage) -> M3u8JobStatus {
    for _ in 0..100 {
        if let Some(s) = get_status(state, id).await
            && s.stage == want
        {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!(
        "job {id} never reached {want:?}: {:?}",
        get_status(state, id).await
    );
}

#[tokio::test]
async fn rejects_bad_token_and_input() {
    let root = tmp_root("auth");
    let state = init_state(config(&root, 1)).await.unwrap();
    let resp = build_router(Arc::clone(&state))
        .oneshot(
            Request::get("/health")
                .header("x-api-token", "wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = build_router(Arc::clone(&state))
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let (code, _, _) = call(&state, "GET", "/health", None, &[]).await;
    assert_eq!(code, StatusCode::OK);
    let (code, _, _) = call(
        &state,
        "POST",
        "/jobs",
        Some(serde_json::json!({"job_id": "x", "url": "https://a/b.m3u8"})),
        &[],
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _, _) = call(
        &state,
        "POST",
        "/jobs",
        Some(serde_json::json!({"job_id": "abcd1234", "url": "file:///etc/passwd"})),
        &[],
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _, _) = call(&state, "GET", "/jobs/nope1234", None, &[]).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn full_job_lifecycle_with_fallback_sse_range_and_delete() {
    let root = tmp_root("life");
    let state = init_state(config(&root, 1)).await.unwrap();
    let id = "job_life_01";

    let (code, _, body) = call(
        &state,
        "POST",
        "/jobs",
        Some(serde_json::json!({"job_id": id, "url": "https://example.com/v.m3u8"})),
        &[],
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    // SSE stream for the job ends by itself once the job is done.
    let (code, headers, body) = tokio::time::timeout(
        Duration::from_secs(20),
        call(&state, "GET", &format!("/jobs/{id}/events"), None, &[]),
    )
    .await
    .expect("SSE stream should end after done");
    assert_eq!(code, StatusCode::OK);
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let text = String::from_utf8(body).unwrap();
    assert!(text.contains("event: status"));
    assert!(text.contains("\"stage\":\"done\""), "{text}");

    let st = get_status(&state, id).await.unwrap();
    assert_eq!(st.stage, JobStage::Done);
    assert_eq!(
        st.engine, "yt-dlp",
        "auto should fall back from re to yt-dlp"
    );
    assert!(st.tar_bytes > 3000);
    assert!(
        !root.join("tmp").join(id).exists(),
        "raw segments must be deleted after packing"
    );

    let (_, _, body) = call(&state, "GET", &format!("/jobs/{id}/logs"), None, &[]).await;
    assert!(String::from_utf8_lossy(&body).contains("Engine re failed"));

    // Privacy: the URL is gone from the state file once the job is finished.
    let saved = std::fs::read_to_string(root.join("jobs.json")).unwrap();
    assert!(saved.contains(id));
    assert!(!saved.contains("example.com"), "{saved}");

    // Range download.
    let (code, headers, body) = call(
        &state,
        "GET",
        &format!("/jobs/{id}/download"),
        None,
        &[("range", "bytes=0-99")],
    )
    .await;
    assert_eq!(code, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.len(), 100);
    assert_eq!(
        headers["content-range"],
        format!("bytes 0-99/{}", st.tar_bytes)
    );
    let (code, headers, body) =
        call(&state, "HEAD", &format!("/jobs/{id}/download"), None, &[]).await;
    assert_eq!(code, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(headers["content-length"], st.tar_bytes.to_string());

    // Re-submitting a finished job reuses the tar.
    let (_, _, body) = call(
        &state,
        "POST",
        "/jobs",
        Some(serde_json::json!({"job_id": id, "url": "https://example.com/v.m3u8"})),
        &[],
    )
    .await;
    let again: M3u8JobStatus = serde_json::from_slice(&body).unwrap();
    assert_eq!(again.stage, JobStage::Done);
    assert!(again.reused);

    let (_, _, body) = call(
        &state,
        "GET",
        &format!("/remnants?ids={id},other_99,bad!"),
        None,
        &[],
    )
    .await;
    let r: RemnantsResp = serde_json::from_slice(&body).unwrap();
    assert_eq!(r.remnants, vec![id.to_string()]);

    // Client verified its copy -> DELETE removes everything.
    let (code, _, _) = call(&state, "DELETE", &format!("/jobs/{id}"), None, &[]).await;
    assert_eq!(code, StatusCode::OK);
    assert!(get_status(&state, id).await.is_none());
    let (_, _, body) = call(&state, "GET", &format!("/remnants?ids={id}"), None, &[]).await;
    let r: RemnantsResp = serde_json::from_slice(&body).unwrap();
    assert!(r.remnants.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn concurrency_limit_queues_and_cancel_while_queued() {
    let root = tmp_root("queue");
    let state = init_state(config(&root, 1)).await.unwrap();

    for id in ["slow_one", "slow_two"] {
        let (code, _, _) = call(&state, "POST", "/jobs", Some(serde_json::json!({"job_id": id, "url": "https://example.com/slow.m3u8", "engine": "yt-dlp"})), &[]).await;
        assert_eq!(code, StatusCode::OK);
    }
    wait_stage(&state, "slow_one", JobStage::Downloading).await;
    assert_eq!(
        get_status(&state, "slow_two").await.unwrap().stage,
        JobStage::Queued
    );

    // Submitting an active job again is idempotent.
    let (_, _, body) = call(
        &state,
        "POST",
        "/jobs",
        Some(serde_json::json!({"job_id": "slow_two", "url": "https://example.com/slow.m3u8"})),
        &[],
    )
    .await;
    let s: M3u8JobStatus = serde_json::from_slice(&body).unwrap();
    assert_eq!(s.stage, JobStage::Queued);

    let (code, _, _) = call(&state, "DELETE", "/jobs/slow_two", None, &[]).await;
    assert_eq!(code, StatusCode::OK);
    assert!(get_status(&state, "slow_two").await.is_none());

    wait_stage(&state, "slow_one", JobStage::Done).await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_resumes_unfinished_jobs() {
    let root = tmp_root("restore");
    let mut ancient = status_json("ancient_fail", "failed");
    ancient["updated_at"] = 0.into();
    let jobs = serde_json::json!({ "jobs": [
        { "status": status_json("resume_me", "downloading"),
          "req": { "job_id": "resume_me", "url": "https://example.com/v.m3u8", "engine": "yt-dlp" } },
        { "status": status_json("orphan_1", "packing"), "req": null },
        { "status": status_json("gone_done", "done"), "req": null },
        { "status": status_json("recent_fail", "failed"), "req": null },
        { "status": ancient, "req": null }
    ]});
    std::fs::write(root.join("jobs.json"), jobs.to_string()).unwrap();

    let state = init_state(config(&root, 2)).await.unwrap();
    let s = wait_stage(&state, "resume_me", JobStage::Done).await;
    assert!(s.tar_bytes > 0);
    assert_eq!(
        get_status(&state, "orphan_1").await.unwrap().stage,
        JobStage::Failed
    );
    assert!(
        get_status(&state, "gone_done").await.is_none(),
        "done job without files is dropped"
    );
    assert_eq!(
        get_status(&state, "recent_fail").await.unwrap().stage,
        JobStage::Failed
    );
    assert!(
        get_status(&state, "ancient_fail").await.is_none(),
        "GC prunes entries past the TTL"
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn status_json(id: &str, stage: &str) -> serde_json::Value {
    serde_json::json!({
        "job_id": id, "stage": stage, "engine": "auto", "cnt": 0, "tot": 0, "bytes": 0,
        "inst_spd": 0.0, "avg_spd": 0.0, "dl_dur": 0.0, "pack_dur": 0.0, "tar_bytes": 0,
        "reused": false, "error": null,
        "updated_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    })
}
