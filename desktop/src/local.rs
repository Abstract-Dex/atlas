//! The registry owns identities and references. Only workspace databases hold user work.
use crate::files::Cancel;
use anyhow::{Context, Result, anyhow, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    env,
    fs::{DirBuilder, File},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const PROVIDERS: [&str; 3] = ["OpenAI", "Anthropic", "OpenRouter"];

pub struct Installation {
    pub(crate) root: PathBuf,
    _lock: File,
}

#[derive(Clone)]
pub struct Session {
    pub(crate) install: Arc<Installation>,
    unlocked: Cancel,
    pub spaces: Vec<(String, String)>,
    pub workspace: Workspace,
}

#[derive(Clone)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub folder: Option<PathBuf>,
    pub credentials: Vec<(String, String)>,
    pub saved: Vec<(String, String)>,
    unlocked: Cancel,
    active: Cancel,
    pub(crate) revision: i64,
}

pub enum Change {
    Create(String),
    Switch(String),
    Folder(Option<PathBuf>),
    Assign(&'static str, String),
    Replace(&'static str, String, String),
    Revoke(&'static str),
}

fn private_directory(path: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "Invalid application directory"
    );
    Ok(())
}

impl Installation {
    pub fn open() -> Result<(Arc<Self>, bool)> {
        let base = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                let home = PathBuf::from(env::var_os("HOME")?);
                Some(home.join(if cfg!(target_os = "macos") {
                    "Library/Application Support"
                } else {
                    ".local/share"
                }))
            })
            .context("Missing local data directory")?;
        Self::at(base.join("atlas-desktop"))
    }

    pub(crate) fn at(root: PathBuf) -> Result<(Arc<Self>, bool)> {
        private_directory(&root)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("instance"))?;
        lock.try_lock().context("Atlas is already running")?;
        let install = Arc::new(Self { root, _lock: lock });
        let db = install.registry()?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS account(singleton INTEGER PRIMARY KEY CHECK(singleton=1), verifier TEXT NOT NULL, current_id TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS spaces(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE COLLATE NOCASE);
            CREATE TABLE IF NOT EXISTS keys(provider TEXT PRIMARY KEY, reference TEXT NOT NULL UNIQUE);")?;
        let exists = db.query_row("SELECT EXISTS(SELECT 1 FROM account)", [], |row| row.get(0))?;
        Ok((install, exists))
    }

    pub(crate) fn registry(&self) -> Result<Connection> {
        Ok(Connection::open(self.root.join("registry.sqlite"))?)
    }

