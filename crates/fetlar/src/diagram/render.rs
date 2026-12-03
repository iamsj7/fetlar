//! The text form of a diagram (spec 6.4): numbered steps and links, with symbols and numbers only.

use crate::model::{Diagram, Role};

/// One line per step.
pub(crate) fn lines(d: &Diagram, _rtl: bool) -> Vec<String> {
    d.nodes
        .iter()
        .map(|n| {
            let targets: Vec<String> = d
                .edges
                .iter()
                .filter(|e| e.from == n.id)
                .map(|e| match &e.label {
                    Some(l) => format!("{l}: {}", e.to),
                    None => e.to.to_string(),
                })
                .collect();
            let mark = if n.role == Role::Decision {
                "\u{25c7} "
            } else {
                ""
            };
            let tail = if targets.is_empty() {
                String::new()
            } else {
                format!(" \u{2192} {}", targets.join(" \u{b7} "))
            };
            format!("{}. {mark}{}{tail}", n.id, n.text)
        })
        .collect()
}
