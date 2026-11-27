//! TOON encoder (spec v4.4) for what rust-guardrails prints: primitives (§7),
//! inline primitive arrays and empty arrays (§9.1), tabular arrays (§9.3).

/// One primitive value.
#[derive(Clone, Debug)]
pub enum Cell {
    S(String),
    N(u64),
}

impl From<&str> for Cell {
    fn from(s: &str) -> Self {
        Self::S(s.to_owned())
    }
}
impl From<String> for Cell {
    fn from(s: String) -> Self {
        Self::S(s)
    }
}
impl From<&String> for Cell {
    fn from(s: &String) -> Self {
        Self::S(s.clone())
    }
}
impl From<u64> for Cell {
    fn from(n: u64) -> Self {
        Self::N(n)
    }
}
impl From<usize> for Cell {
    fn from(n: usize) -> Self {
        Self::N(u64::try_from(n).unwrap_or(u64::MAX))
    }
}

fn is_numeric_like(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let digits = |i: &mut usize| {
        let start = *i;
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i > start
    };
    if !digits(&mut i) {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if !digits(&mut i) {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len()
}

/// §7.2: quote when empty, padded, a keyword, numeric-like, holding structural
/// characters, controls or the comma delimiter, or starting with "-" or "#".
fn needs_quotes(s: &str) -> bool {
    s.is_empty()
        || s.starts_with([' ', '\t'])
        || s.ends_with([' ', '\t'])
        || matches!(s, "true" | "false" | "null")
        || is_numeric_like(s)
        || s.chars()
            .any(|c| matches!(c, ':' | '"' | '\\' | '[' | ']' | '{' | '}' | ',') || c < ' ')
        || s.starts_with(['-', '#'])
}

/// Encode one string value.
pub fn string(s: &str) -> String {
    if !needs_quotes(s) {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn cell(c: &Cell) -> String {
    match c {
        Cell::S(s) => string(s),
        Cell::N(n) => n.to_string(),
    }
}

/// A TOON document built line by line.
#[derive(Default)]
pub struct Doc(String);

impl Doc {
    fn line(&mut self, line: &str) {
        self.0.push_str(line);
        self.0.push('\n');
    }

    pub fn kv(&mut self, key: &str, value: impl Into<Cell>) -> &mut Self {
        self.line(&format!("{key}: {}", cell(&value.into())));
        self
    }

    /// `key[N]: a,b` or `key: []`.
    pub fn list(&mut self, key: &str, items: &[String]) -> &mut Self {
        if items.is_empty() {
            self.line(&format!("{key}: []"));
        } else {
            let joined: Vec<String> = items.iter().map(|s| string(s)).collect();
            self.line(&format!("{key}[{}]: {}", items.len(), joined.join(",")));
        }
        self
    }

    /// `key[N]{f1,f2}:` plus one indented row per entry, or `key: []`.
    pub fn table(&mut self, key: &str, fields: &[&str], rows: &[Vec<Cell>]) -> &mut Self {
        if rows.is_empty() {
            self.line(&format!("{key}: []"));
            return self;
        }
        self.line(&format!("{key}[{}]{{{}}}:", rows.len(), fields.join(",")));
        for row in rows {
            let cells: Vec<String> = row.iter().map(cell).collect();
            self.line(&format!("  {}", cells.join(",")));
        }
        self
    }

    /// `help[N]{hint}:` rows; nothing when there are no hints.
    pub fn hints(&mut self, hints: &[String]) -> &mut Self {
        if hints.is_empty() {
            return self;
        }
        let rows: Vec<Vec<Cell>> = hints.iter().map(|h| vec![Cell::from(h)]).collect();
        self.table("help", &["hint"], &rows)
    }

    pub fn finish(self) -> String {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Doc, string};

    #[test]
    fn quoting_follows_the_spec() {
        let cases = [
            ("plain text", "plain text"),
            ("", "\"\""),
            (" lead", "\" lead\""),
            ("trail\t", "\"trail\\t\""),
            ("true", "\"true\""),
            ("null", "\"null\""),
            ("42", "\"42\""),
            ("-3.5", "\"-3.5\""),
            ("1e-6", "\"1e-6\""),
            ("1.", "1."),
            ("v1.2.3", "v1.2.3"),
            ("-flag", "\"-flag\""),
            ("#tag", "\"#tag\""),
            ("a,b", "\"a,b\""),
            ("a:b", "\"a:b\""),
            ("[x]", "\"[x]\""),
            ("say \"hi\"", "\"say \\\"hi\\\"\""),
            ("a\u{1}b", "\"a\\u0001b\""),
            ("ação", "ação"),
            ("src/main.rs", "src/main.rs"),
        ];
        for (input, want) in cases {
            assert_eq!(string(input), want, "input {input:?}");
        }
    }

    #[test]
    fn empty_collections_are_key_brackets() {
        let mut d = Doc::default();
        d.list("generated", &[])
            .table("findings", &["a"], &[])
            .hints(&[]);
        assert_eq!(d.finish(), "generated: []\nfindings: []\n");
    }

    #[test]
    fn tables_quote_cells_and_keep_numbers_bare() {
        let mut d = Doc::default();
        d.table(
            "findings",
            &["lint", "line", "message"],
            &[vec![
                Cell::from("unwrap_used"),
                Cell::from(3_u64),
                Cell::from("used `unwrap()`, here"),
            ]],
        );
        assert_eq!(
            d.finish(),
            "findings[1]{lint,line,message}:\n  unwrap_used,3,\"used `unwrap()`, here\"\n"
        );
    }
}
