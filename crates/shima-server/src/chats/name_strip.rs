//! Removing the character's name from the start of a streamed reply, which
//! models trained on chat logs like to write (`Aki: Hello!`).

/// Holds back the start of a reply until it's clear whether it begins
/// with `Name:`.
pub struct NameStrip {
    prefix: String,
    held: String,
    decided: bool,
}

impl NameStrip {
    pub fn new(name: &str, on: bool) -> Self {
        let name = name.trim();
        Self { prefix: format!("{name}:"), held: String::new(), decided: !on || name.is_empty() }
    }

    /// The text to show for a new piece of the reply.
    pub fn push(&mut self, text: &str) -> String {
        if self.decided {
            return text.to_owned();
        }
        self.held.push_str(text);
        let start = self.held.trim_start();
        if let Some(rest) = start.strip_prefix(&self.prefix) {
            let rest = rest.trim_start().to_owned();
            self.decided = true;
            self.held.clear();
            rest
        } else if self.prefix.starts_with(start) {
            String::new()
        } else {
            self.finish()
        }
    }

    /// What's still held back, once the reply ends.
    pub fn finish(&mut self) -> String {
        self.decided = true;
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(on: bool, pieces: &[&str]) -> String {
        let mut strip = NameStrip::new("Aki", on);
        let mut out: String = pieces.iter().map(|p| strip.push(p)).collect();
        out.push_str(&strip.finish());
        out
    }

    #[test]
    fn strips_a_leading_name_split_across_pieces() {
        assert_eq!(run(true, &["\nA", "ki", ": Hello", " there"]), "Hello there");
        // The space after the name may come in a later piece; the reply is trimmed when saved.
        assert_eq!(run(true, &["Aki:", " ", "Hi"]), " Hi");
    }

    #[test]
    fn leaves_other_replies_alone() {
        assert_eq!(run(true, &["Ak", "ira waves. Aki: no"]), "Akira waves. Aki: no");
        assert_eq!(run(true, &["Ak"]), "Ak");
        assert_eq!(run(false, &["Aki: Hi"]), "Aki: Hi");
    }
}
