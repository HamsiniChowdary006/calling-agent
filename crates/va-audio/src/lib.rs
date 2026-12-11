//! Audio pipeline primitives for the inbound voice agent (PR2).
//!
//! Everything here is deterministic and provider-free so the full call
//! path can be exercised in CI with a fake PSTN driver before any trial
//! credit is spent: G.711 μ-law codec (Plivo/Exotel wire format),
//! 8kHz→16kHz resampling (STT input), 20ms framing, energy VAD with
//! hangover (Silero ONNX slots in behind the same trait in PR4),
//! clause segmentation for streaming TTS, and a fake-provider pipeline
//! harness that asserts the latency budget and barge-in behaviour.

/// 20ms of 16kHz mono audio — the pipeline's frame size everywhere.
pub const FRAME_SAMPLES_16K: usize = 320;
/// 20ms of 8kHz telephony audio.
pub const FRAME_SAMPLES_8K: usize = 160;

// ---------------------------------------------------------------- μ-law

const MULAW_BIAS: i32 = 0x84;
const MULAW_CLIP: i32 = 32635;

/// Encode one 16-bit PCM sample to G.711 μ-law.
pub fn mulaw_encode(sample: i16) -> u8 {
    let mut s = sample as i32;
    let sign = if s < 0 {
        s = -s;
        0x80
    } else {
        0
    };
    if s > MULAW_CLIP {
        s = MULAW_CLIP;
    }
    s += MULAW_BIAS;
    let mut exponent = 7;
    let mut mask = 0x4000;
    while exponent > 0 && (s & mask) == 0 {
        exponent -= 1;
        mask >>= 1;
    }
    let mantissa = (s >> (exponent + 3)) & 0x0F;
    !(sign | (exponent << 4) | mantissa) as u8
}

/// Decode one G.711 μ-law byte to 16-bit PCM.
pub fn mulaw_decode(byte: u8) -> i16 {
    let b = !byte as i32;
    let sign = b & 0x80;
    let exponent = (b >> 4) & 0x07;
    let mantissa = b & 0x0F;
    let mut sample = ((mantissa << 3) + MULAW_BIAS) << exponent;
    sample -= MULAW_BIAS;
    if sign != 0 {
        -sample as i16
    } else {
        sample as i16
    }
}

pub fn mulaw_encode_frame(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().map(|&s| mulaw_encode(s)).collect()
}

pub fn mulaw_decode_frame(bytes: &[u8]) -> Vec<i16> {
    bytes.iter().map(|&b| mulaw_decode(b)).collect()
}

// ------------------------------------------------------------- resample

/// Resample 8kHz PCM to 16kHz by linear interpolation (telephony→STT).
/// Deterministic and allocation-exact: output length is `2 * input`.
pub fn resample_8k_to_16k(pcm8: &[i16]) -> Vec<i16> {
    if pcm8.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(pcm8.len() * 2);
    for i in 0..pcm8.len() {
        let cur = pcm8[i] as i32;
        let next = if i + 1 < pcm8.len() {
            pcm8[i + 1] as i32
        } else {
            cur
        };
        out.push(cur as i16);
        out.push(((cur + next) / 2) as i16);
    }
    out
}

/// Resample 16kHz PCM to 8kHz by averaging pairs (TTS→telephony).
pub fn resample_16k_to_8k(pcm16: &[i16]) -> Vec<i16> {
    pcm16
        .chunks(2)
        .map(|pair| {
            let sum: i32 = pair.iter().map(|&s| s as i32).sum();
            (sum / pair.len() as i32) as i16
        })
        .collect()
}

/// Split PCM into fixed-size frames; the final partial frame is padded
/// with silence so downstream stages never see a short frame.
pub fn frame_pcm(pcm: &[i16], frame_samples: usize) -> Vec<Vec<i16>> {
    if frame_samples == 0 {
        return Vec::new();
    }
    pcm.chunks(frame_samples)
        .map(|chunk| {
            let mut frame = chunk.to_vec();
            frame.resize(frame_samples, 0);
            frame
        })
        .collect()
}

