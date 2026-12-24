//! Built-in claim playbook. The verifier receives typed rows and has no file or network capability.
use crate::{
    files::{self, Cancel},
    gateway,
    local::Workspace,
    quotes::inr,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

pub const DESCRIPTION: &str = "Manual run · read policy.txt and up to 100 receipts/*.txt · verify IDs and INR limits · no network or model spend · ask before creating one CSV · verify saved bytes";
const VERSION: i64 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    workspace: String,
    revision: i64,
    pub root: PathBuf,
    pub sources: BTreeMap<PathBuf, [u8; 32]>,
    pub gaps: Vec<String>,
    pub output: String,
    pub sheet: String,
    pub operation: String,
    pub state: String,
    pub playbook: bool,
}

fn open(ws: &Workspace) -> Result<Connection> {
    let db = gateway::open(ws)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS playbooks(
        name TEXT,version INTEGER,root TEXT,permissions TEXT,PRIMARY KEY(name,version,root));
        CREATE TABLE IF NOT EXISTS claim_tasks(
        operation TEXT PRIMARY KEY,state TEXT,checkpoint TEXT,updated INTEGER);",
    )?;
    Ok(db)
}

fn grant(ws: &Workspace) -> Result<&Path> {
    let root = ws
        .folder
        .as_deref()
        .context("Grant a receipts folder first")?;
    ws.authorize_read(root)?;
    Ok(root)
}

fn saved(db: &Connection, root: &Path) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM playbooks WHERE name='Claims' AND version=? AND root=? AND permissions=?)",
        params![VERSION,root.to_str(),DESCRIPTION],|r|r.get(0))?)
}

pub fn save_book(ws: &Workspace) -> Result<()> {
    let db = open(ws)?;
    let root = grant(ws)?;
    db.execute(
        "INSERT OR IGNORE INTO playbooks VALUES('Claims',?,?,?)",
        params![VERSION, root.to_str(), DESCRIPTION],
    )?;
    Ok(())
}

fn money(s: &str) -> Result<u64> {
    let digits = s.strip_prefix("INR ").context("Expected INR")?;
    ensure!(
        !digits.is_empty() && digits.len() <= 12 && digits.bytes().all(|b| b.is_ascii_digit()),
        "Use whole INR"
    );
    let amount = digits.parse()?;
    ensure!(amount > 0, "Positive amount required");
    Ok(amount)
}

fn receipt(text: &str) -> Result<(String, String, u64)> {
    let fields = text.trim().split('|').map(str::trim).collect::<Vec<_>>();
    ensure!(
        fields.len() == 3,
        "Expected invoice ID | client | INR amount"
    );
    for (index, field) in fields[..2].iter().enumerate() {
        ensure!(
            field.starts_with(char::is_alphanumeric)
                && field.len() <= 80
                && field.chars().all(|c| c.is_alphanumeric()
                    || " -_".contains(c)
                    || (index == 1 && "’',.&".contains(c))),
            "Check invoice ID and client"
        );
    }
    Ok((fields[0].into(), fields[1].into(), money(fields[2])?))
}

fn scan(ws: &Workspace, book: bool, cancel: &Cancel) -> Result<Plan> {
    let root = grant(ws)?;
    let (policy, content) = files::text(root, Path::new("policy.txt"), cancel)?;
    let limit = money(
        content
            .trim()
            .strip_prefix("Per receipt: ")
            .context("Check policy limit")?,
    )?;
    let mut sources = BTreeMap::from([(policy.relative, policy.version)]);
    let mut rows = BTreeMap::new();
    let mut gaps = Vec::new();
    let names = files::entries(root, Path::new("receipts"), 100)?;
    ensure!(!names.is_empty(), "No receipts found");
    for name in &names {
        grant(ws)?;
        let read = files::text(root, name, cancel);
        let (file, text) = match read {
            Ok(data) => data,
            Err(_) => {
                gaps.push(format!("{} · unreadable", name.display()));
                continue;
            }
        };
        sources.insert(name.clone(), file.version);
        if name.extension().is_none_or(|ext| ext != "txt") {
            gaps.push(format!("{} · unsupported", name.display()));
            continue;
        }
        match receipt(&text) {
            Ok((id, client, amount)) if amount <= limit && !rows.contains_key(&id) => {
                rows.insert(id, (client, amount));
            }
            Ok(_) => gaps.push(format!(
                "{} · duplicate or above {}",
                name.display(),
                inr(limit)
            )),
            Err(error) => gaps.push(format!("{} · {error}", name.display())),
        }
    }
    ensure!(
        files::entries(root, Path::new("receipts"), 100)? == names,
        "Receipts changed during review"
    );
    let mut sheet = String::from("Invoice,Client,INR\n");
    let mut total = 0u64;
    for (id, (client, amount)) in rows {
        if client.contains(',') {
            sheet.push_str(&format!("{id},\"{client}\",{amount}\n"));
        } else {
            sheet.push_str(&format!("{id},{client},{amount}\n"));
        }
        total += amount;
    }
    sheet.push_str(&format!("Total,,{total}\n"));
    let mut inputs = serde_json::to_vec(&(&ws.id, root, VERSION, &sources, &sheet))?;
    if !gaps.is_empty() {
        inputs.extend(serde_json::to_vec(&gaps)?);
    }
    let operation = format!("{:x}", Sha256::digest(inputs));
    Ok(Plan {
        workspace: ws.id.clone(),
        revision: ws.revision,
        root: root.to_owned(),
        sources,
        gaps,
        output: format!("claim-{}.csv", &operation[..20]),
        sheet,
        operation,
        state: "awaiting approval".into(),
        playbook: book,
    })
}

