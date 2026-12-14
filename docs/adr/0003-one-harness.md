# One Harness serves both the console and the API

`/v1/chat/completions` runs the same orchestrator and sub-agents as console chat; there is no separate one-shot retrieval path. One engine means one citation format, one place to enforce caps and one thing to test, at the cost of more latency and model calls per API request than a single retrieve-then-answer call. The API streams only the final answer in OpenAI format and adds a `citations` array; the full trace is stored.
