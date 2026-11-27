//! Bibliography step: detect whether BibTeX or Biber is needed, decide whether it has
//! to run (citations or .bib files changed, like latexmk), run it, and turn its
//! .blg log into problems.
//!
//! Background: LaTeX itself can't read .bib files. The document writes the cited keys
//! to the .aux file (classic `\bibliography{}` → BibTeX) or the .bcf file (`biblatex`
//! → Biber). The external tool then writes a .bbl file with the formatted bibliography,
//! which LaTeX reads in the next pass.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use super::{Problem, Severity};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BibTool {
    Auto,
    BibTex,
    Biber,
    Off,
}

impl BibTool {
    pub const ALL: [BibTool; 4] = [BibTool::Auto, BibTool::BibTex, BibTool::Biber, BibTool::Off];
    pub fn label(self) -> &'static str {
        match self {
            BibTool::Auto => "Automatisch",
            BibTool::BibTex => "BibTeX",
            BibTool::Biber => "Biber",
            BibTool::Off => "Uit",
        }
    }

    /// `% !BIB program = biber` (TeXShop/TeXstudio convention, also `TS-program`).
    pub fn from_magic(text: &str) -> Option<BibTool> {
        for line in text.lines().take(30) {
            let l = line.trim().to_ascii_lowercase();
            if l.starts_with('%') && l.contains("!bib") && l.contains("program") {
                let v = l.split('=').nth(1)?.trim().to_string();
                return match v.as_str() {
                    "bibtex" | "bibtex8" | "bibtexu" => Some(BibTool::BibTex),
                    "biber" => Some(BibTool::Biber),
                    _ => None,
                };
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needed {
    BibTex,
    Biber,
}

impl Needed {
    pub fn label(self) -> &'static str {
        match self {
            Needed::BibTex => "BibTeX",
            Needed::Biber => "Biber",
        }
    }
}

/// Which tool does this document need, given the output of the last LaTeX pass?
/// Returns the tool plus an optional hint when the user's choice doesn't fit the document.
pub fn detect(build: &Path, stem: &str, log: &str, pref: BibTool) -> (Option<Needed>, Option<String>) {
    if pref == BibTool::Off {
        return (None, None);
    }
    let aux = std::fs::read_to_string(build.join(format!("{stem}.aux"))).unwrap_or_default();
    let has_bibdata = aux.contains("\\bibdata");
    // biblatex with the biber backend writes a .bcf control file.
    let has_bcf = build.join(format!("{stem}.bcf")).exists() && log.contains("biblatex");
    match pref {
        BibTool::Off => (None, None),
        BibTool::Auto => {
            if has_bcf {
                (Some(Needed::Biber), None)
            } else if has_bibdata {
                (Some(Needed::BibTex), None)
            } else {
                (None, None)
            }
        }
        BibTool::BibTex => {
            if has_bibdata {
                (Some(Needed::BibTex), None)
            } else if has_bcf {
                (
                    Some(Needed::Biber),
                    Some("Dit document gebruikt biblatex met Biber; BibTeX kan dat niet verwerken. Folio gebruikt daarom Biber (of zet backend=bibtex bij biblatex).".into()),
                )
            } else {
                (None, None)
            }
        }
        BibTool::Biber => {
            if has_bcf {
                (Some(Needed::Biber), None)
            } else if has_bibdata {
                (
                    Some(Needed::BibTex),
                    Some("Dit document gebruikt \\bibliography{} (BibTeX-stijl); Biber werkt alleen met biblatex. Folio gebruikt daarom BibTeX.".into()),
                )
            } else {
                (None, None)
            }
        }
    }
}

fn bib_files(dirs: &[&Path]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in dirs {
        let mut stack = vec![(d.to_path_buf(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    if depth < 3 && !name.starts_with('.') && name != "node_modules" {
                        stack.push((p, depth + 1));
                    }
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bib") || x.eq_ignore_ascii_case("bst")) {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

/// Hash of everything that influences the bibliography: cited keys / style / data
/// sources (from .aux or .bcf) and the contents of the .bib/.bst files.
pub fn fingerprint(tool: Needed, build: &Path, stem: &str, cwd: &Path, shadow: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    tool.label().hash(&mut h);
    match tool {
        Needed::Biber => {
            std::fs::read(build.join(format!("{stem}.bcf"))).unwrap_or_default().hash(&mut h);
        }
        Needed::BibTex => {
            // All .aux files (\include creates one per chapter).
            let mut auxes = Vec::new();
            let mut stack = vec![build.to_path_buf()];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "aux") {
                        auxes.push(p);
                    }
                }
            }
            auxes.sort();
            for a in auxes {
                for line in std::fs::read_to_string(&a).unwrap_or_default().lines() {
                    if line.starts_with("\\citation") || line.starts_with("\\bibdata") || line.starts_with("\\bibstyle") {
                        line.hash(&mut h);
                    }
                }
            }
        }
    }
    for f in bib_files(&[cwd, shadow]) {
        if f.starts_with(build) {
            continue;
        }
        f.hash(&mut h);
        std::fs::read(&f).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

pub struct BibRun {
    pub ok: bool,
    pub problems: Vec<Problem>,
}

/// Run BibTeX or Biber. `run` executes a command with cancellation/timeout.
pub fn run(
    tool: Needed,
    build: &Path,
    stem: &str,
    cwd: &Path,
    shadow: &Path,
    dirty_bibs: &[(PathBuf, String)],
    run: &dyn Fn(Command) -> Result<bool, String>,
    make_cmd: &dyn Fn(&str) -> Command,
) -> BibRun {
    let result = match tool {
        Needed::BibTex => {
            let mut c = make_cmd("bibtex");
            c.current_dir(build)
                .arg(format!("-include-directory={}", shadow.display()))
                .arg(format!("-include-directory={}", cwd.display()))
                .env("BIBINPUTS", format!("{};{};", shadow.display(), cwd.display()))
                .env("BSTINPUTS", format!("{};{};", shadow.display(), cwd.display()))
                .arg(stem);
            run(c)
        }
        Needed::Biber => {
            // Biber looks for data sources in the output directory first, so unsaved
            // .bib buffers are placed there temporarily.
            let mut temp = Vec::new();
            for (path, content) in dirty_bibs {
                if let Ok(rel) = path.strip_prefix(cwd) {
                    let t = build.join(rel);
                    if let Some(p) = t.parent() {
                        let _ = std::fs::create_dir_all(p);
                    }
                    if std::fs::write(&t, content).is_ok() {
                        temp.push(t);
                    }
                }
            }
            let mut c = make_cmd("biber");
            c.current_dir(cwd).arg("--output-directory=.folio/build").arg(stem);
            let r = run(c);
            for t in temp {
                let _ = std::fs::remove_file(t);
            }
            r
        }
    };
    let blg = std::fs::read(build.join(format!("{stem}.blg"))).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut problems = parse_blg(&blg, tool, cwd, shadow);
    let ok = match result {
        Ok(ok) => ok || !problems.iter().any(|p| p.severity == Severity::Error),
        Err(e) if e == "cancelled" => false,
        Err(e) => {
            let hint = format!(
                "{} kon niet gestart worden ({e}). Controleer of het geïnstalleerd is (MiKTeX Console → Packages → '{}').",
                tool.label(),
                if tool == Needed::Biber { "biber" } else { "bibtex" }
            );
            problems.insert(0, Problem { severity: Severity::Error, file: None, line: None, message: hint });
            false
        }
    };
    BibRun { ok, problems }
}

fn map_file(name: &str, cwd: &Path, shadow: &Path) -> PathBuf {
    let p = PathBuf::from(name.trim().replace('/', "\\"));
    let abs = if p.is_absolute() { p } else { cwd.join(p) };
    match abs.strip_prefix(shadow) {
        Ok(rel) => cwd.join(rel),
        Err(_) => abs,
    }
}

/// Parse a BibTeX or Biber .blg log.
pub fn parse_blg(blg: &str, tool: Needed, cwd: &Path, shadow: &Path) -> Vec<Problem> {
    let mut out = Vec::new();
    let prefix = tool.label();
    match tool {
        Needed::BibTex => {
            let lines: Vec<&str> = blg.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let line = line.trim_end();
                if let Some(w) = line.strip_prefix("Warning--") {
                    out.push(Problem { severity: Severity::Warning, file: None, line: None, message: format!("{prefix}: {w}") });
                } else if let Some(pos) = line.find("---line ") {
                    // e.g. "I was expecting a `,' or a `}'---line 7 of file refs.bib"
                    let msg = line[..pos].trim();
                    let rest = &line[pos + 8..];
                    let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    let file = rest.split(" of file ").nth(1).map(|f| map_file(f, cwd, shadow));
                    // Message may be on the previous line when this one starts with "---".
                    let msg = if msg.is_empty() && i > 0 { lines[i - 1].trim() } else { msg };
                    out.push(Problem { severity: Severity::Error, file, line: num.parse().ok(), message: format!("{prefix}: {msg}") });
                } else if line.starts_with("I couldn't open")
                    || line.starts_with("I found no")
                    || line.starts_with("Illegal, another \\bib")
                    || line.contains("is a duplicate entry")
                    || line.starts_with("Repeated entry")
                {
                    let sev = if line.starts_with("I found no \\citation") { Severity::Warning } else { Severity::Error };
                    let msg = line.trim_end_matches("---while reading file").trim();
                    let mut message = format!("{prefix}: {msg}");
                    if line.starts_with("I couldn't open database file") {
                        message.push_str("  —  staat het .bib-bestand in dezelfde map, en klopt de naam in \\bibliography{…}?");
                    }
                    out.push(Problem { severity: sev, file: None, line: None, message });
                }
            }
        }
        Needed::Biber => {
            let line_re = regex::Regex::new(r"line (\d+)").unwrap();
            let file_re = regex::Regex::new(r"([^\\/\s]+\.bib)(?:_\d+\.utf8)?").unwrap();
            for line in blg.lines() {
                let (sev, msg) = if let Some(p) = line.find(" ERROR - ") {
                    (Severity::Error, &line[p + 9..])
                } else if let Some(p) = line.find(" WARN - ") {
                    (Severity::Warning, &line[p + 8..])
                } else {
                    continue;
                };
                let ln = line_re.captures(msg).and_then(|c| c[1].parse().ok());
                let file = file_re.captures(msg).map(|c| map_file(&c[1], cwd, shadow));
                // Strip Biber's temp-file noise from the message.
                let clean = regex::Regex::new(r"[A-Za-z]:\\[^,]*?\.bib_\d+\.utf8").unwrap().replace_all(msg, |_: &regex::Captures| {
                    file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                });
                let mut message = format!("{prefix}: {clean}");
                if msg.contains("Cannot find") && msg.contains(".bib") {
                    message.push_str("  —  klopt de naam in \\addbibresource{…} (inclusief .bib)?");
                }
                out.push(Problem { severity: sev, file: if ln.is_some() { file } else { None }, line: ln, message });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic() {
        assert_eq!(BibTool::from_magic("% !BIB TS-program = biber\n"), Some(BibTool::Biber));
        assert_eq!(BibTool::from_magic("% !BIB program = bibtex"), Some(BibTool::BibTex));
        assert_eq!(BibTool::from_magic("\\documentclass{article}"), None);
    }

    #[test]
    fn bibtex_blg() {
        let blg = "This is BibTeX, Version 0.99d\nDatabase file #1: refs.bib\nWarning--I didn't find a database entry for \"nope\"\nI was expecting a `,' or a `}'---line 7 of file refs.bib\n :   title = {x}\n(There were 1 error messages)\n";
        let cwd = Path::new(r"C:\doc");
        let p = parse_blg(blg, Needed::BibTex, cwd, &cwd.join(".folio\\shadow"));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].severity, Severity::Warning);
        assert!(p[0].message.contains("nope"));
        assert_eq!(p[1].severity, Severity::Error);
        assert_eq!(p[1].line, Some(7));
        assert_eq!(p[1].file.as_deref(), Some(Path::new(r"C:\doc\refs.bib")));
        let p = parse_blg("I couldn't open database file missing.bib\n", Needed::BibTex, cwd, cwd);
        assert_eq!(p[0].severity, Severity::Error);
    }

    #[test]
    fn biber_blg() {
        let blg = "[0] Config.pm:307> INFO - This is Biber 2.19\n[120] Utils.pm:411> WARN - I didn't find a database entry for 'nope' (section 0)\n[130] Utils.pm:427> ERROR - BibTeX subsystem: C:\\Users\\x\\AppData\\Local\\Temp\\abc\\refs.bib_1234.utf8, line 7, syntax error: found \"title\", expected end of entry (\"}\" or \")\") (skipping to next \"@\")\n";
        let cwd = Path::new(r"C:\doc");
        let p = parse_blg(blg, Needed::Biber, cwd, &cwd.join(".folio\\shadow"));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].severity, Severity::Warning);
        assert_eq!(p[1].severity, Severity::Error);
        assert_eq!(p[1].line, Some(7));
        assert_eq!(p[1].file.as_deref(), Some(Path::new(r"C:\doc\refs.bib")));
        assert!(!p[1].message.contains("utf8"), "{}", p[1].message);
    }
}