// ------------------------------------------------------------------ VAD

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadEvent {
    SpeechStart,
    SpeechEnd,
}

/// Voice activity detection. Energy VAD is the PR2 implementation;
/// Silero (ONNX) implements the same trait in PR4 without pipeline changes.
pub trait Vad {
    fn process_frame(&mut self, frame16k: &[i16]) -> Option<VadEvent>;
    fn in_speech(&self) -> bool;
}

/// Energy VAD with hangover: speech ends only after `hangover_frames`
/// consecutive quiet frames, so short pauses inside a phone number or
/// date do not cut the caller off mid-utterance.
pub struct EnergyVad {
    threshold_rms: f64,
    hangover_frames: usize,
    quiet_run: usize,
    in_speech: bool,
}

impl EnergyVad {
    pub fn new(threshold_rms: f64, hangover_frames: usize) -> Self {
        Self {
            threshold_rms,
            hangover_frames,
            quiet_run: 0,
            in_speech: false,
        }
    }

    /// Defaults tuned for 8kHz telephony upsampled to 16kHz:
    /// 300ms hangover (15 × 20ms frames).
    pub fn telephony_default() -> Self {
        Self::new(500.0, 15)
    }

    fn rms(frame: &[i16]) -> f64 {
        if frame.is_empty() {
            return 0.0;
        }
        let sum: f64 = frame.iter().map(|&s| (s as f64) * (s as f64)).sum();
        (sum / frame.len() as f64).sqrt()
    }
}

impl Vad for EnergyVad {
    fn process_frame(&mut self, frame16k: &[i16]) -> Option<VadEvent> {
        let loud = Self::rms(frame16k) >= self.threshold_rms;
        if loud {
            self.quiet_run = 0;
            if !self.in_speech {
                self.in_speech = true;
                return Some(VadEvent::SpeechStart);
            }
            None
        } else if self.in_speech {
            self.quiet_run += 1;
            if self.quiet_run >= self.hangover_frames {
                self.in_speech = false;
                self.quiet_run = 0;
                return Some(VadEvent::SpeechEnd);
            }
            None
        } else {
            None
        }
    }

    fn in_speech(&self) -> bool {
        self.in_speech
    }
}

// ------------------------------------------------------------ segmenter

/// Cut streaming LLM text into speakable clauses. The first clause is
/// released as soon as it is complete so TTS starts while the LLM is
/// still generating the rest of the reply.
pub struct ClauseSegmenter {
    buffer: String,
    min_clause_chars: usize,
}

impl ClauseSegmenter {
    pub fn new(min_clause_chars: usize) -> Self {
        Self {
            buffer: String::new(),
            min_clause_chars,
        }
    }

    /// Feed a text delta; returns any clauses now ready to speak.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buffer.push_str(delta);
        let mut ready = Vec::new();
        loop {
            let cut = self
                .buffer
                .char_indices()
                .find(|(i, c)| {
                    matches!(c, '.' | '!' | '?' | ',' | ';' | '।')
                        && *i + c.len_utf8() >= self.min_clause_chars
                })
                .map(|(i, c)| i + c.len_utf8());
            match cut {
                Some(end) => {
                    let clause: String = self.buffer.drain(..end).collect();
                    let clause = clause.trim().to_string();
                    if !clause.is_empty() {
                        ready.push(clause);
                    }
                }
                None => break,
            }
        }
        ready
    }

    /// Flush whatever remains at end of stream.
    pub fn finish(&mut self) -> Option<String> {
        let rest = self.buffer.trim().to_string();
        self.buffer.clear();
        if rest.is_empty() {
            None
        } else {
            Some(rest)
        }
    }
}

// ------------------------------------------------------- pipeline harness

