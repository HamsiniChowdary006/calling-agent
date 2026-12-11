# Multi-stage build: compile the Rust workspace, ship only the server.
FROM rust:1.85-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p va-server && cp target/release/va-server /va-server

FROM debian:bookworm-slim
RUN useradd --create-home --uid 10001 vauser && mkdir -p /data && chown vauser /data
COPY --from=build /va-server /usr/local/bin/va-server
USER vauser
ENV PORT=8080 STORE_PATH=/data/va.db
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --retries=3 \
  CMD ["sh", "-c", "exec 3<>/dev/tcp/127.0.0.1/$PORT && printf 'GET /health HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q '\"status\":\"ok\"' <&3"]
ENTRYPOINT ["/usr/local/bin/va-server"]
