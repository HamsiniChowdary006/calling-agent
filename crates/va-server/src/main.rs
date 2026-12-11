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
//! PR5: WS loops run the real dialog engine (safety floor, tools,
//! guardrails) with provider selection by env — local sidecar /
//! OpenAI-compatible LLM when configured, deterministic fakes in
//! rehearsal mode. No provider is assumed present.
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

/// Per-call runtime: session + dialog engine + VAD utterance buffer.
/// Provider selection is explicit and honest: local sidecar when
/// SIDECAR_URL is set, OpenAI-compatible LLM when LLM_BASE_URL is
/// set, otherwise the deterministic fakes (rehearsal mode). Paid
/// Sarvam adapters exist in va-dialog behind the BudgetGuard and are
/// selected only when SARVAM_API_KEY is set AND the guard allows.
struct CallRuntime {
    session: CallSession,
    engine: va_dialog::DialogEngine,
    stt: Box<dyn va_dialog::SttProvider>,
    vad: va_audio::EnergyVad,
    utterance: Vec<i16>,
    speaking: bool,
}

impl CallRuntime {
    fn new(call_id: &str, state: &AppState) -> Self {
        let config = va_clinic::ClinicConfig::demo();
        let sidecar = std::env::var("SIDECAR_URL").ok();
        let llm: Box<dyn va_dialog::LlmProvider> = match std::env::var("LLM_BASE_URL") {
            Ok(base) => Box::new(va_dialog::HttpLlm::new(
                &base,
                &std::env::var("LLM_MODEL").unwrap_or_else(|_| "llama3.1".into()),
                state
                    .config
                    .llm_api_key
                    .as_ref()
                    .map(|k| k.expose().to_string()),
            )),
            Err(_) => Box::new(va_dialog::FakeLlm::for_config(&config)),
        };
        let tts: Box<dyn va_dialog::TtsProvider> = match &sidecar {
            Some(url) => Box::new(va_dialog::SidecarTts::new(url)),
            None => Box::new(va_dialog::FakeTts),
        };
        let stt: Box<dyn va_dialog::SttProvider> = match &sidecar {
            Some(url) => Box::new(va_dialog::SidecarStt::new(url)),
            None => Box::new(va_dialog::FakeStt::new(vec![])),
        };
        Self {
            session: CallSession::new(call_id, Language::EnIn),
            engine: va_dialog::DialogEngine::new(config, llm, tts),
            stt,
            vad: va_audio::EnergyVad::telephony_default(),
            utterance: Vec::new(),
            speaking: false,
        }
    }

    fn greeting_commands(&mut self) -> Vec<CallCommand> {
        let _ = self.session.answer();
        let _ = self.session.start_speaking();
        let greeting = self.engine.greeting(self.session.language);
        let frames = va_dialog::TtsProvider::synthesize(
            &va_dialog::FakeTts,
            &greeting,
            self.session.language,
        )
        .unwrap_or_default();
        self.speaking = true;
        let _ = self.session.greeting_done();
        self.speaking = false;
        frames
            .into_iter()
            .map(|pcm16| CallCommand::PlayAudio { pcm16 })
            .collect()
    }

    /// Feed one caller media frame; returns commands to send.
    fn on_media(&mut self, pcm16: &[i16], record: &mut Option<CallRecord>) -> Vec<CallCommand> {
        use va_audio::{Vad, VadEvent};
        let mut commands = Vec::new();
        match self.vad.process_frame(pcm16) {
            Some(VadEvent::SpeechStart) => {
                if self.speaking {
                    let _ = self.session.barge_in();
                    commands.push(CallCommand::ClearAudio);
                    self.speaking = false;
                }
                self.utterance.clear();
                self.utterance.extend_from_slice(pcm16);
            }
            Some(VadEvent::SpeechEnd) => {
                let utterance = std::mem::take(&mut self.utterance);
                let _ = self.session.caller_finished_speaking();
                if let Some(r) = record.as_mut() {
                    r.turns += 1;
                }
                if let Ok(turn) =
                    self.engine
                        .handle_audio(&mut self.session, self.stt.as_ref(), &utterance)
                {
                    if let va_dialog::TurnOutcome::Booked { reference } = &turn.outcome {
                        if let Some(r) = record.as_mut() {
                            r.booking_reference = Some(reference.clone());
                        }
                    }
                    let _ = self.session.start_speaking();
                    self.speaking = true;
                    for frame in turn.audio_frames {
                        commands.push(CallCommand::PlayAudio { pcm16: frame });
                    }
                    let _ = self.session.greeting_done();
                    self.speaking = false;
                }
            }
            None => {
                if self.vad.in_speech() {
                    self.utterance.extend_from_slice(pcm16);
                }
            }
        }
        commands
    }
}

async fn plivo_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| plivo_session(socket, state))
}

async fn plivo_session(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut runtime: Option<CallRuntime> = None;
    let mut record: Option<CallRecord> = None;

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        match plivo::parse_event(&text) {
            Ok(CallEvent::Started { call_id, from, to }) => {
                let mut rt = CallRuntime::new(&call_id, &state);
                record = Some(CallRecord::new(
                    &call_id,
                    Provider::Plivo,
                    &from,
                    &to,
                    now_unix(),
                ));
                for cmd in rt.greeting_commands() {
                    let _ = sink
                        .send(Message::Text(plivo::encode_command(&cmd).into()))
                        .await;
                }
                runtime = Some(rt);
            }
            Ok(CallEvent::Media { pcm16 }) => {
                if let Some(rt) = runtime.as_mut() {
                    for cmd in rt.on_media(&pcm16, &mut record) {
                        let _ = sink
                            .send(Message::Text(plivo::encode_command(&cmd).into()))
                            .await;
                    }
                }
            }
            Ok(CallEvent::Dtmf(_)) => {}
            Ok(CallEvent::PlaybackDone { .. }) | Ok(CallEvent::Cleared) => {}
            Ok(CallEvent::Stopped { .. }) => break,
            Err(_) => break,
        }
    }
    finish_record(&state, record);
}

async fn exotel_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| exotel_session(socket, state))
}

async fn exotel_session(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut runtime: Option<CallRuntime> = None;
    let mut record: Option<CallRecord> = None;
    let mut stream_sid = String::new();

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        match exotel::parse_event(&text, 8000) {
            Ok(Some(CallEvent::Started { call_id, from, to })) => {
                stream_sid = call_id.clone();
                let mut rt = CallRuntime::new(&call_id, &state);
                record = Some(CallRecord::new(
                    &call_id,
                    Provider::Exotel,
                    &from,
                    &to,
                    now_unix(),
                ));
                for cmd in rt.greeting_commands() {
                    if let Ok(wire) = exotel::encode_command(&cmd, &stream_sid) {
                        let _ = sink.send(Message::Text(wire.into())).await;
                    }
                }
                runtime = Some(rt);
            }
            Ok(Some(CallEvent::Media { pcm16 })) => {
                if let Some(rt) = runtime.as_mut() {
                    for cmd in rt.on_media(&pcm16, &mut record) {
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
    finish_record(&state, record);
}

fn finish_record(state: &AppState, record: Option<CallRecord>) {
    if let Some(mut r) = record {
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