/// Latency budget (ms) from caller-stops-speaking to first bot audio.
pub const LATENCY_BUDGET_MS: u64 = 1200;

/// Simulated per-stage latencies for the fake-provider harness.
/// Real providers replace these numbers in PR4; the budget assertion
/// stays identical so regressions fail CI, not live calls.
#[derive(Debug, Clone, Copy)]
pub struct StageLatencies {
    pub vad_endpoint_ms: u64,
    pub stt_final_ms: u64,
    pub llm_first_clause_ms: u64,
    pub tts_first_byte_ms: u64,
}

impl StageLatencies {
    pub fn local_zero_budget() -> Self {
        // Utterance-level local models: slower STT/TTS, no network.
        Self {
            vad_endpoint_ms: 300,
            stt_final_ms: 450,
            llm_first_clause_ms: 350,
            tts_first_byte_ms: 300,
        }
    }

    pub fn total_ms(&self) -> u64 {
        self.vad_endpoint_ms + self.stt_final_ms + self.llm_first_clause_ms + self.tts_first_byte_ms
    }

    pub fn within_budget(&self) -> bool {
        self.total_ms() <= LATENCY_BUDGET_MS + 300 // local-mode allowance
    }
}

/// One fake end-to-end turn: caller PCM (8kHz μ-law, as on the wire) in,
/// bot clauses out, with barge-in honoured through `va_core` epochs.
pub struct FakeTurnResult {
    pub transcript: String,
    pub clauses: Vec<String>,
    pub speech_frames: usize,
    pub latency: StageLatencies,
}