fn record(db: &Connection, plan: &Plan) -> Result<()> {
    db.execute(
        "INSERT INTO claim_tasks VALUES(?,?,?,unixepoch()) ON CONFLICT(operation) DO UPDATE SET
        state=excluded.state,checkpoint=excluded.checkpoint,updated=excluded.updated",
        params![plan.operation, plan.state, serde_json::to_string(plan)?],
    )?;
    Ok(())
}

pub fn prepare(ws: &Workspace, book: bool, cancel: &Cancel) -> Result<Plan> {
    let mut db = open(ws)?;
    ensure!(
        !book || saved(&db, grant(ws)?)?,
        "Review and save the playbook for this folder first"
    );
    let mut plan = scan(ws, book, cancel)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM claim_tasks WHERE operation=?",
            [&plan.operation],
            |r| r.get(0),
        )
        .optional()?;
    if !plan.gaps.is_empty() {
        plan.state = "paused".into();
    } else if matches!(state.as_deref(), Some("running" | "completed"))
        && output_matches(&plan, cancel)
    {
        plan.state = "completed".into();
    }
    grant(ws)?;
    cancel.check()?;
    record(&tx, &plan)?;
    tx.commit()?;
    Ok(plan)
}

fn output_matches(plan: &Plan, cancel: &Cancel) -> bool {
    files::text(&plan.root, Path::new(&plan.output), cancel)
        .is_ok_and(|(_, text)| text == plan.sheet)
}

pub fn resolve(ws: &Workspace, mut plan: Plan, approve: bool, cancel: &Cancel) -> Result<Plan> {
    ensure!(
        plan.workspace == ws.id && plan.root == grant(ws)? && plan.revision == ws.revision,
        "Review permissions again"
    );
    let mut db = open(ws)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved_plan: String = tx.query_row(
        "SELECT checkpoint FROM claim_tasks WHERE operation=? AND state='awaiting approval'",
        [&plan.operation],
        |r| r.get(0),
    )?;
    ensure!(
        saved_plan == serde_json::to_string(&plan)? && plan.gaps.is_empty(),
        "Approval changed"
    );
    if !approve {
        plan.state = "cancelled".into();
        record(&tx, &plan)?;
        tx.commit()?;
        return Ok(plan);
    }
    ensure!(
        !plan.playbook || saved(&tx, &plan.root)?,
        "Playbook changed"
    );
    ensure!(
        scan(ws, plan.playbook, cancel)? == plan,
        "Receipts changed. Review again."
    );
    plan.state = "running".into();
    record(&tx, &plan)?;
    tx.commit()?;
    let result = files::save_new(&plan.root, &plan.output, plan.sheet.as_bytes(), || {
        cancel.check()?;
        grant(ws)?;
        let verified = scan(ws, plan.playbook, cancel)?;
        ensure!(
            verified.operation == plan.operation && verified.gaps.is_empty(),
            "Review the new receipts before saving"
        );
        Ok(())
    });
    match result {
        Ok(()) => {
            grant(ws)?;
            ensure!(output_matches(&plan, cancel), "Could not verify output");
            plan.state = "completed".into();
        }
        Err(error) => {
            plan.state = "failed".into();
            record(&db, &plan)?;
            return Err(error);
        }
    }
    record(&db, &plan)?;
    Ok(plan)
}
