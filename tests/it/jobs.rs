//! Ticket 09: the job queue seam.

use std::collections::HashSet;

use atlas::jobs;

use crate::support::{TestApp, VALID_KEY, signed_in};

#[tokio::test]
async fn concurrent_workers_never_claim_the_same_job() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: uuid::Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    for n in 0..40 {
        let id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO documents (workspace_id, sha256, filename, size_bytes, storage_key) VALUES ($1, $2, 'f.pdf', 1, 'k') RETURNING id",
        )
        .bind(workspace)
        .bind(format!("{n}"))
        .fetch_one(&t.app.db)
        .await
        .unwrap();
        jobs::enqueue(&mut t.app.db.acquire().await.unwrap(), id, jobs::Kind::Ingest).await.unwrap();
    }

    let claimers = (0..8).map(|_| {
        let db = t.app.db.clone();
        tokio::spawn(async move {
            let mut claimed = Vec::new();
            while let Some(job) = jobs::claim(&db).await.unwrap() {
                claimed.push(job.id);
            }
            claimed
        })
    });
    let mut all = Vec::new();
    for claimer in claimers {
        all.extend(claimer.await.unwrap());
    }
    assert_eq!(all.len(), 40, "every job was claimed");
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), 40, "no job was claimed twice");
    t.cleanup().await;
}
