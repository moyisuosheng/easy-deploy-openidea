//! Upload filters: the suffix exclusion list (`*.log;*.iml`) and the regular
//! expression used by `path::1` entries, mirroring easy-deploy's
//! `ExtExcludeFilter` and `RegexFileFilter`.

use regex::Regex;

/// Splits an exclude string into normalized extensions. Every token loses its
/// `*` and `.` characters (`*.log` becomes `log`), exactly like easy-deploy.
pub fn exclude_extensions(exclude: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in exclude.split(';') {
        let t: String = token.trim().chars().filter(|c| *c != '*' && *c != '.').collect();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The extension of a file name after the last `.`, if any.
pub fn extension_of(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    let ext = &name[dot + 1..];
    if ext.is_empty() { None } else { Some(ext) }
}

/// Returns the excluded extension when `name` must be skipped.
pub fn excluded_extension<'a>(name: &str, extensions: &'a [String]) -> Option<&'a str> {
    let ext = extension_of(name)?;
    extensions.iter().find(|e| e.as_str() == ext).map(|s| s.as_str())
}

/// A "whole name" regular expression filter (Java's `Pattern.matches`).
#[derive(Clone, Debug)]
pub struct NameRegex {
    pattern: String,
    re: Regex,
}

impl NameRegex {
    pub fn new(pattern: &str) -> Result<Self, String> {
        let re = Regex::new(&format!("^(?:{pattern})$"))
            .map_err(|e| format!("Invalid regular expression '{pattern}': {e}"))?;
        Ok(Self { pattern: pattern.to_owned(), re })
    }

    pub fn is_match(&self, name: &str) -> bool {
        self.re.is_match(name)
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_extensions_normalization() {
        assert_eq!(exclude_extensions("*.log;*.iml"), vec!["log".to_owned(), "iml".to_owned()]);
        assert_eq!(exclude_extensions(" .tmp ; *.class ;;log"), vec!["tmp".to_owned(), "class".to_owned(), "log".to_owned()]);
        assert!(exclude_extensions("").is_empty());
        assert!(exclude_extensions(" ; ;").is_empty());
    }

    #[test]
    fn excluded_extension_checks_suffix_after_last_dot() {
        let exts = exclude_extensions("*.log;*.iml");
        assert_eq!(excluded_extension("app.log", &exts), Some("log"));
        assert_eq!(excluded_extension("app.iml", &exts), Some("iml"));
        assert_eq!(excluded_extension("app.jar", &exts), None);
        assert_eq!(excluded_extension("log", &exts), None);
        assert_eq!(excluded_extension("a.b.log", &exts), Some("log"));
        assert_eq!(excluded_extension("app.LOG", &exts), None, "comparison is case-sensitive like easy-deploy");
        assert_eq!(excluded_extension("noext", &[]), None);
    }

    #[test]
    fn regex_is_whole_name_match() {
        let r = NameRegex::new("App.*\\.class").unwrap();
        assert!(r.is_match("App.class"));
        assert!(r.is_match("ApplicationHandler.class"));
        assert!(!r.is_match("MyApp.class"));
        assert!(!r.is_match("App.class.bak"));
        let any = NameRegex::new(".*\\.jar").unwrap();
        assert!(any.is_match("a.jar"));
        assert!(!any.is_match("ajar"));
        assert!(NameRegex::new("a(b").is_err());
    }
}
