# Rust migration and cutover record

## Current contract

The repository ships one Rust HTTP server with embedded HTML/CSS/JavaScript and a non-root multi-stage Docker image. The application preserves provider presets, provider-specific capabilities, custom OpenAI-compatible URLs, request-header editing, model catalogs, manual model IDs, chat, SSE, request token usage, rate-limit inspection, TTS, STT, image generation, video submission/status, and Gemini Native and Live.

The Rust service implements Gemini Live through the Gemini `v1alpha` WebSocket protocol with `tokio-tungstenite`. It sends one `clientContent` turn and converts provider PCM audio to WAV.

`docker compose up --build` is the supported runtime. The default published address is `127.0.0.1:8501`. Keep `ENDPOINT_TESTER_BIND`, `ENDPOINT_TESTER_PORT`, and `ENDPOINT_TESTER_ALLOWED_ORIGINS`. Keep `/_stcore/health` for health checks. Docker runtime validation occurs on the staging VM, never on the Windows workspace.

## Cutover completed

- The Python/Streamlit application, launchers, requirements, tests, PyO3 bindings, bridge fixtures, and bridge artifacts were removed.
- `rust/endpoint-client-rs` is a Rust library crate, not a Python extension.
- `rust/endpoint-tester` is the standalone Rust server and Docker build target.
- Dockerfile, Compose configuration, `.dockerignore`, `.gitignore`, and README describe the Rust-only runtime.

## Current verification

Run these checks locally without Docker:

```sh
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo fmt --check --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo clippy --all-targets --manifest-path rust/endpoint-tester/Cargo.toml --locked -- -D warnings
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo test --locked --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo build --release --locked --manifest-path rust/endpoint-tester/Cargo.toml
```

Validate the merged `dev` revision on the staging VM:

```sh
docker compose up --build --wait
curl -fsS http://127.0.0.1:8501/_stcore/health
docker compose down
```

## Historical evidence

Prior Python reference measurements, PyO3 bridge comparisons, and preview-image results are historical migration evidence only. They do not validate the current Rust-only revision. The current code and product contract are documented in `docs/RUST_MIGRATION.md`.
