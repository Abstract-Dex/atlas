# Every model call goes through the Decision Gateway, which consults Jev

The Decision Gateway is the only code that calls a model; the Harness and ingestion get model handles from it, so nothing escapes routing or metering. For each agent invocation or figure caption, the gateway asks Jev (TypeSafe AI's hosted decision model, reached through OpenRouter) for a task type (Choice) and a difficulty (Score), then deterministically filters the pool by context, tools and vision and maps task type and difficulty to a tier and a model. Jev sees only the agent's instruction and the latest user message, truncated, never retrieved or web text. If Jev fails, the gateway routes by rules and says so in the reason. Fallback and escalation stay inside the pool and are done by the gateway, not by OpenRouter's `models` list or `openrouter/auto`, so each attempt has its own reason.

All models come from OpenRouter for now: everything else runs locally, but most teams cannot host capable models themselves. Local models (Ollama) can be added later behind the same gateway.

## Considered Options

- Jev picks a pool model id directly: rejected because typed decision models follow the option's name more than its description, and model ids are poor names.
- Rule-only routing: kept only as the fallback.

## Spend control

The gateway also enforces each workspace's monthly cap against the ledger before every call, including Jev and caption calls. There are no per-conversation time or cost caps; the user controls spend with the one monthly figure.
