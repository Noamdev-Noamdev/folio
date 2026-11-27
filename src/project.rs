//! Multi-file documents: a main ("root") document that pulls in child files with
//! `\input`, `\include`, `\subfile`, `\import`/`\subimport`.
//!
//! Like TeXstudio, Folio finds the root automatically: a file that includes the
//! current one is its parent, and the topmost parent is the root. An explicit main
//! document (Build → "Huidig bestand als hoofddocument") and the magic comment
//! `% !TEX root = main.tex` override the automatic detection.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::compile::same_path;
use crate::outline::{self, Entry, Kind};

#[derive(Clone, Debug, PartialEq)]
pub struct Include {
    /// The file argument as written, e.g. "chapters/intro".
    pub arg: String,
    /// For \import{dir}{file}: the directory.
    pub dir: Option<String>,
    /// 0-based line.
    pub line: usize,
    /// Char columns of the whole command, `\input{...}` (end exclusive).
    pub cols: (usize, usize),
}

const CMDS: &[&str] = &["input", "include", "subfile", "import", "subimport", "inputfrom", "subinputfrom", "includefrom", "subincludefrom"];

/// Contents of the first `{...}` group at the start of `s` (after spaces), and the
/// byte length consumed.
fn group(s: &str) -> Option<(String, usize)> {
    let lead = s.len() - s.trim_start().len();
    let rest = s[lead..].strip_prefix('{')?;
    let end = rest.find('}')?;
    Some((rest[..end].trim().to_string(), lead + 1 + end + 1))
}

/// All file inclusions in `text` (comments skipped).
pub fn includes(text: &str) -> Vec<Include> {
    let mut out = Vec::new();
    for (ln, raw) in text.lines().enumerate() {
        let line = strip_comment(raw);
        let mut from = 0;
        while let Some(p) = line[from..].find('\\') {
            let start = from + p;
            let after = &line[start + 1..];
            let name: String = after.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            from = start + 1 + name.len();
            if !CMDS.contains(&name.as_str()) {
                continue;
            }
            let rest = &line[from..];
            let rest_trim = rest.strip_prefix('*').unwrap_or(rest);
            let star = rest.len() - rest_trim.len();
            let two = matches!(name.as_str(), "import" | "subimport" | "inputfrom" | "subinputfrom" | "includefrom" | "subincludefrom");
            let parsed = if two {
                group(rest_trim).and_then(|(d, n1)| group(&rest_trim[n1..]).map(|(f, n2)| (Some(d), f, n1 + n2)))
            } else if let Some((f, n)) = group(rest_trim) {
                Some((None, f, n))
            } else if name == "input" {
                // TeX primitive form: \input chapter1
                let lead = rest_trim.len() - rest_trim.trim_start().len();
                let word: String = rest_trim[lead..].chars().take_while(|c| !c.is_whitespace() && *c != '\\' && *c != '}').collect();
                (!word.is_empty() && lead > 0).then(|| (None, word.clone(), lead + word.len()))
            } else {
                None
            };
            if let Some((dir, arg, used)) = parsed {
                if arg.is_empty() || arg.contains('#') {
                    continue;
                }
                let end = from + star + used;
                let cols = (raw[..start].chars().count(), raw[..end].chars().count());
                out.push(Include { arg, dir, line: ln, cols });
                from = end;
            }
        }
    }
    out
}

fn strip_comment(raw: &str) -> &str {
    let b = raw.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'%' && (i == 0 || b[i - 1] != b'\\') {
            return &raw[..i];
        }
    }
    raw
}

/// Where an include points to. LaTeX resolves paths relative to the root document's
/// folder; `\subfile`/`\import` relative to the including file. Both are tried.
pub fn resolve(inc: &Include, including_dir: &Path, root_dir: &Path) -> Option<PathBuf> {
    let rel = match &inc.dir {
        Some(d) => Path::new(d).join(&inc.arg),
        None => PathBuf::from(&inc.arg),
    };
    for base in [root_dir, including_dir] {
        let p = base.join(&rel);
        let with_tex = if p.extension().is_some() { None } else { Some(p.with_extension("tex")) };
        for cand in [with_tex, Some(p.clone())].into_iter().flatten() {
            if cand.is_file() {
                return Some(clean(&cand));
            }
        }
    }
    None
}

/// Removes "." and ".." components so equal files compare equal.
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

pub fn is_main_document(text: &str) -> bool {
    text.lines().take(400).any(|l| strip_comment(l).contains("\\documentclass"))
}

/// The topmost document that (indirectly) includes `child`, found among `candidates`
/// (open documents plus .tex files near the child). `read` gives the text of a file.
pub fn find_root(child: &Path, candidates: &[PathBuf], read: &dyn Fn(&Path) -> Option<String>) -> Option<PathBuf> {
    let mut current = child.to_path_buf();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(crate::compile::norm(child));
    let mut found = None;
    'climb: loop {
        if read(&current).is_some_and(|t| is_main_document(&t)) && found.is_some() {
            break;
        }
        for cand in candidates {
            if same_path(cand, &current) || seen.contains(&crate::compile::norm(cand)) {
                continue;
            }
            let Some(text) = read(cand) else { continue };
            // The path in \input is relative to the (still unknown) root's folder:
            // try the candidate's own folder, the folders above it and those of
            // all other candidates.
            let mut bases: Vec<&Path> = cand.ancestors().skip(1).take(4).collect();
            bases.extend(candidates.iter().filter_map(|c| c.parent()));
            let includes_current = includes(&text).iter().any(|inc| {
                let rel = match &inc.dir {
                    Some(d) => Path::new(d).join(&inc.arg),
                    None => PathBuf::from(&inc.arg),
                };
                bases.iter().any(|b| {
                    let p = clean(&b.join(&rel));
                    same_path(&p, &current) || (p.extension().is_none() && same_path(&p.with_extension("tex"), &current))
                })
            });
            if includes_current {
                seen.insert(crate::compile::norm(cand));
                found = Some(cand.clone());
                current = cand.clone();
                continue 'climb;
            }
        }
        break;
    }
    found
}

