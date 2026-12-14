//! A workspace's pool and its tiers.
//!
//! The pool is the subset of the catalog a workspace has chosen, and the only
//! models any of its calls may use. Its available models are sorted by price
//! and split into thirds, small, medium and large, unless the user pins a
//! model to a tier. Routing to an empty tier moves up to the next tier that
//! has a model, and only moves down when nothing above has one.

use std::fmt;

use anyhow::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::catalog::Model;

/// A band of pool models by cost and capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Small,
    Medium,
    Large,
}

impl Tier {
    /// Every tier, cheapest first.
    pub const ALL: [Tier; 3] = [Tier::Small, Tier::Medium, Tier::Large];

    /// The name stored in the database and shown in the console.
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Small => "small",
            Tier::Medium => "medium",
            Tier::Large => "large",
        }
    }

    /// Parses a stored or submitted tier name.
    pub fn parse(name: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.as_str() == name)
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A pool model with its pin and the tier it resolved to (`None` while unavailable).
#[derive(Clone, Debug)]
pub struct PoolModel {
    pub model: Model,
    pub pin: Option<Tier>,
    pub tier: Option<Tier>,
}

impl PoolModel {
    /// Whether the user pinned this model to `tier`.
    pub fn is_pinned(&self, tier: &Tier) -> bool {
        self.pin == Some(*tier)
    }
}

/// A workspace's pool, with tiers assigned.
#[derive(Clone, Debug)]
pub struct Pool {
    pub models: Vec<PoolModel>,
}

/// What a call needs from its model; the gateway filters the pool by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub tools: bool,
    pub vision: bool,
    /// Tokens the request needs to fit in the context window.
    pub context: i32,
}

impl Needs {
    /// Whether `model` meets these needs.
    pub fn met_by(&self, model: &Model) -> bool {
        (!self.tools || model.tools) && (!self.vision || model.vision) && model.context_length >= self.context
    }
}

/// Why a model cannot pin a turn.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PinRefused {
    #[error("{0} is not in this workspace's pool. Use \"auto\" or a pool model.")]
    NotInPool(String),
    #[error("{0} is no longer available from OpenRouter. Use \"auto\" or another pool model.")]
    Unavailable(String),
    #[error("{0} does not support tool calls, which every answer needs. Use \"auto\" or a pool model with tool support.")]
    NoTools(String),
}

/// Why a pool could not be saved.
#[derive(Debug, PartialEq, Eq)]
pub enum PoolRefused {
    NoToolModel,
}

impl fmt::Display for PoolRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PoolRefused::NoToolModel => f.write_str("A pool needs at least one model that can call tools."),
        }
    }
}

impl Pool {
    /// Loads the workspace's pool and assigns tiers.
    pub async fn load(db: &PgPool, workspace_id: Uuid) -> Result<Pool> {
        let rows = sqlx::query!(
            "SELECT c.id, c.name, c.prompt_price, c.completion_price, c.context_length, c.tools, c.vision,
                    c.expiration_date, c.listed, p.tier_pin
             FROM pool_models p JOIN catalog_models c ON c.id = p.model_id
             WHERE p.workspace_id = $1 ORDER BY c.name",
            workspace_id
        )
        .fetch_all(db)
        .await?;
        let models = rows
            .into_iter()
            .map(|r| PoolModel {
                pin: r.tier_pin.as_deref().and_then(Tier::parse),
                tier: None,
                model: Model {
                    id: r.id,
                    name: r.name,
                    prompt_price: r.prompt_price,
                    completion_price: r.completion_price,
                    context_length: r.context_length,
                    tools: r.tools,
                    vision: r.vision,
                    expiration_date: r.expiration_date,
                    listed: r.listed,
                },
            })
            .collect();
        Ok(Pool::new(models))
    }

    /// Builds a pool from its models, assigning tiers.
    pub fn new(mut models: Vec<PoolModel>) -> Pool {
        assign_tiers(&mut models);
        Pool { models }
    }

    /// Whether any available model accepts images, which figure captioning needs.
    pub fn has_vision(&self) -> bool {
        self.models.iter().any(|m| m.model.vision && m.model.available())
    }

    /// Whether some pool model is no longer offered or has expired.
    pub fn has_unavailable(&self) -> bool {
        self.models.iter().any(|m| m.tier.is_none())
    }

    /// The tier a request for `wanted` lands in: itself if it has a model, else the next one up, else down.
    pub fn resolve(&self, wanted: Tier) -> Option<Tier> {
        let has = |tier: Tier| self.models.iter().any(|m| m.tier == Some(tier));
        let up = Tier::ALL.into_iter().filter(|t| *t >= wanted);
        let down = Tier::ALL.into_iter().rev().filter(|t| *t < wanted);
        up.chain(down).find(|t| has(*t))
    }