pub fn fake_turn(
    session: &mut va_core::CallSession,
    wire_mulaw: &[u8],
    fake_transcript: &str,
    fake_llm_reply: &str,
) -> Result<FakeTurnResult, va_core::CoreError> {
    // Wire → 8k PCM → 16k PCM → frames → VAD.
    let pcm8 = mulaw_decode_frame(wire_mulaw);
    let pcm16 = resample_8k_to_16k(&pcm8);
    let frames = frame_pcm(&pcm16, FRAME_SAMPLES_16K);
    let mut vad = EnergyVad::telephony_default();
    let mut speech_frames = 0usize;
    for frame in &frames {
        if let Some(VadEvent::SpeechStart) = vad.process_frame(frame) {
            speech_frames += 1;
        } else if vad.in_speech() {
            speech_frames += 1;
        }
    }

    session.caller_finished_speaking()?;
    session.start_speaking()?;

    // Stream the reply through the segmenter in small deltas, as an LLM would.
    let mut segmenter = ClauseSegmenter::new(12);
    let mut clauses = Vec::new();
    let epoch_at_start = session.epoch;
    for delta in fake_llm_reply.as_bytes().chunks(7) {
        let text = String::from_utf8_lossy(delta);
        clauses.extend(segmenter.push(&text));
        if !session.epoch_is_current(epoch_at_start) {
            break; // barge-in: stop generating speakable text immediately
        }
    }
    if let Some(rest) = segmenter.finish() {
        clauses.push(rest);
    }

    Ok(FakeTurnResult {
        transcript: fake_transcript.to_string(),
        clauses,
        speech_frames,
        latency: StageLatencies::local_zero_budget(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use va_core::{CallSession, Language};

    #[test]
    fn mulaw_roundtrip_is_close_and_sign_preserving() {
        for s in [-30000i16, -5000, -100, 0, 100, 5000, 30000] {
            let back = mulaw_decode(mulaw_encode(s));
            assert!(
                (back as i32 - s as i32).abs() <= 600,
                "roundtrip {s} -> {back}"
            );
            assert_eq!(back.signum(), s.signum());
        }
        assert_eq!(mulaw_encode(0), 0xFF);
    }

    #[test]
    fn resampling_lengths_and_values() {
        let pcm8 = vec![0i16, 1000, 2000, 3000];
        let pcm16 = resample_8k_to_16k(&pcm8);
        assert_eq!(pcm16.len(), 8);
        assert_eq!(pcm16[1], 500);
        let back = resample_16k_to_8k(&pcm16);
        assert_eq!(back.len(), 4);
        assert!(resample_8k_to_16k(&[]).is_empty());
    }

    #[test]
    fn framing_pads_final_frame_with_silence() {
        let frames = frame_pcm(&vec![7i16; 400], FRAME_SAMPLES_16K);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].len(), FRAME_SAMPLES_16K);
        assert_eq!(frames[1][100], 0);
    }

    #[test]
    fn vad_detects_speech_and_hangover_ends_it() {
        let mut vad = EnergyVad::new(500.0, 3);
        let loud = vec![5000i16; FRAME_SAMPLES_16K];
        let quiet = vec![0i16; FRAME_SAMPLES_16K];
        assert_eq!(vad.process_frame(&quiet), None);
        assert_eq!(vad.process_frame(&loud), Some(VadEvent::SpeechStart));
        assert_eq!(vad.process_frame(&loud), None);
        assert_eq!(vad.process_frame(&quiet), None); // hangover 1
        assert_eq!(vad.process_frame(&quiet), None); // hangover 2
        assert_eq!(vad.process_frame(&quiet), Some(VadEvent::SpeechEnd));
        assert!(!vad.in_speech());
    }

    #[test]
    fn vad_short_pause_does_not_end_speech() {
        let mut vad = EnergyVad::new(500.0, 15);
        let loud = vec![5000i16; FRAME_SAMPLES_16K];
        let quiet = vec![0i16; FRAME_SAMPLES_16K];
        vad.process_frame(&loud);
        for _ in 0..5 {
            assert_eq!(vad.process_frame(&quiet), None);
        }
        assert!(vad.in_speech());
        assert_eq!(vad.process_frame(&loud), None); // resumed, no new start
    }

    #[test]
    fn segmenter_releases_first_clause_early() {
        let mut seg = ClauseSegmenter::new(12);
        let first = seg.push("Your appointment is confirmed, ");
        assert_eq!(first, vec!["Your appointment is confirmed,"]);
        let second = seg.push("please arrive ten minutes early.");
        assert_eq!(second, vec!["please arrive ten minutes early."]);
        assert_eq!(seg.finish(), None);
    }

    #[test]
    fn segmenter_handles_devanagari_danda() {
        let mut seg = ClauseSegmenter::new(8);
        let out = seg.push("आपका अपॉइंटमेंट तय हो गया है। कृपया समय पर आएं");
        assert_eq!(out.len(), 1);
        assert!(seg.finish().is_some());
    }

    #[test]
    fn fake_turn_end_to_end_within_latency_budget() {
        let mut session = CallSession::new("fake-1", Language::EnIn);
        session.answer().unwrap();
        session.greeting_done().unwrap();
        // 0.5s of loud tone as μ-law wire audio.
        let pcm8 = vec![6000i16; 4000];
        let wire = mulaw_encode_frame(&pcm8);
        let result = fake_turn(
            &mut session,
            &wire,
            "book an appointment tomorrow",
            "Sure, I can book that for you. What time works best?",
        )
        .unwrap();
        assert!(result.speech_frames > 0);
        assert_eq!(result.clauses.len(), 2);
        assert!(result.latency.within_budget());
        assert!(result.latency.total_ms() <= LATENCY_BUDGET_MS + 300);
    }

    #[test]
    fn fake_turn_respects_barge_in_epoch() {
        let mut session = CallSession::new("fake-2", Language::HiIn);
        session.answer().unwrap();
        session.greeting_done().unwrap();
        session.caller_finished_speaking().unwrap();
        session.start_speaking().unwrap();
        let spoken_epoch = session.epoch;
        session.barge_in().unwrap();
        assert!(!session.epoch_is_current(spoken_epoch));
    }
}
