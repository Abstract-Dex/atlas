//! Asking Jev, TypeSafe's decision model, how to route a call.
//!
//! One request to OpenRouter's Decisions API asks two typed questions: a
//! Choice of task type and a Score of difficulty over five ordered levels.
//! The score is a probability-weighted level index, scaled here to 0..1.
//! Jev sees only the agent's instruction and the latest user message, each
//! cut to a fixed length, and never passage or web text.

use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result, anyhow};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::TaskType;

/// How much of the instruction and of the user message Jev sees, in characters.
pub const MAX_CHARS: usize = 2000;
/// How long routing waits for Jev before falling back to rules.
const TIMEOUT: Duration = Duration::from_secs(5);

const DIFFICULTY_LEVELS: [&str; 5] = [
    "Trivial: a greeting, thanks, or a one-line lookup.",
    "Easy: a direct question with a short factual answer.",
    "Moderate: needs a few facts combined or a short explanation.",
    "Hard: needs careful reasoning across several sources or steps.",
    "Very hard: expert, multi-step analysis where mistakes are costly.",
];

/// Jev's answer, and what OpenRouter charged for it.
#[derive(Debug, Clone)]
pub struct Answer {
    pub task_type: TaskType,
    pub probability: f64,
    pub difficulty: f64,
    pub model: String,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub cost: Decimal,
}

/// The two questions, with only the instruction and message Jev may see.
pub fn request_body(model: &str, instruction: &str, message: &str) -> Value {
    let text = format!("Agent instruction:\n{}\n\nUser message:\n{}", cut(instruction), cut(message));
    json!({
        "model": model,
        "state": { "text": text },
        "questions": {
            "task": {
                "type": "choice",
                "instructions": "Which kind of work does this agent run need to do?",
                "criteria": {
                    "summarize": "Make a shorter version of a text or conversation.",
                    "extract": "Find and pull specific facts or passages out of documents.",
                    "reason": "Plan, analyse or decide, working through steps.",
                    "code": "Write, read or change program code.",
                    "chat": "Write a conversational answer for the user.",
                    "caption": "Describe what an image shows."
                }
            },
            "difficulty": {
                "type": "score",
                "instructions": "How difficult is this work for a language model?",
                "criteria": DIFFICULTY_LEVELS
            }
        }
    })
}

/// Asks Jev; any failure, timeout or unreadable answer is an error, and the caller routes by rules.
pub async fn ask(http: &reqwest::Client, decisions_url: &str, key: &str, body: &Value) -> Result<Answer> {
    let response = http.post(decisions_url).bearer_auth(key).timeout(TIMEOUT).json(body).send().await?;
    let response: Value = response.error_for_status()?.json().await?;
    let task = &response["answers"]["task"];
    let choice = task["choice"].as_str().context("no task choice")?;
    let task_type = TaskType::parse(choice).ok_or_else(|| anyhow!("unknown task type {choice}"))?;
    let score = response["answers"]["difficulty"]["score"].as_f64().context("no difficulty score")?;
    let usage = &response["usage"];
    Ok(Answer {
        task_type,
        probability: task["probabilities"][choice].as_f64().unwrap_or(0.0),
        difficulty: (score / (DIFFICULTY_LEVELS.len() - 1) as f64).clamp(0.0, 1.0),
        model: response["model"].as_str().unwrap_or(body["model"].as_str().unwrap_or_default()).to_string(),
        input_tokens: usage["input_tokens"].as_i64().unwrap_or(0) as i32,
        output_tokens: usage["output_tokens"].as_i64().unwrap_or(0) as i32,
        cost: usage.get("cost").and_then(|c| Decimal::from_str(&c.to_string()).ok()).unwrap_or_default(),
    })
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_CHARS).collect()
}
