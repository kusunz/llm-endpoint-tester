# LLM Endpoint Tester

Local Rust web app for testing chat, text-to-speech, transcription, image generation, video gateways, and Gemini Live.

## Run with Docker

Docker Compose is the supported one-command runtime. Start Docker Desktop or Docker Engine, then run from the repository root:

```sh
docker compose up --build
```

Open <http://127.0.0.1:8501>. Stop the app with `Ctrl+C`, then remove the local container and network with:

```sh
docker compose down
```

The app binds to loopback by default. Set `ENDPOINT_TESTER_PORT` to use another host port. For trusted LAN access, set `ENDPOINT_TESTER_BIND` to the intended LAN IP. The app has no sign-in; never expose it publicly.

For an API gateway on the Docker host, use `host.docker.internal` in the base URL and set `ENDPOINT_TESTER_ALLOWED_ORIGINS` to that gateway's exact origin.

## Build from source

Install Rust 1.97 or later and run:

```sh
cargo run --locked --release --manifest-path rust/endpoint-tester/Cargo.toml
```

## Test an endpoint

Select a provider preset or set a custom base URL. Enter the API key when required, then enter a model ID or choose one after selecting **Fetch models**. Available methods and operations depend on the provider. The endpoint decides whether it supports the model ID. Video uses the gateway routes `/videos/generations` and `/videos/tasks/{task_id}`.

For Gemini Chat, choose OpenAI Chat Completions, Gemini Generate Content, or Gemini Live. Live uses the official `v1alpha` WebSocket endpoint and sends one completed text turn. Enter a Live model ID and choose the modality it supports. For the native-audio example, choose `AUDIO`, set **Thinking level** to `HIGH`, and enter `Aoede` as the voice. Leave thinking and voice at provider defaults if the model does not require those settings. Custom URL defaults to OpenAI Chat Completions. Chat shows provider-reported input, output, and total tokens when available.

Use **Request headers** to add or edit endpoint-specific headers. Use **API Key** for authorization. For video tasks, select **Check status** after submission. For a trusted gateway on the local network or Docker host, set `ENDPOINT_TESTER_ALLOWED_ORIGINS` to a comma-separated list of exact origins, including the scheme and any non-default port.
