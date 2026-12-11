//! va-server: HTTP + WebSocket entry points.
//!
//! Routes:
//! - `GET /health` — liveness + mode
//! - `POST /webhooks/plivo/answer` — Plivo Answer URL; verifies the
//!   V3 signature when a token is configured (always in production),
//!   returns `<Stream>` XML pointing at `/ws/plivo`
//! - `GET /ws/plivo` — Plivo media WebSocket (μ-law)
//! - `POST /webhooks/exotel/bot` — Exotel bot endpoint; returns the
//!   per-call wss URL JSON
//! - `GET /ws/exotel` — Exotel AgentStream WebSocket (PCM16)
//! - `GET /calls` — CDR list (masked numbers only)
//!
//! PR4 scope: transport + call lifecycle + CDR. Bot replies are
//! placeholder tone frames; PR5 wires STT/LLM/TTS into the same loops.
//! Paid providers are admitted through the BudgetGuard — at the
//! default zero budget, real carrier calls are refused politely and
//! only the fake driver runs.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use va_core::config::AppConfig;
use va_core::{BudgetGuard, CallSession, Language};
use va_telephony::cdr::{admit_call, CallOutcome, CallRecord, CdrStore};
use va_telephony::{exotel, plivo, CallCommand, CallEvent, Provider};

#[derive(Clone)]
struct AppState {
    config: AppConfig,
    guard: Arc<Mutex<BudgetGuard>>,
    cdrs: Arc<Mutex<CdrStore>>,
    public_base_url: String,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tone_frames(frames: usize) -> Vec<CallCommand> {
    (0..frames)
        .map(|_| CallCommand::PlayAudio {
            pcm16: vec![2000i16; va_audio::FRAME_SAMPLES_16K],
        })
        .collect()
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "inbound-voice-agent",
        "mode": if state.config.is_production() { "production" } else { "development" },
        "providers": ["plivo", "exotel", "fake"],
        "languages": Language::all().iter().map(|l| l.bcp47()).collect::<Vec<_>>(),
        "budget_cap_paise": state.guard.lock().map(|g| g.period_cap_paise).unwrap_or(0),
    }))
}

async fn list_calls(State(state): State<AppState>) -> Json<serde_json::Value> {
    let store = state.cdrs.lock().expect("cdr lock");
    Json(serde_json::json!({
        "calls": store.list(),
        "total_estimated_cost_paise": store.total_estimated_cost_paise(),
    }))
}

/// Plivo Answer URL. Signature V3 is enforced whenever a token is
/// configured; production config guarantees one exists.
async fn plivo_answer(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = &state.config.plivo_auth_token {
        let url = format!("{}/webhooks/plivo/answer", state.public_base_url);
        let sig = headers
            .get("x-plivo-signature-v3")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let nonce = headers
            .get("x-plivo-signature-v3-nonce")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if plivo::verify_v3_signature(&url, nonce, sig, token.expose()).is_err() {
            return (StatusCode::FORBIDDEN, "bad signature").into_response();
        }
    }
    let guard = state.guard.lock().expect("guard lock");
    if admit_call(Provider::Plivo, &guard).is_err() {
        // Zero budget: answer politely, do not stream to a paid pipeline.
        return (
            [(header::CONTENT_TYPE, "text/xml")],
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Speak>Thank you for calling. Our appointment assistant is not available right now. Please call again later.</Speak></Response>",
        )
            .into_response();
    }
    let wss = state
        .public_base_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    (
        [(header::CONTENT_TYPE, "text/xml")],
        plivo::answer_xml(&format!("{wss}/ws/plivo")),
    )
        .into_response()
}

async fn exotel_bot(State(state): State<AppState>) -> Response {
    let guard = state.guard.lock().expect("guard lock");
    if admit_call(Provider::Exotel, &guard).is_err() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "budget guard: paid calls disabled",
        )
            .into_response();
    }
    let wss = state
        .public_base_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    (
        [(header::CONTENT_TYPE, "application/json")],
        exotel::bot_endpoint_reply(&format!("{wss}/ws/exotel")),
    )
        .into_response()
}

async fn plivo_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| plivo_session(socket, state))
}

