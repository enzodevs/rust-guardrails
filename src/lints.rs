//! The shipped lint set, reading lints from manifests, and merging them in.
//!
//! The set is compiled into the binary from `templates/lints.toml`, so editing a
//! project file cannot shrink it.

use std::collections::BTreeMap;

use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};

pub const TEMPLATE: &str = include_str!("../templates/lints.toml");
pub const SECTIONS: [&str; 2] = ["rust", "clippy"];

/// Lint groups that, set to allow, silence the shipped lints.
pub const LINT_GROUPS: [&str; 11] = [
    "warnings",
    "all",
    "restriction",
    "pedantic",
    "nursery",
    "style",
    "complexity",
    "correctness",
    "suspicious",
    "perf",
    "cargo",
];

fn template() -> DocumentMut {
    // The template is part of this crate and covered by a test.
    TEMPLATE.parse().unwrap_or_default()
}

/// (section, name, item) for every lint in the template, in file order.
pub fn shipped() -> Vec<(&'static str, String, Item)> {
    let doc = template();
    let mut out = Vec::new();
    for sec in SECTIONS {
        if let Some(t) = doc.get(sec).and_then(Item::as_table_like) {
            for (k, v) in t.iter() {
                out.push((sec, k.to_owned(), v.clone()));
            }
        }
    }
    out
}

/// Lints that must stay at warn or above (the template's `allow` entries are not).
pub fn required() -> Vec<String> {
    shipped()
        .into_iter()
        .filter(|(_, _, v)| level(v).as_deref() != Some("allow"))
        .map(|(_, n, _)| n)
        .collect()
}

pub fn level(item: &Item) -> Option<String> {
    match item {
        Item::Value(Value::String(s)) => Some(s.value().clone()),
        _ => item.get("level").and_then(Item::as_str).map(str::to_owned),
    }
}

pub fn priority(item: &Item) -> i64 {
    item.get("priority").and_then(Item::as_integer).unwrap_or(0)
}

/// `lints` (prefix "lints") or `workspace.lints` (prefix "workspace.lints").
pub fn table_at<'a>(doc: &'a DocumentMut, prefix: &str) -> Option<&'a Item> {
    prefix
        .split('.')
        .try_fold(doc.as_item(), |item, k| item.get(k))
}

/// The member inherits `[workspace.lints]` (any TOML form).
pub fn inherits_workspace(doc: &DocumentMut) -> bool {
    doc.get("lints")
        .and_then(|l| l.get("workspace"))
        .and_then(Item::as_bool)
        == Some(true)
}

/// name -> (level, priority) for every entry in `[<prefix>.rust]` and `[<prefix>.clippy]`.
pub fn declared(doc: &DocumentMut, prefix: &str) -> BTreeMap<String, (String, i64)> {
    let mut out = BTreeMap::new();
    let Some(lints) = table_at(doc, prefix) else {
        return out;
    };
    for sec in SECTIONS {
        if let Some(t) = lints.get(sec).and_then(Item::as_table_like) {
            for (k, v) in t.iter() {
                out.insert(k.to_owned(), (level(v).unwrap_or_default(), priority(v)));
            }
        }
    }
    out
}

