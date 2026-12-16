//! The preset's reasoning choice, in each provider's terms.
//!
//! Providers and models differ a lot here: some think by default, some
//! can't stop, some take an effort level, others a token budget. Each
//! adapter asks this module what to send for the model in the request.

use serde_json::{Map, Value, json};
use shima_protocol::connections::ProviderKind;

use crate::Reasoning;

/// Share of the reply length a thinking budget gets, for models that take one.
fn budget_share(r: Reasoning) -> f64 {
    match r {
        Reasoning::Low => 0.1,
        Reasoning::Medium => 0.25,
        Reasoning::High => 0.5,
        _ => 0.95,
    }
}

fn budget(r: Reasoning, max_tokens: u32, min: u32, cap: u32) -> u32 {
    // Reply lengths are far below 2^52, so the float round trip is exact enough.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let share = (f64::from(max_tokens) * budget_share(r)) as u32;
    share.clamp(min, cap.max(min))
}

/// The `<major>.<minor>` that follows `prefix` in a model id, e.g. `4.6` in
/// `claude-opus-4-6` or `2.5` in `gemini-2.5-flash`. A date is not a minor.
fn version_after(id: &str, prefix: &str) -> Option<(u32, u32)> {
    let rest = &id[id.find(prefix)? + prefix.len()..];
    let mut parts = rest.split(['-', '.', '@', ':']);
    let major = parts.next().filter(|m| m.len() <= 2)?.parse().ok()?;
    let minor = parts.next().filter(|m| m.len() <= 2).and_then(|m| m.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

/// How a Claude model takes thinking settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claude {
    /// `{type: "enabled", budget_tokens}`; no thinking unless asked.
    Budget,
    Adaptive {
        /// Thinks unless told otherwise.
        on_by_default: bool,
        /// Hides its thoughts unless asked for a summary.
        hides_thoughts: bool,
        off: ClaudeOff,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaudeOff {
    Disabled,
    BetweenTools,
    /// Thinking can't be turned off: think as little as possible.
    LowEffort,
}

fn claude(model: &str) -> Claude {
    let id = model.to_ascii_lowercase();
    let newest = Claude::Adaptive { on_by_default: true, hides_thoughts: true, off: ClaudeOff::LowEffort };
    if id.contains("fable") || id.contains("mythos") {
        return newest;
    }
    let Some((family, version)) = ["opus", "sonnet", "haiku"]
        .into_iter()
        .find_map(|f| version_after(&id, &format!("{f}-")).map(|v| (f, v)))
    else {
        // Older ids put the version first (`claude-3-7-sonnet`); unknown ids are
        // most likely newer models.
        return if version_after(&id, "claude-").is_some() { Claude::Budget } else { newest };
    };
    let adaptive = if family == "haiku" { version >= (5, 0) } else { version >= (4, 6) };
    if !adaptive {
        return Claude::Budget;
    }
    let off = match family {
        "opus" if version >= (5, 5) => ClaudeOff::LowEffort,
        "sonnet" if version >= (5, 5) => ClaudeOff::BetweenTools,
        _ => ClaudeOff::Disabled,
    };
    Claude::Adaptive { on_by_default: version >= (5, 0), hides_thoughts: version >= (4, 7), off }
}

fn effort(r: Reasoning) -> &'static str {
    match r {
        Reasoning::Default | Reasoning::Off | Reasoning::Low => "low",
        Reasoning::Medium => "medium",
        Reasoning::High => "high",
        Reasoning::Max => "max",
    }
}

/// Add Anthropic's thinking settings to `body`, which already has
/// `max_tokens` and any sampling settings.
pub(crate) fn anthropic(body: &mut Map<String, Value>, model: &str, r: Reasoning, show: bool) {
    match claude(model) {
        Claude::Budget => {
            if matches!(r, Reasoning::Default | Reasoning::Off) {
                return;
            }
            let max = body.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
            let max = u32::try_from(max).unwrap_or(u32::MAX);
            let tokens = budget(r, max, 1024, u32::MAX);
            if tokens >= max {
                // The budget is part of the reply length: keep room for the reply.
                body.insert("max_tokens".into(), (tokens.saturating_add(max)).into());
            }
            body.insert("thinking".into(), json!({"type": "enabled", "budget_tokens": tokens}));
            // Thinking doesn't work with changed sampling.
            for key in ["temperature", "top_p", "top_k"] {
                body.remove(key);
            }
        }
        Claude::Adaptive { on_by_default, hides_thoughts, off } => {
            let mut adaptive = json!({"type": "adaptive"});
            if hides_thoughts {
                adaptive["display"] = (if show { "summarized" } else { "omitted" }).into();
            }
            let effort = match (r, off) {
                (Reasoning::Default, _) => {
                    if on_by_default && show && hides_thoughts {
                        body.insert("thinking".into(), adaptive);
                    }
                    return;
                }
                (Reasoning::Off, ClaudeOff::Disabled) => {
                    body.insert("thinking".into(), json!({"type": "disabled"}));
                    return;
                }
                (Reasoning::Off, ClaudeOff::BetweenTools) => {
                    body.insert("thinking".into(), json!({"type": "between_tools"}));
                    return;
                }
                _ => effort(r),
            };
            body.insert("thinking".into(), adaptive);
            body.insert("output_config".into(), json!({"effort": effort}));
        }
    }
}

/// Gemini's `thinkingConfig`, if anything should be sent.
pub(crate) fn gemini(model: &str, r: Reasoning, show: bool, max_tokens: Option<u32>) -> Option<Value> {
    let id = model.to_ascii_lowercase();
    if !id.starts_with("gemini") {
        return None;
    }
    // `gemini-flash-latest` and the like point at current models.
    let version = version_after(&id, "gemini-").unwrap_or((99, 0));
    if version < (2, 5) {
        return None;
    }
    let flash = id.contains("flash");
    let mut config = Map::new();
    if version >= (3, 0) {
        let level = match r {
            Reasoning::Default => None,
            Reasoning::Off => Some(if flash { "minimal" } else { "low" }),
            Reasoning::Low => Some("low"),
            Reasoning::Medium => Some(if flash { "medium" } else { "high" }),
            Reasoning::High | Reasoning::Max => Some("high"),
        };
        if let Some(level) = level {
            config.insert("thinkingLevel".into(), level.into());
        }
    } else {
        let pro = id.contains("pro");
        let min = if pro {
            128
        } else if id.contains("lite") {
            512
        } else {
            1
        };
        let cap = if pro { 32_768 } else { 24_576 };
        let tokens = match r {
            Reasoning::Default => None,
            // Pro can't stop thinking: as little as it allows.
            Reasoning::Off => Some(if pro { min } else { 0 }),
            _ => Some(budget(r, max_tokens.unwrap_or(8192), min, cap)),
        };
        if let Some(tokens) = tokens {
            config.insert("thinkingBudget".into(), tokens.into());
        }
    }
    if show && r != Reasoning::Off {
        config.insert("includeThoughts".into(), true.into());
    }
    (!config.is_empty()).then_some(Value::Object(config))
}

/// Fields for OpenAI-style requests.
pub(crate) fn openai(provider: ProviderKind, r: Reasoning, show: bool) -> Vec<(&'static str, Value)> {
    let level = |off: &'static str, max: &'static str| match r {
        Reasoning::Default => None,
        Reasoning::Off => Some(off),
        Reasoning::Low => Some("low"),
        Reasoning::Medium => Some("medium"),
        Reasoning::High => Some("high"),
        Reasoning::Max => Some(max),
    };
    match provider {
        ProviderKind::OpenAi => {
            level("none", "xhigh").map(|l| ("reasoning_effort", l.into())).into_iter().collect()
        }
        ProviderKind::Groq | ProviderKind::Custom => {
            level("none", "high").map(|l| ("reasoning_effort", l.into())).into_iter().collect()
        }
        ProviderKind::OpenRouter => {
            let mut reasoning = Map::new();
            if let Some(l) = level("none", "xhigh") {
                reasoning.insert("effort".into(), l.into());
            }
            if !show {
                reasoning.insert("exclude".into(), true.into());
            }
            if reasoning.is_empty() { Vec::new() } else { vec![("reasoning", Value::Object(reasoning))] }
        }
        ProviderKind::DeepSeek => match r {
            Reasoning::Default => Vec::new(),
            Reasoning::Off => vec![("thinking", json!({"type": "disabled"}))],
            _ => vec![("thinking", json!({"type": "enabled"}))],
        },
        ProviderKind::XAi => match r {
            Reasoning::Low | Reasoning::Medium => vec![("reasoning_effort", "low".into())],
            Reasoning::High | Reasoning::Max => vec![("reasoning_effort", "high".into())],
            _ => Vec::new(),
        },
        ProviderKind::Mistral | ProviderKind::Anthropic | ProviderKind::Gemini => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_models_by_generation() {
        assert_eq!(claude("claude-3-7-sonnet-20250219"), Claude::Budget);
        assert_eq!(claude("claude-sonnet-4-5-20250929"), Claude::Budget);
        assert_eq!(claude("claude-haiku-4-5"), Claude::Budget);
        assert_eq!(
            claude("claude-opus-4-6"),
            Claude::Adaptive { on_by_default: false, hides_thoughts: false, off: ClaudeOff::Disabled }
        );
        assert_eq!(
            claude("claude-sonnet-5-5"),
            Claude::Adaptive { on_by_default: true, hides_thoughts: true, off: ClaudeOff::BetweenTools }
        );
        assert_eq!(
            claude("claude-opus-5-5"),
            Claude::Adaptive { on_by_default: true, hides_thoughts: true, off: ClaudeOff::LowEffort }
        );
        assert_eq!(
            claude("claude-opus-5"),
            Claude::Adaptive { on_by_default: true, hides_thoughts: true, off: ClaudeOff::Disabled }
        );
        assert!(matches!(claude("claude-fable-5-2"), Claude::Adaptive { off: ClaudeOff::LowEffort, .. }));
    }

    #[test]
    fn claude_budget_makes_room_and_drops_sampling() {
        let mut body = Map::new();
        body.insert("max_tokens".into(), 1000.into());
        body.insert("temperature".into(), 0.7.into());
        anthropic(&mut body, "claude-3-7-sonnet-latest", Reasoning::Low, true);
        assert_eq!(body["thinking"], json!({"type": "enabled", "budget_tokens": 1024}));
        assert_eq!(body["max_tokens"], 2024);
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn claude_adaptive_effort_and_display() {
        let mut body = Map::new();
        anthropic(&mut body, "claude-opus-5-5", Reasoning::Max, true);
        assert_eq!(body["thinking"], json!({"type": "adaptive", "display": "summarized"}));
        assert_eq!(body["output_config"], json!({"effort": "max"}));
        let mut body = Map::new();
        anthropic(&mut body, "claude-opus-4-8", Reasoning::Off, true);
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
        let mut body = Map::new();
        anthropic(&mut body, "claude-opus-4-8", Reasoning::Default, true);
        assert!(body.is_empty(), "4.8 doesn't think by default");
    }

    #[test]
    fn gemini_levels_and_budgets() {
        assert_eq!(gemini("gemini-2.0-flash", Reasoning::High, true, None), None);
        assert_eq!(
            gemini("gemini-2.5-flash", Reasoning::Off, true, None),
            Some(json!({"thinkingBudget": 0}))
        );
        assert_eq!(
            gemini("gemini-2.5-pro", Reasoning::Medium, true, Some(4000)),
            Some(json!({"thinkingBudget": 1000, "includeThoughts": true}))
        );
        assert_eq!(
            gemini("gemini-3-pro-preview", Reasoning::Low, false, None),
            Some(json!({"thinkingLevel": "low"}))
        );
        assert_eq!(gemini("gemini-3-flash", Reasoning::Default, false, None), None);
    }

    #[test]
    fn openai_style_fields() {
        assert_eq!(
            openai(ProviderKind::OpenAi, Reasoning::Max, true),
            [("reasoning_effort", "xhigh".into())]
        );
        assert_eq!(
            openai(ProviderKind::OpenRouter, Reasoning::Default, false),
            [("reasoning", json!({"exclude": true}))]
        );
        assert!(openai(ProviderKind::Mistral, Reasoning::High, true).is_empty());
        assert_eq!(
            openai(ProviderKind::DeepSeek, Reasoning::Off, true),
            [("thinking", json!({"type": "disabled"}))]
        );
    }
}
