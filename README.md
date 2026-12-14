# Atlas

A self-hosted document AI platform. Upload documents, search them, and chat with an AI that cites them, with every model call routed and metered.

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

## Quick start

```sh
docker compose up
```

Then open <http://localhost:8080>, create your user (an install has exactly one, with no roles), and create a workspace with a name and an OpenRouter key. Each workspace keeps its own key, documents, models and usage; switch between them from the header. There is no `.env` file and nothing to edit: on first run, `atlas init` generates every secret into a Docker volume and keeps it for later runs.

Forgot the password? Run `docker compose exec serve atlas reset-password`. It prints the user's name and a new random password, and signs out every session. Only someone who can run commands on the install can do this.

Only the console is published, on `127.0.0.1:8080`. To reach it from other machines, change the `serve` port line in `compose.yaml` to `"8080:8080"`.

## How it runs

| Service | Role |
| --- | --- |
| `init` | One-shot: writes the Postgres password, S3 keys and SeaweedFS identities, Meilisearch master key and app encryption key |
| `serve` | `atlas serve`: the API and the console. Runs migrations and creates the bucket, Qdrant collection and Meilisearch indexes on every boot |
| `worker` | `atlas worker`: ingestion. Claims jobs from Postgres, one loop per CPU core |
| `postgres` | Postgres 17: every relational record, and the job queue |
| `seaweedfs` | Original files over S3. Starts only after its identities file exists |
| `qdrant` | Passage vectors and BM25 for answering |
| `meilisearch` | People's search over passages and documents |

`GET /healthz` returns `ok` once `atlas serve` is up. OpenRouter keys are checked against OpenRouter before they are saved, and stored encrypted with the app key.

## Models

Atlas fetches OpenRouter's catalog on startup and on **Refresh models**. Each workspace picks its **pool** from it: the only models its calls may use. A pool needs at least one model that can call tools; without a vision model, figures are not captioned. Routers (`openrouter/auto`) and Jev are never offered.

Pool models are sorted by price into thirds, the small, medium and large **tiers**. A pin in Settings overrides the automatic tier. A request for an empty tier moves up to the next tier with a model. A model that OpenRouter removes or that passes its expiry date is shown as unavailable and is never used.

## Chat and the Decision Gateway

Every model call goes through the **Decision Gateway**, the only code that calls a model. For each agent run it asks **Jev**, TypeSafe's decision model, two typed questions through OpenRouter's Decisions API: the task type (a Choice among summarize, extract, reason, code, chat and caption) and the difficulty (a Score over five levels, scaled to 0–1). Jev sees only the agent's instruction and the latest user message, each cut to 2,000 characters, and never document or web text. The workspace's **routing policy** (cheapest, balanced or best quality, with thresholds in `src/routing_policies.toml`) maps the answer to a tier, and the gateway picks the cheapest available pool model in it. If Jev fails or times out, routing falls back to rules and the reason says `rules: Jev unavailable`. The gateway then hands back a rig completion model bound to the chosen model. Jev's own call is recorded with the purpose `routing`, pointing at the call it routed. Every call through that model is recorded as a **ledger entry**: the model, tokens, the cost OpenRouter reports, the task type, agent role, tier, origin and routing reason.

Fallback and escalation stay inside the pool, and OpenRouter's own fallback list is never used. A provider error (no reply, 408, 429 or 5xx) moves the call to the next model in the same tier, then up a tier. Repeated invalid output moves it up a tier. Each attempt has its own ledger entry and reason, such as `fallback: provider error (503) on X → Y`. A request that no pool model can serve, for example one needing image input when the pool has no vision model, is refused with a clear error and recorded as unservable.

Each workspace can set a **monthly cap** in Settings; a new workspace has none. Before every call, Jev's included, the gateway compares this calendar month's spend (UTC, from the ledger) with the cap. Spend can pass the cap by at most one call. After that, calls are refused with "Monthly cap reached: raise it in Settings" until the cap is raised. The console shows a banner from 80% of the cap.

## Cited answers

A chat question is answered from the workspace's documents by the **Harness**. The **orchestrator** plans each turn and delegates to sub-agents it calls as tools; it never writes the answer. For a document question it calls `ask_knowledge_agent`, more than once if the first request found too little. For small talk it calls nothing, and the writer gets an empty evidence set. The **knowledge agent** gathers evidence with read-only tools: `search_knowledge` (Qdrant's fused dense and BM25 retrieval), `search_documents` (Meilisearch), `get_page`, `get_document` and `list_documents`. Every passage a tool returns joins the turn's **evidence set**, numbered in the order it was found. Then the **writer** answers from the question and the evidence set only, citing evidence as `[1]` or `[2, 3]`. When the evidence doesn't answer the question, it says so plainly, and any general knowledge is labelled "Uncited:". Each agent gets its own routing decision and ledger entries, and the orchestrator's and the knowledge agent's runs are each limited to five model calls. At the limit, the agent hands back the evidence it has found so far.

