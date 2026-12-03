//! A first argument that is neither a file nor a command: say so, and point at the right command.
//!
//! `fetlar describe-format docx` would otherwise fall through to the converter, which complains about a
//! missing `-o <folder>` (two "inputs"). People and AI agents also try the names of the MCP tools on the
//! command line; those are mapped to their command-line equivalents.

use std::path::Path;

/// The commands of the command line.
const COMMANDS: [&str; 7] = ["write", "fill", "diff", "update", "index", "search", "mcp"];

/// MCP tool names (and their usual short forms) with the command that does the same.
const TOOLS: [(&str, &str); 14] = [
    ("describe_write_format", "fetlar write --format docx"),
    ("describe_format", "fetlar write --format docx"),
    ("read_office_file", "fetlar <file>"),
    ("describe_office_file", "fetlar <file>"),
    ("read", "fetlar <file>"),
    ("write_office_file", "fetlar write INPUT.json -o OUT"),
    ("compare_office_files", "fetlar diff OLD NEW"),
    ("compare", "fetlar diff OLD NEW"),
    (
        "fill_office_template",
        "fetlar fill TEMPLATE DATA.json -o OUT",
    ),
    ("search_office_files", "fetlar search WORDS"),
    ("index_status", "fetlar index status"),
    ("index_add_folder", "fetlar index add FOLDER"),
    ("index_list", "fetlar index list"),
    ("help", "fetlar --help"),
];

/// Number of single-character edits between two words.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Whether the argument looks like a command name: letters, digits, `-` and `_` only, so no extension and
/// no folder separator.
fn looks_like_command(arg: &str) -> bool {
    !arg.is_empty()
        && !arg.starts_with('-')
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The message for a first argument that is not a file and looks like a command name, or `None` when the
/// arguments are to be handled as files as usual. `rest` are the arguments after the first.
pub(crate) fn unknown_command(first: &str, rest: &[String]) -> Option<String> {
    if !looks_like_command(first) || Path::new(first).exists() {
        return None;
    }
    let name = first.to_ascii_lowercase().replace('-', "_");
    let head = format!("`{first}` is not a command or a file.");
    if let Some((_, cmd)) = TOOLS.iter().find(|(t, _)| *t == name) {
        let kind = rest.first().map(String::as_str);
        let cmd = match (*cmd, kind) {
            (
                "fetlar write --format docx",
                Some(k @ ("csv" | "tsv" | "xlsx" | "docx" | "template" | "all")),
            ) => format!("fetlar write --format {k}"),
            _ => (*cmd).to_string(),
        };
        return Some(format!("{head} The command line does this with `{cmd}`."));
    }
    let lower = first.to_ascii_lowercase();
    let limit = if lower.len() < 4 { 1 } else { 2 };
    let best = COMMANDS
        .iter()
        .map(|c| (distance(&lower, c), *c))
        .min_by_key(|(d, _)| *d)
        .filter(|(d, c)| *d <= limit || (lower.len() >= 2 && c.starts_with(&lower)));
    // Anything else is most likely a file that does not exist: leave it to the reader ("No such file").
    best.map(|(_, c)| format!("{head} Did you mean `fetlar {c}`?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(first: &str, rest: &[&str]) -> Option<String> {
        let rest: Vec<String> = rest.iter().map(|s| (*s).to_string()).collect();
        unknown_command(first, &rest)
    }

    #[test]
    fn tool_names_map_to_commands() {
        let m = msg("describe-format", &["xlsx"]).unwrap();
        assert!(m.contains("`fetlar write --format xlsx`"), "{m}");
        let m = msg("describe_write_format", &[]).unwrap();
        assert!(m.contains("fetlar write --format docx"), "{m}");
        assert!(msg("compare_office_files", &[])
            .unwrap()
            .contains("fetlar diff"));
        assert!(msg("fill_office_template", &[])
            .unwrap()
            .contains("fetlar fill"));
        assert!(msg("search_office_files", &[])
            .unwrap()
            .contains("fetlar search"));
        assert!(msg("read_office_file", &[])
            .unwrap()
            .contains("fetlar <file>"));
    }

    #[test]
    fn near_misses_suggest_the_closest_command() {
        assert!(msg("wirte", &[]).unwrap().contains("`fetlar write`"));
        assert!(msg("serach", &[]).unwrap().contains("`fetlar search`"));
        assert!(msg("upd", &[]).unwrap().contains("`fetlar update`"));
        // A missing file without an extension is reported as a missing file, not as a command.
        assert!(msg("zzzzzz", &[]).is_none());
        assert!(msg("Makefile", &[]).is_none());
        assert!(msg("notes", &[]).is_none());
    }

    #[test]
    fn files_and_paths_are_left_alone() {
        assert!(msg("report.docx", &[]).is_none());
        assert!(msg("dir/name", &[]).is_none());
        assert!(msg("-", &[]).is_none());
        assert!(msg("--help", &[]).is_none());
    }
}
