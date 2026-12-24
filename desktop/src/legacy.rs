//! Read a single offline snapshot. Never apply legacy permissions or credentials.
use crate::{
    files,
    local::{Installation, Session},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, IsTerminal, Read},
    path::Path,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const TABLES: [&str; 8] = [
    "documents",
    "pool",
    "conversations",
    "messages",
    "evidence",
    "traces",
    "refusals",
    "ledger",
];
const MAX: u64 = 256 * 1024 * 1024;

#[cfg(test)]
mod tests;

fn field<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key].as_str().with_context(|| format!("Missing {key}"))
}

fn rows<'a>(manifest: &'a Value, key: &str) -> Result<&'a [Value]> {
    manifest[key]
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("Missing {key}"))
}

fn uuid<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    let id = field(row, key)?;
    ensure!(Uuid::parse_str(id)?.to_string() == id, "Invalid UUID");
    Ok(id)
}

// PostgreSQL numeric(20,10) never passes through floating point.
fn units(cost: &str) -> Result<i128> {
    let (whole, fraction) = cost.split_once('.').context("Missing cost scale")?;
    ensure!(
        !whole.is_empty()
            && fraction.len() == 10
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit()),
        "Invalid cost"
    );
    Ok(format!("{whole}{fraction}").parse()?)
}

struct Snapshot {
    bytes: Vec<u8>,
    data: Value,
    digest: String,
}

impl Snapshot {
    fn parse(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        reader.take(MAX + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX, "Manifest exceeds 256 MiB");
        let data: Value = serde_json::from_slice(&bytes)?;
        ensure!(data["format"] == 1, "Unsupported export format");
        let workspace = uuid(&data["workspace"], "id")?;
        for table in TABLES {
            for row in rows(&data, table)? {
                ensure!(
                    field(row, "workspace_id")? == workspace,
                    "Foreign {table} record"
                );
            }
        }
        let ids = |table| -> Result<HashSet<&str>> {
            let mut set = HashSet::new();
            for row in rows(&data, table)? {
                ensure!(set.insert(uuid(row, "id")?), "Duplicate {table} ID");
            }
            Ok(set)
        };
        let documents = ids("documents")?;
        let conversations = ids("conversations")?;
        let messages = ids("messages")?;
        for row in rows(&data, "messages")? {
            ensure!(
                conversations.contains(field(row, "conversation_id")?),
                "Missing conversation"
            );
        }
        let mut linked = 0;
        for table in ["evidence", "traces"] {
            for row in rows(&data, table)? {
                ensure!(messages.contains(field(row, "turn_id")?), "Missing turn");
                if table == "evidence"
                    && row["document_id"]
                        .as_str()
                        .is_some_and(|id| documents.contains(id))
                {
                    linked += 1;
                }
            }
        }
        ids("ledger")?;
        let mut total = 0i128;
        for row in rows(&data, "ledger")? {
            total = total
                .checked_add(units(field(row, "cost")?)?)
                .context("Ledger overflow")?;
        }
        ensure!(units(field(&data, "total")?)? == total, "Ledger mismatch");
        let digest = format!("{:x}", Sha256::digest(&bytes));
        println!(
            "Workspace {workspace} · {} PDFs · {} threads · {} messages · {linked}/{} evidence records linked to originals · {} traces · {} ledger entries · USD {}",
            documents.len(),
            conversations.len(),
            messages.len(),
            rows(&data, "evidence")?.len(),
            rows(&data, "traces")?.len(),
            rows(&data, "ledger")?.len(),
            field(&data, "total")?
        );
        Ok(Self {
            bytes,
            data,
            digest,
        })
    }

    fn originals(&self, root: &Path, stage: Option<&Path>) -> Result<()> {
        let workspace = field(&self.data["workspace"], "id")?;
        for row in rows(&self.data, "documents")? {
            let id = uuid(row, "id")?;
            let key = format!("{workspace}/documents/{id}.pdf");
            ensure!(field(row, "storage_key")? == key, "Unexpected object key");
            let name = format!("{id}.pdf");
            let relative = if stage.is_some() { &key } else { &name };
            let mut source = files::open(root, Path::new(relative))?;
            let size = row["size_bytes"].as_u64().context("Missing PDF size")?;
            ensure!(
                source.metadata()?.len() == size && size <= MAX,
                "Missing or oversized original {id}"
            );
            let mut output = stage
                .map(|dir| File::create_new(dir.join(name)))
                .transpose()?;
            let mut hash = Sha256::new();
            let mut buf = [0; 65536];
            let mut remaining = size;
            while remaining > 0 {
                let n = remaining.min(buf.len() as u64) as usize;
                source.read_exact(&mut buf[..n])?;
                hash.update(&buf[..n]);
                if let Some(file) = output.as_mut() {
                    io::Write::write_all(file, &buf[..n])?;
                }
                remaining -= n as u64;
            }
            ensure!(
                source.read(&mut buf[..1])? == 0
                    && format!("{:x}", hash.finalize()) == field(row, "sha256")?,
                "Original {id} changed"
            );
            if let Some(file) = output {
                file.sync_all()?;
            }
        }
        Ok(())
    }