    pub(crate) fn create_space(&self, db: &Connection, name: &str) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.len() <= 64 && !name.contains(char::is_control),
            "Use a workspace name of 1–64 bytes"
        );
        let id = Uuid::new_v4().to_string();
        db.execute("INSERT INTO spaces VALUES(?,?)", params![id, name])
            .context("Could not create workspace. Choose a unique name.")?;
        let dir = self.root.join(&id);
        private_directory(&dir)?;
        Connection::open(dir.join("workspace.sqlite"))?.execute_batch(
            "CREATE TABLE policy(singleton INTEGER PRIMARY KEY CHECK(singleton=1),folder TEXT,revision INTEGER NOT NULL);
             INSERT INTO policy VALUES(1,NULL,0);
             CREATE TABLE credentials(provider TEXT PRIMARY KEY, reference TEXT NOT NULL);")?;
        Ok(id)
    }

    pub fn authenticate(
        self: &Arc<Self>,
        create: bool,
        password: Zeroizing<String>,
    ) -> Result<Session> {
        let mut db = self.registry()?;
        let tx = db.transaction()?;
        if create {
            ensure!(
                password.chars().count() >= 8,
                "Use at least eight characters"
            );
            let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes())
                .map_err(|_| anyhow!("Salt generation failed"))?;
            let hash = Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map_err(|_| anyhow!("Password hashing failed"))?
                .to_string();
            let id = self.create_space(&tx, "Personal")?;
            tx.execute("INSERT INTO account VALUES(1,?,?)", params![hash, id])?;
        } else {
            let hash: String = tx.query_row("SELECT verifier FROM account", [], |r| r.get(0))?;
            let parsed =
                PasswordHash::new(&hash).map_err(|_| anyhow!("Invalid stored verifier"))?;
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .map_err(|_| anyhow!("Incorrect password"))?;
        }
        tx.commit()?;
        self.current(Cancel::default())
    }

    fn current(self: &Arc<Self>, unlocked: Cancel) -> Result<Session> {
        unlocked.check()?;
        let db = self.registry()?;
        let spaces = pairs(&db, "SELECT id,name FROM spaces ORDER BY name")?;
        let (id, name): (String, String) = db.query_row(
            "SELECT id,name FROM spaces JOIN account ON id=current_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            Uuid::parse_str(&id)?.to_string() == id,
            "Invalid workspace ID"
        );
        let path = self.root.join(&id).join("workspace.sqlite");
        let store =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let (folder, revision): (Option<String>, i64) =
            store.query_row("SELECT folder,revision FROM policy", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        // A workspace grants access by provider. Resolve its current key only at unlock.
        let saved = pairs(&db, "SELECT provider,reference FROM keys")?;
        let grants = pairs(&store, "SELECT provider,reference FROM credentials")?;
        let credentials = saved
            .iter()
            .filter(|(provider, _)| grants.iter().any(|(p, _)| p == provider))
            .cloned()
            .collect();
        let workspace = Workspace {
            id,
            name,
            path,
            folder: folder.map(PathBuf::from),
            revision,
            credentials,
            saved,
            unlocked: unlocked.clone(),
            active: Cancel::default(),
        };
        Ok(Session {
            install: self.clone(),
            unlocked,
            spaces,
            workspace,
        })
    }
}

