//! SSH is optional. An explicitly paired host gets an opaque identifier and a position.
use super::*;
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest, Sha256};
use std::process::Command;

#[derive(Clone)]
pub struct Document {
    item: String,
    position: u32,
    digest: String,
    extension: String,
}

impl Document {
    fn parse(input: &str) -> Result<Self> {
        let mut words = input.split_whitespace();
        let item = words
            .next()
            .context("Enter a document ID and page or paragraph")?;
        let position = words.next().unwrap_or("1").parse()?;
        ensure!(
            item.len() == 32
                && item.bytes().all(|b| b.is_ascii_hexdigit())
                && position > 0
                && words.next().is_none(),
            "Expected a 32-digit hexadecimal ID and a positive position"
        );
        Ok(Self {
            item: item.to_ascii_lowercase(),
            position,
            digest: String::new(),
            extension: String::new(),
        })
    }

    pub fn name(&self) -> String {
        format!("{}.{}", self.item, self.extension)
    }

    fn receive(&mut self, bytes: &[u8], copy: bool) -> Result<Vec<u8>> {
        let split = bytes
            .iter()
            .position(|b| *b == b'\n')
            .context("Missing host reply")?;
        let header = std::str::from_utf8(&bytes[..split])?
            .split_whitespace()
            .collect::<Vec<_>>();
        let payload = &bytes[split + 1..];
        ensure!(
            header.len() == 3
                && matches!(header[0], "pdf" | "docx")
                && header[1].len() == 64
                && header[1].bytes().all(|b| b.is_ascii_hexdigit())
                && header[2].parse::<usize>()? == payload.len(),
            "Incomplete host reply"
        );
        if copy {
            ensure!(
                self.extension == header[0]
                    && self.digest == header[1]
                    && format!("{:x}", Sha256::digest(payload)) == self.digest,
                "Document changed. Preview again."
            );
        } else {
            ensure!(payload.len() <= 256 * 1024, "Preview too large");
            self.extension = header[0].into();
            self.digest = header[1].into();
        }
        Ok(payload.to_vec())
    }
}

impl Desktop {
    pub(super) fn remote_action(&mut self, copy: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let mut doc = if copy {
            let Some(doc) = self.remote.clone() else {
                return;
            };
            doc
        } else {
            match Document::parse(&self.draft) {
                Ok(doc) => doc,
                Err(error) => {
                    self.status = error.to_string();
                    return;
                }
            }
        };
        self.stop_preview(cx);
        self.file = None;
        self.query.clear();
        self.sidebar = true;
        self.busy = true;
        self.status = "Checking paired host…".into();
        let workspace = session.workspace;
        let cancel = self.cancel.clone();
        let operation = if copy { "copy" } else { "preview" };
        let job = cx.background_spawn(async move {
            workspace.check()?;
            let mut ssh = Command::new("ssh");
            ssh.args([
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oClearAllForwardings=yes",
                "-oForwardAgent=no",
                "-oConnectTimeout=5",
            ])
            .arg(format!("atlas-{}", workspace.id))
            .args([operation, &doc.item, &doc.position.to_string()]);
            let bytes = files::helper(&mut ssh, &cancel)
                .context("Host unavailable or permission revoked")?;
            let payload = doc.receive(&bytes, copy)?;
            workspace.check()?;
            cancel.check()?;
            if copy {
                let folder = workspace
                    .folder
                    .as_ref()
                    .context("Choose a local destination first")?;
                let name = doc.name();
                files::save_new(folder, &name, &payload, || {
                    cancel.check()?;
                    workspace.authorize_read(folder)
                })?;
                Ok::<_, anyhow::Error>((doc, None, Some(folder.join(name))))
            } else {
                Ok((doc, Some(String::from_utf8(payload)?), None))
            }
        });
        let token = self.cancel.clone();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let preview = this
                .update(cx, |s, cx| {
                    if token.check().is_err() {
                        return false;
                    }
                    s.busy = false;
                    match result {
                        Ok((doc, Some(text), _)) => {
                            s.status = format!(
                                "{} · position {} · temporary preview",
                                doc.name(),
                                doc.position
                            );
                            s.text_preview = Some(text);
                            s.remote = Some(doc);
                        }
                        Ok((_, _, Some(path))) => {
                            s.sidebar = false;
                            s.status = "Local copy saved".into();
                            cx.reveal_path(&path);
                        }
                        Err(error) => {
                            s.sidebar = false;
                            s.status = error.to_string();
                        }
                        _ => unreachable!(),
                    }
                    cx.notify();
                    s.remote.is_some()
                })
                .unwrap_or(false);
            if preview {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if token.check().is_ok() && s.remote.is_some() {
                        // The transfer finished. Another task can now own the cancellation token.
                        s.remote = None;
                        s.text_preview = None;
                        s.sidebar = false;
                        if !s.busy {
                            s.status = "Preview expired. Reopen to recheck access.".into();
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Digest, Document, Result, Sha256};
    #[test]
    fn interrupted_or_changed_copy_is_rejected() -> Result<()> {
        assert!(Document::parse("../file.pdf").is_err());
        let mut doc = Document::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 2")?;
        let hash = format!("{:x}", Sha256::digest(b"file"));
        doc.receive(format!("pdf {hash} 4\ntext").as_bytes(), false)?;
        for bad in ["fi", "else"] {
            assert!(
                doc.receive(format!("pdf {hash} 4\n{bad}").as_bytes(), true)
                    .is_err()
            );
        }
        assert_eq!(
            doc.receive(format!("pdf {hash} 4\nfile").as_bytes(), true)?,
            b"file"
        );
        Ok(())
    }
}
