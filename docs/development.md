# Development

How to build, run and test Atlas from source. For Linux prerequisites see the [desktop guide](desktop.md). The [legacy service guide](legacy-service.md) covers Docker setup.

## Desktop measurements

The packaged desktop with folder search and saved playbooks used a 101 MiB stripped development executable in a 23 MiB archive. On the Ubuntu VM described below, SwiftShader displayed the login and benchmark PDF. The first frame callback took 309 ms, page 999 was ready in 1,029 ms and synthetic key handling to the next frame took 15.73 ms at p95 over 80 samples. Idle RSS was 65,356 KiB, sampled peak RSS including helpers was 90,388 KiB, idle CPU was 1.3% of one core and the process had zero listening sockets.

The earlier llvmpipe runs below recorded callbacks even when the VM displayed a transparent window during later screenshot capture. Verify visible output separately when evaluating a driver.

### Baseline and reproduction

Run `cargo build --locked` then `python3 scripts/benchmark-desktop.py target/debug/atlas-desktop` in an active graphical session with psutil 6+ and Poppler utilities. The fixture streams into a 10,000-message list, scrolls and tabs through controls while opening page 999 of a 1,000-page PDF made by repeating the sample. The frame callback measures synthetic key handling to the next GPUI frame. Physical display latency and screen-reader compatibility still need device tests.

An Ubuntu 22.04 x86-64 VM with two vCPUs, 7.7 GiB RAM and X11 Mesa llvmpipe recorded 341 ms to the first frame, 1,340 ms to prepare the highlighted page, and 15.49 ms p95 across 71 frame callbacks during the prototype run. Idle RSS was 132,708 KiB with 0.7% of one core over three seconds. Peak sampled RSS including PDF helpers was 158,192 KiB. The application had zero observed TCP listeners. Other compilation work shared the VM.

The dev desktop binary occupied 82 MiB with debug symbols disabled. The service binary occupied 307 MiB with application debug symbols plus 777 MiB of local models. The original service build reached a libstdc++ link failure at 9m04s on this image and needed a newer C++ runtime for ONNX. The existing routing fixture charges USD 0.000002 for Jev and USD 0.00042 per scripted completion (12 input, 4 output tokens). Live provider spend depends on the selected routes and usage.

The packaged prototype on that VM reached its first benchmark frame in 251 ms and opened page 999 in 701 ms with a fresh data directory. It sampled 15.28 ms p95 over 80 synthetic events, 138,088 KiB idle RSS, 161,284 KiB peak RSS, 0.7% of one core idle and zero listening sockets. The archive was about 21 MiB. The stripped development executable was about 95 MiB. A clean native build took 6m17s and an unchanged rebuild took 1.33s. For 20 prompt and five output tokens, desktop fixture charges are USD 0.000016 on direct OpenAI, USD 0.000045 on direct Anthropic and USD 0.000100 on OpenRouter, plus USD 0.000002 for the scripted Jev response when used. These are fixture calculations. Local excerpts, decisions and receipt checks make zero paid calls.

## Service development

The default Cargo target is the desktop. For the legacy service use `cargo build -p atlas` and `cargo test -p atlas`. Every service location can be overridden with an `ATLAS_*` variable, so `cargo run -p atlas -- serve` and the tests can use services that are already running:

| Variable | Default |
| --- | --- |
| `ATLAS_DATABASE_URL` | `postgres://atlas:<secret>@postgres:5432/atlas` |
| `ATLAS_S3_ENDPOINT`, `ATLAS_S3_REGION`, `ATLAS_S3_BUCKET` | `http://seaweedfs:8333`, `us-east-1`, `atlas` |
| `ATLAS_S3_ACCESS_KEY`, `ATLAS_S3_SECRET_KEY` | from the secrets volume |
| `ATLAS_QDRANT_URL`, `ATLAS_QDRANT_API_KEY` | `http://qdrant:6334`, none |
| `ATLAS_MEILI_URL`, `ATLAS_MEILI_KEY` | `http://meilisearch:7700`, from the secrets volume |
| `ATLAS_APP_KEY` | from the secrets volume (32 bytes, base64) |
| `ATLAS_OPENROUTER_URL` | `https://openrouter.ai/api/v1` |
| `ATLAS_JEV_MODEL` | `typesafe/jev-1.14` |
| `ATLAS_BRAVE_URL` | `https://api.search.brave.com/res/v1` |
| `ATLAS_MODELS_DIR` | `.models` (`/app/.models` in the image) |
| `ATLAS_JOB_BACKOFF_SECS` | `10` |
| `ATLAS_PREFIX` | `atlas`: the prefix of every collection and index |
| `ATLAS_BIND` | `0.0.0.0:8080` |

For legacy tests, run `scripts/fetch-models.sh` once from the repository root to download the local models (about 830 MB) into `.models/`. `cargo test -p atlas` runs the integration tests. If a `.env.dev` file sets the variables above, they use those services, creating only `atlas_*` collections and indexes. Otherwise they start their own containers with testcontainers.

SQL is checked at compile time against `.sqlx/`. After changing a query or migration, run `cargo sqlx prepare -- -p atlas --all-targets` against a migrated database.

The console's CSS is built with the Tailwind standalone CLI: `tailwindcss -i styles/app.css -o assets/app.css`. The Docker image does this for you.
