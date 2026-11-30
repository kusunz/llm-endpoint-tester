# LLM Endpoint Tester

Local Rust web app for testing chat, text-to-speech, transcription, image generation, and video gateways.

## Download and run

Download the Windows x64 executable or Linux amd64 package from [GitHub Releases](https://github.com/kusunz/llm-endpoint-tester/releases). The release includes SHA-256 checksums.

- Windows 10 or later (x64). Run `endpoint-tester-windows-x64.exe` from PowerShell or double-click it.
- Debian 12+, Ubuntu 24.04+ (amd64). Run `sudo apt install ./endpoint-tester_0.1.0_amd64.deb` with the downloaded filename, then run `endpoint-tester`.

Open <http://127.0.0.1:8501>. Keep the terminal open while using the app. Press Ctrl+C to stop it. Set `ENDPOINT_TESTER_LISTEN` to a different loopback address and port if needed.

## Build from source

Install Rust 1.97 or later and the native toolchain. From the repository root, run:

```sh
cargo run --locked --release --manifest-path rust/endpoint-tester/Cargo.toml
```

## Optional Docker setup

With Docker Engine running and Docker Compose available, run this from the cloned repository:

```sh
docker compose up --build
```

Open <http://localhost:8501>. Enter an API key in the app when testing a provider that requires one. Press Ctrl+C to stop the app or run `docker compose down` to remove the containers and network.

If port 8501 is in use, set `ENDPOINT_TESTER_PORT` to another port in your shell or in a local `.env` file, then use that port in the browser.

For access from another machine on a trusted network, set `ENDPOINT_TESTER_BIND` to the server's LAN IP before starting Compose. Open that IP and the published port in your browser. The app has no sign-in, so restrict access to trusted clients.

For an API gateway on your host, use `host.docker.internal` in its base URL. Make the gateway reachable from Docker and add its exact origin to `ENDPOINT_TESTER_ALLOWED_ORIGINS` in your shell or `.env`.

## Test an endpoint

Select a provider preset or set a custom base URL. Enter the API key when required, then enter a model ID or choose one after selecting **Fetch models**. Available methods and operations depend on the provider. The endpoint decides whether it supports the model ID. Video uses the gateway routes `/videos/generations` and `/videos/tasks/{task_id}`.

For Gemini Chat, choose OpenAI Chat Completions, Gemini Generate Content, or Gemini Live. Live uses the official `v1alpha` WebSocket endpoint and sends one completed text turn. Enter a Live model ID and choose the modality it supports. For the native-audio example, choose `AUDIO`, set **Thinking level** to `HIGH`, and enter `Aoede` as the voice. Leave thinking and voice at provider defaults if the model does not require those settings. Custom URL defaults to OpenAI Chat Completions. Chat shows provider-reported input, output, and total tokens when available.

Use **Request headers** to add or edit endpoint-specific headers. Use **API Key** for authorization. For video tasks, select **Check status** after submission. For a trusted gateway on the local network or Docker host, set `ENDPOINT_TESTER_ALLOWED_ORIGINS` to a comma-separated list of exact origins, including the scheme and any non-default port.