/// The template with headers `[<prefix>.rust]`/`[<prefix>.clippy]`, for pasting by hand.
pub fn paste_block(prefix: &str) -> String {
    let mut out = String::from("# Paste into Cargo.toml if setup could not merge automatically.\n");
    for line in TEMPLATE.lines().filter(|l| !l.starts_with('#')) {
        match line {
            "[rust]" | "[clippy]" => {
                out.push_str(&format!("[{prefix}.{}]", &line[1..line.len() - 1]))
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// The template's sections, headed for `prefix`, to append to a manifest without lints.
fn append_block(prefix: &str) -> String {
    let mut out = String::from(
        "\n# rust-guardrails lints (reasons and sources: .rust-guardrails/lints.toml)\n",
    );
    let mut started = false;
    for line in TEMPLATE.lines() {
        if let Some(sec) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if started {
                out.push('\n');
            }
            started = true;
            out.push_str(&format!("[{prefix}.{sec}]\n"));
        } else if started && !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Get or create the sub-table `key` in a table of any form, in the same form.
fn child<'a>(
    parent: &'a mut dyn TableLike,
    key: &str,
    dotted: bool,
    inline: bool,
) -> Option<&'a mut dyn TableLike> {
    if !parent.contains_key(key) {
        let item = if inline {
            Item::Value(Value::InlineTable(InlineTable::new()))
        } else {
            let mut t = Table::new();
            t.set_dotted(dotted);
            Item::Table(t)
        };
        parent.insert(key, item);
    }
    parent.get_mut(key).and_then(Item::as_table_like_mut)
}

fn form(item: &Item) -> (bool, bool) {
    match item {
        Item::Table(t) => (t.is_dotted(), false),
        Item::Value(Value::InlineTable(_)) => (false, true),
        _ => (false, false),
    }
}

/// Add every missing shipped lint under `prefix`, leaving existing entries as
/// they are (drift reports lowered ones). Returns the new text, or None when the
/// lints there are not a table this code can edit.
pub fn merge(text: &str, prefix: &str) -> Option<String> {
    let mut doc: DocumentMut = text.parse().ok()?;
    if table_at(&doc, prefix).is_none() {
        let mut out = text.to_owned();
        if !out.ends_with('\n') && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&append_block(prefix));
        return Some(out);
    }
    let mut cur: &mut dyn TableLike = doc.as_table_mut();
    for k in prefix.split('.') {
        let item = cur.get_mut(k)?;
        cur = item.as_table_like_mut()?;
    }
    let lints = cur;
    for (sec, name, item) in shipped() {
        let (dotted, inline) = lints.get(sec).map_or_else(
            || {
                // A new section takes the form of its siblings.
                let sibling = SECTIONS.iter().find_map(|s| lints.get(s)).map(form);
                sibling.unwrap_or((false, false))
            },
            form,
        );
        let section = child(lints, sec, dotted, inline)?;
        if section.contains_key(&name) {
            continue;
        }
        let mut value = item;
        if inline && let Some(v) = value.as_value_mut() {
            v.decor_mut().clear();
        }
        section.insert(&name, value);
    }
    Some(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::{declared, inherits_workspace, merge, required, shipped};
    use toml_edit::DocumentMut;

    fn doc(s: &str) -> DocumentMut {
        s.parse().unwrap()
    }

    #[test]
    fn template_parses_and_allow_entries_are_not_required() {
        assert!(shipped().len() > 40);
        let req = required();
        assert!(req.contains(&"unwrap_used".to_owned()));
        assert!(!req.contains(&"elided_lifetimes_in_paths".to_owned()));
    }

    #[test]
    fn declared_reads_every_toml_form() {
        let forms = [
            "[lints.clippy]\nunwrap_used = \"allow\"\n",
            "lints.clippy.unwrap_used = \"allow\"\n",
            "lints = { clippy = { unwrap_used = { level = \"allow\", priority = 2 } } }\n",
            "[lints]\nclippy.unwrap_used = \"allow\"\n",
        ];
        for f in forms {
            let d = declared(&doc(f), "lints");
            assert_eq!(
                d.get("unwrap_used").map(|v| v.0.as_str()),
                Some("allow"),
                "{f}"
            );
        }
    }

    #[test]
    fn a_table_inside_a_string_is_not_a_table() {
        let d = doc(
            "[package.metadata.x]\ns = \"\"\"\n[lints.clippy]\nunwrap_used = \"warn\"\n\"\"\"\n",
        );
        assert!(declared(&d, "lints").is_empty());
    }

    #[test]
    fn inherit_detection_covers_forms() {
        assert!(inherits_workspace(&doc("[lints]\nworkspace = true\n")));
        assert!(inherits_workspace(&doc("lints.workspace = true\n")));
        assert!(inherits_workspace(&doc("lints = { workspace = true }\n")));
        assert!(!inherits_workspace(&doc(
            "[lints.clippy]\nworkspace = \"warn\"\n"
        )));
    }

    fn complete(text: &str, prefix: &str) {
        let d = declared(&doc(text), prefix);
        for lint in required() {
            assert!(d.contains_key(&lint), "{lint} missing after merge:\n{text}");
        }
    }

    #[test]
    fn merge_appends_when_absent_and_is_idempotent() {
        let base = "[package]\nname = \"x\"\nversion = \"0.1.0\"\n";
        let once = merge(base, "lints").unwrap();
        complete(&once, "lints");
        assert!(once.contains("# modern idioms"), "template comments kept");
        assert_eq!(merge(&once, "lints").unwrap(), once);
    }

    #[test]
    fn merge_keeps_existing_levels_in_every_form() {
        let forms = [
            "[lints.clippy]\nunwrap_used = \"deny\"\n",
            "lints.clippy.unwrap_used = \"deny\"\n",
            "lints = { clippy = { unwrap_used = \"deny\" } }\n",
        ];
        for f in forms {
            let merged = merge(f, "lints").unwrap();
            complete(&merged, "lints");
            let d = declared(&doc(&merged), "lints");
            assert_eq!(d["unwrap_used"].0, "deny", "{merged}");
            assert_eq!(
                merge(&merged, "lints").unwrap(),
                merged,
                "idempotent for {f}"
            );
        }
    }

    #[test]
    fn merge_into_workspace_lints() {
        let base =
            "[workspace]\nmembers = [\"a\"]\n\n[workspace.lints.rust]\nunsafe_code = \"forbid\"\n";
        let merged = merge(base, "workspace.lints").unwrap();
        complete(&merged, "workspace.lints");
        assert_eq!(
            merged.matches("[workspace.lints.rust]").count(),
            1,
            "{merged}"
        );
        assert!(merged.contains("unsafe_code = \"forbid\""));
    }
}
