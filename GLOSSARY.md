# Atlas

A self-hosted document AI platform: a user uploads documents, searches them, and chats with an AI that cites them, with every model call routed and metered.

## Tenancy

**User**:
A person who signs in to Atlas and owns one or more workspaces.
_Avoid_: Admin, member, account

**Workspace**:
The boundary that owns documents, an OpenRouter key, a pool, settings, conversations and usage. It belongs to one user, and nothing is shared across workspaces.
_Avoid_: Tenant, org, project

## Knowledge

**Document**:
One uploaded file in a workspace, identified by its content; uploading the same content again yields the same document.
_Avoid_: File, upload, asset

**Passage**:
A contiguous piece of a document's text, anchored to one or more regions (a page and a box on it). The unit that search returns and that answers cite.
_Avoid_: Chunk, snippet, segment

**Figure**:
An image region of a document, anchored to a page, with a generated caption that makes it searchable and citable.
_Avoid_: Image, picture

**Generation**:
One complete build of a document's passages and figures. Only the live generation is searched and read; re-ingest builds the next one beside it, then swaps it in.
_Avoid_: Version, revision, snapshot

**Evidence**:
A passage, figure or web source, with its text, that a tool returned while answering one question. All the evidence gathered for one answer is its evidence set.
_Avoid_: Context, results, retrieved chunks

**Scope**:
The set of documents a conversation is limited to, fixed when the conversation starts; no scope means the whole workspace.
_Avoid_: Filter, focus, context

**Citation**:
A reference in an answer to an item of its evidence set.
_Avoid_: Source, reference, footnote

## Models

**Catalog**:
Every model OpenRouter offers, as last fetched.
_Avoid_: Model list, registry

**Pool**:
The subset of the catalog a workspace has chosen; the only models any of its calls may use.
_Avoid_: Selection, allowed models

**Decision Gateway**:
The single path through which every model call passes; it chooses a model from the pool, falls back within it, and meters the call.
_Avoid_: Router, proxy, Jev (Jev is the model it consults, not the gateway itself)

**Jev**:
TypeSafe AI's decision model, which the Decision Gateway consults to make routing decisions. It answers typed questions; it never writes prose and is never part of a pool.
_Avoid_: Router

**Task type**:
The kind of work a model call does: summarize, extract, reason, code, chat or caption.
_Avoid_: Intent, category

**Tier**:
A band of pool models by cost and capability: small, medium or large.
_Avoid_: Level, size, class

**Routing policy**:
A workspace's rule for turning a task type and difficulty into a tier: cheapest, balanced (the default) or best quality.
_Avoid_: Strategy, mode

**Monthly cap**:
The most a workspace may spend on model calls in a calendar month, set by its user; once reached, the Decision Gateway refuses further calls until the user raises it.
_Avoid_: Budget, limit, quota

**Ledger entry**:
The permanent record of one model call: model, tokens, cost, purpose and the reason it was routed that way.
_Avoid_: Log, usage row, event

## Answering

**Harness**:
The one engine that turns a question into a cited answer by running an orchestrator and its sub-agents; both the console chat and the API use it.
_Avoid_: Chat engine, pipeline, Ask API

**Trace**:
The nested record of a turn's steps, each agent run and tool call with its routing reason, model, tokens and cost; shown live while the answer is built and kept under the reply.
_Avoid_: Log, timeline, activity

**Agent run**:
One run of one agent (orchestrator, knowledge agent, web research agent, writer or summarizer) within a turn, with its own routing decision; the ledger records which agent run each model call served.
_Avoid_: Invocation, session

**Step**:
One agent run or one tool call in a trace.
_Avoid_: Event, span
