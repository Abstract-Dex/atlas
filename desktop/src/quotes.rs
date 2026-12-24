//! A small, deterministic contract for installed-cost offers. Amounts are whole INR.
//! Each quote has one subject and an explicit tax basis. Unknown clauses fail closed.
use crate::{
    files::{self, Cancel, Source},
    local::Workspace,
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Terms {
    pub choice: String,
    pub limit: u64,
    pub warning: u32,
    pub revisions: String,
    pub reason: String,
}

impl Terms {
    pub fn parse(text: &str) -> Result<Self> {
        let fields: Vec<_> = text.split('|').map(str::trim).collect();
        ensure!(
            fields.len() == 5 && !fields[4].is_empty() && text.len() <= 500,
            "Enter choice | INR limit | warning days | revision folder | reason"
        );
        let result = Self {
            choice: fields[0].into(),
            limit: amount(fields[1])?,
            warning: fields[2].parse()?,
            revisions: fields[3].into(),
            reason: fields[4].into(),
        };
        ensure!(
            matches!(result.choice.as_str(), "A" | "B" | "C")
                && result.limit > 0
                && result.warning <= 365,
            "Check choice, limit and warning days"
        );
        ensure!(
            !result.revisions.is_empty()
                && result
                    .revisions
                    .chars()
                    .all(|c| c.is_alphanumeric() || " -_".contains(c)),
            "Use one named revision subfolder"
        );
        Ok(result)
    }

    pub fn draft(&self) -> String {
        format!(
            "{} | {} | {} | {} | {}",
            self.choice, self.limit, self.warning, self.revisions, self.reason
        )
    }
}

fn amount(value: &str) -> Result<u64> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        "Expected whole INR without separators"
    );
    let n = value.parse()?;
    ensure!(n <= 1_000_000_000_000, "Amount exceeds supported range");
    Ok(n)
}

pub fn inr(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::from("₹");
    for (i, c) in digits.chars().enumerate() {
        let remaining = digits.len() - i;
        if i > 0 && remaining >= 3 && remaining % 2 == 1 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Offer {
    pub path: PathBuf,
    pub version: [u8; 32],
    pub contractor: String,
    pub revision: u32,
    base: u64,
    installation: u64,
    until: NaiveDate,
    pub scope: String,
    pub clauses: String,
}

impl Offer {
    fn parse(source: Source, text: &str) -> Result<Self> {
        let lines: Vec<_> = text.lines().collect();
        ensure!(
            lines.len() == 7,
            "Expected seven quote lines including letterhead"
        );
        let field = |index: usize, prefix: &str| {
            lines[index]
                .strip_prefix(prefix)
                .filter(|s| !s.trim().is_empty())
                .context("Missing or ambiguous clause")
        };
        let contractor = field(1, "Contractor: ")?;
        ensure!(
            matches!(contractor, "A" | "B" | "C"),
            "Confirm contractor identity"
        );
        let installation = match field(5, "Installation: ")? {
            "included" => 0,
            other => amount(
                other
                    .strip_prefix("INR ")
                    .context("Verify installation currency")?,
            )?,
        };
        Ok(Self {
            path: source.relative,
            version: source.version,
            contractor: contractor.into(),
            revision: field(2, "Revision: ")?.parse()?,
            scope: field(3, "Scope (tax included): ")?.to_string(),
            base: amount(field(4, "Base: INR ")?)?,
            installation,
            until: field(6, "Valid through: ")?.parse()?,
            clauses: lines[1..].join("\n"),
        })
    }

    pub fn total(&self) -> u64 {
        self.base + self.installation
    }
    fn status(&self, day: NaiveDate, terms: &Terms) -> &'static str {
        let remaining = (self.until - day).num_days();
        if remaining < 0 {
            "expired"
        } else if remaining <= i64::from(terms.warning) {
            "expiring"
        } else {
            "valid"
        }
    }

    pub fn describe(&self, day: NaiveDate, terms: &Terms) -> String {
        let over = self
            .total()
            .checked_sub(terms.limit)
            .filter(|n| *n > 0)
            .map(|n| format!(" · {} over budget", inr(n)))
            .unwrap_or_default();
        format!(
            "{} · {} + {} installation = {}{} · {} through {:?} {} · {} lines 5–7",
            self.contractor,
            inr(self.base),
            inr(self.installation),
            inr(self.total()),
            over,
            self.status(day, terms),
            self.until.weekday(),
            self.until,
            self.path.display()
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    pub terms: Terms,
    pub root: PathBuf,
    pub day: NaiveDate,
    pub offers: BTreeMap<String, Offer>,
    pub coverage: Vec<(PathBuf, [u8; 32])>,
}

impl Snapshot {
    pub fn changes(&self, baseline: &Self) -> Vec<String> {
        let mut changes = Vec::new();
        for (key, current) in &self.offers {
            let old = &baseline.offers[key];
            if (
                current.base,
                current.installation,
                current.until,
                current.status(self.day, &self.terms),
            ) != (
                old.base,
                old.installation,
                old.until,
                old.status(baseline.day, &baseline.terms),
            ) {
                changes.push(format!(
                    "{}:{}:{}:{}:{}",
                    key,
                    current.base,
                    current.installation,
                    current.until,
                    current.status(self.day, &self.terms)
                ));
            }
        }
        changes
    }
    pub fn best(&self) -> Option<&Offer> {
        self.offers
            .values()
            .filter(|q| q.until >= self.day && q.total() <= self.terms.limit)
            .min_by_key(|q| q.total())
    }
}

pub fn scan(ws: &Workspace, terms: Terms, day: NaiveDate, cancel: &Cancel) -> Result<Snapshot> {
    let root = ws.folder.as_ref().context("Grant the quote folder first")?;
    ws.authorize_read(root)?;
    let mut files: Vec<_> = ["A.txt", "B.txt", "C.txt"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    files.extend(files::entries(root, Path::new(&terms.revisions), 32)?);
    let mut offers = BTreeMap::<String, Offer>::new();
    let mut coverage = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, path) in files.iter().enumerate() {
        ensure!(
            path.extension().is_some_and(|ext| ext == "txt"),
            "Confirm unsupported revision {}",
            path.display()
        );
        ws.authorize_read(root)?;
        let (source, text) = files::text(root, path, cancel)
            .with_context(|| format!("Cannot read {}", path.display()))?;
        coverage.push((path.clone(), source.version));
        let quote = Offer::parse(source, &text)
            .with_context(|| format!("Check clauses in {}", path.display()))?;
        ensure!(
            index >= 3 || path == Path::new(&format!("{}.txt", quote.contractor)),
            "Confirm identity of {}",
            path.display()
        );
        let key = quote.contractor.clone();
        ensure!(
            seen.insert((key.clone(), quote.revision)),
            "Ambiguous revision in {}",
            path.display()
        );
        if offers
            .get(&key)
            .is_none_or(|old| old.revision < quote.revision)
        {
            offers.insert(key, quote);
        }
    }
    ensure!(
        offers.values().all(|q| q.scope == offers["A"].scope),
        "Verify scope before comparing quotes"
    );
    Ok(Snapshot {
        terms,
        root: root.clone(),
        day,
        offers,
        coverage,
    })
}
