//! Parse pdflatex/xelatex/lualatex logs (run with -file-line-error) into problems.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    BadBox,
}

#[derive(Clone, Debug)]
pub struct Problem {
    pub severity: Severity,
    /// File as written in the log (resolved against the working dir later).
    pub file: Option<PathBuf>,
    /// 1-based line.
    pub line: Option<usize>,
    pub message: String,
}

fn looks_like_file_start(s: &str) -> Option<&str> {
    // After "(" TeX prints the path of the file it opens.
    let end = s.find(|c: char| c == ')' || c == '(' || c == '\n' || c == '[' || c == '{' || c == '<' || c == '"').unwrap_or(s.len());
    let mut cand = s[..end].trim_end();
    // Paths may contain spaces; cut at the first space after a known extension.
    for ext in [".tex", ".sty", ".cls", ".clo", ".cfg", ".def", ".fd", ".aux", ".toc", ".bbl", ".out", ".ltx", ".lbx", ".bbx", ".cbx", ".dict", ".ldf", ".code.tex", ".tikz"] {
        if let Some(i) = cand.find(ext) {
            let after = i + ext.len();
            if cand[after..].chars().next().is_none_or(|c| c.is_whitespace()) {
                cand = &cand[..after];
                return Some(cand);
            }
        }
    }
    None
}

pub fn parse(log: &str) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    let lines: Vec<&str> = log.lines().collect();
    let mut file_stack: Vec<Option<PathBuf>> = Vec::new();
    let current_file = |stack: &Vec<Option<PathBuf>>| -> Option<PathBuf> { stack.iter().rev().flatten().next().cloned() };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];

        // file:line: message  (from -file-line-error)
        if let Some(p) = parse_file_line_error(line) {
            let mut msg = p.2.to_string();
            // Look ahead for "l.NN context"
            for next in lines.iter().skip(i + 1).take(6) {
                if let Some(rest) = next.strip_prefix("l.") {
                    if let Some(sp) = rest.find(' ') {
                        let ctx = rest[sp..].trim();
                        if !ctx.is_empty() {
                            msg.push_str("  —  ");
                            msg.push_str(ctx);
                        }
                    }
                    break;
                }
            }
            out.push(Problem { severity: Severity::Error, file: Some(PathBuf::from(p.0)), line: Some(p.1), message: msg });
            i += 1;
            continue;
        }

        if let Some(rest) = line.strip_prefix("! ") {
            let mut msg = rest.to_string();
            let mut ln = None;
            for next in lines.iter().skip(i + 1).take(8) {
                if let Some(r) = next.strip_prefix("l.") {
                    ln = r.split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok());
                    break;
                }
            }
            if msg.starts_with("==> Fatal error") || msg.starts_with("Emergency stop") {
                msg = format!("Fatal: {msg}");
            }
            out.push(Problem { severity: Severity::Error, file: current_file(&file_stack), line: ln, message: msg });
            i += 1;
            continue;
        }

        // Warnings: LaTeX Warning / Package X Warning / Class X Warning, possibly multi-line.
        let warn_start = line.find("LaTeX Warning: ").map(|p| (p, "LaTeX Warning: ".len()))
            .or_else(|| {
                if line.starts_with("Package ") || line.starts_with("Class ") || line.starts_with("LaTeX Font Warning") {
                    line.find(" Warning: ").map(|p| (p, " Warning: ".len()))
                } else {
                    None
                }
            });
        if let Some((pos, len)) = warn_start {
            let pkg_prefix: Option<String> = if line.starts_with("Package ") || line.starts_with("Class ") {
                line.split_whitespace().nth(1).map(|p| format!("({p})"))
            } else {
                None
            };
            let mut msg = line[pos + len..].trim().to_string();
            let mut j = i + 1;
            // Continuation lines: "(pkg)   more text" or indented text until empty line.
            while j < lines.len() {
                let l = lines[j];
                let t = l.trim_start();
                let is_cont = match &pkg_prefix {
                    Some(pp) => t.starts_with(pp.as_str()),
                    None => !l.is_empty() && l.starts_with(' ') && !msg.ends_with('.'),
                };
                if !is_cont {
                    break;
                }
                let t = match &pkg_prefix {
                    Some(pp) => t[pp.len()..].trim(),
                    None => t.trim(),
                };
                msg.push(' ');
                msg.push_str(t);
                j += 1;
            }
            let mut ln = None;
            if let Some(p) = msg.rfind("on input line ") {
                ln = msg[p + 14..].trim_end_matches('.').trim().parse().ok();
            }
            let sev = Severity::Warning;
            out.push(Problem { severity: sev, file: current_file(&file_stack), line: ln, message: msg });
            i = j;
            continue;
        }

        // Bad boxes
        if line.starts_with("Overfull \\") || line.starts_with("Underfull \\") {
            let mut ln = None;
            if let Some(p) = line.find("at lines ") {
                ln = line[p + 9..].split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok());
            } else if let Some(p) = line.find("at line ") {
                ln = line[p + 8..].split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok());
            }
            out.push(Problem { severity: Severity::BadBox, file: current_file(&file_stack), line: ln, message: line.trim().to_string() });
            i += 1;
            continue;
        }

        // Track opened/closed files with parentheses.
        let bytes = line.as_bytes();
        let mut k = 0;
        while k < bytes.len() {
            match bytes[k] {
                b'(' => {
                    let rest = &line[k + 1..];
                    if let Some(f) = looks_like_file_start(rest) {
                        file_stack.push(Some(PathBuf::from(f)));
                        k += 1 + f.len();
                        continue;
                    } else {
                        file_stack.push(None);
                    }
                }
                b')' => {
                    file_stack.pop();
                }
                _ => {}
            }
            k += 1;
        }
        i += 1;
    }
    // Deduplicate identical messages (reruns can repeat warnings).
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert((p.severity, p.file.clone(), p.line, p.message.clone())));
    out
}

