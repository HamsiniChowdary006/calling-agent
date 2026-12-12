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
//! - `POST /webhooks/twilio/voice` — Twilio voice webhook (college
//!   trial path, US number); verifies X-Twilio-Signature when a
//!   token is configured, returns `<Connect><Stream>` TwiML
//! - `GET /ws/twilio` — Twilio Media Streams WebSocket (μ-law)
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
use va_telephony::{exotel, plivo, twilio, CallCommand, CallEvent, Provider};

#[derive(Clone)]
struct AppState {
    config: AppConfig,
    guard: Arc<Mutex<BudgetGuard>>,
    cdrs: Arc<Mutex<CdrStore>>,
    store: Arc<Mutex<Box<dyn va_store::Store>>>,
    schedule: Arc<Mutex<va_clinic::Schedule>>,
    admin_token: Option<String>,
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
        "providers": ["plivo", "exotel", "twilio", "fake"],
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

// ------------------------------------------------------------- admin API
// Token-gated (ADMIN_TOKEN). When no token is configured the admin
// API is disabled (503) rather than open — nothing is assumed.

fn admin_authorized(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let Some(expected) = &state.admin_token else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "admin API not configured").into_response());
    };
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if va_telephony::constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "bad admin token").into_response())
    }
}

async fn admin_calls(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_authorized(&state, &headers) {
        return r;
    }
    let store = state.store.lock().expect("store lock");
    match store.list_calls() {
        Ok(calls) => Json(serde_json::json!({ "calls": calls })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn admin_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(call_id): axum::extract::Path<String>,
) -> Response {
    if let Err(r) = admin_authorized(&state, &headers) {
        return r;
    }
    let store = state.store.lock().expect("store lock");
    match store.get_call(&call_id) {
        Ok(Some(call)) => Json(serde_json::json!(call)).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "call not found").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn admin_bookings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_authorized(&state, &headers) {
        return r;
    }
    let store = state.store.lock().expect("store lock");
    match store.load_bookings() {
        Ok(bookings) => Json(serde_json::json!({ "bookings": bookings })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn admin_audit(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin_authorized(&state, &headers) {
        return r;
    }
    let store = state.store.lock().expect("store lock");
    match store.audit_log() {
        Ok(entries) => Json(serde_json::json!({ "audit": entries })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn admin_retention_sweep(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    if let Err(r) = admin_authorized(&state, &headers) {
        return r;
    }
    let days = body["retention_days"].as_u64().unwrap_or(90);
    let cutoff = now_unix().saturating_sub(days * 86_400);
    let mut store = state.store.lock().expect("store lock");
    match store.retention_sweep(cutoff) {
        Ok(deleted) => {
            Json(serde_json::json!({ "deleted_calls": deleted, "retention_days": days }))
                .into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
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
    transcript: Vec<va_store::TranscriptTurn>,
    store: Arc<Mutex<Box<dyn va_store::Store>>>,
    last_persisted_bookings: Vec<va_clinic::Booking>,
}

impl CallRuntime {
    fn new(call_id: &str, state: &AppState) -> Self {
        let config = va_clinic::ClinicConfig::demo();
        let sidecar = std::env::var("SIDECAR_URL").ok().filter(|v| !v.is_empty());
        let sarvam_key = state
            .config
            .sarvam_api_key
            .as_ref()
            .map(|k| k.expose().to_string());
        let speech = select_speech(sidecar.is_some(), sarvam_key.is_some());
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
        let guard_snapshot = state.guard.lock().map(|g| g.clone()).unwrap_or_default();
        let (tts, stt): (
            Box<dyn va_dialog::TtsProvider>,
            Box<dyn va_dialog::SttProvider>,
        ) = match speech {
            SpeechChoice::Sidecar => {
                let url = sidecar.as_deref().unwrap_or_default();
                (
                    Box::new(va_dialog::SidecarTts::new(url)),
                    Box::new(va_dialog::SidecarStt::new(url)),
                )
            }
            SpeechChoice::Sarvam => {
                let key = sarvam_key.clone().unwrap_or_default();
                (
                    Box::new(va_dialog::SarvamTts::new(
                        key.clone(),
                        guard_snapshot.clone(),
                    )),
                    Box::new(va_dialog::SarvamStt::new(key, guard_snapshot)),
                )
            }
            SpeechChoice::Fake => (
                Box::new(va_dialog::FakeTts),
                Box::new(va_dialog::FakeStt::new(vec![])),
            ),
        };
        Self {
            session: CallSession::new(call_id, Language::EnIn),
            engine: va_dialog::DialogEngine::with_shared_schedule(
                config,
                llm,
                tts,
                state.schedule.clone(),
            ),
            stt,
            vad: va_audio::EnergyVad::telephony_default(),
            utterance: Vec::new(),
            speaking: false,
            transcript: Vec::new(),
            store: state.store.clone(),
            last_persisted_bookings: Vec::new(),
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
                    self.transcript.push(va_store::TranscriptTurn {
                        role: "caller".into(),
                        text: turn.caller_text.clone(),
                        language: turn.language.bcp47().into(),
                    });
                    self.transcript.push(va_store::TranscriptTurn {
                        role: "bot".into(),
                        text: turn.reply_text.clone(),
                        language: turn.language.bcp47().into(),
                    });
                    // Persist bookings when they changed so a crash
                    // mid-call cannot lose a confirmed booking. The
                    // shared schedule is authoritative across calls.
                    let bookings = self.engine.bookings();
                    if bookings != self.last_persisted_bookings {
                        self.last_persisted_bookings = bookings.clone();
                        if let Ok(mut store) = self.store.lock() {
                            let _ = store.save_bookings(&bookings);
                        }
                    }
                    if let Ok(mut store) = self.store.lock() {
                        if let va_dialog::TurnOutcome::Booked { reference } = &turn.outcome {
                            let _ = store.audit(va_store::AuditEntry {
                                at_unix: now_unix(),
                                event: "booking_confirmed".into(),
                                call_id: self.session.call_id.clone(),
                                detail: reference.clone(),
                            });
                        }
                        if turn.guardrail_applied {
                            let _ = store.audit(va_store::AuditEntry {
                                at_unix: now_unix(),
                                event: "guardrail_triggered".into(),
                                call_id: self.session.call_id.clone(),
                                detail: "LLM text replaced by safe script".into(),
                            });
                        }
                    }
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
    finish_record(
        &state,
        record,
        runtime.map(|rt| rt.transcript).unwrap_or_default(),
    );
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
    finish_record(
        &state,
        record,
        runtime.map(|rt| rt.transcript).unwrap_or_default(),
    );
}

/// Parse an application/x-www-form-urlencoded body into pairs.
fn parse_form(body: &str) -> Vec<(String, String)> {
    fn decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'+' => {
                    out.push(b' ');
                    i += 1;
                }
                b'%' if i + 2 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                    match u8::from_str_radix(hex, 16) {
                        Ok(b) => {
                            out.push(b);
                            i += 3;
                        }
                        Err(_) => {
                            out.push(bytes[i]);
                            i += 1;
                        }
                    }
                }
                b => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (decode(k), decode(v)),
            None => (decode(pair), String::new()),
        })
        .collect()
}

/// Twilio voice webhook. Signature enforced whenever a token is
/// configured. Zero budget answers with a polite <Say> refusal.
async fn twilio_voice(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    let params = parse_form(&body);
    if let Some(token) = &state.config.twilio_auth_token {
        let url = format!("{}/webhooks/twilio/voice", state.public_base_url);
        let sig = headers
            .get("x-twilio-signature")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if twilio::verify_signature(&url, &params, sig, token.expose()).is_err() {
            return (StatusCode::FORBIDDEN, "bad signature").into_response();
        }
    }
    let guard = state.guard.lock().expect("guard lock");
    if admit_call(Provider::Twilio, &guard).is_err() {
        return (
            [(header::CONTENT_TYPE, "text/xml")],
            twilio::twiml_refusal(),
        )
            .into_response();
    }
    drop(guard);
    let get = |k: &str| {
        params
            .iter()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let wss = state
        .public_base_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    (
        [(header::CONTENT_TYPE, "text/xml")],
        twilio::twiml_stream(&format!("{wss}/ws/twilio"), &get("From"), &get("To")),
    )
        .into_response()
}

async fn twilio_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| twilio_session(socket, state))
}

async fn twilio_session(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut runtime: Option<CallRuntime> = None;
    let mut record: Option<CallRecord> = None;
    let mut stream_sid = String::new();

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        match twilio::parse_event(&text) {
            Ok((Some(CallEvent::Started { call_id, from, to }), sid)) => {
                if let Some(sid) = sid {
                    stream_sid = sid;
                }
                let mut rt = CallRuntime::new(&call_id, &state);
                record = Some(CallRecord::new(
                    &call_id,
                    Provider::Twilio,
                    &from,
                    &to,
                    now_unix(),
                ));
                for cmd in rt.greeting_commands() {
                    if let Ok(wire) = twilio::encode_command(&cmd, &stream_sid) {
                        let _ = sink.send(Message::Text(wire.into())).await;
                    }
                }
                runtime = Some(rt);
            }
            Ok((Some(CallEvent::Media { pcm16 }), _)) => {
                if let Some(rt) = runtime.as_mut() {
                    for cmd in rt.on_media(&pcm16, &mut record) {
                        if let Ok(wire) = twilio::encode_command(&cmd, &stream_sid) {
                            let _ = sink.send(Message::Text(wire.into())).await;
                        }
                    }
                }
            }
            Ok((Some(CallEvent::Stopped { .. }), _)) => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    finish_record(
        &state,
        record,
        runtime.map(|rt| rt.transcript).unwrap_or_default(),
    );
}

fn finish_record(
    state: &AppState,
    record: Option<CallRecord>,
    transcript: Vec<va_store::TranscriptTurn>,
) {
    if let Some(mut r) = record {
        let turns = r.turns;
        r.finish(now_unix(), CallOutcome::Completed, (turns as u64) * 120);
        if let Ok(mut guard) = state.guard.lock() {
            guard.record(r.estimated_cost_paise);
        }
        if let Ok(mut store) = state.store.lock() {
            let _ = store.save_call(va_store::StoredCall {
                record: r.clone(),
                transcript,
                recording_consented: false,
                has_recording: false,
            });
            let _ = store.audit(va_store::AuditEntry {
                at_unix: now_unix(),
                event: "call_ended".into(),
                call_id: r.call_id.clone(),
                detail: format!("turns={turns}"),
            });
        }
        if let Ok(mut store) = state.cdrs.lock() {
            store.insert(r);
        }
    }
}

// ---------------------------------------------------------- simulator
// Browser rehearsal endpoint. Typed turns run the dialog engine
// directly; mic audio runs VAD + STT (sidecar when configured,
// otherwise the agent honestly asks for a repeat). Same engine,
// same guardrails, same persistence as carrier calls.

async fn simulator_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| simulator_session(socket, state))
}

fn sim_bot_messages(turn: &va_dialog::DialogTurn) -> Vec<String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    let mut out =
        vec![serde_json::json!({"type": "bot_text", "text": turn.reply_text}).to_string()];
    for frame in &turn.audio_frames {
        let bytes: Vec<u8> = frame.iter().flat_map(|s| s.to_le_bytes()).collect();
        out.push(
            serde_json::json!({"type": "bot_audio", "pcm16_b64": B64.encode(bytes)}).to_string(),
        );
    }
    let (outcome, reference) = match &turn.outcome {
        va_dialog::TurnOutcome::Booked { reference } => ("booked", Some(reference.clone())),
        va_dialog::TurnOutcome::TransferredToHuman => ("transferred", None),
        va_dialog::TurnOutcome::EmergencyEscalated => ("emergency", None),
        va_dialog::TurnOutcome::Continue => ("continue", None),
    };
    out.push(
        serde_json::json!({"type": "outcome", "outcome": outcome, "booking_reference": reference})
            .to_string(),
    );
    out
}

async fn simulator_session(socket: WebSocket, state: AppState) {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    let (mut sink, mut stream) = socket.split();
    let call_id = format!("sim-{}", now_unix());
    let mut runtime = CallRuntime::new(&call_id, &state);
    let mut record = Some(CallRecord::new(
        &call_id,
        Provider::Fake,
        "+91 90000 00000",
        "+918047123456",
        now_unix(),
    ));

    while let Some(Ok(Message::Text(text))) = stream.next().await {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(&text) else {
            break;
        };
        match msg["type"].as_str() {
            Some("start") => {
                if let Some(lang) = msg["language"].as_str() {
                    runtime.session.language = Language::from_detected(lang);
                }
                let greeting = runtime.engine.greeting(runtime.session.language);
                let _ = runtime.session.answer();
                let _ = runtime.session.greeting_done();
                let frames = va_dialog::TtsProvider::synthesize(
                    &va_dialog::FakeTts,
                    &greeting,
                    runtime.session.language,
                )
                .unwrap_or_default();
                let turn = va_dialog::DialogTurn {
                    caller_text: String::new(),
                    reply_text: greeting,
                    audio_frames: frames,
                    epoch: runtime.session.epoch,
                    tool_results: vec![],
                    outcome: va_dialog::TurnOutcome::Continue,
                    language: runtime.session.language,
                    safety_floor: false,
                    guardrail_applied: false,
                };
                for m in sim_bot_messages(&turn) {
                    let _ = sink.send(Message::Text(m.into())).await;
                }
            }
            Some("text") => {
                let Some(caller_text) = msg["text"].as_str() else {
                    continue;
                };
                let _ = runtime.session.caller_finished_speaking();
                if let Some(r) = record.as_mut() {
                    r.turns += 1;
                }
                if let Ok(turn) =
                    runtime
                        .engine
                        .handle_utterance(&mut runtime.session, caller_text, None)
                {
                    runtime.transcript.push(va_store::TranscriptTurn {
                        role: "caller".into(),
                        text: turn.caller_text.clone(),
                        language: turn.language.bcp47().into(),
                    });
                    runtime.transcript.push(va_store::TranscriptTurn {
                        role: "bot".into(),
                        text: turn.reply_text.clone(),
                        language: turn.language.bcp47().into(),
                    });
                    persist_turn(&mut runtime, &turn, &mut record);
                    let _ = runtime.session.start_speaking();
                    let _ = runtime.session.greeting_done();
                    for m in sim_bot_messages(&turn) {
                        let _ = sink.send(Message::Text(m.into())).await;
                    }
                }
            }
            Some("audio") => {
                if let Some(b64) = msg["pcm16_b64"].as_str() {
                    if let Ok(bytes) = B64.decode(b64) {
                        let pcm: Vec<i16> = bytes
                            .chunks_exact(2)
                            .map(|b| i16::from_le_bytes([b[0], b[1]]))
                            .collect();
                        for cmd in runtime.on_media(&pcm, &mut record) {
                            if let CallCommand::PlayAudio { pcm16 } = cmd {
                                let bytes: Vec<u8> =
                                    pcm16.iter().flat_map(|s| s.to_le_bytes()).collect();
                                let _ = sink.send(Message::Text(serde_json::json!({"type": "bot_audio", "pcm16_b64": B64.encode(bytes)}).to_string().into())).await;
                            }
                        }
                    }
                }
            }
            Some("audio_end") => {
                // Flush: run the buffered utterance through STT + engine.
                let utterance = std::mem::take(&mut runtime.utterance);
                if !utterance.is_empty() {
                    let _ = runtime.session.caller_finished_speaking();
                    if let Some(r) = record.as_mut() {
                        r.turns += 1;
                    }
                    if let Ok(turn) = runtime.engine.handle_audio(
                        &mut runtime.session,
                        runtime.stt.as_ref(),
                        &utterance,
                    ) {
                        runtime.transcript.push(va_store::TranscriptTurn {
                            role: "caller".into(),
                            text: turn.caller_text.clone(),
                            language: turn.language.bcp47().into(),
                        });
                        runtime.transcript.push(va_store::TranscriptTurn {
                            role: "bot".into(),
                            text: turn.reply_text.clone(),
                            language: turn.language.bcp47().into(),
                        });
                        persist_turn(&mut runtime, &turn, &mut record);
                        let _ = runtime.session.start_speaking();
                        let _ = runtime.session.greeting_done();
                        for m in sim_bot_messages(&turn) {
                            let _ = sink.send(Message::Text(m.into())).await;
                        }
                    }
                }
            }
            Some("stop") => break,
            _ => {}
        }
    }
    finish_record(&state, record, runtime.transcript);
}

/// Persist bookings + audit for one dialog turn (shared by simulator;
/// carrier loops do the same inline in CallRuntime::on_media).
fn persist_turn(
    runtime: &mut CallRuntime,
    turn: &va_dialog::DialogTurn,
    record: &mut Option<CallRecord>,
) {
    // The shared schedule is authoritative; persist only on change.
    let bookings = runtime.engine.bookings();
    if bookings != runtime.last_persisted_bookings {
        runtime.last_persisted_bookings = bookings.clone();
        if let Ok(mut store) = runtime.store.lock() {
            let _ = store.save_bookings(&bookings);
        }
    }
    if let Ok(mut store) = runtime.store.lock() {
        if let va_dialog::TurnOutcome::Booked { reference } = &turn.outcome {
            let _ = store.audit(va_store::AuditEntry {
                at_unix: now_unix(),
                event: "booking_confirmed".into(),
                call_id: runtime.session.call_id.clone(),
                detail: reference.clone(),
            });
            if let Some(r) = record.as_mut() {
                r.booking_reference = Some(reference.clone());
            }
        }
        if turn.guardrail_applied {
            let _ = store.audit(va_store::AuditEntry {
                at_unix: now_unix(),
                event: "guardrail_triggered".into(),
                call_id: runtime.session.call_id.clone(),
                detail: "LLM text replaced by safe script".into(),
            });
        }
    }
}

async fn security_headers(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("header"),
    );
    headers.insert(header::X_FRAME_OPTIONS, "DENY".parse().expect("header"));
    headers.insert(
        header::REFERRER_POLICY,
        "no-referrer".parse().expect("header"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:"
            .parse()
            .expect("header"),
    );
    response
}

/// Speech provider selection (trial wiring). Local sidecar wins when
/// configured (₹0); Sarvam is used when its key is present (each
/// request still passes the BudgetGuard); otherwise rehearsal fakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpeechChoice {
    Sidecar,
    Sarvam,
    Fake,
}

fn select_speech(sidecar_configured: bool, sarvam_configured: bool) -> SpeechChoice {
    if sidecar_configured {
        SpeechChoice::Sidecar
    } else if sarvam_configured {
        SpeechChoice::Sarvam
    } else {
        SpeechChoice::Fake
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
    // Storage: SQLite file when STORE_PATH is set, in-memory otherwise.
    // Bookings are restored into the shared schedule at startup.
    let mut store: Box<dyn va_store::Store> = match std::env::var("STORE_PATH") {
        Ok(path) if !path.is_empty() => {
            Box::new(va_store::SqliteStore::open(&path).expect("open sqlite store"))
        }
        _ => Box::new(va_store::MemoryStore::new()),
    };
    let mut schedule = va_clinic::Schedule::new();
    if let Ok(bookings) = store.load_bookings() {
        schedule.restore(bookings);
    }
    let _ = &mut store;
    let state = AppState {
        config,
        guard: Arc::new(Mutex::new(BudgetGuard::from_env())),
        cdrs: Arc::new(Mutex::new(CdrStore::new())),
        store: Arc::new(Mutex::new(store)),
        schedule: Arc::new(Mutex::new(schedule)),
        admin_token: std::env::var("ADMIN_TOKEN").ok().filter(|v| !v.is_empty()),
        public_base_url,
    };

    let app = Router::new()
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("../static/index.html")) }),
        )
        .route(
            "/simulator",
            get(|| async { axum::response::Html(include_str!("../static/simulator.html")) }),
        )
        .route("/ws/simulator", get(simulator_ws))
        .route("/health", get(health))
        .route("/calls", get(list_calls))
        .route("/admin/calls", get(admin_calls))
        .route("/admin/calls/{call_id}", get(admin_call))
        .route("/admin/bookings", get(admin_bookings))
        .route("/admin/audit", get(admin_audit))
        .route("/admin/retention/sweep", post(admin_retention_sweep))
        .route("/webhooks/plivo/answer", post(plivo_answer))
        .route("/webhooks/exotel/bot", post(exotel_bot))
        .route("/ws/plivo", get(plivo_ws))
        .route("/ws/exotel", get(exotel_ws))
        .route("/webhooks/twilio/voice", post(twilio_voice))
        .route("/ws/twilio", get(twilio_ws))
        .layer(axum::middleware::from_fn(security_headers))
        .with_state(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("listening on {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind");
    axum::serve(listener, app).await.expect("serve");
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn speech_selection_precedence() {
        assert_eq!(select_speech(true, true), SpeechChoice::Sidecar);
        assert_eq!(select_speech(true, false), SpeechChoice::Sidecar);
        assert_eq!(select_speech(false, true), SpeechChoice::Sarvam);
        assert_eq!(select_speech(false, false), SpeechChoice::Fake);
    }
}
