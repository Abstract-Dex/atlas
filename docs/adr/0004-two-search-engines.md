# Meilisearch for people's search, Qdrant for Harness retrieval

People searching in the console need typo tolerance, as-you-type results, highlights and facets, which Meilisearch gives through its built-in hybrid search over the same dense vectors. The Harness needs dense plus BM25 retrieval fused in one query, which Qdrant does server-side; fastembed-rs has no BM25 model, so Qdrant computes BM25 itself. Running both costs one extra container and double indexing, accepted for retrieval that holds up as the knowledge base grows.

## Considered Options

- Meilisearch only (its hybrid search could serve the Harness too): simpler, kept as the fallback if Qdrant proves unnecessary.
- Qdrant only: loses typo tolerance and facets for people.
- Postgres full-text, Elasticsearch, OpenSearch: too basic or too heavy.
