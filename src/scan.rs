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

/// Lines that turn lints off for clippy:
/// - `allow(..)`/`expect(..)` of a silencer anywhere: attributes, `cfg_attr`, and
///   macro input that a macro may turn into an attribute;
/// - an inner `#![allow(..)]`/`#![expect(..)]` of a shipped lint (module-wide;
///   clippy's `allow_attributes` does not see inner attributes);
/// - a `cfg`/`cfg_attr` predicate, `cfg_select!` or `cfg_match!` on `clippy`.
///
/// Err when the file does not tokenize.
pub fn offending_lines(src: &str, shipped: &[String]) -> Result<Vec<usize>, String> {
    // rustc ignores a leading shebang line; the tokenizer would not.
    let src = match src.strip_prefix("#!") {
        Some(rest) if !rest.trim_start().starts_with('[') => &src[src.find('\n').unwrap_or(src.len())..],
        _ => src,
    };
    let ts = TokenStream::from_str(src).map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    walk(ts, shipped, &mut lines);
    lines.sort_unstable();
    lines.dedup();
    Ok(lines)
}

/// Lines with an `ast-grep-ignore` suppression comment.
pub fn ast_grep_ignores(src: &str) -> Vec<usize> {
    src.lines().enumerate().filter(|(_, l)| l.contains("ast-grep-ignore")).map(|(i, _)| i + 1).collect()
}

fn walk(ts: TokenStream, shipped: &[String], lines: &mut Vec<usize>) {
    let tokens: Vec<TokenTree> = ts.into_iter().collect();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                let inner = matches!(tokens.get(i + 1), Some(TokenTree::Punct(b)) if b.as_char() == '!');
                if inner
                    && let Some(TokenTree::Group(g)) = tokens.get(i + 2)
                    && g.delimiter() == Delimiter::Bracket
                    && inner_allows_shipped(&g.stream().into_iter().collect::<Vec<_>>(), shipped)
                {
                    lines.push(p.span().start().line);
                }
            }
            TokenTree::Ident(id) => {
                let name = ident(t).unwrap_or_default();
                let line = id.span().start().line;
                let next = tokens.get(i + 1);
                let offends = match name.as_str() {
                    "allow" | "expect" => paren(next).is_some_and(|args| lists_silencer(&args)),
                    "cfg" | "cfg_attr" => paren(next).is_some_and(|args| mentions_clippy(&args)),
                    "cfg_select" | "cfg_match" => {
                        matches!(next, Some(TokenTree::Punct(b)) if b.as_char() == '!')
                            && tokens.get(i + 2).is_some_and(|g| mentions_clippy(std::slice::from_ref(g)))
                    }
                    _ => false,
                };
                if offends {
                    lines.push(line);
                }
            }
            TokenTree::Group(g) => walk(g.stream(), shipped, lines),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

fn lists_silencer(args: &[TokenTree]) -> bool {
    split_commas(args).iter().filter_map(|item| path_of(item)).any(|p| SILENCERS.contains(&p.as_str()))
}

/// `allow(..)`/`expect(..)` naming a shipped lint (`clippy::unwrap_used` or `unsafe_code`).
fn inner_allows_shipped(body: &[TokenTree], shipped: &[String]) -> bool {
    let is_allow = body.first().and_then(ident).is_some_and(|n| n == "allow" || n == "expect");
    is_allow
        && paren(body.get(1)).is_some_and(|args| {
            split_commas(&args).iter().filter_map(|item| path_of(item)).any(|p| {
                let name = p.strip_prefix("clippy::").unwrap_or(&p);
                shipped.iter().any(|s| s == name)
            })
        })
}

fn ident(t: &TokenTree) -> Option<String> {
    match t {
        TokenTree::Ident(i) => {
            let s = i.to_string();
            Some(s.strip_prefix("r#").map_or_else(|| s.clone(), str::to_owned))
        }
        _ => None,
    }
}