async fn plivo_session(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut session: Option<CallSession> = None;
    let mut record: Option<CallRecord> = None;
    let mut vad = va_audio::EnergyVad::telephony_default();

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        match plivo::parse_event(&text) {
            Ok(CallEvent::Started { call_id, from, to }) => {
                let mut s = CallSession::new(call_id.clone(), Language::EnIn);
                let _ = s.answer();
                let _ = s.start_speaking();
                session = Some(s);
                record = Some(CallRecord::new(
                    &call_id,
                    Provider::Plivo,
                    &from,
                    &to,
                    now_unix(),
                ));
                for cmd in tone_frames(40) {
                    let _ = sink
                        .send(Message::Text(plivo::encode_command(&cmd).into()))
                        .await;
                }
                if let Some(s) = session.as_mut() {
                    let _ = s.greeting_done();
                }
            }
            Ok(CallEvent::Media { pcm16 }) => {
                if va_audio::Vad::process_frame(&mut vad, &pcm16)
                    == Some(va_audio::VadEvent::SpeechEnd)
                {
                    if let Some(s) = session.as_mut() {
                        let _ = s.caller_finished_speaking();
                        let _ = s.start_speaking();
                    }
                    if let Some(r) = record.as_mut() {
                        r.turns += 1;
                    }
                    for cmd in tone_frames(25) {
                        let _ = sink
                            .send(Message::Text(plivo::encode_command(&cmd).into()))
                            .await;
                    }
                    if let Some(s) = session.as_mut() {
                        let _ = s.greeting_done();
                    }
                }
            }
            Ok(CallEvent::Dtmf(_)) => {}
            Ok(CallEvent::PlaybackDone { .. }) | Ok(CallEvent::Cleared) => {}
            Ok(CallEvent::Stopped { .. }) => break,
            Err(_) => break, // malformed stream: hang up
        }
    }
    if let Some(mut r) = record.take() {
        let turns = r.turns;
        r.finish(now_unix(), CallOutcome::Completed, (turns as u64) * 120);
        if let Ok(mut store) = state.cdrs.lock() {
            store.insert(r);
        }
    }
}

async fn exotel_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| exotel_session(socket, state))
}

async fn exotel_session(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut record: Option<CallRecord> = None;
    let mut stream_sid = String::new();
    let mut vad = va_audio::EnergyVad::telephony_default();

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        match exotel::parse_event(&text, 8000) {
            Ok(Some(CallEvent::Started { call_id, from, to })) => {
                stream_sid = call_id.clone();
                record = Some(CallRecord::new(
                    &call_id,
                    Provider::Exotel,
                    &from,
                    &to,
                    now_unix(),
                ));
                for cmd in tone_frames(40) {
                    if let Ok(wire) = exotel::encode_command(&cmd, &stream_sid) {
                        let _ = sink.send(Message::Text(wire.into())).await;
                    }
                }
            }
            Ok(Some(CallEvent::Media { pcm16 })) => {
                if va_audio::Vad::process_frame(&mut vad, &pcm16)
                    == Some(va_audio::VadEvent::SpeechEnd)
                {
                    if let Some(r) = record.as_mut() {
                        r.turns += 1;
                    }
                    for cmd in tone_frames(25) {
                        if let Ok(wire) = exotel::encode_command(&cmd, &stream_sid) {
                            let _ = sink.send(Message::Text(wire.into())).await;
                        }
                    }
                }
            }
            Ok(Some(CallEvent::Stopped { .. })) => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    if let Some(mut r) = record.take() {
        let turns = r.turns;
        r.finish(now_unix(), CallOutcome::Completed, (turns as u64) * 120);
        if let Ok(mut store) = state.cdrs.lock() {
            store.insert(r);
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "va_server=info".into()),
        )
        .init();

    let config = AppConfig::from_env().unwrap_or_else(|e| {
        tracing::error!("config error: {e}");
        std::process::exit(1);
    });
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8080);
    let public_base_url =
        std::env::var("PUBLIC_BASE_URL").unwrap_or_else(|_| format!("http://127.0.0.1:{port}"));
    let state = AppState {
        config,
        guard: Arc::new(Mutex::new(BudgetGuard::default())),
        cdrs: Arc::new(Mutex::new(CdrStore::new())),
        public_base_url,
    };

    let app = Router::new()
        .route("/health", get(health))
        .route("/calls", get(list_calls))
        .route("/webhooks/plivo/answer", post(plivo_answer))
        .route("/webhooks/exotel/bot", post(exotel_bot))
        .route("/ws/plivo", get(plivo_ws))
        .route("/ws/exotel", get(exotel_ws))
        .with_state(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("listening on {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind");
    axum::serve(listener, app).await.expect("serve");
}
