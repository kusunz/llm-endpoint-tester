# Rust migration record

> Historical planning and evidence. The Rust-only cutover is complete; Python, Streamlit, launchers, PyO3 bridge source, and bridge fixtures are not part of the current repository or supported runtime.

## Current contract

The repository ships a Rust Axum/Tokio HTTP server with embedded HTML/CSS/JavaScript and a non-root multi-stage Docker image. It preserves provider presets, provider-specific capabilities, custom OpenAI-compatible URLs, request-header editing, model catalogs, manual model IDs, chat, SSE, token usage, rate-limit inspection, TTS, STT, image generation, video submission/status, and Gemini Native and Live.

Gemini Live uses the Gemini `v1alpha` WebSocket protocol directly with `tokio-tungstenite`, sends one `clientContent` turn, and converts PCM audio to WAV.

Use `docker compose up --build` on the staging VM. The default published address is `127.0.0.1:8501`; retain `ENDPOINT_TESTER_BIND`, `ENDPOINT_TESTER_PORT`, `ENDPOINT_TESTER_ALLOWED_ORIGINS`, and `/_stcore/health`.

## Current validation

Run local Rust checks without Docker:

```sh
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo fmt --check --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo clippy --all-targets --manifest-path rust/endpoint-tester/Cargo.toml --locked -- -D warnings
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo test --locked --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo build --release --locked --manifest-path rust/endpoint-tester/Cargo.toml
```

After merge into `dev`, validate the same revision on `sun@192.168.1.183` under `~/repos/testEndpoint`:

```sh
docker compose up --build --wait
curl -fsS http://127.0.0.1:8501/_stcore/health
docker compose down
```

## Historical verification evidence

- Dependency advisory check on 2026-11-28. OSV querybatch returned zero listed advisories for the 182 unique registry package versions across both Rust lockfiles. This check covers Rust packages only.
- The six buffered HTTP routes were exercised against a local fixture that returned 429. The application returned 502 with upstream status 429 and the provider error code, and redacted the synthetic credential.
- A clean Docker Compose build of standalone-preview reached healthy on port 8504. The host received HTTP 200 from the UI and both embedded assets. The temporary Compose project was removed.
- Run the endpoint-client bridge gate from the repository root with Python on the import path. It covers the crate at `rust/endpoint-client-rs`. Run `cargo test --locked --manifest-path rust/endpoint-tester/Cargo.toml` for the standalone server transport suite. Docker builds the standalone package with its own lockfile. The client gate passed 170 of 170 recorded cases and the standalone transport suite passed 8 of 8 tests.

- Bridge benchmark with rust-anything bench. Across 19 exports, the geometric mean speedup was 0.46x including Python-to-Rust conversion. PCM-to-WAV was 1.65x faster. The standalone Docker server handles requests without the Python bridge, so these timings measure compatibility overhead only.
- Same-VM Docker health benchmark. Three fresh starts per image and 300 measured loopback health requests per runtime after warm-up. Python to Rust: image size from docker image inspect 204.3 to 35.9 MB, median startup 1649 to 342 ms, warm p50 0.799 to 0.503 ms and p95 1.552 to 0.910 ms. Health timings exclude inference, streaming and media.
- The sse-preview image superseded standalone-preview. A VM Docker fixture verified multiline upstream SSE. On Windows, Chromium exercised provider switching against the actual VM and chat, token usage, rate limits, catalogs, WAV download, transcription, PNG download and video status against intercepted application API responses. Hermes reviewed the SSE implementation after the before/after fixture checks.
- The standalone server now passes 10 transport tests. The Gemini Live fixture covers setup, a single prompt, the order of progress callbacks, partial results on a WebSocket close, WAV output, usage and provider diagnostics. The browser opts into SSE for Live progress on the existing POST. Clients using JSON receive the same final response and HTTP status. Chromium checked the browser progress and playable partial WAV with a delayed synthetic response. Real Gemini availability and billing remain untested.
- The VM preview runs live-progress-preview on port 8503. Codex and Hermes independently verified health HTTP 200, JSON HTTP 502 without a key, and opt-in SSE HTTP 200 with the same validation message and a done event. The image measures 35.9 MB versus 204.3 MB for the Python reference using Docker image inspect. One idle Docker stats sample after health checks gave 908 KiB for Rust and 51.42 MiB for Python. Memory under provider traffic was not measured.
