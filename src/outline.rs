//! Document structure (sections, labels, figures) for the sidebar.

#[derive(Clone, Debug)]
pub struct Entry {
    pub level: u8,
    pub title: String,
    /// 0-based line.
    pub line: usize,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Section,
    Label,
    Float,
    /// An included file (project structure only).
    Include,
}

const LEVELS: &[(&str, u8)] = &[
    ("part", 0),
    ("chapter", 1),
    ("section", 2),
    ("subsection", 3),
    ("subsubsection", 4),
    ("paragraph", 5),
];

fn braced(s: &str) -> Option<String> {
    let s = s.trim_start();
    let s = if s.starts_with('[') { &s[s.find(']')? + 1..] } else { s };
    let s = s.trim_start().strip_prefix('{')?;
    let mut depth = 1;
    for (i, c) in s.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s[..i].to_string());
                }
            }
            _ => {}
        }
    }
    Some(s.to_string())
}

pub fn build(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for (ln, raw) in text.lines().enumerate() {
        let line = match raw.find('%') {
            Some(p) if p == 0 || raw.as_bytes()[p - 1] != b'\\' => &raw[..p],
            _ => raw,
        };
        let mut rest = line;
        while let Some(p) = rest.find('\\') {
            rest = &rest[p + 1..];
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            let after = &rest[name.len()..];
            let after_star = after.strip_prefix('*').unwrap_or(after);
            if let Some((_, lvl)) = LEVELS.iter().find(|(n, _)| *n == name) {
                if let Some(t) = braced(after_star) {
                    out.push(Entry { level: *lvl, title: t, line: ln, kind: Kind::Section });
                }
            } else if name == "label" {
                if let Some(t) = braced(after) {
                    out.push(Entry { level: 9, title: t, line: ln, kind: Kind::Label });
                }
            } else if name == "begin" {
                if let Some(env) = braced(after) {
                    if matches!(env.as_str(), "figure" | "figure*" | "table" | "table*") {
                        out.push(Entry { level: 9, title: env, line: ln, kind: Kind::Float });
                    } else if env == "frame" {
                        // beamer slide: \begin{frame}{Title} or [options]{Title}
                        let rest = after.trim_start();
                        let rest = rest.strip_prefix('{').and_then(|r| r.find('}').map(|i| &r[i + 1..])).unwrap_or(rest);
                        let title = braced(rest).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "(slide)".into());
                        out.push(Entry { level: 3, title: format!("▸ {title}"), line: ln, kind: Kind::Section });
                    }
                }
            }
        }
    }
    out
}

/// Entries of a .bib file: "key" per @type{key, line.
pub fn build_bib(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix('@') {
            let kind: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            let low = kind.to_ascii_lowercase();
            if low.is_empty() || low == "comment" || low == "string" || low == "preamble" {
                continue;
            }
            let key = rest[kind.len()..].trim_start_matches(['{', '(', ' ']).split(',').next().unwrap_or("").trim().to_string();
            out.push(Entry { level: 2, title: format!("{key}  ·  {low}"), line: ln, kind: Kind::Section });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outline() {
        let e = build("\\section{Intro}\n% \\section{no}\n\\subsection*{A {b} c}\\label{x}\n\\begin{figure}");
        assert_eq!(e.len(), 4);
        assert_eq!(e[0].title, "Intro");
        assert_eq!(e[1].title, "A {b} c");
        assert_eq!(e[1].line, 2);
        assert_eq!(e[2].kind, Kind::Label);
        assert_eq!(e[3].kind, Kind::Float);
        let f = build("\\begin{frame}{Intro}\n\\begin{frame}[fragile]{Code}\n\\begin{frame}");
        assert_eq!(f.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["▸ Intro", "▸ Code", "▸ (slide)"]);
    }
}
