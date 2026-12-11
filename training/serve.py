"""Local speech sidecar implementing the va-dialog sidecar contract.

Endpoints (matching SidecarStt / SidecarTts in va-dialog):
    POST /stt?lang=hi-IN   body: raw 16kHz PCM16LE
        -> {"text": str, "language": "hi-IN", "confidence": float}
    POST /tts              body: {"text": str, "language": "hi-IN"}
        -> raw 16kHz PCM16LE bytes

Modes:
    --stub          contract-test mode: returns a canned transcript and
                    tone audio. Clearly a stub; never use for real calls.
    (default)       loads real models via transformers:
                    STT: ai4bharat/indic-conformer-600m-multilingual
                         (or --stt-model), TTS: ai4bharat/indic-parler-tts
                         (or --tts-model). Requires model downloads and
                         a Hugging Face token for gated models. If a
                         model cannot load, the endpoint returns 503 —
                         it never fakes a transcript.

Run:  python training/serve.py --port 8091 [--stub]
"""

from __future__ import annotations

import argparse
import json
import math
import struct
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse

STUB_TRANSCRIPT = "book dr rao tomorrow"


def tone_pcm16(seconds: float = 0.5, freq: float = 220.0, rate: int = 16000) -> bytes:
    frames = int(seconds * rate)
    return b"".join(
        struct.pack("<h", int(6000 * math.sin(2 * math.pi * freq * i / rate)))
        for i in range(frames)
    )


class Sidecar:
    def __init__(self, stub: bool, stt_model: str, tts_model: str) -> None:
        self.stub = stub
        self.stt_model = stt_model
        self.tts_model = tts_model
        self._stt = None
        self._tts = None

    def stt(self, pcm: bytes, lang: str) -> tuple[int, dict]:
        if self.stub:
            return 200, {"text": STUB_TRANSCRIPT, "language": lang if lang != "auto" else "en-IN", "confidence": 0.5, "stub": True}
        if self._stt is None:
            try:
                from transformers import pipeline  # type: ignore

                self._stt = pipeline("automatic-speech-recognition", model=self.stt_model)
            except Exception as exc:  # model missing/gated/offline
                return 503, {"error": f"STT model unavailable: {exc}"}
        import io
        import wave

        buf = io.BytesIO()
        with wave.open(buf, "wb") as wav:
            wav.setnchannels(1)
            wav.setsampwidth(2)
            wav.setframerate(16000)
            wav.writeframes(pcm)
        result = self._stt(buf.getvalue())
        return 200, {"text": result.get("text", ""), "language": lang, "confidence": 0.9}

    def tts(self, text: str, lang: str) -> tuple[int, bytes]:
        if self.stub:
            return 200, tone_pcm16(max(0.2, len(text) / 40.0))
        if self._tts is None:
            try:
                from transformers import pipeline  # type: ignore

                self._tts = pipeline("text-to-speech", model=self.tts_model)
            except Exception as exc:
                return 503, json.dumps({"error": f"TTS model unavailable: {exc}"}).encode()
        result = self._tts(text)
        audio = result["audio"]
        return 200, b"".join(struct.pack("<h", int(max(-1.0, min(1.0, float(s))) * 32767)) for s in audio)


def make_handler(sidecar: Sidecar):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):  # quiet
            pass

        def do_POST(self):  # noqa: N802
            parsed = urlparse(self.path)
            length = int(self.headers.get("Content-Length", 0))
            body = self.rfile.read(length)
            if parsed.path == "/stt":
                lang = parse_qs(parsed.query).get("lang", ["auto"])[0]
                status, payload = sidecar.stt(body, lang)
                data = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(data)
            elif parsed.path == "/tts":
                req = json.loads(body or b"{}")
                status, data = sidecar.tts(req.get("text", ""), req.get("language", "en-IN"))
                self.send_response(status)
                self.send_header("Content-Type", "audio/L16;rate=16000" if status == 200 else "application/json")
                self.end_headers()
                self.wfile.write(data)
            elif parsed.path == "/health":
                data = json.dumps({"status": "ok", "stub": sidecar.stub}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(data)
            else:
                self.send_response(404)
                self.end_headers()

    return Handler


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8091)
    parser.add_argument("--stub", action="store_true")
    parser.add_argument("--stt-model", default="ai4bharat/indic-conformer-600m-multilingual")
    parser.add_argument("--tts-model", default="ai4bharat/indic-parler-tts")
    args = parser.parse_args()
    sidecar = Sidecar(args.stub, args.stt_model, args.tts_model)
    server = HTTPServer(("127.0.0.1", args.port), make_handler(sidecar))
    print(f"sidecar listening on 127.0.0.1:{args.port} stub={args.stub}")
    server.serve_forever()


if __name__ == "__main__":
    main()