fn parse_file_line_error(line: &str) -> Option<(&str, usize, &str)> {
    // e.g. "./chap/a.tex:12: Undefined control sequence." or "C:\x\main.tex:5: ..."
    let bytes = line.as_bytes();
    let start = if bytes.len() > 2 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') { 2 } else { 0 };
    let mut search = start;
    while let Some(off) = line[search..].find(':') {
        let colon = search + off;
        let rest = &line[colon + 1..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && rest[digits.len()..].starts_with(": ") {
            let file = &line[..colon];
            if file.contains(' ') && !file.contains(['/', '\\']) {
                return None;
            }
            let file_l = file.to_ascii_lowercase();
            if !(file_l.ends_with(".tex") || file_l.ends_with(".sty") || file_l.ends_with(".cls") || file_l.ends_with(".bbl") || file_l.ends_with(".aux") || file_l.ends_with(".ltx") || file_l.ends_with(".def") || file_l.ends_with(".cfg")) {
                return None;
            }
            let msg = &rest[digits.len() + 2..];
            return Some((file, digits.parse().ok()?, msg));
        }
        search = colon + 1;
    }
    None
}

/// Does this log ask for another run?
pub fn needs_rerun(log: &str) -> bool {
    log.contains("Rerun to get")
        || log.contains("Label(s) may have changed")
        || log.contains("Please rerun LaTeX")
        || log.contains("rerunfilecheck Warning: File")
        || log.contains("Please (re)run")
        || log.contains("There were undefined references") && log.contains("Please rerun")
}

pub fn resolve(file: &Path, cwd: &Path) -> PathBuf {
    let s = file.to_string_lossy().replace('/', "\\");
    let p = PathBuf::from(s.trim_start_matches(".\\"));
    if p.is_absolute() {
        p
    } else {
        cwd.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"This is pdfTeX, Version 3.141592653-2.6-1.40.26 (MiKTeX 24.4) (preloaded format=pdflatex 2024.5.1)
 file:line:error style messages enabled.
(main.tex
LaTeX2e <2023-11-01> patch level 1
(C:\Users\x\AppData\Local\Programs\MiKTeX\tex/latex/base\article.cls
Document Class: article 2023/05/17 v1.4n Standard LaTeX document class
(C:\Users\x\AppData\Local\Programs\MiKTeX\tex/latex/base\size10.clo))
LaTeX Warning: Reference `nope' on page 1 undefined on input line 3.

(./chap/a.tex
Overfull \hbox (12.0pt too wide) in paragraph at lines 4--6
[]\OT1/cmr/m/n/10 Something
)
./main.tex:5: Undefined control sequence.
l.5 \undefinedcmd

Package natbib Warning: Citation `knuth' on page 1 undefined on input line 9.

Package hyperref Warning: Token not allowed in a PDF string (Unicode):
(hyperref)                removing `math shift' on input line 12.

! Missing $ inserted.
<inserted text>
                $
l.14 a_b

LaTeX Warning: Label(s) may have changed. Rerun to get cross-references right.

 )
"#;

    #[test]
    fn parses() {
        let p = parse(LOG);
        let err = p.iter().find(|p| p.message.starts_with("Undefined control sequence")).unwrap();
        assert_eq!(err.severity, Severity::Error);
        assert_eq!(err.line, Some(5));
        assert_eq!(err.file.as_deref(), Some(Path::new("./main.tex")));
        assert!(err.message.contains("\\undefinedcmd"));

        let w = p.iter().find(|p| p.message.contains("Reference `nope'")).unwrap();
        assert_eq!(w.severity, Severity::Warning);
        assert_eq!(w.line, Some(3));
        assert_eq!(w.file.as_deref(), Some(Path::new("main.tex")));

        let ob = p.iter().find(|p| p.severity == Severity::BadBox).unwrap();
        assert_eq!(ob.line, Some(4));
        assert_eq!(ob.file.as_deref(), Some(Path::new("./chap/a.tex")));

        let hy = p.iter().find(|p| p.message.contains("Token not allowed")).unwrap();
        assert_eq!(hy.line, Some(12));
        assert!(hy.message.contains("removing"));

        let m = p.iter().find(|p| p.message.contains("Missing $")).unwrap();
        assert_eq!(m.line, Some(14));

        let c = p.iter().find(|p| p.message.contains("Citation `knuth'")).unwrap();
        assert_eq!(c.line, Some(9));
        assert!(needs_rerun(LOG));
    }

    #[test]
    fn windows_path_error() {
        let (f, l, m) = parse_file_line_error(r"C:\Users\me\doc\main.tex:12: Missing } inserted.").unwrap();
        assert_eq!(f, r"C:\Users\me\doc\main.tex");
        assert_eq!(l, 12);
        assert_eq!(m, "Missing } inserted.");
        assert!(parse_file_line_error("Some text: 12: no").is_none());
    }
}
