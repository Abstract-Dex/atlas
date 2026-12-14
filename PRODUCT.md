# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

A team that cannot send its documents to a SaaS: engineers and analysts who run Atlas themselves with `docker compose up`. One user per install owns one or more workspaces. Day to day they upload PDFs, watch ingestion, browse and search their documents, chat with an AI that cites the exact passage it used, and keep an eye on model spend.

## Product Purpose

A self-hosted document AI platform: upload documents, search them, and chat with an AI that cites them, with every model call routed and metered. It replaces DIY glue code and heavy platforms that send every request to one model, show nothing about spend or ingestion, and make stored documents hard to browse. Success is a team trusting the answers, because every citation opens the exact highlighted region, and trusting the bill, because every call is visible.

## Positioning

Everything runs locally in one Rust binary beside Postgres, SeaweedFS, Qdrant and Meilisearch, except model calls, which go to OpenRouter. Every call passes through the Decision Gateway, which asks Jev how to route it, picks a model from the workspace's pool and meters it against a monthly cap, with the routing reason recorded and shown.

## Operating Context

A server-rendered console (Askama templates, small inline scripts, Tailwind) on `127.0.0.1:8080`, used in a desktop browser. Its tabs are Pipeline, Knowledge (with the PDF viewer), Chat, Usage, Routing and Settings, plus a workspace switcher. There is also an OpenAI-compatible API for other apps. Domain terms come from `GLOSSARY.md` and are used exactly in UI labels.

## Capabilities and Constraints

- PDF only in v1, up to 100 MB. Passages are anchored to regions (a page and a box on it), and the viewer highlights them.
- No frontend build: no Node at build or run time, and no CDN. Vendored assets (PDF.js, Chart.js) are served from `assets/`.
- One user, no roles. Everything is scoped to a workspace.
- "Atlas" is a working name.

## Brand Commitments

None yet: no logo, palette or brand assets.

## Product Principles

- A quiet working tool: dense, calm and fast to scan, with familiar patterns and precise details.
- Show the evidence: citations open the exact region, and every model call shows its model, reason, tokens and cost.
- Nothing hidden about spend or ingestion state.
- Zero configuration: what works under `docker compose up` is the product.
