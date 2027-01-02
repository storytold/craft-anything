//! The cost meter: USD per million tokens by model, overridable in settings.

use crate::config::Price;
use crate::model::{TurnResult, Usage};
use std::collections::BTreeMap;

const fn p(input: f64, output: f64, cache_read: f64) -> Price {
    Price { input_per_mtok: input, output_per_mtok: output, cache_read_per_mtok: Some(cache_read), cache_write_per_mtok: None }
}

/// Built-in prices that do not require the OpenAI billing endpoint.
pub fn builtin(model: &str) -> Option<Price> {
    let m = model.rsplit('/').next().unwrap_or(model);
    Some(match m {
        // Anthropic API rates (checked 2026-10; Opus 5.6 2026-12-22).
        "claude-opus-5-6" => p(4.0, 20.0, 0.20),
        "claude-opus-5-5" => p(4.0, 20.0, 0.20),
        "claude-sonnet-5-5" => p(2.0, 10.0, 0.20),
        "claude-haiku-5-5" => p(0.10, 0.50, 0.01),
        "claude-fable-5-1" => p(10.0, 50.0, 0.25),
        "claude-opus-5" => p(5.0, 25.0, 0.50),
        "claude-sonnet-5" => p(2.0, 10.0, 0.20),
        // OpenRouter's list price (checked 2026-11-03).
        "kimi-k3.1-pro" => p(2.0, 10.0, 0.20),
        _ => return None,
    })
}

const GPT_5_ALIAS: &str = "gpt-5";
const GPT_5_SNAPSHOT: &str = "gpt-5-2025-08-07";

/// A documented snapshot the first-party endpoint may report for a requested alias.
/// https://developers.openai.com/api/docs/models/gpt-5
pub(crate) fn openai_snapshot(requested: &str, openai_standard: bool) -> Option<&'static str> {
    (openai_standard && requested == GPT_5_ALIAS).then_some(GPT_5_SNAPSHOT)
}

/// OpenAI Standard text-token rates (checked 2026-12-27). Without a reported token
/// count, reserve at the higher rate: an estimate cannot rule out crossing the tier.
fn openai_builtin(model: &str, input_tokens: Option<u64>) -> Option<Price> {
    let tiered = |input, output, cache_read| {
        if input_tokens.is_none_or(|n| n > 272_000) { p(input * 2.0, output * 1.5, cache_read * 2.0) } else { p(input, output, cache_read) }
    };
    Some(match model {
        GPT_5_ALIAS | GPT_5_SNAPSHOT => p(1.25, 10.0, 0.125),
        // https://developers.openai.com/api/docs/pricing.md
        "gpt-6.3-astra" | "gpt-6.2-astra" => tiered(8.0, 40.0, 0.40),
        "gpt-6.2-sol" | "gpt-6.1-sol" => tiered(2.0, 10.0, 0.10),
        "gpt-6.1-terra" => tiered(1.0, 5.0, 0.05),
        "gpt-6-luna" => tiered(0.10, 0.50, 0.01),
        _ => return None,
    })
}

pub(crate) fn for_request(model: &str, input_tokens: Option<u64>, overrides: &BTreeMap<String, Price>, openai_standard: bool) -> Option<Price> {
    overrides.get(model).copied().or_else(|| builtin_for_endpoint(model, input_tokens, openai_standard))
}

fn builtin_for_endpoint(model: &str, input_tokens: Option<u64>, openai_standard: bool) -> Option<Price> {
    builtin(model).or_else(|| if openai_standard { openai_builtin(model, input_tokens) } else { None })
}

/// Cost of one turn's usage without first-party OpenAI billing context.
/// Local models cost nothing. An unknown price returns `None`.
pub fn cost(model: &str, usage: &Usage, overrides: &BTreeMap<String, Price>, local: bool) -> Option<f64> {
    if local { Some(0.0) } else { reported_cost(model, model, usage, overrides, false) }
}

pub(crate) fn turn_cost(requested: &str, turn: &TurnResult, overrides: &BTreeMap<String, Price>, local: bool, openai_standard: bool) -> Option<f64> {
    if local {
        return Some(0.0);
    }
    if turn.usage_incomplete {
        return None;
    }
    reported_cost(requested, &turn.model, &turn.usage, overrides, openai_standard)
}

fn reported_cost(requested: &str, model: &str, usage: &Usage, overrides: &BTreeMap<String, Price>, openai_standard: bool) -> Option<f64> {
    let total_input = usage.input_tokens.saturating_add(usage.cache_read_tokens).saturating_add(usage.cache_write_tokens);
    let alias_override = (openai_snapshot(requested, openai_standard) == Some(model)).then(|| overrides.get(requested)).flatten();
    let price = overrides.get(model).or(alias_override).copied().or_else(|| builtin_for_endpoint(model, Some(total_input), openai_standard))?;
    let per = |tokens: u64, rate: f64| tokens as f64 * rate / 1_000_000.0;
    let read = price.cache_read_per_mtok.unwrap_or(price.input_per_mtok * 0.1);
    let write = price.cache_write_per_mtok.unwrap_or(price.input_per_mtok * 1.25);
    Some(
        per(usage.input_tokens, price.input_per_mtok)
            + per(usage.output_tokens, price.output_per_mtok)
            + per(usage.cache_read_tokens, read)
            + per(usage.cache_write_tokens, write),
    )
}

/// Running totals for a conversation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meter {
    pub usage: Usage,
    pub cost_usd: f64,
    /// False once any turn had an unknown cost.
    pub cost_known: bool,
    turns: u64,
}

impl Meter {
    pub fn add(&mut self, usage: Usage, cost: Option<f64>) {
        if self.turns == 0 {
            self.cost_known = true;
        }
        self.turns += 1;
        self.usage.add(usage);
        match cost {
            Some(c) => self.cost_usd += c,
            None => self.cost_known = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_math() {
        let u = Usage { input_tokens: 1_000_000, output_tokens: 100_000, cache_read_tokens: 1_000_000, cache_write_tokens: 0 };
        let c = cost("claude-opus-5-5", &u, &BTreeMap::new(), false).unwrap();
        assert!((c - (4.0 + 2.0 + 0.2)).abs() < 1e-9, "{c}");
        assert_eq!(cost("anthropic/claude-sonnet-5-5", &Usage { output_tokens: 1_000_000, ..Default::default() }, &BTreeMap::new(), false), Some(10.0));
        assert_eq!(cost("mystery", &u, &BTreeMap::new(), false), None);
        // Kimi K3.1 Pro through OpenRouter is priced by its model id.
        let k = cost("moonshotai/kimi-k3.1-pro", &Usage { input_tokens: 1_000_000, output_tokens: 1_000_000, ..Default::default() }, &BTreeMap::new(), false)
            .unwrap();
        assert!((k - (2.0 + 10.0)).abs() < 1e-9, "{k}");
        assert_eq!(cost("mystery", &u, &BTreeMap::new(), true), Some(0.0));
        let mut o = BTreeMap::new();
        o.insert("mystery".into(), Price { input_per_mtok: 1.0, output_per_mtok: 1.0, cache_read_per_mtok: None, cache_write_per_mtok: None });
        let w = Usage { cache_write_tokens: 1_000_000, ..Default::default() };
        assert_eq!(cost("mystery", &w, &o, false), Some(1.25));
        let mut m = Meter::default();
        m.add(u, Some(1.0));
        m.add(u, None);
        assert!(!m.cost_known);
        assert_eq!(m.usage.input_tokens, 2_000_000);
    }
}
