//! A reader for `operateShutters.conf` that follows Python's
//! `RawConfigParser(strict=False)` closely enough to load every file the
//! Python version accepted:
//!
//! * option names are case-insensitive (stored lower-case), section names
//!   are case-sensitive;
//! * `=` and `:` are both delimiters (whichever comes first);
//! * full-line comments start with `#` or `;`, there are no inline comments;
//! * an indented line continues the previous value;
//! * duplicate sections merge and duplicate options overwrite.
//!
//! Writing is done line-by-line by [`crate::config::Config`], so comments and
//! layout in the file survive edits.

use std::path::Path;

use indexmap::IndexMap;

#[derive(Debug, Default, Clone)]
pub struct Ini {
    sections: IndexMap<String, IndexMap<String, String>>,
}

impl Ini {
    pub fn load(path: &Path) -> std::io::Result<Ini> {
        Ok(Ini::parse(&std::fs::read_to_string(path)?))
    }

    pub fn parse(text: &str) -> Ini {
        let mut ini = Ini::default();
        let mut section: Option<String> = None;
        let mut option: Option<String> = None;
        let mut option_indent = 0usize;

        for raw in text.lines() {
            let stripped = raw.trim();
            if stripped.is_empty() || stripped.starts_with('#') || stripped.starts_with(';') {
                continue;
            }
            let indent = raw.len() - raw.trim_start().len();

            // Continuation line of a multi-line value
            if let (Some(sect), Some(opt)) = (&section, &option) {
                if indent > option_indent {
                    if let Some(value) = ini.sections.get_mut(sect).and_then(|s| s.get_mut(opt)) {
                        value.push('\n');
                        value.push_str(stripped);
                    }
                    continue;
                }
            }

            if stripped.starts_with('[') {
                if let Some(end) = stripped.rfind(']') {
                    if end > 1 {
                        let name = stripped[1..end].to_string();
                        ini.sections.entry(name.clone()).or_default();
                        section = Some(name);
                        option = None;
                        continue;
                    }
                }
            }

            let Some(sect) = &section else {
                continue; // option before the first section header
            };
            let Some(pos) = stripped.find(['=', ':']) else {
                continue; // not an option line
            };
            let key = stripped[..pos].trim_end().to_lowercase();
            if key.is_empty() {
                continue;
            }
            let value = stripped[pos + 1..].trim().to_string();
            ini.sections.entry(sect.clone()).or_default().insert(key.clone(), value);
            option = Some(key);
            option_indent = indent;
        }
        ini
    }

    pub fn has_section(&self, section: &str) -> bool {
        self.sections.contains_key(section)
    }

    pub fn has_option(&self, section: &str, key: &str) -> bool {
        self.get(section, key).is_some()
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections.get(section).and_then(|s| s.get(&key.to_lowercase())).map(String::as_str)
    }

    /// All `(key, value)` pairs of a section in file order; empty when the
    /// section does not exist.
    pub fn items(&self, section: &str) -> Vec<(String, String)> {
        self.sections.get(section).map(|s| s.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
    }

    pub fn sections(&self) -> impl Iterator<Item = &str> {
        self.sections.keys().map(String::as_str)
    }
}

/// `ConfigParser.getboolean`
pub fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_lowercase().as_str() {
        "1" | "yes" | "true" | "on" => Some(true),
        "0" | "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_raw_config_parser() {
        let ini = Ini::parse(
            "# comment\n[General]\nLogLocation = /var/log/\nHTTPPort: 8080\n; other\n\
             Password =\n[Scheduler]\n1 = active,once,2024/01/01,clock,12:30,up,0x1\n\
             [General]\nhttpport = 9090\nmulti = a\n   b\n",
        );
        assert_eq!(ini.get("General", "loglocation"), Some("/var/log/"));
        assert_eq!(ini.get("General", "HTTPPort"), Some("9090"));
        assert_eq!(ini.get("General", "Password"), Some(""));
        assert_eq!(ini.get("General", "multi"), Some("a\nb"));
        assert_eq!(ini.get("Scheduler", "1"), Some("active,once,2024/01/01,clock,12:30,up,0x1"));
        assert!(!ini.has_section("general"));
        assert!(ini.items("Missing").is_empty());
    }

    #[test]
    fn booleans() {
        assert_eq!(parse_bool("True"), Some(true));
        assert_eq!(parse_bool("off"), Some(false));
        assert_eq!(parse_bool("maybe"), None);
    }
}
