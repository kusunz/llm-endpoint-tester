FROM rust:1.97-bookworm AS build
WORKDIR /src
COPY rust/endpoint-client-rs/Cargo.toml ./endpoint-client-rs/
COPY rust/endpoint-client-rs/src ./endpoint-client-rs/src
COPY rust/endpoint-tester/Cargo.toml rust/endpoint-tester/Cargo.lock ./endpoint-tester/
COPY rust/endpoint-tester/src ./endpoint-tester/src
COPY rust/endpoint-tester/web ./endpoint-tester/web
RUN cargo build --manifest-path endpoint-tester/Cargo.toml --locked --release \
    && strip endpoint-tester/target/release/endpoint-tester

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/endpoint-tester/target/release/endpoint-tester /usr/local/bin/endpoint-tester
ENV ENDPOINT_TESTER_LISTEN=0.0.0.0:8501
EXPOSE 8501
USER 65532:65532
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s \
    CMD ["curl", "--fail", "--silent", "--max-time", "2", "http://127.0.0.1:8501/_stcore/health"]
ENTRYPOINT ["/usr/local/bin/endpoint-tester"]