    /// The cheapest model that meets `needs` in the tier `wanted` resolves to, moving up
    /// (then down) past tiers with no such model. `None` when no pool model meets `needs`.
    pub fn pick(&self, wanted: Tier, needs: Needs) -> Option<&PoolModel> {
        let in_tier = |tier: Tier| self.models.iter().filter(move |m| m.tier == Some(tier) && needs.met_by(&m.model));
        let up = Tier::ALL.into_iter().filter(|t| *t >= wanted);
        let down = Tier::ALL.into_iter().rev().filter(|t| *t < wanted);
        up.chain(down)
            .find_map(|tier| in_tier(tier).min_by(|a, b| a.model.price().total_cmp(&b.model.price())))
    }

    /// Where a call goes after a provider error: the cheapest untried model that meets
    /// `needs` in `tier`, else in the tiers above it. Never a model outside the pool.
    pub fn fallback(&self, tier: Tier, needs: Needs, tried: &[String]) -> Option<&PoolModel> {
        Tier::ALL.into_iter().filter(|t| *t >= tier).find_map(|t| self.cheapest(t, needs, tried))
    }

    /// Where a call goes after repeated invalid output: the cheapest untried model
    /// that meets `needs` in a tier above `tier`.
    pub fn escalation(&self, tier: Tier, needs: Needs, tried: &[String]) -> Option<&PoolModel> {
        Tier::ALL.into_iter().filter(|t| *t > tier).find_map(|t| self.cheapest(t, needs, tried))
    }

    /// The pool model a turn may be pinned to by the override. Every turn's agents call tools,
    /// so a model without tool support is refused up front rather than failing mid-turn.
    pub fn pinnable(&self, id: &str) -> Result<&PoolModel, PinRefused> {
        let Some(model) = self.models.iter().find(|m| m.model.id == id) else {
            return Err(PinRefused::NotInPool(id.into()));
        };
        if model.tier.is_none() {
            return Err(PinRefused::Unavailable(id.into()));
        }
        if !model.model.tools {
            return Err(PinRefused::NoTools(id.into()));
        }
        Ok(model)
    }

    fn cheapest(&self, tier: Tier, needs: Needs, tried: &[String]) -> Option<&PoolModel> {
        self.models
            .iter()
            .filter(|m| m.tier == Some(tier) && needs.met_by(&m.model) && !tried.contains(&m.model.id))
            .min_by(|a, b| a.model.price().total_cmp(&b.model.price()))
    }
}

/// Sorts available models by price into thirds, anchored at the top so a small
/// pool fills large first; a pin overrides the automatic tier.
fn assign_tiers(models: &mut [PoolModel]) {
    let mut ranked: Vec<usize> = (0..models.len()).filter(|&i| models[i].model.available()).collect();
    ranked.sort_by(|&a, &b| {
        let (a, b) = (&models[a].model, &models[b].model);
        a.price().total_cmp(&b.price()).then_with(|| a.id.cmp(&b.id))
    });
    let n = ranked.len();
    for (rank, &i) in ranked.iter().enumerate() {
        let from_top = (n - 1 - rank) * 3 / n;
        models[i].tier = Some(models[i].pin.unwrap_or(Tier::ALL[2 - from_top]));
    }
}

/// Replaces the workspace's pool with `model_ids`, keeping pins on models that stay.
/// Refuses, writing nothing, when no chosen model is available and can call tools.
pub async fn replace(conn: &mut PgConnection, workspace_id: Uuid, model_ids: &[String]) -> Result<Result<(), PoolRefused>> {
    let usable = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM catalog_models
               WHERE id = ANY($1) AND tools AND listed AND (expiration_date IS NULL OR expiration_date > current_date)
           ) AS "usable!""#,
        model_ids
    )
    .fetch_one(&mut *conn)
    .await?;
    if !usable {
        return Ok(Err(PoolRefused::NoToolModel));
    }
    sqlx::query!("DELETE FROM pool_models WHERE workspace_id = $1 AND model_id <> ALL($2)", workspace_id, model_ids)
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "INSERT INTO pool_models (workspace_id, model_id)
         SELECT $1, id FROM catalog_models WHERE id = ANY($2) ON CONFLICT DO NOTHING",
        workspace_id,
        model_ids
    )
    .execute(&mut *conn)
    .await?;
    Ok(Ok(()))
}

