# One image for every Atlas process: `atlas init`, `atlas serve` and `atlas worker`.

FROM rust:1.100.1-trixie AS build
ARG TARGETARCH
ARG TAILWIND_VERSION=v4.3.5
WORKDIR /src
RUN arch=$([ "$TARGETARCH" = "arm64" ] && echo arm64 || echo x64) \
 && curl -fsSLo /usr/local/bin/tailwindcss \
    "https://github.com/tailwindlabs/tailwindcss/releases/download/${TAILWIND_VERSION}/tailwindcss-linux-${arch}" \
 && chmod +x /usr/local/bin/tailwindcss
COPY . .
ENV SQLX_OFFLINE=true
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/atlas /usr/local/bin/atlas
RUN tailwindcss --input styles/app.css --output assets/app.css --minify

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 atlas \
 && mkdir /secrets && chown atlas /secrets
COPY --from=build /usr/local/bin/atlas /usr/local/bin/atlas
COPY --from=build /src/assets /app/assets
ENV ATLAS_ASSETS_DIR=/app/assets
USER atlas
EXPOSE 8080
ENTRYPOINT ["atlas"]
CMD ["serve"]
