//! Provider traits + fake/local/paid implementations.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use va_core::{BudgetGuard, Language};

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub language: Language,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmReply {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("provider request failed: {0}")]
    Request(String),
    #[error("paid provider blocked by budget guard")]
    BudgetBlocked,
    #[error("provider not configured: {0}")]
    NotConfigured(String),
}

pub trait SttProvider: Send + Sync {
    fn transcribe(
        &self,
        pcm16: &[i16],
        hint: Option<Language>,
    ) -> Result<Transcript, ProviderError>;
}

pub trait TtsProvider: Send + Sync {
    /// Synthesize one clause to 16kHz PCM frames (20ms each).
    fn synthesize(&self, text: &str, language: Language) -> Result<Vec<Vec<i16>>, ProviderError>;
}

pub trait LlmProvider: Send + Sync {
    fn complete(
        &self,
        system: &str,
        history: &[(String, String)],
        user: &str,
        tools: &[serde_json::Value],
    ) -> Result<LlmReply, ProviderError>;
}

// ------------------------------------------------------------ fakes (CI)

/// Scripted STT: returns queued transcripts in order.
pub struct FakeStt {
    queue: Mutex<VecDeque<Transcript>>,
}

impl FakeStt {
    pub fn new(transcripts: Vec<Transcript>) -> Self {
        Self {
            queue: Mutex::new(transcripts.into()),
        }
    }
    pub fn from_texts(texts: &[&str], language: Language) -> Self {
        Self::new(
            texts
                .iter()
                .map(|t| Transcript {
                    text: t.to_string(),
                    language,
                    confidence: 0.95,
                })
                .collect(),
        )
    }
}

impl SttProvider for FakeStt {
    fn transcribe(
        &self,
        _pcm16: &[i16],
        hint: Option<Language>,
    ) -> Result<Transcript, ProviderError> {
        Ok(self
            .queue
            .lock()
            .expect("stt lock")
            .pop_front()
            .unwrap_or(Transcript {
                text: String::new(),
                language: hint.unwrap_or(Language::EnIn),
                confidence: 0.0,
            }))
    }
}

/// Deterministic TTS stand-in: tone frames proportional to text length.
pub struct FakeTts;

impl TtsProvider for FakeTts {
    fn synthesize(&self, text: &str, _language: Language) -> Result<Vec<Vec<i16>>, ProviderError> {
        let frames = (text.chars().count() / 12).max(1);
        Ok((0..frames)
            .map(|_| vec![2000i16; va_audio::FRAME_SAMPLES_16K])
            .collect())
    }
}

/// Deterministic rule-based LLM stand-in for CI: extracts booking
/// slots from the utterance (incl. code-mix keywords and spoken
/// digits) and emits the same tool calls a real LLM would. Counts
/// invocations so tests can prove the safety floor bypasses it.
pub struct FakeLlm {
    pub calls: Mutex<u32>,
    /// Test hook: force this reply text (guardrail tests).
    pub forced_text: Option<String>,
    /// (doctor_id, doctor_name) pairs from the clinic config.
    pub doctors: Vec<(String, String)>,
}

impl FakeLlm {
    pub fn new() -> Self {
        Self {
            calls: Mutex::new(0),
            forced_text: None,
            doctors: Vec::new(),
        }
    }

    pub fn for_config(config: &va_clinic::ClinicConfig) -> Self {
        Self {
            doctors: config
                .doctors
                .iter()
                .map(|d| (d.id.clone(), d.name.clone()))
                .collect(),
            ..Self::new()
        }
    }
    pub fn call_count(&self) -> u32 {
        *self.calls.lock().expect("llm lock")
    }
}

impl Default for FakeLlm {
    fn default() -> Self {
        Self::new()
    }
}

impl LlmProvider for FakeLlm {
    fn complete(
        &self,
        _system: &str,
        _history: &[(String, String)],
        user: &str,
        _tools: &[serde_json::Value],
    ) -> Result<LlmReply, ProviderError> {
        *self.calls.lock().expect("llm lock") += 1;
        if let Some(text) = &self.forced_text {
            return Ok(LlmReply {
                text: text.clone(),
                tool_calls: vec![],
            });
        }
        let slots = crate::normalize::extract_slots(user, &self.doctors);
        let mut tool_calls = Vec::new();
        let lower = user.to_lowercase();
        let wants_booking = ["book", "appointment", "chahiye", "kavali", "venum", "beku"]
            .iter()
            .any(|k| lower.contains(k));
        if let (Some(doctor), Some(date)) = (&slots.doctor_id, &slots.date) {
            if slots.slot.is_none() {
                tool_calls.push(ToolCall {
                    name: "list_slots".into(),
                    arguments: serde_json::json!({"doctor_id": doctor, "date": date}),
                });
            }
        }
        if let (Some(doctor), Some(date), Some(slot), Some(name), Some(phone)) = (
            &slots.doctor_id,
            &slots.date,
            &slots.slot,
            &slots.name,
            &slots.phone_last4,
        ) {
            tool_calls.push(ToolCall {
                name: "propose_booking".into(),
                arguments: serde_json::json!({
                    "doctor_id": doctor, "date": date, "slot": slot,
                    "patient_name": name, "phone_last4": phone
                }),
            });
        }
        if slots.confirm {
            tool_calls.push(ToolCall {
                name: "confirm_booking".into(),
                arguments: serde_json::json!({}),
            });
        }
        if slots.cancel {
            tool_calls.push(ToolCall {
                name: "cancel_booking".into(),
                arguments: serde_json::json!({
                    "reference": slots.reference.clone().unwrap_or_default(),
                    "phone_last4": slots.phone_last4.clone().unwrap_or_default()
                }),
            });
        }
        let text = if wants_booking && tool_calls.is_empty() {
            "I can help you book. Which doctor and date would you like?".into()
        } else if tool_calls.is_empty() {
            "I can help with appointments and general enquiries. How may I help?".into()
        } else {
            String::new() // engine composes reply from tool results
        };
        Ok(LlmReply { text, tool_calls })
    }
}

