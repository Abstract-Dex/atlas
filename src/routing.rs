//! Routing policies: how a task type and a difficulty become a tier.
//!
//! The thresholds live in `routing_policies.toml`, compiled into the binary,
//! so they are readable in one place. Balanced is every workspace's default.

use std::{collections::HashMap, sync::OnceLock};

use serde::Deserialize;

use crate::{gateway::TaskType, pool::Tier};

/// A workspace's rule for turning a task type and difficulty into a tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutingPolicy {
    Cheapest,
    Balanced,
    BestQuality,
}

#[derive(Deserialize)]
struct Thresholds {
    small_below: f64,
    large_above: f64,
    #[serde(default)]
    floor: HashMap<String, String>,
}

fn policies() -> &'static HashMap<String, Thresholds> {
    static POLICIES: OnceLock<HashMap<String, Thresholds>> = OnceLock::new();
    POLICIES.get_or_init(|| toml::from_str(include_str!("routing_policies.toml")).expect("routing_policies.toml is valid"))
}

impl RoutingPolicy {
    /// Every policy, in the order Settings lists them.
    pub const ALL: [RoutingPolicy; 3] = [RoutingPolicy::Cheapest, RoutingPolicy::Balanced, RoutingPolicy::BestQuality];

    /// The name stored on the workspace and used in the policy file.
    pub fn as_str(self) -> &'static str {
        match self {
            RoutingPolicy::Cheapest => "cheapest",
            RoutingPolicy::Balanced => "balanced",
            RoutingPolicy::BestQuality => "best_quality",
        }
    }

    /// The label Settings shows.
    pub fn label(&self) -> &'static str {
        match self {
            RoutingPolicy::Cheapest => "Cheapest",
            RoutingPolicy::Balanced => "Balanced",
            RoutingPolicy::BestQuality => "Best quality",
        }
    }

    /// Parses a stored or submitted policy name.
    pub fn parse(name: &str) -> Option<RoutingPolicy> {
        RoutingPolicy::ALL.into_iter().find(|p| p.as_str() == name)
    }

    /// The tier this policy sends a task of this difficulty to.
    pub fn tier(self, task_type: TaskType, difficulty: f64) -> Tier {
        let policy = &policies()[self.as_str()];
        let by_difficulty = if difficulty < policy.small_below {
            Tier::Small
        } else if difficulty > policy.large_above {
            Tier::Large
        } else {
            Tier::Medium
        };
        let floor = policy.floor.get(task_type.as_str()).and_then(|t| Tier::parse(t)).unwrap_or(Tier::Small);
        by_difficulty.max(floor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RoutingPolicy::*;
    use TaskType::*;

    #[test]
    fn balanced_splits_at_point_four_and_point_seven_five() {
        assert_eq!(Balanced.tier(Chat, 0.39), Tier::Small);
        assert_eq!(Balanced.tier(Chat, 0.4), Tier::Medium);
        assert_eq!(Balanced.tier(Chat, 0.75), Tier::Medium);
        assert_eq!(Balanced.tier(Chat, 0.76), Tier::Large);
    }

    #[test]
    fn cheapest_stays_small_unless_a_floor_raises_it() {
        assert_eq!(Cheapest.tier(Chat, 0.6), Tier::Small);
        assert_eq!(Cheapest.tier(Chat, 1.0), Tier::Medium);
        assert_eq!(Cheapest.tier(Code, 0.1), Tier::Medium);
    }

    #[test]
    fn best_quality_never_goes_below_medium() {
        assert_eq!(BestQuality.tier(Chat, 0.0), Tier::Medium);
        assert_eq!(BestQuality.tier(Summarize, 0.41), Tier::Large);
    }
}
