//! The Qdrant adapter: the passage collection behind Harness retrieval.
//!
//! Each point holds a passage's dense vector and its text for Qdrant's own
//! BM25, which fastembed-rs cannot compute (ADR 0004). The collection has a
//! tenant index on workspace id, so every query is filtered by workspace.

use std::collections::HashMap;

use anyhow::Result;
use qdrant_client::{
    Payload, Qdrant,
    qdrant::{
        Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder, Distance,
        Document, FieldType, Filter, KeywordIndexParamsBuilder, Modifier, PointId, PointStruct, PrefetchQueryBuilder, Query,
        QueryPointsBuilder, RrfBuilder, SparseVectorParamsBuilder, SparseVectorsConfigBuilder, UpsertPointsBuilder,
        Vector, VectorParamsBuilder, VectorsConfigBuilder,
    },
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::converter::Region;

/// Dimensions of multilingual-e5-small (ADR 0005).
pub const DENSE_DIMENSIONS: u64 = 384;
/// Name of the dense vector in each point.
pub const DENSE: &str = "dense";
/// Name of the BM25 sparse vector in each point.
pub const BM25: &str = "bm25";
/// Qdrant's built-in BM25 model, which turns text into the sparse vector server-side.
const BM25_MODEL: &str = "qdrant/bm25";
/// Candidates each of dense and BM25 search contributes before fusion.
const CANDIDATES: u64 = 50;

/// A passage as indexed: its vector, its text for BM25, and what search hands back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexedPassage {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub document_id: Uuid,
    pub text: String,
    pub headings: Vec<String>,
    pub regions: Vec<Region>,
    /// passage, or figure for a figure's caption.
    #[serde(default = "passage_kind")]
    pub kind: String,
    #[serde(skip)]
    pub dense: Vec<f32>,
}

/// The kind of every passage indexed before figures were captioned.
pub fn passage_kind() -> String {
    "passage".into()
}

/// A passage that search found, best first.
#[derive(Clone, Debug)]
pub struct Hit {
    pub passage: IndexedPassage,
    /// The fused RRF score.
    pub score: f32,
}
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

    /// Creates the collection and its payload indexes if they are missing.
    pub async fn ensure_collection(&self) -> Result<()> {
        if !self.client.collection_exists(&self.collection).await? {
            self.create_collection().await?;
        }
        // Creating an index that exists is a no-op, so older collections gain new indexes.
        self.client
            .create_field_index(
                CreateFieldIndexCollectionBuilder::new(&self.collection, "document_id", FieldType::Keyword).wait(true),
            )
            .await?;
        Ok(())
    }

    async fn create_collection(&self) -> Result<()> {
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

    /// Replaces a document's passages in the index.
    pub async fn index_document(&self, document_id: Uuid, passages: Vec<IndexedPassage>) -> Result<()> {
        self.delete_document(document_id).await?;
        self.upsert(passages).await
    }

    /// Adds passages, replacing any with the same ids.
    pub async fn upsert(&self, passages: Vec<IndexedPassage>) -> Result<()> {
        let points = passages
            .into_iter()
            .map(|passage| {
                let vectors = HashMap::from([
                    (DENSE.to_string(), Vector::new_dense(passage.dense.clone())),
                    (BM25.to_string(), Vector::from(Document::new(passage.text.clone(), BM25_MODEL))),
                ]);
                let payload = Payload::try_from(serde_json::to_value(&passage)?)?;
                Ok(PointStruct::new(passage.id.to_string(), vectors, payload))
            })
            .collect::<Result<Vec<_>>>()?;
        for batch in points.chunks(256) {
            self.client.upsert_points(UpsertPointsBuilder::new(&self.collection, batch.to_vec()).wait(true)).await?;
        }
        Ok(())
    }

    /// Removes a document's passages from the index.
    pub async fn delete_document(&self, document_id: Uuid) -> Result<()> {
        let filter = Filter::must([Condition::matches("document_id", document_id.to_string())]);
        self.client.delete_points(DeletePointsBuilder::new(&self.collection).points(filter).wait(true)).await?;
        Ok(())
    }

    /// Removes passages from the index by id.
    pub async fn delete_ids(&self, ids: &[Uuid]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let points: Vec<PointId> = ids.iter().map(|id| PointId::from(id.to_string())).collect();
        self.client.delete_points(DeletePointsBuilder::new(&self.collection).points(points).wait(true)).await?;
        Ok(())
    }

    /// Dense and BM25 search over one workspace's passages, optionally only within the documents
    /// `within` lists, fused with RRF in Qdrant.
    pub async fn search(&self, workspace_id: Uuid, query: &str, dense: Vec<f32>, within: Option<&[Uuid]>, limit: u64) -> Result<Vec<Hit>> {
        let mut conditions = vec![Condition::matches("workspace_id", workspace_id.to_string())];
        if let Some(ids) = within {
            conditions.push(Condition::matches("document_id", ids.iter().map(Uuid::to_string).collect::<Vec<_>>()));
        }
        let workspace = Filter::must(conditions);
        let request = QueryPointsBuilder::new(&self.collection)
            .add_prefetch(PrefetchQueryBuilder::default().query(Query::new_nearest(dense)).using(DENSE).filter(workspace.clone()).limit(CANDIDATES))
            .add_prefetch(
                PrefetchQueryBuilder::default()
                    .query(Query::new_nearest(Document::new(query, BM25_MODEL)))
                    .using(BM25)
                    .filter(workspace.clone())
                    .limit(CANDIDATES),
            )
            .query(Query::new_rrf(RrfBuilder::new()))
            .filter(workspace)
            .with_payload(true)
            .limit(limit);
        let response = self.client.query(request).await?;
        response
            .result
            .into_iter()
            .map(|point| {
                let passage = serde_json::from_value(serde_json::Value::from(Payload::from(point.payload)))?;
                Ok(Hit { passage, score: point.score })
            })
            .collect()
    }
}