// ------------------------------------------------- OpenAI-compatible LLM

/// Chat-completions client for any OpenAI-compatible endpoint
/// (local Ollama by default at ₹0; hosted providers when configured).
pub struct HttpLlm {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    client: reqwest::blocking::Client,
}

impl HttpLlm {
    pub fn new(base_url: &str, model: &str, api_key: Option<String>) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').into(),
            model: model.into(),
            api_key,
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl LlmProvider for HttpLlm {
    fn complete(
        &self,
        system: &str,
        history: &[(String, String)],
        user: &str,
        tools: &[serde_json::Value],
    ) -> Result<LlmReply, ProviderError> {
        let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
        for (role, content) in history {
            messages.push(serde_json::json!({"role": role, "content": content}));
        }
        messages.push(serde_json::json!({"role": "user", "content": user}));
        let mut req = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .json(&serde_json::json!({
                "model": self.model,
                "messages": messages,
                "tools": tools,
                "temperature": 0.2,
            }));
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        let resp: serde_json::Value = req
            .send()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .error_for_status()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .json()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        let message = &resp["choices"][0]["message"];
        let text = message["content"].as_str().unwrap_or_default().to_string();
        let mut tool_calls = Vec::new();
        if let Some(calls) = message["tool_calls"].as_array() {
            for call in calls {
                let name = call["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let args_str = call["function"]["arguments"].as_str().unwrap_or("{}");
                let arguments: serde_json::Value =
                    serde_json::from_str(args_str).unwrap_or(serde_json::json!({}));
                tool_calls.push(ToolCall { name, arguments });
            }
        }
        Ok(LlmReply { text, tool_calls })
    }
}

// ---------------------------------------------- local sidecar (₹0 default)

/// STT via a local inference sidecar (IndicConformer/IndicWhisper
/// served on localhost; see training/serve.py in PR7). No per-call
/// cost, no caller audio leaves the host.
pub struct SidecarStt {
    pub base_url: String,
    client: reqwest::blocking::Client,
}

impl SidecarStt {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').into(),
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl SttProvider for SidecarStt {
    fn transcribe(
        &self,
        pcm16: &[i16],
        hint: Option<Language>,
    ) -> Result<Transcript, ProviderError> {
        let bytes: Vec<u8> = pcm16.iter().flat_map(|s| s.to_le_bytes()).collect();
        let resp: serde_json::Value = self
            .client
            .post(format!("{}/stt", self.base_url))
            .query(&[("lang", hint.map(|l| l.bcp47()).unwrap_or("auto"))])
            .header("content-type", "audio/L16;rate=16000")
            .body(bytes)
            .send()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .error_for_status()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .json()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        Ok(Transcript {
            text: resp["text"].as_str().unwrap_or_default().to_string(),
            language: Language::from_detected(resp["language"].as_str().unwrap_or("en-IN")),
            confidence: resp["confidence"].as_f64().unwrap_or(0.0) as f32,
        })
    }
}

pub struct SidecarTts {
    pub base_url: String,
    client: reqwest::blocking::Client,
}

impl SidecarTts {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').into(),
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl TtsProvider for SidecarTts {
    fn synthesize(&self, text: &str, language: Language) -> Result<Vec<Vec<i16>>, ProviderError> {
        let resp = self
            .client
            .post(format!("{}/tts", self.base_url))
            .json(&serde_json::json!({"text": text, "language": language.bcp47()}))
            .send()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .error_for_status()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        let bytes = resp
            .bytes()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok(va_audio::frame_pcm(&samples, va_audio::FRAME_SAMPLES_16K))
    }
}

// ---------------------------------------------------- Sarvam (paid, gated)

fn guard_allows(guard: &BudgetGuard, est_paise: u64) -> Result<(), ProviderError> {
    if guard.can_spend(est_paise, 0, 0) {
        Ok(())
    } else {
        Err(ProviderError::BudgetBlocked)
    }
}

pub struct SarvamStt {
    pub api_key: String,
    pub guard: BudgetGuard,
    client: reqwest::blocking::Client,
}

impl SarvamStt {
    pub fn new(api_key: String, guard: BudgetGuard) -> Self {
        Self {
            api_key,
            guard,
            client: reqwest::blocking::Client::new(),
        }
    }
}

/// Minimal 16-bit PCM WAV encoder (Sarvam STT takes file uploads).
fn wav_bytes(pcm16: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = (pcm16.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm16 {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

impl SttProvider for SarvamStt {
    fn transcribe(
        &self,
        pcm16: &[i16],
        hint: Option<Language>,
    ) -> Result<Transcript, ProviderError> {
        let minutes = pcm16.len() as f64 / 16_000.0 / 60.0;
        guard_allows(&self.guard, (minutes * 49.0).ceil() as u64)?;
        // Documented shape (docs.sarvam.ai STT REST): multipart/form-data
        // with file (WAV), model, language_code, mode. Sync API caps at
        // 30s per request; call utterances are far shorter.
        let part = reqwest::blocking::multipart::Part::bytes(wav_bytes(pcm16, 16_000))
            .file_name("utterance.wav")
            .mime_str("audio/wav")
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        let form = reqwest::blocking::multipart::Form::new()
            .part("file", part)
            .text("model", "saaras:v3")
            .text("mode", "codemix")
            .text(
                "language_code",
                hint.map(|l| l.bcp47()).unwrap_or("unknown"),
            );
        let resp: serde_json::Value = self
            .client
            .post("https://api.sarvam.ai/speech-to-text")
            .header("api-subscription-key", &self.api_key)
            .multipart(form)
            .send()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .error_for_status()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .json()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        Ok(Transcript {
            text: resp["transcript"].as_str().unwrap_or_default().to_string(),
            language: Language::from_detected(resp["language_code"].as_str().unwrap_or("en-IN")),
            confidence: 0.9,
        })
    }
}

pub struct SarvamTts {
    pub api_key: String,
    pub guard: BudgetGuard,
    client: reqwest::blocking::Client,
}

impl SarvamTts {
    pub fn new(api_key: String, guard: BudgetGuard) -> Self {
        Self {
            api_key,
            guard,
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl TtsProvider for SarvamTts {
    fn synthesize(&self, text: &str, language: Language) -> Result<Vec<Vec<i16>>, ProviderError> {
        let est = (text.chars().count() as u64 * 200).div_ceil(1000);
        guard_allows(&self.guard, est)?;
        let resp: serde_json::Value = self
            .client
            .post("https://api.sarvam.ai/text-to-speech")
            .header("api-subscription-key", &self.api_key)
            .json(&serde_json::json!({
                "text": text,
                "target_language_code": language.bcp47(),
                "model": "bulbul:v3",
            }))
            .send()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .error_for_status()
            .map_err(|e| ProviderError::Request(e.to_string()))?
            .json()
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        let audio = resp["audios"][0].as_str().unwrap_or_default();
        let bytes = B64
            .decode(audio)
            .map_err(|e| ProviderError::Request(e.to_string()))?;
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok(va_audio::frame_pcm(&samples, va_audio::FRAME_SAMPLES_16K))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sarvam_providers_refuse_at_zero_budget_without_network() {
        let stt = SarvamStt {
            api_key: "test".into(),
            guard: BudgetGuard::default(),
            client: reqwest::blocking::Client::new(),
        };
        assert!(matches!(
            stt.transcribe(&[0i16; 16000], None),
            Err(ProviderError::BudgetBlocked)
        ));
        let tts = SarvamTts {
            api_key: "test".into(),
            guard: BudgetGuard::default(),
            client: reqwest::blocking::Client::new(),
        };
        assert!(matches!(
            tts.synthesize("hello", Language::EnIn),
            Err(ProviderError::BudgetBlocked)
        ));
    }

    #[test]
    fn fake_llm_emits_booking_tool_calls_from_code_mix() {
        let llm = FakeLlm::for_config(&va_clinic::ClinicConfig::demo());
        let reply = llm
            .complete("", &[], "kal dr rao ke paas appointment chahiye", &[])
            .unwrap();
        assert!(reply.tool_calls.iter().any(|c| c.name == "list_slots"));
        assert_eq!(llm.call_count(), 1);
    }

    #[test]
    fn fake_stt_and_tts_are_deterministic() {
        let stt = FakeStt::from_texts(&["hello"], Language::EnIn);
        assert_eq!(stt.transcribe(&[], None).unwrap().text, "hello");
        let tts = FakeTts;
        let frames = tts
            .synthesize("hello world this is a clause", Language::EnIn)
            .unwrap();
        assert!(!frames.is_empty());
        assert_eq!(frames[0].len(), va_audio::FRAME_SAMPLES_16K);
    }
}
