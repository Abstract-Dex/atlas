# Everything is scoped to a user-owned workspace

Every row, object, vector and search document carries a workspace id, and a workspace belongs to one user and holds its own OpenRouter key, pool and settings. A user can create several workspaces, each with a different key, so spend and data stay separate. Adding the workspace id later would mean re-indexing Qdrant and Meilisearch, so it is there from the first migration. There is no admin or member role for now; the owner can do everything in their workspaces.
