# Hồ sơ triển khai lịch sử

Tài liệu này lưu bằng chứng của ứng dụng Python/Streamlit trước đây. Runtime đó đã bị loại khỏi repository trong đợt cutover Rust. Không dùng các lệnh, launcher hoặc file Python dưới đây để chạy hay kiểm thử phiên bản hiện tại.

## Cutover hoàn tất

- Runtime hiện hành là Axum/Tokio, với giao diện HTML/CSS/JavaScript được nhúng trong binary Rust.
- `endpoint_client.py`, `app.py`, launcher Python, requirements và test Python đã bị xóa.
- Không còn bridge PyO3 hoặc `rust-anything` runtime trong source tree.
- Docker Compose là cách chạy được hỗ trợ. Chỉ kiểm thử Docker trên VM staging.

## Xác minh hiện hành

Chạy local trên Windows, không chạy Docker:

```sh
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo fmt --check --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo clippy --all-targets --manifest-path rust/endpoint-tester/Cargo.toml --locked -- -D warnings
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo test --locked --manifest-path rust/endpoint-tester/Cargo.toml
CARGO_TARGET_DIR=.agent-tmp/cargo-target cargo build --release --locked --manifest-path rust/endpoint-tester/Cargo.toml
```

Sau khi revision `dev` được merge, kiểm thử staging trên `sun@192.168.1.183` tại `~/repos/testEndpoint`:

```sh
docker compose up --build --wait
curl -fsS http://127.0.0.1:8501/_stcore/health
docker compose down
```

## Bằng chứng lịch sử

Các kết quả Python/Streamlit, AppTest, launcher Bash/Batch và bridge benchmark trước cutover không phải bằng chứng nghiệm thu cho runtime Rust. Chúng chỉ được giữ làm bối cảnh cho yêu cầu chức năng đã được chuyển sang `docs/RUST_MIGRATION.md` và `docs/SPEC.md`.
