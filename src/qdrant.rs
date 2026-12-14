//! The Qdrant adapter: the passage collection behind Harness retrieval.
//!
//! Each point holds a passage's dense vector and its text for Qdrant's own
//! BM25, which fastembed-rs cannot compute (ADR 0004). The collection has a
//! tenant index on workspace id, so every query is filtered by workspace.

use anyhow::Result;
use qdrant_client::{
    Qdrant,
    qdrant::{
        CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, Distance, FieldType,
        KeywordIndexParamsBuilder, Modifier, SparseVectorParamsBuilder, SparseVectorsConfigBuilder,
        VectorParamsBuilder, VectorsConfigBuilder,
    },
};

/// Dimensions of multilingual-e5-small (ADR 0005).
pub const DENSE_DIMENSIONS: u64 = 384;
/// Name of the dense vector in each point.
pub const DENSE: &str = "dense";
/// Name of the BM25 sparse vector in each point.
pub const BM25: &str = "bm25";

/// A handle on Atlas's passage collection.
#[derive(Clone)]
pub struct Passages {
    client: std::sync::Arc<Qdrant>,
    collection: String,
}

impl Passages {
    /// Connects to Qdrant over gRPC; `prefix` names the collection.
    pub fn new(url: &str, api_key: Option<String>, prefix: &str) -> Result<Self> {
        let client = Qdrant::from_url(url).api_key(api_key).skip_compatibility_check().build()?;
        Ok(Self { client: client.into(), collection: format!("{prefix}_passages") })
    }

    /// The collection's name.
    pub fn collection(&self) -> &str {
        &self.collection
    }

    /// The underlying client, for tests and maintenance.
    pub fn client(&self) -> &Qdrant {
        &self.client
    }

    /// Creates the collection and its workspace index if they are missing.
    pub async fn ensure_collection(&self) -> Result<()> {
        if self.client.collection_exists(&self.collection).await? {
            return Ok(());
        }
        let mut dense = VectorsConfigBuilder::default();
        dense.add_named_vector_params(DENSE, VectorParamsBuilder::new(DENSE_DIMENSIONS, Distance::Cosine));
        let mut sparse = SparseVectorsConfigBuilder::default();
        sparse.add_named_vector_params(BM25, SparseVectorParamsBuilder::default().modifier(Modifier::Idf));
        self.client
            .create_collection(
                CreateCollectionBuilder::new(&self.collection).vectors_config(dense).sparse_vectors_config(sparse),
            )
            .await?;
        self.client
            .create_field_index(
                CreateFieldIndexCollectionBuilder::new(&self.collection, "workspace_id", FieldType::Keyword)
                    .field_index_params(KeywordIndexParamsBuilder::default().is_tenant(true))
                    .wait(true),
            )
            .await?;
        Ok(())
    }
}