/// One line of the project-wide structure.
#[derive(Clone, Debug)]
pub struct TreeEntry {
    pub file: PathBuf,
    pub entry: Entry,
    /// Nesting depth of the file (0 = root).
    #[cfg_attr(not(test), allow(dead_code))]
    pub depth: usize,
}

/// Structure of the whole document starting at `root`: its sections, with every
/// included file shown as a node (Kind::Include) followed by that file's structure.
pub fn tree(root: &Path, read: &dyn Fn(&Path) -> Option<String>) -> Vec<TreeEntry> {
    let mut out = Vec::new();
    let root_dir = root.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut stack = HashSet::new();
    walk(root, &root_dir, 0, read, &mut out, &mut stack);
    out
}

fn walk(file: &Path, root_dir: &Path, depth: usize, read: &dyn Fn(&Path) -> Option<String>, out: &mut Vec<TreeEntry>, stack: &mut HashSet<String>) {
    let key = crate::compile::norm(file);
    if depth > 8 || !stack.insert(key.clone()) {
        return;
    }
    let Some(text) = read(file) else {
        stack.remove(&key);
        return;
    };
    let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut entries = outline::build(&text);
    let incs = includes(&text);
    // Merge includes into the outline in document order (by line, then column).
    let mut merged: Vec<(usize, usize, Option<Entry>, Option<Include>)> = entries.drain(..).map(|e| (e.line, 0, Some(e), None)).collect();
    merged.extend(incs.into_iter().map(|i| (i.line, i.cols.0 + 1, None, Some(i))));
    merged.sort_by_key(|m| (m.0, m.1));
    for (_, _, e, inc) in merged {
        if let Some(e) = e {
            out.push(TreeEntry { file: file.to_path_buf(), entry: e, depth });
        } else if let Some(inc) = inc {
            let target = resolve(&inc, &dir, root_dir);
            let title = target.as_ref().and_then(|t| t.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("{} (niet gevonden)", inc.arg));
            out.push(TreeEntry { file: file.to_path_buf(), entry: Entry { level: 9, title, line: inc.line, kind: Kind::Include }, depth });
            if let Some(t) = target {
                if t.extension().is_none_or(|e| e.eq_ignore_ascii_case("tex")) {
                    walk(&t, root_dir, depth + 1, read, out, stack);
                }
            }
        }
    }
    stack.remove(&key);
}

/// The include command under char column `col` of `line` (0-based), if any.
pub fn include_at(text: &str, line: usize, col: usize) -> Option<Include> {
    let l = text.split('\n').nth(line)?;
    includes(l).into_iter().find(|i| col >= i.cols.0 && col <= i.cols.1).map(|mut i| {
        i.line = line;
        i
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn parses_includes() {
        let t = "\\input{a}\n% \\include{no}\n\\include{ch/b} \\subfile{c.tex}\n\\import{sec/}{d}\n\\input e\n\\input{\\foo#1}";
        let v = includes(t);
        let args: Vec<_> = v.iter().map(|i| (i.arg.as_str(), i.dir.as_deref(), i.line)).collect();
        assert_eq!(args, vec![("a", None, 0), ("ch/b", None, 2), ("c.tex", None, 2), ("d", Some("sec/"), 3), ("e", None, 4)]);
        assert_eq!(v[0].cols, (0, 9));
        assert_eq!(v[2].cols, (15, 30));
        assert_eq!(include_at(t, 2, 20).unwrap().arg, "c.tex");
        assert!(include_at(t, 2, 14).is_none_or(|i| i.arg == "ch/b"));
        assert!(include_at(t, 1, 5).is_none());
    }

    fn project() -> (PathBuf, HashMap<PathBuf, String>) {
        let d = std::env::temp_dir().join(format!("folio-project-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("chapters")).unwrap();
        let files = [
            ("main.tex", "\\documentclass{book}\n\\begin{document}\n\\chapter{Intro}\n\\include{chapters/one}\n\\input{chapters/two}\n\\end{document}"),
            ("chapters/one.tex", "\\section{Eén}\n\\input{chapters/deep}\n"),
            ("chapters/deep.tex", "\\subsection{Diep}\n"),
            ("chapters/two.tex", "\\section{Twee}\n\\label{x}\n"),
            ("other.tex", "\\documentclass{article}\n"),
        ];
        let mut map = HashMap::new();
        for (n, t) in files {
            let p = d.join(n);
            std::fs::write(&p, t).unwrap();
            map.insert(clean(&p), t.to_string());
        }
        (d, map)
    }

    #[test]
    fn finds_root_and_tree() {
        let (d, map) = project();
        let read = |p: &Path| std::fs::read_to_string(p).ok();
        let cands: Vec<PathBuf> = map.keys().cloned().collect();
        let deep = d.join("chapters").join("deep.tex");
        let root = find_root(&deep, &cands, &read).unwrap();
        assert!(same_path(&root, &d.join("main.tex")), "{root:?}");
        assert!(find_root(&d.join("other.tex"), &cands, &read).is_none());

        let t = tree(&d.join("main.tex"), &read);
        let lines: Vec<String> = t.iter().map(|e| format!("{}{}", "  ".repeat(e.depth), e.entry.title)).collect();
        assert_eq!(lines, vec!["Intro", "one.tex", "  Eén", "  deep.tex", "    Diep", "two.tex", "  Twee", "  x"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
