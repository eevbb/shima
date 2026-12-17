//! Ending a streamed reply where the model starts writing someone else's
//! line (`\nRen:`), in a chat with several characters. Done here rather
//! than with the provider's stop sequences, which some limit to a few.

/// Holds back text that may be the start of a mark until it's clear.
pub struct StopAt {
    marks: Vec<String>,
    held: String,
    stopped: bool,
}

impl StopAt {
    /// Stops at a new line starting with one of these names and a colon.
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let marks =
            names.into_iter().map(str::trim).filter(|n| !n.is_empty()).map(|n| format!("\n{n}:")).collect();
        Self { marks, held: String::new(), stopped: false }
    }

    /// The text to show for a new piece of the reply, and whether the reply
    /// ends here.
    pub fn push(&mut self, text: &str) -> (String, bool) {
        if self.stopped {
            return (String::new(), true);
        }
        if self.marks.is_empty() {
            return (text.to_owned(), false);
        }
        self.held.push_str(text);
        if let Some(at) = self.marks.iter().filter_map(|m| self.held.find(m.as_str())).min() {
            self.stopped = true;
            self.held.truncate(at);
            return (std::mem::take(&mut self.held), true);
        }
        // Keep back the longest end that could still become a mark.
        let keep = self
            .held
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| self.marks.iter().any(|m| m.starts_with(&self.held[i..])))
            .unwrap_or(self.held.len());
        let rest = self.held.split_off(keep);
        (std::mem::replace(&mut self.held, rest), false)
    }

    /// What's still held back, once the reply ends.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pieces: &[&str]) -> (String, bool) {
        let mut stop = StopAt::new(["Ren", "Mo"]);
        let mut out = String::new();
        for p in pieces {
            let (text, stopped) = stop.push(p);
            out.push_str(&text);
            if stopped {
                return (out, true);
            }
        }
        out.push_str(&stop.finish());
        (out, false)
    }

    #[test]
    fn stops_at_another_characters_line() {
        assert_eq!(run(&["Hi.\nR", "en: Yo"]), ("Hi.".into(), true));
        assert_eq!(run(&["Hi.", "\n", "Mo:", " ok"]), ("Hi.".into(), true));
    }

    #[test]
    fn leaves_everything_else() {
        assert_eq!(run(&["Hi.\nRe", "named: Rena"]), ("Hi.\nRenamed: Rena".into(), false));
        assert_eq!(run(&["Ren: talks", " to Mo: ok"]), ("Ren: talks to Mo: ok".into(), false));
        assert_eq!(run(&["Hi.\nRe"]), ("Hi.\nRe".into(), false));
        let mut none = StopAt::new([]);
        assert_eq!(none.push("a\nRen: b"), ("a\nRen: b".into(), false));
    }
}
