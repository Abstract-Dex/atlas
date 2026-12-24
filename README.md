# Atlas

[![CI](https://github.com/Abstract-Dex/atlas/actions/workflows/ci.yml/badge.svg)](https://github.com/Abstract-Dex/atlas/actions/workflows/ci.yml)

## Atlas Desktop · Linux prototype

The default build opens a native GPUI window. Create a local account and open Personal. Use Settings to add a workspace, revoke folder access or assign a key from the system keychain. Ctrl+L locks Atlas. Restarting reopens the last workspace after offline login.

Select a folder, approve read access and choose a PDF inside it. Search a page for a phrase to see the highlighted line beside the conversation. Tab and Shift+Tab move between actions, Enter selects, Page Up and Page Down scroll history, and Escape closes the menu or sidebar.

For UTF-8 TXT or DOCX, the sidebar numbers lines or Word body paragraphs. **Ask about document** requests permission to send all extracted text up to 48,000 numbered bytes. The file menu offers **Detach** to return to ordinary chat. Previews support up to 64 KiB of text, with DOCX limited to a 15 MiB archive and 4 MiB body XML. The reader extracts plain text from the main document, including table paragraphs, and skips drawings and deleted runs.

**Search folder** runs locally within the workspace grant. Use **New scan** with an empty draft to list supported documents, or type filters such as `installation | quotes | docx | 2026-01-01 | 2026-12-31` for text, relative path, type and inclusive UTC modification dates. Leave fields blank to omit them. Prefix the whole search with `literal:` to match pipes as text, for example `literal:A001 | Client name | INR 800`. Text search finds the first matching PDF page, TXT line or Word paragraph. **Next gap** shows skipped and failed entries.

**Pause scan** and **Resume saved** use one saved queue per workspace. A new scan replaces the filters and results. Changing or revoking the folder clears them. Resume uses the saved file versions and already listed directories. Start a new scan to include changes. Limits are 4,096 entries per directory and 20,000 queued and processed entries combined. Directories exceeding either bound are reported as gaps.

After a manual scan, choose **Save as playbook** and review the proposed folder, file types, text extraction permission and limits. **Confirm permissions** saves a new version. **View playbook** loads the latest version. Enter fresh filters and choose **Run with draft**. Each run uses the same local coverage report and resume controls. Only the scan checkpoint keeps the individual query, path and dates. Revoking the folder deletes the saved versions.

For questions, add an OpenAI, Anthropic or OpenRouter key in Settings. Atlas validates it with that provider before saving. Enter your question, choose **Ask about page**, review the disclosure and choose **Send once**. The provider receives the question and numbered text from the selected page. Auto chooses among the workspace’s assigned starter models. Click the routing control to pin one. Optional Jev routing sends up to 2,000 characters of the question to OpenRouter for classification.

The prototype reserves estimated spend against USD 1 per question and USD 10 per workspace per UTC month. Direct calls use fixed token rates and OpenRouter uses reported cost. An uncertain charge holds its reservation. The desktop currently supports one saved key per provider across workspaces.

On Ubuntu with Rust stable, a Vulkan driver and a desktop session with an XDG file chooser, run

```sh
sudo apt install build-essential pkg-config libxkbcommon-x11-dev libfontconfig-dev libwayland-dev libxcb1-dev libx11-xcb-dev poppler-utils
cargo run --locked
```

Run `scripts/check-desktop.sh` to inspect dependency isolation, then `cargo test --locked` for the desktop suite. In a graphical session with an unlocked Secret Service collection, run `cargo test --locked --test keychain -- --ignored` to check key storage. The preview uses Poppler on demand. Local state lives in `$XDG_DATA_HOME/atlas-desktop` (normally `~/.local/share/atlas-desktop`). The prototype reads local files and leaves existing installations and their data in place.

To find an earlier message, enter a phrase in the composer and choose **Memory → Find draft in chats**. Atlas searches the current workspace locally, including imported messages. **Previous message** and **Next message** cycle through matches. Use **Next citation** to select a source and **Open** to check the original version. Native citations reopen the cited PDF line, text line or Word paragraph. Private, paused and forgotten turns stay out of search.

### Track an installed-cost decision

The Linux prototype supports one confirmed comparison per workspace. Grant a folder containing three UTF-8 quotes named `A.txt`, `B.txt` and `C.txt`, plus a dedicated `revisions` subfolder. Each offer uses seven lines, whole INR, tax-inclusive scope and an inclusive UTC date. For example, A starts with

```text
Company letterhead
Contractor: A
Revision: 1
Scope (tax included): reception
Base: INR 480000
Installation: included
Valid through: 2027-03-01
```

After a chat answer, select **Keep this decision up to date**, then **Edit choice or criteria**. Adjust the draft, select **Review draft**, inspect the clauses and confirm the baseline. Add a new text file under the confirmed revision folder with the same contractor and scope, a higher revision and e.g. `Installation: INR 45000`. Choose **Check now** or reopen the workspace. The checker reads at most 32 revision files of up to 64 KiB each and reports gaps on ambiguous terms. Reconfirmation drafts stay in the composer.

### Prepare a local claim sheet

Grant a folder containing `policy.txt` with a single line such as `Per receipt: INR 5000` and a `receipts` subfolder. Use one UTF-8 text file per invoice, e.g. `A001 | Client name | INR 800`. Choose **Claims** and **Prepare or resume claim**. Inspect the sheet, policy and individual sources. Duplicate IDs, unsupported files and amounts outside the policy pause the task for correction.

**Approve CSV creation** authorizes the displayed file in the selected workspace folder. Atlas checks the inputs again and refuses overwrites. A late invoice creates a separate proposed revision. **Save as playbook** stores the built-in workflow version and folder after permission review. Each run requires approval to publish a new sheet.

### Optional remote previews

Use a dedicated OpenSSH key and the workspace alias shown in Settings. Configure its HostName, User, IdentityFile and IdentitiesOnly in the local SSH config, and verify and pin the host key before use. On the Linux host, restrict that key to a dedicated account with a forced command such as `restrict,command="/usr/bin/python3 -I /opt/atlas/remote/host.py /private/pair.json"` in authorized_keys. Use a distinct host-owned manifest per key, outside shared folders.

Each manifest maps a random 32-digit lowercase hex ID to an object containing `path` (absolute), `sha256` (lowercase hex) and optional `export` (true allows copying). Remove the entry to revoke access. The host rechecks each chunk. It needs Poppler for PDFs. Enter the ID and a one-based PDF page or DOCX paragraph in the draft and select **Preview remote**. The excerpt expires after 30 seconds. **Save a local copy** publishes the verified original in the displayed folder. Both operations support originals up to 15 MiB. Local writes require a filesystem supporting unnamed temporary files.

### Package and recover a workspace

From the repository root, run `scripts/package-desktop.sh atlas-linux.tar.gz`. Extract on a matching Linux system with X11 or Wayland, Vulkan, xkbcommon-x11, Poppler, a desktop portal and a Secret Service keyring. Inside the extracted folder, run `sha256sum -c SHA256SUMS` and launch `./atlas-desktop`. The package contains a stripped development build and the optional SQL exporter.

Keep the original release, app key, database backup and matching bucket snapshot together for recovery. Run the SQL against an isolated PostgreSQL restore at migration 17. Materialize a read-only bucket copy with object keys preserved as relative paths. Set `WORKSPACE` to one legacy workspace UUID, `BUCKET` to the absolute bucket path and `DEST` to a new folder under a private directory outside the desktop state. Use a shell with pipefail and standard PostgreSQL connection settings.

```sh
set -o pipefail
psql -XAtq -v ON_ERROR_STOP=1 -v workspace="$WORKSPACE" -f export-legacy.sql |
  ./atlas-desktop --stage-legacy "$BUCKET" "$DEST"
./atlas-desktop --verify-legacy "$DEST"
```

Compare counts, total USD and sampled citations with the restore. Keep the verified manifest SHA-256 separately as `DIGEST`. Staging and verification leave the desktop registry untouched. The prototype accepts manifests and individual PDFs up to 256 MiB each. Create the desktop account, close Atlas and run

```sh
systemd-ask-password 'Atlas desktop password' |
  ./atlas-desktop --import-legacy "$DEST" "$DIGEST"
```

On login, use **Switch workspace** to find **Imported** followed by the old workspace ID. Grant the staged `originals` folder and use **Settings → Imported chats** to inspect messages and open cited PDF pages. Retain the staged folder for future access. The archive preserves source metadata, thread summaries, traces, usage and settings separately from active recall and permissions. Reconnect provider keys in Settings. A missing or deleted source stays unlinked.

Repeating an identical import reuses its workspace. A different manifest for that source is refused. To roll back, switch to the previous desktop workspace or reopen the prior service with the preserved database, objects and app key. Later desktop activity stays in the desktop installation.

## Existing service and recovery path

Keep the original installation, volumes and secrets for recovery. Use `cargo build -p atlas --locked` for the service binary. The Compose deployment below also provides the API endpoints used by other applications.

Atlas is one Rust binary beside Postgres, SeaweedFS, Qdrant and Meilisearch. Models come only from OpenRouter.

```mermaid
flowchart LR
  people[People, in the console] --> serve
  apps[Other apps, with an API key] -->|/v1/chat/completions, /v1/search| serve
  subgraph binary[The atlas binary]
    serve[atlas serve: console, API, Harness]
    worker[atlas worker: ingestion]
    gateway[Decision Gateway]
    serve --> gateway
    worker --> gateway
  end
  gateway -->|Jev, then pool models| openrouter[(OpenRouter)]
  serve -.->|web research, when on| brave[(Brave Search)]
  serve & worker --> postgres[(Postgres: records, job queue, ledger)]
  serve & worker --> seaweedfs[(SeaweedFS: originals, figure crops)]
  serve & worker --> qdrant[(Qdrant: dense + BM25 for answering)]
  serve & worker --> meili[(Meilisearch: people's search)]
```

## Screenshots

Every citation opens the original PDF with the cited passage highlighted:

![The viewer, with a cited passage and its table highlighted in the original PDF](docs/images/viewer.png)

The Knowledge tab searches passages and figure captions across a workspace's documents:

![Knowledge search results, with the matching words highlighted in each passage](docs/images/knowledge.png)

The document in these screenshots is a fictional handbook made for the demo.

## Quick start

```sh
docker compose up
```

Open <http://localhost:8080>. Create your user (an install has exactly one), then a workspace with a name and an OpenRouter key. There is no `.env` file and nothing to edit: on first run, `atlas init` generates every secret into a Docker volume.

- **Reach it from other machines:** only `127.0.0.1:8080` is published. In `compose.yaml`, change the `serve` port line to `"8080:8080"`.
- **Forgot the password:** `docker compose exec serve atlas reset-password` prints the user's name and a new password, and signs out every session.

## What it does

- **Workspaces** keep their own OpenRouter key, model pool, documents, settings and usage.
- **Ingestion** converts PDFs with docling.rs into passages anchored to page regions. Vision models caption figures. Passages are embedded locally and indexed in Qdrant and Meilisearch.
- **Cited chat:** an orchestrator delegates to a knowledge agent (and, if enabled, a web research agent). Then a writer answers from the evidence, citing it as `[n]`, with every citation checked.
- **The Decision Gateway** routes every model call. Jev classifies the task and its difficulty, a routing policy picks a tier of the pool, and each call is recorded in the ledger against a monthly cap.
- **The console:** Chat with a live trace, Pipeline, Knowledge search with a PDF viewer, Usage, Routing and Settings.
- **The OpenAI-compatible API:** `/v1/chat/completions` and `/v1/search`, with API keys per workspace.

[How Atlas works](docs/how-it-works.md) covers each of these in detail.

## Repository layout

| Path | What it holds |
| --- | --- |
| `src/main.rs` | The `atlas` command: `init`, `serve`, `worker`, `reset-password` |
| `src/app.rs`, `src/config.rs`, `src/init.rs` | Booting a process, configuration from `ATLAS_*` variables, first-run secrets |
| `src/web/` | HTTP: console pages, the OpenAI-compatible API, the viewer, Usage and Routing |
| `src/harness/` | The Harness: orchestrator, knowledge, web research and writer agents, memory and citation checks |
| `src/gateway/` | The Decision Gateway: Jev routing, metering, fallback and escalation; the only code that calls a model |
| `src/worker.rs`, `src/jobs.rs`, `src/captioning.rs` | Ingestion: the job queue and the pipeline stages |
| `src/converter.rs`, `src/embedder.rs` | Local models: PDF conversion (docling.rs) and embeddings (multilingual-e5-small) |
| `src/db.rs`, `src/storage.rs`, `src/qdrant.rs`, `src/meili.rs` | One adapter per data store |
| `src/documents.rs`, `src/knowledge.rs`, `src/evidence.rs` | Documents, passages and figures, and searching them |
| `src/workspaces.rs`, `src/users.rs`, `src/api_keys.rs`, `src/crypto.rs` | Tenancy, sign-in, API keys and stored secrets |
| `src/openrouter.rs`, `src/catalog.rs`, `src/pool.rs`, `src/routing.rs`, `src/routing_policies.toml` | OpenRouter's catalog, each workspace's pool and tiers, routing policies |
| `src/ledger.rs`, `src/monthly_cap.rs`, `src/usage.rs` | The ledger, spend against the cap, and the dashboards' figures |
| `src/conversations.rs`, `src/trace.rs` | Conversations, messages and each turn's trace |
| `migrations/` | Postgres schema, applied by `atlas serve` on boot |
| `templates/`, `styles/`, `assets/` | Askama templates, Tailwind source, and static JS (PDF.js and Chart.js, vendored) |
| `tests/it/`, `tests/fixtures/` | Integration tests, one module per feature, against real services with OpenRouter stubbed; the sample PDF and catalog they use |
| `scripts/fetch-models.sh` | Downloads the local models, pinned by SHA-256 |
| `Dockerfile`, `compose.yaml` | The image (models baked in) and the whole install |
| `docs/` | [How Atlas works](docs/how-it-works.md), [development](docs/development.md) and the [ADRs](docs/adr/) |
| `GLOSSARY.md` | The domain terms, used exactly in code and UI |

## Learn more

- [How Atlas works](docs/how-it-works.md): each feature in detail.
- [Development](docs/development.md): running from source, configuration and tests.
- [GLOSSARY.md](GLOSSARY.md): the domain terms.
- [docs/adr/](docs/adr/): the architectural decisions.

## License

MIT, see [LICENSE](LICENSE). Vendored PDF.js (Apache-2.0) and Chart.js (MIT) keep their own licenses in `assets/vendor/`.