fn pairs(db: &Connection, sql: &str) -> Result<Vec<(String, String)>> {
    Ok(db
        .prepare(sql)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Session {
    pub fn lock(&self) {
        self.unlocked.stop();
    }

    pub fn change(&self, change: Change) -> Result<Self> {
        let mut db = self.install.registry()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let workspace = &self.workspace;
        workspace.check()?;
        let current: String = tx.query_row("SELECT current_id FROM account", [], |r| r.get(0))?;
        ensure!(current == workspace.id, "Workspace changed");
        match change {
            Change::Switch(id) => {
                ensure!(
                    self.spaces.iter().any(|(key, _)| key == &id),
                    "Unknown workspace"
                );
                tx.execute("UPDATE account SET current_id=?", [id])?;
            }
            Change::Create(name) => {
                let id = self.install.create_space(&tx, &name)?;
                tx.execute("UPDATE account SET current_id=?", [id])?;
            }
            change => {
                tx.execute(
                    "ATTACH DATABASE ? AS ws",
                    [workspace.path.to_str().context("Invalid data path")?],
                )?;
                match change {
                    Change::Folder(path) => {
                        if let Some(p) = &path {
                            ensure!(
                                p.is_absolute() && p.is_dir() && p.canonicalize()? == *p,
                                "Choose an existing folder without links"
                            );
                            ensure!(
                                !p.starts_with(&self.install.root)
                                    && !self.install.root.starts_with(p),
                                "Choose a folder separate from Atlas data"
                            );
                        }
                        let value = path
                            .as_ref()
                            .map(|p| p.to_str().context("Invalid folder name"))
                            .transpose()?;
                        tx.execute("UPDATE ws.policy SET folder=?", [value])?;
                    }
                    Change::Assign(provider, reference) => {
                        ensure!(PROVIDERS.contains(&provider), "Unknown provider");
                        let existing: Option<String> = tx
                            .query_row(
                                "SELECT reference FROM keys WHERE provider=?",
                                [provider],
                                |r| r.get(0),
                            )
                            .optional()?;
                        ensure!(
                            existing.as_ref().is_none_or(|key| key == &reference),
                            "Key already exists"
                        );
                        tx.execute(
                            "INSERT OR IGNORE INTO keys VALUES(?,?)",
                            params![provider, reference],
                        )?;
                        tx.execute(
                            "INSERT OR REPLACE INTO ws.credentials VALUES(?,?)",
                            params![provider, reference],
                        )?;
                    }
                    Change::Replace(provider, old, new) => {
                        ensure!(
                            tx.execute(
                                "UPDATE keys SET reference=? WHERE provider=? AND reference=?
                            AND EXISTS(SELECT 1 FROM ws.credentials WHERE provider=?)",
                                params![new, provider, old, provider]
                            )? == 1,
                            "Key assignment changed"
                        );
                    }
                    Change::Revoke(provider) => {
                        tx.execute("DELETE FROM ws.credentials WHERE provider=?", [provider])?;
                    }
                    _ => unreachable!(),
                }
                tx.execute("UPDATE ws.policy SET revision=revision+1", [])?;
            }
        }
        self.unlocked.check()?;
        tx.commit()?;
        workspace.active.stop();
        self.install.current(self.unlocked.clone())
    }
}

impl Workspace {
    pub fn check(&self) -> Result<()> {
        self.unlocked.check()?;
        self.active.check()
    }

    pub fn authorize_read(&self, root: &Path) -> Result<()> {
        self.check()?;
        ensure!(
            self.folder.as_deref() == Some(root),
            "Folder is outside this workspace"
        );
        let db =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let valid: bool = db.query_row(
            "SELECT revision=? AND folder=? FROM policy",
            params![self.revision, root.to_str()],
            |r| r.get(0),
        )?;
        ensure!(valid, "Folder permission changed");
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_login_switch_revoke_lock_and_restart() -> Result<()> {
        let dir = crate::test_dir()?;
        let docs = dir.path().join("docs");
        private_directory(&docs)?;
        let open = || Installation::at(dir.path().join("app"));
        let password = || Zeroizing::new("test password".to_owned());
        let work;
        {
            let (install, exists) = open()?;
            assert!(!exists);
            assert!(open().is_err());
            let personal = install.authenticate(true, password())?;
            assert!(install.authenticate(true, password()).is_err());
            assert!(
                install
                    .authenticate(false, Zeroizing::new("wrong".to_owned()))
                    .is_err()
            );
            let personal = personal
                .change(Change::Folder(Some(docs.clone())))?
                .change(Change::Assign("OpenAI", "reference".into()))?;
            personal.workspace.authorize_read(&docs)?;
            let second = personal.change(Change::Create("Work".into()))?;
            work = second.workspace.id.clone();
            assert_ne!(personal.workspace.path, second.workspace.path);
            assert!(second.workspace.credentials.is_empty());
            assert!(second.workspace.authorize_read(&docs).is_err());
            assert!(personal.workspace.authorize_read(&docs).is_err());
            let second = second.change(Change::Assign("OpenAI", "reference".into()))?;
            let rotate = || Change::Replace("OpenAI", "reference".into(), "staged".into());
            second.lock();
            assert!(second.change(rotate()).is_err());
            let second = install.authenticate(false, password())?;
            assert_eq!(second.workspace.credentials[0].1, "reference");
            let back = second
                .change(rotate())?
                .change(Change::Revoke("OpenAI"))?
                .change(Change::Switch(personal.workspace.id.clone()))?;
            assert_eq!(back.workspace.credentials[0].1, "staged");
            back.workspace.authorize_read(&docs)?;
            let revoked = back
                .change(Change::Folder(None))?
                .change(Change::Revoke("OpenAI"))?;
            assert!(back.workspace.authorize_read(&docs).is_err());
            assert!(revoked.workspace.credentials.is_empty());
            let second = revoked.change(Change::Switch(work.clone()))?;
            second.lock();
            assert!(second.change(Change::Create("Blocked".into())).is_err());
        }
        let (install, exists) = open()?;
        assert!(exists);
        assert_eq!(install.authenticate(false, password())?.workspace.id, work);
        Ok(())
    }
}