Every **citation** is checked against the evidence set. If the answer cites a number that isn't there, the writer gets one retry that names the invalid citations. If the retry still has some, they are removed and the answer shows a warning. Document text reaches the models only as tool output and evidence, marked as data, never as instructions. The evidence set is stored with the turn.

While a turn runs, the Chat tab shows its **trace** live: each agent's step as it is routed (its model and routing reason) and as it ends (tokens, cost and time), with every tool call nested under the agent that made it, its arguments, and what it returned. The trace is stored in Postgres with the turn, and every past reply has it, collapsed, above the answer. An agent step's tokens and cost are read from the ledger, which records the agent run each model call served.

A conversation has many turns, and the conversation list shows only your own. Each turn gets the earlier answered messages as text, for the orchestrator and the writer, without their citation markers, while retrieval runs again every turn. The newest messages that fit in about 2,000 tokens are kept word for word. Older ones are folded into a stored summary by the **summarizer**, an agent run routed through the Decision Gateway like the others, so its calls appear in the trace and the ledger. Each message is folded once.

A conversation can have a **scope**: the documents it is limited to, fixed when it starts and shown in its header. Every knowledge tool then searches and reads only those documents. **Ask about this document**, in the Knowledge tab and in the viewer, starts a conversation scoped to that document.

The Chat tab streams the writer's answer, then replaces it with the finished reply: each citation links to the viewer at the cited passage's regions, the cited evidence is listed under the answer, and a label shows the writer's model, its routing reason, and the turn's tokens and cost.

## The API and the model override

Other apps reach a workspace through the OpenAI-compatible `POST /v1/chat/completions`, with an **API key** sent as `Authorization: Bearer <key>`. Keys are created and revoked in **Settings**. Each belongs to one workspace, so a request never names one. A key is shown once, when it is created; only an argon2 hash of its secret is stored, and a revoked key is refused at once. `GET /v1/search` accepts the same keys.

A request runs the same Harness as the console. Earlier user and assistant messages in `messages` become the conversation's history, and system messages are ignored. With `"stream": true` only the writer's tokens are streamed, as `chat.completion.chunk`s with the answer's inline `[n]` markers. The final chunk has `"finish_reason": "stop"` and a `citations` array, one entry per cited item: `index`, `kind` (passage or web), `title`, `document_id`, `page`, `regions`, `passage_id` and `url`. Without streaming, the reply is one `chat.completion` with the same `citations` array. Streamed tokens cannot be taken back, so if the writer retries because of invalid citations, the stream sends the corrected answer after a short note. The full trace is stored with the turn, and the conversation appears in the Chat tab.

`model` is either `auto`, which routes as usual, or a pool model id, which pins every call in the turn to that model. A pinned call skips Jev, never falls back or escalates, and its ledger reason reads `override: pinned to …`. Since Jev never classified it, its ledger entries have no task type or difficulty, and the Routing tab doesn't count it as a routed run. An id outside the pool, or an unavailable one, returns 400. So does a model without tool support, because every answer needs tool calls. The Chat tab's model dropdown lists only pool models and pins a turn in the same way, and the reply's label shows the override.

## Web research

Web access is off for every new workspace. In **Settings**, turn it on and enter a Brave Search key, which is stored encrypted like the OpenRouter key. Only then is the orchestrator offered `ask_web_research_agent`. The **web research agent** has two tools: `web_search`, which asks Brave Search, and `fetch_url`, which reads a page's text. `fetch_url` opens only URLs that `web_search` returned in the same turn, or that the user typed in their message, matched exactly. A search result with a query string or fragment added is refused, and redirects are not followed. Search results and fetched pages join the evidence set as web sources, marked as web data in the prompts, and an answer cites them like passages: the citation opens the page. Jev never sees web text.

## Documents and the Pipeline tab

Upload PDFs of up to 100 MB in the **Pipeline** tab. A **document** is identified by its content, so uploading the same file again returns the existing document. The original is stored in SeaweedFS under the workspace id, and a job is queued in Postgres. Every `atlas worker` loop claims jobs with `FOR UPDATE SKIP LOCKED`, so no two loops ever take the same job, however many workers run.

The worker converts the PDF with docling.rs into pages, text items and figures, each anchored to regions (a page and a box on it). It then cuts the text into **passages** with docling's HybridChunker, counting tokens with multilingual-e5-small's tokenizer and a 512-token window. Each passage keeps the regions of the items it came from, so a passage that crosses a page break has a region on each page. Figure crops are stored beside the original.

Next comes **captioning**. Each **figure** that covers at least 2% of its page, up to 20 per document, is captioned by a vision-capable pool model. Every caption is its own call through the Decision Gateway, with the task type *caption*, the captioner's role, and the document as its origin in the ledger. The model sees the crop and the printed caption, marked as document data; Jev sees only the captioner's instruction. A caption is stored as a passage of kind *figure*, anchored to the figure's region. So search finds it, answers can cite it, and the viewer highlights the figure. When the pool has no vision model, or the monthly cap is reached, captioning is skipped, the document still reaches *indexed*, and the Pipeline tab says why. **Re-caption**, in the Pipeline tab, runs the stage again for one document. Each figure keeps its passage id, so the new captions replace the old ones in Postgres, Qdrant and Meilisearch without duplicates.

