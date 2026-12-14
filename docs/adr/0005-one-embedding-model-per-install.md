# One multilingual embedding model per install

All passages and figure captions are embedded locally with fastembed's multilingual-e5-small (384 dimensions), and passages are cut to its 512-token window with docling's HybridChunker using the same tokenizer. The model is fixed for the install because changing it means re-embedding and re-indexing every document in Qdrant and Meilisearch. Multilingual was chosen over bge-small-en-v1.5, which is slightly stronger in English, so that non-English documents work without configuration.
