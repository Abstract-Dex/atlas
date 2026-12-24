# Import a legacy workspace and keep a rollback path

[Build and extract the Linux package](desktop.md#linux-package). Run these commands from the extracted `atlas` directory.

Keep the original release, app key, database backup and matching bucket snapshot together for recovery. Run the SQL against an isolated PostgreSQL restore at migration 17. Materialize a read-only bucket copy with object keys preserved as relative paths. Set `WORKSPACE` to one legacy workspace UUID, `BUCKET` to the absolute bucket path and `DEST` to a new folder under a private directory outside the desktop state. Use a shell with pipefail and standard PostgreSQL connection settings.

```sh
set -o pipefail
psql -XAtq -v ON_ERROR_STOP=1 -v workspace="$WORKSPACE" -f export-legacy.sql |
  ./atlas-desktop --stage-legacy "$BUCKET" "$DEST"
./atlas-desktop --verify-legacy "$DEST"
```

Compare counts, total USD and sampled citations with the restore. Keep the verified manifest SHA-256 separately as `DIGEST`. Staging and verification leave the desktop registry untouched. The prototype accepts manifests and individual PDFs up to 256 MiB each. Create the desktop account, close Atlas and run

```sh
systemd-ask-password 'Atlas desktop password' |
  ./atlas-desktop --import-legacy "$DEST" "$DIGEST"
```

On login, use **Switch workspace** to find **Imported** followed by the old workspace ID. Grant the staged `originals` folder and use **Settings → Imported chats** to inspect messages and open cited PDF pages. Retain the staged folder for future access. The archive preserves source metadata, thread summaries, traces, usage and settings separately from active recall and permissions. Reconnect provider keys in Settings. A missing or deleted source stays unlinked.

Repeating an identical import reuses its workspace. A different manifest for that source is refused. To roll back, switch to the previous desktop workspace or reopen the prior service with the preserved database, objects and app key. Later desktop activity stays in the desktop installation.
