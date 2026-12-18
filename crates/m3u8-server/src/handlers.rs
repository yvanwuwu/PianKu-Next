use crate::range::serve_file_with_range;
use crate::state::{AppState, constant_time_eq, is_terminal};
use crate::worker::{cancel_and_delete_job, disk_done_status, start_job, validate_job_id};
use axum::{
    Json,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{
        Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::Stream;
use m3u8_protocol::{CreateM3u8JobReq, HealthResp, LogsResp, M3u8JobStatus, OkResp, RemnantsResp};
use serde::Deserialize;
use std::collections::{HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::{self, error::RecvError};

type ApiErr = (StatusCode, String);

fn bad_id() -> ApiErr {
    (StatusCode::BAD_REQUEST, "Invalid job_id".into())
}

/// Every route requires `X-API-Token` (compared in constant time).
pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, ApiErr> {
    let token = req
        .headers()
        .get("x-api-token")
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    if !constant_time_eq(token, state.config.api_token.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Invalid or missing X-API-Token".into(),
        ));
    }
    Ok(next.run(req).await)
}

fn free_gb(state: &AppState) -> f64 {
    let dir = state.config.tmp_dir();
    let probe = if dir.exists() {
        dir
    } else {
        std::path::PathBuf::from(".")
    };
    fs4::available_space(&probe).unwrap_or(0) as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// GET /health
pub async fn health(State(state): State<Arc<AppState>>) -> Json<HealthResp> {
    Json(HealthResp {
        ok: true,
        version: env!("CARGO_PKG_VERSION").to_string(),
        active_jobs: state.active_count().await,
        free_gb: (free_gb(&state) * 10.0).round() / 10.0,
        tmp_dir: state.config.tmp_dir().to_string_lossy().to_string(),
        // The Aria2 file area is not part of this server.
        downloads_dir: String::new(),
    })
}

/// POST /jobs
pub async fn create_job(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateM3u8JobReq>,
) -> Result<Json<M3u8JobStatus>, ApiErr> {
    if !validate_job_id(&req.job_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            "Invalid job_id (must match ^[a-zA-Z0-9_-]{4,64}$)".into(),
        ));
    }
    if !req.url.starts_with("http://") && !req.url.starts_with("https://") {
        return Err((
            StatusCode::BAD_REQUEST,
            "URL must start with http(s)://".into(),
        ));
    }
    let known = disk_done_status(&state, &req.job_id).is_some()
        || state
            .status_of(&req.job_id)
            .await
            .is_some_and(|s| !is_terminal(&s.stage));
    if !known && state.config.min_free_gb > 0.0 {
        let free = free_gb(&state);
        if free < state.config.min_free_gb {
            return Err((
                StatusCode::INSUFFICIENT_STORAGE,
                format!(
                    "Server disk almost full ({free:.1} GB free, need {:.1} GB)",
                    state.config.min_free_gb
                ),
            ));
        }
    }
    Ok(Json(start_job(state, req).await))
}

async fn lookup(state: &AppState, job_id: &str) -> Option<M3u8JobStatus> {
    match state.status_of(job_id).await {
        Some(s) => Some(s),
        // e.g. the state file was lost but the finished files are still there
        None => disk_done_status(state, job_id).map(|mut s| {
            s.updated_at = 0;
            s
        }),
    }
}

/// GET /jobs/{job_id}
pub async fn get_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<M3u8JobStatus>, ApiErr> {
    if !validate_job_id(&job_id) {
        return Err(bad_id());
    }
    lookup(&state, &job_id)
        .await
        .map(Json)
        .ok_or((StatusCode::NOT_FOUND, format!("Job {job_id} not found")))
}

/// GET | HEAD /jobs/{job_id}/download (Range supported)
pub async fn download_job_tar(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    if !validate_job_id(&job_id) {
        return Err(bad_id());
    }
    if !state.config.job_done(&job_id).is_file() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Job {job_id} has no finished archive"),
        ));
    }
    serve_file_with_range(
        &state.config.job_tar(&job_id),
        &headers,
        method == Method::HEAD,
    )
    .await
}

/// DELETE /jobs/{job_id}
pub async fn delete_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<OkResp>, ApiErr> {
    if !validate_job_id(&job_id) {
        return Err(bad_id());
    }
    cancel_and_delete_job(&state, &job_id).await;
    Ok(Json(OkResp {
        ok: true,
        message: Some(format!("Cleaned job {job_id}")),
    }))
}

#[derive(Deserialize)]
pub struct IdsQuery {
    #[serde(default)]
    pub ids: String,
}

fn parse_ids(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|id| validate_job_id(id))
        .map(str::to_string)
        .collect()
}

/// GET /remnants?ids=a,b — which of these ids still have files on the server.
pub async fn check_remnants(
    State(state): State<Arc<AppState>>,
    Query(q): Query<IdsQuery>,
) -> Json<RemnantsResp> {
    let cfg = &state.config;
    let remnants = parse_ids(&q.ids)
        .into_iter()
        .filter(|id| {
            cfg.job_dir(id).exists()
                || cfg.job_tar(id).exists()
                || cfg.job_tar_tmp(id).exists()
                || cfg.job_done(id).exists()
        })
        .collect();
    Json(RemnantsResp { remnants })
}