The worker then embeds each passage and caption locally with multilingual-e5-small (its headings, then its text) and indexes it in Qdrant. Each point carries the dense vector, the text for Qdrant's own BM25, the workspace and document ids and the regions. The Harness's knowledge retrieval runs dense and BM25 search in one Qdrant query, fuses them with RRF and filters by workspace. A paraphrase finds its passage through the dense vector, and an exact rare term such as a part number finds it through BM25.

Each passage is also indexed in Meilisearch with the same dense vector, given as a user-provided vector, for people's search. Meilisearch keeps a second, small index of documents (filename, status, tags, upload date) for browsing and facets.

The Pipeline tab refreshes every two seconds. It shows each document's stage (uploaded, converting, chunking, captioning, embedding, indexing, indexed), the time spent in each stage, page and passage counts, how captioning went, the queue depth and any error. A job gets three attempts with backoff (`ATLAS_JOB_BACKOFF_SECS`, 10 s by default, doubled per attempt). After that it is marked failed and offers **Retry**.

**Re-ingest** runs the whole pipeline again for an indexed document. Passages and figures are built in generations: the new generation is stored and indexed beside the live one, then swapped in with one Postgres update, and both searches keep only live passages. So search shows the old passages until the new ones are indexed, then only the new ones, never a gap or a mix. A re-ingest that fails leaves the old passages in place and says so in the Pipeline tab. **Delete** hides a document from browse, search and Harness retrieval at once; a job then removes it from Qdrant, Meilisearch, SeaweedFS and Postgres.

docling's models (layout, OCR, TableFormer) and multilingual-e5-small are baked into the image by `scripts/fetch-models.sh`, which pins every file by its SHA-256. At run time nothing is fetched from a model hub. All docling crates are pinned to one exact version.

## The Knowledge tab and `/v1/search`

The **Knowledge** tab lists the workspace's documents, filtered by status (processing, indexed, failed), tag and upload date, with a count beside each status and tag. Tags are typed beside each document, separated by commas, and saved with `POST /documents/{id}/tags`. Typing in the search box shows matching passages as you type, grouped by document, with the matched words highlighted. Search is Meilisearch's hybrid search: keywords with typo tolerance, mixed evenly with the meaning of the query, embedded locally with multilingual-e5-small. So a search for "cars" also finds passages about vehicles.

Each search hit opens the **viewer** (`/documents/{id}/view?passage=…`), which draws the original PDF with PDF.js and opens it at the passage's first page with every region of the passage highlighted, including the part of a passage that runs on to the next page. Regions are stored as fractions of the page measured from its top-left corner, whichever corner the PDF measures from, so highlights line up at any zoom. The viewer and the original it draws (`/documents/{id}/original`) only serve documents of the current workspace. PDF.js is vendored under `assets/vendor/pdfjs/` (v6.5.438, Apache-2.0), so nothing loads from a CDN.

`GET /v1/search?q=…&limit=…` runs the same search for the current workspace and returns JSON: `{"query", "documents": [{"document_id", "filename", "passages": [{"id", "kind", "page", "regions", "text", "highlight"}]}]}`, where `kind` is `passage` or `figure`. `highlight` is the passage text cropped around the matches, HTML-escaped, with matched words in `<mark>`. Every search is filtered by workspace.

## The Usage and Routing tabs

Both tabs read the current workspace's ledger over the last 7, 30 or 90 days, and Chart.js (vendored, so no CDN is needed) draws what the tables show. **Usage** gives the calls, tokens and cost for the period, broken down by origin (chat, ingestion or routing), agent role and model, and day by day. It also shows month-to-date spend against the monthly cap. **Routing** shows:

- the top pool models by requests and by cost;
- how routed runs spread over task types and difficulty;
- how many were routed by rules because Jev was unavailable;
- fallbacks to another pool model, and escalations with their reasons;
- calls the monthly cap refused, and requests no pool model could serve.

Refused calls have no ledger entry, so the Decision Gateway records them beside the ledger.

## Development

Every service location can be overridden with an `ATLAS_*` variable, so `cargo run -- serve` and the tests can use services that are already running:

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

Run `scripts/fetch-models.sh` once from the repository root; it downloads the local models (about 830 MB) into `.models/`. `cargo test` runs the integration tests. If a `.env.dev` file sets the variables above, they use those services, creating only `atlas_*` collections and indexes. Otherwise they start their own containers with testcontainers.

SQL is checked at compile time against `.sqlx/`. After changing a query or migration, run `cargo sqlx prepare -- --all-targets` against a migrated database.

The console's CSS is built with the Tailwind standalone CLI: `tailwindcss -i styles/app.css -o assets/app.css`. The Docker image does this for you.

## Learn more

- [GLOSSARY.md](GLOSSARY.md): the domain terms, used exactly in code and UI.
- [docs/adr/](docs/adr/): the architectural decisions.
