//! Token counting. The model's own tokenizer where shima has one (OpenAI's,
//! with the `tiktoken` feature: the server), else an estimate. As in
//! SillyTavern, the tokenizer is picked from the model's name ("best
//! match"); other providers' tokenizers aren't public or aren't bundled, so
//! their counts are estimates.

pub use shima_protocol::presets::Tokenizer;

/// UTF-8 bytes per token in the estimate (SillyTavern's figure).
const BYTES_PER_TOKEN: f64 = 3.35;

/// Model names (after any `vendor/`) that start with these use o200k.
const O200K: [&str; 9] = ["gpt-4o", "chatgpt-4o", "gpt-4.1", "gpt-4.5", "gpt-5", "gpt-oss", "o1", "o3", "o4"];

/// The tokenizer for a model id, e.g. `gpt-4o-mini` or `openai/gpt-4.1`.
pub fn best_match(model: &str) -> Tokenizer {
    let model = model.to_lowercase();
    let name = model.rsplit('/').next().unwrap_or(&model);
    if O200K.iter().any(|p| name.starts_with(p)) {
        Tokenizer::O200k
    } else if name.starts_with("gpt-4") || name.starts_with("gpt-3.5") {
        Tokenizer::Cl100k
    } else {
        Tokenizer::Estimate
    }
}

/// Tokens in `text`.
pub fn count(tokenizer: Tokenizer, text: &str) -> usize {
    match tokenizer {
        #[cfg(feature = "tiktoken")]
        Tokenizer::O200k => tiktoken_rs::o200k_base_singleton().count_ordinary(text),
        #[cfg(feature = "tiktoken")]
        Tokenizer::Cl100k => tiktoken_rs::cl100k_base_singleton().count_ordinary(text),
        _ => estimate(text),
    }
}

/// The estimate: about 3.35 bytes per token.
pub fn estimate(text: &str) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let tokens = (text.len() as f64 / BYTES_PER_TOKEN).ceil() as usize;
    tokens
}

/// What each message adds besides its text (its role and separators): 3
/// in OpenAI's chat format.
pub const MESSAGE_OVERHEAD: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_by_model_name() {
        assert_eq!(best_match("gpt-4o-mini"), Tokenizer::O200k);
        assert_eq!(best_match("openai/gpt-4.1"), Tokenizer::O200k);
        assert_eq!(best_match("o3-mini"), Tokenizer::O200k);
        assert_eq!(best_match("GPT-5"), Tokenizer::O200k);
        assert_eq!(best_match("gpt-4-turbo"), Tokenizer::Cl100k);
        assert_eq!(best_match("gpt-3.5-turbo"), Tokenizer::Cl100k);
        assert_eq!(best_match("claude-opus-5-5"), Tokenizer::Estimate);
        assert_eq!(best_match("anthropic/claude-sonnet-5-5"), Tokenizer::Estimate);
        assert_eq!(best_match("llama-3.3-70b"), Tokenizer::Estimate);
    }

    #[test]
    fn estimates_by_bytes() {
        assert_eq!(estimate(""), 0);
        assert_eq!(estimate("abc"), 1);
        assert_eq!(estimate(&"a".repeat(335)), 100);
        // Non-Latin text has more bytes per character, and more tokens.
        assert_eq!(estimate("日本語"), 3);
    }

    #[cfg(feature = "tiktoken")]
    #[test]
    fn counts_with_openai_tokenizers() {
        assert_eq!(count(Tokenizer::O200k, "Hello, world!"), 4);
        assert_eq!(count(Tokenizer::Cl100k, "Hello, world!"), 4);
    }
}
