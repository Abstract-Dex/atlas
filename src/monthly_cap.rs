//! The monthly cap: the most a workspace may spend on model calls in a month.
//!
//! Months are calendar months in UTC. Spend is the sum of this month's
//! ledger entries. The Decision Gateway checks it before every call, so spend
//! can pass the cap by at most one call. A new workspace has no cap.

use anyhow::Result;
use chrono::{DateTime, Datelike, TimeZone, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

/// The message every refused call carries.
pub const REACHED: &str = "Monthly cap reached: raise it in Settings";

/// Share of the cap at which the console warns.
const WARN_AT: Decimal = Decimal::from_parts(8, 0, 0, false, 1);

/// This month's spend against the cap.
#[derive(Clone, Debug)]
pub struct Spend {
    pub month_to_date: Decimal,
    pub cap: Option<Decimal>,
}

impl Spend {
    /// Whether the next call must be refused.
    pub fn reached(&self) -> bool {
        self.cap.is_some_and(|cap| self.month_to_date >= cap)
    }

    /// The share of the cap spent, in percent, once it reaches 80%.
    pub fn warning(&self) -> Option<u32> {
        let cap = self.cap.filter(|cap| !cap.is_zero())?;
        let share = self.month_to_date / cap;
        (share >= WARN_AT).then(|| (share * Decimal::ONE_HUNDRED).floor().try_into().unwrap_or(u32::MAX))
    }
}

/// The first instant of `now`'s calendar month in UTC.
pub fn month_start(now: DateTime<Utc>) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0).single().expect("the 1st at midnight exists")
}

/// The workspace's spend this month and its cap.
pub async fn spend(db: &PgPool, workspace_id: Uuid) -> Result<Spend> {
    let row = sqlx::query!(
        r#"SELECT w.monthly_cap,
                  (SELECT COALESCE(SUM(cost), 0) FROM ledger_entries
                   WHERE workspace_id = w.id AND created_at >= $2) AS "month_to_date!"
           FROM workspaces w WHERE w.id = $1"#,
        workspace_id,
        month_start(Utc::now())
    )
    .fetch_one(db)
    .await?;
    Ok(Spend { month_to_date: row.month_to_date, cap: row.monthly_cap })
}

/// Sets the cap, or removes it with `None`.
pub async fn set(db: &PgPool, workspace_id: Uuid, cap: Option<Decimal>) -> Result<()> {
    sqlx::query!("UPDATE workspaces SET monthly_cap = $2 WHERE id = $1", workspace_id, cap).execute(db).await?;
    Ok(())
}

/// Records a call the gateway refused, for the Routing tab.
pub async fn record_refusal(db: &PgPool, workspace_id: Uuid, kind: &str, agent_role: &str, detail: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO refusals (workspace_id, kind, agent_role, detail) VALUES ($1, $2, $3, $4)",
        workspace_id,
        kind,
        agent_role,
        detail
    )
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_month_starts_at_midnight_utc_on_the_first() {
        let late = Utc.with_ymd_and_hms(2026, 3, 31, 23, 59, 59).unwrap();
        assert_eq!(month_start(late), Utc.with_ymd_and_hms(2026, 3, 1, 0, 0, 0).unwrap());
        let first = Utc.with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap();
        assert_eq!(month_start(first), first);
    }

    #[test]
    fn warns_from_eighty_percent_and_refuses_at_the_cap() {
        let spend = |spent: i64, cap: Option<i64>| Spend { month_to_date: spent.into(), cap: cap.map(Into::into) };
        assert_eq!(spend(79, Some(100)).warning(), None);
        assert_eq!(spend(80, Some(100)).warning(), Some(80));
        assert!(!spend(99, Some(100)).reached());
        assert!(spend(100, Some(100)).reached());
        assert!(!spend(1_000_000, None).reached());
        assert_eq!(spend(1_000_000, None).warning(), None);
    }
}
