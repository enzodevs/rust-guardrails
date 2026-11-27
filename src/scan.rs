//! Source attributes that switch lints off for clippy.
//!
//! Files are tokenized (comments and strings never match), and each attribute is
//! read as tokens, so layout, line breaks and list order do not matter.

use std::str::FromStr as _;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// Paths that, allowed or expected, silence the shipped lints wholesale.
const SILENCERS: [&str; 12] = [
    "warnings",
    "clippy::all",
    "clippy::restriction",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::style",
    "clippy::complexity",
    "clippy::correctness",
    "clippy::suspicious",
    "clippy::perf",
    "clippy::allow_attributes",
    "clippy::allow_attributes_without_reason",
];

/// Lines of attributes that turn lints off: `allow`/`expect` of a silencer
/// (also inside `cfg_attr`), or any `cfg`/`cfg_attr` predicate on `clippy`.
/// Err when the file does not tokenize.
pub fn offending_lines(src: &str) -> Result<Vec<usize>, String> {
    let ts = TokenStream::from_str(src).map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    walk(ts, &mut lines);
    lines.sort_unstable();
    lines.dedup();
    Ok(lines)
}

fn walk(ts: TokenStream, lines: &mut Vec<usize>) {
    let tokens: Vec<TokenTree> = ts.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        if let TokenTree::Punct(p) = &tokens[i]
            && p.as_char() == '#'
        {
            let mut j = i + 1;
            if matches!(tokens.get(j), Some(TokenTree::Punct(b)) if b.as_char() == '!') {
                j += 1;
            }
            if let Some(TokenTree::Group(g)) = tokens.get(j)
                && g.delimiter() == Delimiter::Bracket
            {
                let body: Vec<TokenTree> = g.stream().into_iter().collect();
                if attr_offends(&body) {
                    lines.push(p.span().start().line);
                }
                i = j + 1;
                continue;
            }
        }
        if let TokenTree::Group(g) = &tokens[i] {
            walk(g.stream(), lines);
        }
        i += 1;
    }
}

fn ident(t: &TokenTree) -> Option<String> {
    match t {
        TokenTree::Ident(i) => {
            let s = i.to_string();
            Some(
                s.strip_prefix("r#")
                    .map_or_else(|| s.clone(), str::to_owned),
            )
        }
        _ => None,
    }
}

fn paren(t: Option<&TokenTree>) -> Option<Vec<TokenTree>> {
    match t {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
            Some(g.stream().into_iter().collect())
        }
        _ => None,
    }
}

/// Split a token list at top-level commas.
fn split_commas(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    tokens
        .split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','))
        .filter(|s| !s.is_empty())
        .collect()
}

/// `clippy :: all` -> "clippy::all"; None when the item is not a plain path.
fn path_of(item: &[TokenTree]) -> Option<String> {
    let mut out = String::new();
    for t in item {
        match t {
            TokenTree::Ident(_) => out.push_str(&ident(t)?),
            TokenTree::Punct(p) if p.as_char() == ':' => out.push(':'),
            _ => return None,
        }
    }
    Some(out)
}

fn mentions_clippy(tokens: &[TokenTree]) -> bool {
    tokens.iter().any(|t| match t {
        TokenTree::Ident(_) => ident(t).as_deref() == Some("clippy"),
        TokenTree::Group(g) => mentions_clippy(&g.stream().into_iter().collect::<Vec<_>>()),
        _ => false,
    })
}

fn attr_offends(body: &[TokenTree]) -> bool {
    let Some(name) = body.first().and_then(ident) else {
        return false;
    };
    let Some(args) = paren(body.get(1)) else {
        return false;
    };
    match name.as_str() {
        "allow" | "expect" => split_commas(&args)
            .iter()
            .filter_map(|item| path_of(item))
            .any(|p| SILENCERS.contains(&p.as_str())),
        "cfg" => mentions_clippy(&args),
        "cfg_attr" => {
            let parts = split_commas(&args);
            let Some((pred, attrs)) = parts.split_first() else {
                return false;
            };
            mentions_clippy(pred) || attrs.iter().any(|a| attr_offends(a))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::offending_lines;

    fn hits(src: &str) -> Vec<usize> {
        offending_lines(src).unwrap()
    }

    #[test]
    fn catches_every_layout() {
        assert_eq!(hits("#![allow(warnings)]\nfn a() {}\n"), [1]);
        assert_eq!(hits("#![allow(dead_code, warnings)]\n"), [1]);
        assert_eq!(
            hits("fn a() {}\n#![allow(\n    dead_code,\n    clippy::allow_attributes,\n)]\n"),
            [2]
        );
        assert_eq!(
            hits("#[expect(clippy :: pedantic, reason = \"x\")]\nfn a() {}\n"),
            [1]
        );
        assert_eq!(hits("#[cfg(not(clippy))]\nfn hidden() {}\n"), [1]);
        assert_eq!(
            hits("#[cfg(all(not(clippy), unix))]\nfn hidden() {}\n"),
            [1]
        );
        assert_eq!(
            hits("#[cfg_attr(clippy, allow(clippy::unwrap_used))]\nfn a() {}\n"),
            [1]
        );
        assert_eq!(hits("#[cfg_attr(test, allow(warnings))]\nmod t {}\n"), [1]);
        assert_eq!(hits("mod m {\n    #![allow(r#warnings)]\n}\n"), [2]);
        assert_eq!(
            hits("macro_rules! m { () => { #[allow(warnings)] fn x() {} } }\n"),
            [1]
        );
    }

    #[test]
    fn ignores_comments_strings_and_ordinary_attributes() {
        assert!(hits("// never #![allow(warnings)] or cfg(not(clippy))\nfn a() {}\n").is_empty());
        assert!(
            hits("/* #![allow(warnings)] */\nconst S: &str = \"#![allow(warnings)]\";\n")
                .is_empty()
        );
        assert!(hits("/// Do not write `#[allow(warnings)]`.\nfn a() {}\n").is_empty());
        assert!(
            hits("#[expect(clippy::unwrap_used, reason = \"checked above\")]\nfn a() {}\n")
                .is_empty()
        );
        assert!(hits("#[cfg(test)]\n#[derive(Debug)]\nstruct S;\n").is_empty());
        assert!(hits("const R: &str = r#\"#[cfg(not(clippy))]\"#;\n").is_empty());
    }

    #[test]
    fn untokenizable_source_is_an_error() {
        assert!(offending_lines("fn a() { \"unterminated }\n").is_err());
    }
}
