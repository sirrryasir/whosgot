//! Terminal events into app events, and tab completion for the filter line.

use crossterm::event::Event as Term;

use crate::app::Event;

pub fn from_terminal(e: Term) -> Option<Event> {
    match e {
        Term::Key(k) => Some(Event::Key(k)),
        Term::Mouse(m) => Some(Event::Mouse(m)),
        Term::Resize(w, h) => Some(Event::Resize(w, h)),
        Term::FocusGained => Some(Event::Focus(true)),
        Term::FocusLost => Some(Event::Focus(false)),
        _ => None,
    }
}

const KEYS: [&str; 12] = [
    "project:",
    "app:",
    "origin:",
    "user:",
    "container:",
    "pid:",
    "proto:",
    "bind:",
    "cat:",
    "is:",
    "up>",
    "idle>",
];

const FLAGS: [&str; 10] = [
    "stale",
    "idle",
    "active",
    "exposed",
    "orphaned",
    "container",
    "restricted",
    "mine",
    "hidden",
    "leased",
];

/// Completes the last token of the filter line: keys first, then known values after a colon.
/// With several matches it extends to their common prefix.
pub fn complete(text: &str, known: &dyn Fn(&str) -> Vec<String>) -> String {
    let start = text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let (head, tok) = text.split_at(start);
    let neg = tok.strip_prefix(['-', '!']).map_or("", |_| &tok[..1]);
    let body = &tok[neg.len()..];
    let candidates: Vec<String> = match body.split_once([':', '=']) {
        None => KEYS.iter().map(|k| (*k).to_string()).collect(),
        Some(("is", _)) => FLAGS.iter().map(|f| format!("is:{f}")).collect(),
        Some((key, _)) => known(key)
            .into_iter()
            .map(|v| format!("{key}:{v}"))
            .collect(),
    };
    let lower = body.to_lowercase();
    let hits: Vec<&String> = candidates
        .iter()
        .filter(|c| c.to_lowercase().starts_with(&lower))
        .collect();
    let Some(first) = hits.first() else {
        return text.to_string();
    };
    let common = hits.iter().fold((*first).clone(), |acc, h| {
        acc.chars()
            .zip(h.chars())
            .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
            .map(|(a, _)| a)
            .collect()
    });
    format!("{head}{neg}{common}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_keys_flags_and_values() {
        let known = |k: &str| {
            if k == "origin" {
                vec!["claude-code".into(), "compose".into()]
            } else {
                vec![]
            }
        };
        assert_eq!(complete("proj", &known), "project:");
        assert_eq!(complete("shop is:st", &known), "shop is:stale");
        assert_eq!(complete("origin:cl", &known), "origin:claude-code");
        assert_eq!(complete("origin:c", &known), "origin:c");
        assert_eq!(complete("-is:ex", &known), "-is:exposed");
        assert_eq!(complete("zzz", &known), "zzz");
    }
}
