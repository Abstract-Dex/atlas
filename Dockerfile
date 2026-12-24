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
    cargo build -p atlas --release --locked && cp target/release/atlas /usr/local/bin/atlas
RUN tailwindcss --input styles/app.css --output assets/app.css --minify

# The models run locally, so the image needs no network access to model hubs.
FROM debian:trixie-slim AS models
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY scripts/fetch-models.sh scripts/
RUN scripts/fetch-models.sh

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 atlas \
 && mkdir /secrets && chown atlas /secrets
COPY --from=build /usr/local/bin/atlas /usr/local/bin/atlas
COPY --from=build /src/assets /app/assets
COPY --from=models /app/.models /app/.models
WORKDIR /app
ENV ATLAS_ASSETS_DIR=/app/assets ATLAS_MODELS_DIR=/app/.models DOCLING_RS_MODELS_DIR=/app/.models
USER atlas
EXPOSE 8080
ENTRYPOINT ["atlas"]
CMD ["serve"]
