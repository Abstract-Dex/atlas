#!/usr/bin/env bash
set -euo pipefail

# Inspect what an unqualified build actually selects, including build dependencies.
tree=$(cargo tree --locked --edges normal,build --prefix none --format '{p}')
test "${tree%% *}" = atlas-desktop
if grep -E '^(atlas |axum |askama |sqlx(-postgres)? |rusty-s3 |qdrant-client |meilisearch-sdk |docling[^ ]* |fastembed |ort(-sys)? |rig-[^ ]* )' <<<"$tree"; then
    echo 'Legacy dependency in the default desktop build' >&2
    exit 1
fi
