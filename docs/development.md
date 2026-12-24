# Development

How to build, run and test Atlas from source. To install it with Docker, see the [README](../README.md).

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
