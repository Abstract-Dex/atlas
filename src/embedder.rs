//! The embedding model: multilingual-e5-small, run locally with fastembed (ADR 0005).
//!
//! The model is loaded from `.models/e5` and never fetched from a model hub.
//! It is loaded once per process, on first use, and shared: there is one
//! embedding model per install. E5 expects its inputs prefixed with
//! `passage: ` or `query: `. It shares docling's ONNX Runtime environment,
//! since a process may only have one.

use std::{path::Path, sync::{Mutex, OnceLock}};

use anyhow::{Context, Result, anyhow};
use fastembed::{InitOptionsUserDefined, Pooling, TextEmbedding, TokenizerFiles, UserDefinedEmbeddingModel};

/// The process's embedding model.
pub struct Embedder(Mutex<TextEmbedding>);

static EMBEDDER: OnceLock<Embedder> = OnceLock::new();

/// The shared embedder, loading it from `models_dir` the first time. Blocking.
pub fn load(models_dir: &Path) -> Result<&'static Embedder> {
    if let Some(embedder) = EMBEDDER.get() {
        return Ok(embedder);
    }
    let dir = models_dir.join("e5");
    let read = |name: &str| {
        std::fs::read(dir.join(name)).with_context(|| format!("reading {}; run scripts/fetch-models.sh", dir.join(name).display()))
    };
    let tokenizer = TokenizerFiles {
        tokenizer_file: read("tokenizer.json")?,
        config_file: read("config.json")?,
        special_tokens_map_file: read("special_tokens_map.json")?,
        tokenizer_config_file: read("tokenizer_config.json")?,
    };
    let model = UserDefinedEmbeddingModel::new(read("model.onnx")?, tokenizer).with_pooling(Pooling::Mean);
    // A process has one ONNX Runtime environment, and docling owns it.
    let environment = docling_onnx::environment().map_err(|e| anyhow!(e))?.clone();
    let options = InitOptionsUserDefined::new().with_max_length(512).with_environment(environment);
    let model = TextEmbedding::try_new_from_user_defined(model, options)
        .map_err(|e| anyhow!("loading multilingual-e5-small: {e}"))?;
    Ok(EMBEDDER.get_or_init(|| Embedder(Mutex::new(model))))
}

impl Embedder {
    /// Embeds passages for indexing. Blocking and CPU-heavy.
    pub fn passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let inputs: Vec<String> = texts.iter().map(|text| format!("passage: {text}")).collect();
        self.0.lock().unwrap().embed(inputs, Some(32)).map_err(|e| anyhow!("embedding passages: {e}"))
    }

    /// Embeds a search query. Blocking.
    pub fn query(&self, query: &str) -> Result<Vec<f32>> {
        let mut vectors = self.0.lock().unwrap().embed([format!("query: {query}")], None).map_err(|e| anyhow!("embedding a query: {e}"))?;
        vectors.pop().context("the model returned no vector")
    }
}