#[derive(Deserialize)]
pub struct LogsQuery {
    #[serde(default = "default_tail")]
    pub tail: usize,
}

fn default_tail() -> usize {
    200
}

/// GET /logs?tail=200
pub async fn get_server_logs(
    State(state): State<Arc<AppState>>,
    Query(q): Query<LogsQuery>,
) -> Json<LogsResp> {
    Json(LogsResp {
        lines: state.tail_logs(q.tail),
    })
}

/// GET /jobs/{job_id}/logs
pub async fn get_job_logs(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<LogsResp>, ApiErr> {
    if !validate_job_id(&job_id) {
        return Err(bad_id());
    }
    let lines = state
        .jobs
        .read()
        .await
        .get(&job_id)
        .map(|e| e.logs.clone())
        .unwrap_or_default();
    Ok(Json(LogsResp { lines }))
}

// ---- Server-Sent Events -----------------------------------------------------

/// How long an SSE stream may stay silent before the current status is re-sent.
/// Doubles as a heartbeat and lets the stream notice deleted jobs.
const SSE_RESEND: Duration = Duration::from_secs(3);

fn status_event(s: &M3u8JobStatus) -> Event {
    Event::default()
        .event("status")
        .json_data(s)
        .unwrap_or_else(|_| Event::default().comment("serialize error"))
}

struct SseState {
    state: Arc<AppState>,
    rx: broadcast::Receiver<M3u8JobStatus>,
    /// `None` = all jobs; otherwise only these ids.
    filter: Option<HashSet<String>>,
    /// Single-job stream: end after the job reaches a terminal stage.
    single: Option<String>,
    pending: VecDeque<M3u8JobStatus>,
    finished: bool,
}

impl SseState {
    fn wants(&self, s: &M3u8JobStatus) -> bool {
        self.filter.as_ref().is_none_or(|f| f.contains(&s.job_id))
    }

    async fn current(&self) -> Vec<M3u8JobStatus> {
        let jobs = self.state.jobs.read().await;
        let mut v: Vec<M3u8JobStatus> = jobs
            .values()
            .map(|e| e.status.clone())
            .filter(|s| self.wants(s))
            .collect();
        v.sort_by(|a, b| a.job_id.cmp(&b.job_id));
        v
    }

    /// Returns the next status to send, or `None` to end the stream.
    async fn next(&mut self) -> Option<M3u8JobStatus> {
        loop {
            if self.finished {
                return None;
            }
            if let Some(s) = self.pending.pop_front() {
                if self.single.is_some() && is_terminal(&s.stage) {
                    self.finished = true;
                }
                return Some(s);
            }
            match tokio::time::timeout(SSE_RESEND, self.rx.recv()).await {
                Ok(Ok(s)) => {
                    if self.wants(&s) {
                        self.pending.push_back(s);
                    }
                }
                Ok(Err(RecvError::Lagged(_))) | Err(_) => {
                    // Missed updates or quiet period: send a fresh snapshot.
                    let cur = self.current().await;
                    if let Some(id) = &self.single {
                        match cur.into_iter().find(|s| &s.job_id == id) {
                            Some(s) => self.pending.push_back(s),
                            None => match lookup(&self.state, id).await {
                                Some(s) => self.pending.push_back(s),
                                None => return None, // job was deleted
                            },
                        }
                    } else {
                        self.pending.extend(cur);
                    }
                }
                Ok(Err(RecvError::Closed)) => return None,
            }
        }
    }
}

fn sse_stream(st: SseState) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(st, |mut st| async move {
        let s = st.next().await?;
        Some((Ok(status_event(&s)), st))
    })
}

fn sse_response(st: SseState) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    Sse::new(sse_stream(st)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// GET /jobs/{job_id}/events — status pushes for one job. The current status
/// is sent first; the stream ends after a terminal stage (done/failed/cancelled).
pub async fn job_events(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiErr> {
    if !validate_job_id(&job_id) {
        return Err(bad_id());
    }
    // Subscribe before reading the current status so nothing is missed.
    let rx = state.events.subscribe();
    let first = lookup(&state, &job_id)
        .await
        .ok_or((StatusCode::NOT_FOUND, format!("Job {job_id} not found")))?;
    let filter = Some(HashSet::from([job_id.clone()]));
    Ok(sse_response(SseState {
        state,
        rx,
        filter,
        single: Some(job_id),
        pending: VecDeque::from([first]),
        finished: false,
    }))
}

/// GET /events?ids=a,b — status pushes for all jobs (or the listed ids).
/// Starts with a snapshot of the matching jobs; never ends on its own.
pub async fn all_events(
    State(state): State<Arc<AppState>>,
    Query(q): Query<IdsQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.events.subscribe();
    let ids = parse_ids(&q.ids);
    let filter = (!ids.is_empty()).then(|| ids.into_iter().collect::<HashSet<_>>());
    let mut st = SseState {
        state,
        rx,
        filter,
        single: None,
        pending: VecDeque::new(),
        finished: false,
    };
    st.pending = st.current().await.into();
    sse_response(st)
}