/// Pins a pool model to a tier, or clears the pin with `None`.
pub async fn pin(db: &PgPool, workspace_id: Uuid, model_id: &str, tier: Option<Tier>) -> Result<()> {
    sqlx::query!(
        "UPDATE pool_models SET tier_pin = $3 WHERE workspace_id = $1 AND model_id = $2",
        workspace_id,
        model_id,
        tier.map(Tier::as_str)
    )
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, price: f64, pin: Option<Tier>) -> PoolModel {
        PoolModel {
            model: Model {
                id: id.into(),
                name: id.into(),
                prompt_price: price,
                completion_price: 0.0,
                context_length: 100_000,
                tools: true,
                vision: false,
                expiration_date: None,
                listed: true,
            },
            pin,
            tier: None,
        }
    }

    fn tiers(pool: &Pool) -> Vec<(&str, Option<Tier>)> {
        pool.models.iter().map(|m| (m.model.id.as_str(), m.tier)).collect()
    }

    #[test]
    fn splits_by_price_into_thirds() {
        let pool = Pool::new(vec![
            model("f", 6.0, None),
            model("a", 1.0, None),
            model("c", 3.0, None),
            model("b", 2.0, None),
            model("e", 5.0, None),
            model("d", 4.0, None),
        ]);
        use Tier::*;
        let expected = [("f", Large), ("a", Small), ("c", Medium), ("b", Small), ("e", Large), ("d", Medium)];
        assert_eq!(tiers(&pool), expected.map(|(id, t)| (id, Some(t))));
    }

    #[test]
    fn a_pin_overrides_the_price_tier() {
        let pool = Pool::new(vec![model("cheap", 1.0, Some(Tier::Large)), model("mid", 2.0, None), model("dear", 3.0, None)]);
        assert_eq!(tiers(&pool), [("cheap", Some(Tier::Large)), ("mid", Some(Tier::Medium)), ("dear", Some(Tier::Large))]);
        assert_eq!(pool.resolve(Tier::Small), Some(Tier::Medium));
    }

    #[test]
    fn small_pools_fill_from_the_top_and_resolve_every_tier_upwards() {
        let one = Pool::new(vec![model("only", 1.0, None)]);
        assert_eq!(tiers(&one), [("only", Some(Tier::Large))]);
        assert!(Tier::ALL.iter().all(|t| one.resolve(*t) == Some(Tier::Large)));

        let two = Pool::new(vec![model("cheap", 1.0, None), model("dear", 2.0, None)]);
        assert_eq!(tiers(&two), [("cheap", Some(Tier::Medium)), ("dear", Some(Tier::Large))]);
        assert_eq!(two.resolve(Tier::Small), Some(Tier::Medium));
    }

    #[test]
    fn an_empty_top_tier_resolves_downwards() {
        let pool = Pool::new(vec![model("only", 1.0, Some(Tier::Small))]);
        assert_eq!(pool.resolve(Tier::Large), Some(Tier::Small));
    }

    #[test]
    fn pick_skips_models_that_miss_a_need() {
        let mut no_tools = model("no-tools", 2.0, None);
        no_tools.model.tools = false;
        let pool = Pool::new(vec![model("cheap", 1.0, None), no_tools, model("dear", 3.0, None)]);
        let needs = Needs { tools: true, ..Needs::default() };
        assert_eq!(pool.pick(Tier::Medium, Needs::default()).unwrap().model.id, "no-tools");
        assert_eq!(pool.pick(Tier::Medium, needs).unwrap().model.id, "dear");
        assert!(pool.pick(Tier::Small, Needs { vision: true, ..Needs::default() }).is_none());
    }

    #[test]
    fn fallback_stays_in_the_tier_then_moves_up_and_escalation_moves_up() {
        let pool = Pool::new(vec![
            model("small", 1.0, None),
            model("medium-a", 2.0, None),
            model("medium-b", 3.0, Some(Tier::Medium)),
            model("large", 4.0, None),
        ]);
        let id = |m: Option<&PoolModel>| m.map(|m| m.model.id.clone());
        let tried = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none = Needs::default();
        assert_eq!(id(pool.fallback(Tier::Medium, none, &tried(&["medium-a"]))), Some("medium-b".into()));
        assert_eq!(id(pool.fallback(Tier::Medium, none, &tried(&["medium-a", "medium-b"]))), Some("large".into()));
        assert_eq!(id(pool.fallback(Tier::Large, none, &tried(&["large"]))), None, "never back down, never outside the pool");
        assert_eq!(id(pool.escalation(Tier::Small, none, &tried(&["small"]))), Some("medium-a".into()));
        assert_eq!(id(pool.escalation(Tier::Large, none, &tried(&["large"]))), None);
    }

    #[test]
    fn unavailable_models_get_no_tier() {
        let mut gone = model("gone", 1.0, None);
        gone.model.listed = false;
        let pool = Pool::new(vec![gone, model("here", 2.0, None)]);
        assert_eq!(tiers(&pool), [("gone", None), ("here", Some(Tier::Large))]);
        assert!(pool.has_unavailable());
    }
}