    fn stage(&self, bucket: &Path, destination: &Path) -> Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use std::os::unix::fs::PermissionsExt;
        ensure!(destination.is_absolute(), "Use an absolute destination");
        let parent = destination.parent().context("Choose a new folder")?;
        ensure!(
            parent.canonicalize()? == parent,
            "Choose a destination without links"
        );
        let temp = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        let originals = temp.path().join("originals");
        std::fs::create_dir(&originals)?;
        self.originals(bucket, Some(&originals))?;
        self.originals(&originals, None)?;
        File::open(&originals)?.sync_all()?;
        for (name, content) in [
            ("manifest.json", &self.bytes[..]),
            ("manifest.sha256", self.digest.as_bytes()),
        ] {
            let mut file = File::create_new(temp.path().join(name))?;
            io::Write::write_all(&mut file, content)?;
            file.sync_all()?;
        }
        File::open(temp.path())?.sync_all()?;
        renameat_with(CWD, temp.path(), CWD, destination, RenameFlags::NOREPLACE)?;
        let _ = temp.keep();
        File::open(parent)?.sync_all()?;
        Ok(())
    }

    fn verify(root: &Path) -> Result<Self> {
        let snapshot = Self::parse(files::open(root, Path::new("manifest.json"))?)?;
        let mut hash = String::new();
        files::open(root, Path::new("manifest.sha256"))?
            .take(65)
            .read_to_string(&mut hash)?;
        ensure!(hash == snapshot.digest, "Manifest checksum changed");
        snapshot.originals(&root.join("originals"), None)?;
        Ok(snapshot)
    }

    fn activate(&self, session: &Session) -> Result<String> {
        let install = &session.install;
        let mut db = install.registry()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        session.workspace.check()?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS imports(source TEXT PRIMARY KEY,digest TEXT,space TEXT REFERENCES spaces(id))")?;
        let source = uuid(&self.data["workspace"], "id")?;
        if let Some((hash, id)) = tx
            .query_row(
                "SELECT digest,space FROM imports WHERE source=?",
                [source],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            ensure!(
                self.digest == hash,
                "A different snapshot of this workspace is already installed"
            );
            ensure!(
                Uuid::parse_str(&id)?.to_string() == id,
                "Invalid import identity"
            );
            let db = Connection::open_with_flags(
                install.root.join(&id).join("workspace.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            let saved: String = db.query_row(
                "SELECT snapshot FROM legacy_manifest WHERE digest=?",
                [hash],
                |r| r.get(0),
            )?;
            ensure!(
                saved.as_bytes() == self.bytes,
                "Restore a verified backup of the imported workspace"
            );
            return Ok(id);
        }
        let id = install.create_space(&tx, &format!("Imported {source}"))?;
        let path = install.root.join(&id).join("workspace.sqlite");
        let mut store = Connection::open(path)?;
        let staging = store.transaction()?;
        staging.execute_batch(
            "CREATE TABLE legacy_manifest(digest TEXT PRIMARY KEY, snapshot TEXT NOT NULL)",
        )?;
        staging.execute(
            "INSERT INTO legacy_manifest VALUES(?,?)",
            params![self.digest, std::str::from_utf8(&self.bytes)?],
        )?;
        let saved: String =
            staging.query_row("SELECT snapshot FROM legacy_manifest", [], |row| row.get(0))?;
        ensure!(
            saved.as_bytes() == self.bytes,
            "Could not verify stored manifest"
        );
        staging.execute_batch(include_str!("legacy/archive.sql"))?;
        let counts: (i64, i64) = staging.query_row(
            "SELECT (SELECT count(*) FROM legacy_messages),(SELECT count(*) FROM legacy_anchors)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            counts
                == (
                    rows(&self.data, "messages")?.len() as i64,
                    rows(&self.data, "evidence")?.len() as i64
                ),
            "Archive counts changed"
        );
        staging.commit()?;
        File::open(install.root.join(&id))?.sync_all()?;
        File::open(&install.root)?.sync_all()?;
        tx.execute(
            "INSERT INTO imports VALUES(?,?,?)",
            params![source, self.digest, id],
        )?;
        session.workspace.check()?;
        tx.commit()?;
        Ok(id)
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let snapshot = match args {
        [cmd, bucket, dest] if cmd == "--stage-legacy" => {
            let snapshot = Snapshot::parse(io::stdin().lock())?;
            snapshot.stage(Path::new(bucket), Path::new(dest))?;
            snapshot
        }
        [cmd, path] if cmd == "--verify-legacy" => Snapshot::verify(Path::new(path))?,
        [cmd, path, digest] if cmd == "--import-legacy" => {
            let snapshot = Snapshot::verify(Path::new(path))?;
            ensure!(snapshot.digest == *digest, "Expected another snapshot");
            ensure!(
                !io::stdin().is_terminal(),
                "Pipe your desktop password from a secure prompt"
            );
            let (install, exists) = Installation::open()?;
            ensure!(exists, "Create a desktop account first");
            let mut password = Zeroizing::new(String::new());
            io::stdin().take(4096).read_to_string(&mut password)?;
            if password.ends_with('\n') {
                password.pop();
            }
            let session = install.authenticate(false, password)?;
            println!(
                "Available via Switch workspace · {}",
                snapshot.activate(&session)?
            );
            snapshot
        }
        _ => anyhow::bail!(
            "Expected --stage-legacy BUCKET DEST, --verify-legacy DEST or --import-legacy DEST SHA256"
        ),
    };
    println!("Verified SHA-256 {}", snapshot.digest);
    Ok(())
}
