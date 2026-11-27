//! `.rust-guardrails/config.toml`: mode, generated globs, ratcheted lints, exceptions.

use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, Item};

use crate::util::{Fail, Res, write_through};

pub const TEMPLATE: &str = include_str!("../templates/config.toml");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Audit,
    Enforce,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "audit" => Some(Self::Audit),
            "enforce" => Some(Self::Enforce),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Audit => "audit",
            Self::Enforce => "enforce",
        }
    }
}

pub struct Config {
    path: PathBuf,
    doc: DocumentMut,
    pub mode: Mode,
    pub generated: Vec<String>,
    pub enforced: Vec<String>,
    pub exceptions: Vec<String>,
    pub nextest: bool,
}

/// An array of strings, or an error naming the key: a malformed policy must not
/// read as an empty one.
fn strings(doc: &DocumentMut, key: &str) -> Res<Vec<String>> {
    let bad = || Fail::new(format!("{key} in .rust-guardrails/config.toml must be an array of strings"), "");
    let Some(item) = doc.get(key) else { return Ok(Vec::new()) };
    let arr = item.as_array().ok_or_else(bad)?;
    arr.iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(bad))
        .filter(|r| r.as_ref().map_or(true, |s| !s.is_empty()))
        .collect()
}

/// Replace a value, keeping its comments and spacing.
fn set_keeping_decor(doc: &mut DocumentMut, key: &str, new: toml_edit::Value) {
    if let Some(old) = doc.get_mut(key).and_then(Item::as_value_mut) {
        let decor = old.decor().clone();
        *old = new;
        *old.decor_mut() = decor;
    } else {
        doc[key] = Item::Value(new);
    }
}

impl Config {
    pub fn load(path: &Path) -> Res<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            Fail::new(
                format!("cannot read .rust-guardrails/config.toml ({e})"),
                "run the rust-guardrails setup.sh in this project",
            )
        })?;
        let doc: DocumentMut = text.parse().map_err(|e| {
            Fail::new(
                format!("invalid .rust-guardrails/config.toml: {e}"),
                "fix the TOML syntax; see templates/config.toml",
            )
        })?;
        let raw_mode = doc.get("mode").and_then(Item::as_str).unwrap_or_default().to_owned();
        let mode = Mode::parse(&raw_mode).ok_or_else(|| {
            Fail::new(format!("mode must be audit or enforce in .rust-guardrails/config.toml (got {raw_mode})"), "")
        })?;
        Ok(Self {
            path: path.to_owned(),
            mode,
            generated: strings(&doc, "generated")?,
            enforced: strings(&doc, "enforced")?,
            exceptions: strings(&doc, "exceptions")?,
            nextest: doc.get("test_runner").and_then(Item::as_str) == Some("nextest"),
            doc,
        })
    }

    pub fn set_mode(&mut self, mode: Mode) -> Res<()> {
        if mode == self.mode {
            return Ok(());
        }
        self.mode = mode;
        set_keeping_decor(&mut self.doc, "mode", mode.as_str().into());
        self.save()
    }

    pub fn set_enforced(&mut self, lints: Vec<String>) -> Res<()> {
        if lints == self.enforced {
            return Ok(());
        }
        set_keeping_decor(&mut self.doc, "enforced", Array::from_iter(lints.iter().map(String::as_str)).into());
        self.enforced = lints;
        self.save()
    }

    fn save(&self) -> Res<()> {
        write_through(&self.path, &self.doc.to_string())
            .map_err(|e| Fail::new(format!("cannot write .rust-guardrails/config.toml ({e})"), ""))
    }
}

/// The initial config: audit mode, so an interrupted setup never leaves a
/// brownfield project in enforce.
pub fn initial(generated: &[String]) -> String {
    let globs = Array::from_iter(generated.iter().map(String::as_str));
    TEMPLATE.replace("__MODE__", Mode::Audit.as_str()).replace("[__GENERATED__]", &globs.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Config, Mode, initial};

    #[test]
    fn initial_config_round_trips_and_edits_keep_comments() {
        let dir = std::env::temp_dir().join(format!("rg-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, initial(&["src/models/_entities/**".to_owned(), "a \"q\"".to_owned()])).unwrap();
        let mut c = Config::load(&path).unwrap();
        assert_eq!(c.mode, Mode::Audit);
        assert_eq!(c.generated, ["src/models/_entities/**", "a \"q\""]);
        c.set_enforced(vec!["deny".to_owned(), "unwrap_used".to_owned()]).unwrap();
        c.set_mode(Mode::Enforce).unwrap();
        let again = Config::load(&path).unwrap();
        assert_eq!(again.mode, Mode::Enforce);
        assert_eq!(again.enforced, ["deny", "unwrap_used"]);
        assert!(std::fs::read_to_string(&path).unwrap().contains("# Test runner"));
        std::fs::write(&path, "mode = \"audit\" # owner: team\nenforced = \"unwrap_used\"\n").unwrap();
        assert!(Config::load(&path).is_err(), "a string is not an array");
        std::fs::write(&path, "mode = \"audit\" # owner: team\n").unwrap();
        Config::load(&path).unwrap().set_mode(Mode::Enforce).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mode = \"enforce\" # owner: team\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