fn paren(t: Option<&TokenTree>) -> Option<Vec<TokenTree>> {
    match t {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => Some(g.stream().into_iter().collect()),
        _ => None,
    }
}

/// Split a token list at top-level commas.
fn split_commas(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    tokens.split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ',')).filter(|s| !s.is_empty()).collect()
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

#[cfg(test)]
mod tests {
    use super::offending_lines;

    fn hits(src: &str) -> Vec<usize> {
        offending_lines(src, &["unwrap_used".to_owned(), "unsafe_code".to_owned()]).unwrap()
    }

    #[test]
    fn catches_every_layout() {
        assert_eq!(hits("#![allow(warnings)]\nfn a() {}\n"), [1]);
        assert_eq!(hits("#![allow(dead_code, warnings)]\n"), [1]);
        assert_eq!(hits("fn a() {}\n#![allow(\n    dead_code,\n    clippy::allow_attributes,\n)]\n"), [2]);
        assert_eq!(hits("#[expect(clippy :: pedantic, reason = \"x\")]\nfn a() {}\n"), [1]);
        assert_eq!(hits("#[cfg(not(clippy))]\nfn hidden() {}\n"), [1]);
        assert_eq!(hits("#[cfg(all(not(clippy), unix))]\nfn hidden() {}\n"), [1]);
        assert_eq!(hits("#[cfg_attr(clippy, allow(clippy::unwrap_used))]\nfn a() {}\n"), [1]);
        assert_eq!(hits("#[cfg_attr(test, allow(warnings))]\nmod t {}\n"), [1]);
        assert_eq!(hits("mod m {\n    #![allow(r#warnings)]\n}\n"), [2]);
        assert_eq!(hits("macro_rules! m { () => { #[allow(warnings)] fn x() {} } }\n"), [1]);
    }

    #[test]
    fn catches_macro_built_attributes_and_module_wide_allows() {
        let src = "macro_rules! quiet { ($m:meta, $($i:item)*) => { $( #[$m] $i )* } }\n\
                   quiet! { allow(warnings, clippy::restriction), pub fn u() {} }\n";
        assert_eq!(hits(src), [2]);
        assert_eq!(hits("#![allow(clippy::unwrap_used, reason = \"x\")]\n"), [1]);
        assert_eq!(hits("mod m {\n    #![expect(unsafe_code, reason = \"ffi\")]\n}\n"), [2]);
        assert_eq!(hits("fn f() { cfg_select! { clippy => { 1 } _ => { 2 } } }\n"), [1]);
        assert_eq!(hits("#!/usr/bin/env cargo \"\n#![allow(warnings)]\n"), [2]);
    }

    #[test]
    fn outer_expect_of_a_shipped_lint_is_the_documented_exception() {
        assert!(hits("#[expect(clippy::unwrap_used, reason = \"checked\")]\nfn a() {}\n").is_empty());
        assert!(hits("fn f() -> bool { cfg!(clippy) }\n").is_empty());
    }

    #[test]
    fn ignores_comments_strings_and_ordinary_attributes() {
        assert!(hits("// never #![allow(warnings)] or cfg(not(clippy))\nfn a() {}\n").is_empty());
        assert!(hits("/* #![allow(warnings)] */\nconst S: &str = \"#![allow(warnings)]\";\n").is_empty());
        assert!(hits("/// Do not write `#[allow(warnings)]`.\nfn a() {}\n").is_empty());
        assert!(hits("#[expect(clippy::unwrap_used, reason = \"checked above\")]\nfn a() {}\n").is_empty());
        assert!(hits("#[cfg(test)]\n#[derive(Debug)]\nstruct S;\n").is_empty());
        assert!(hits("const R: &str = r#\"#[cfg(not(clippy))]\"#;\n").is_empty());
    }

    #[test]
    fn untokenizable_source_is_an_error() {
        assert!(offending_lines("fn a() { \"unterminated }\n", &[]).is_err());
    }
}
