//! Spell checking with Hunspell dictionaries (via spellbook), LaTeX-aware tokenizer,
//! background worker.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use crate::highlight::MATH_ENVS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpellLang {
    Nl,
    En,
    Off,
}

impl SpellLang {
    pub fn label(self) -> &'static str {
        match self {
            SpellLang::Nl => "Nederlands",
            SpellLang::En => "English",
            SpellLang::Off => "Geen spellcheck",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            SpellLang::Nl => "NL",
            SpellLang::En => "EN",
            SpellLang::Off => "—",
        }
    }
}

/// Look for babel/polyglossia language in the preamble.
pub fn detect_lang(text: &str) -> Option<SpellLang> {
    let pre = match text.find("\\begin{document}") {
        Some(i) => &text[..i],
        None => &text[..text.len().min(4000)],
    };
    let lower = pre.to_lowercase();
    for line in lower.lines() {
        let line = line.split('%').next().unwrap_or("");
        if line.contains("babel") || line.contains("polyglossia") || line.contains("setmainlanguage") || line.contains("documentclass") {
            // Last language option in babel is the main language.
            let nl = line.rfind("dutch");
            let en = ["english", "british", "american", "ukenglish", "usenglish"].iter().filter_map(|k| line.rfind(k)).max();
            match (nl, en) {
                (Some(a), Some(b)) => return Some(if a > b { SpellLang::Nl } else { SpellLang::En }),
                (Some(_), None) => return Some(SpellLang::Nl),
                (None, Some(_)) => return Some(SpellLang::En),
                _ => {}
            }
        }
    }
    None
}

/// Commands whose braced arguments contain no prose.
const SKIP_ARG_CMDS: &[&str] = &[
    "label", "ref", "eqref", "cref", "Cref", "autoref", "pageref", "nameref", "cite", "citep", "citet",
    "parencite", "textcite", "autocite", "nocite", "usepackage", "RequirePackage", "documentclass", "input",
    "include", "includegraphics", "bibliography", "addbibresource", "bibliographystyle", "begin", "end", "url",
    "href", "newcommand", "renewcommand", "providecommand", "newenvironment", "renewenvironment", "def",
    "setlength", "addtolength", "setcounter", "addtocounter", "pagestyle", "thispagestyle", "pagenumbering",
    "hypersetup", "geometry", "definecolor", "color", "textcolor", "colorbox", "lstset", "lstinputlisting",
    "verb", "hspace", "vspace", "includepdf", "DeclareMathOperator", "graphicspath", "newtheorem", "tikz",
    "usetikzlibrary", "si", "SI", "num", "unit", "qty", "ang", "selectlanguage", "foreignlanguage", "fontsize",
    "linespread", "setmainfont", "setsansfont", "setmonofont", "bibitem", "column", "multicolumn", "cline",
    "tikzset", "pgfplotsset", "captionsetup", "sisetup", "newcolumntype", "settowidth", "resizebox", "scalebox",
];

const VERBATIM_ENVS: &[&str] = &["verbatim", "lstlisting", "minted", "tikzpicture", "comment", "filecontents", "axis", "tabular_spec"];

/// Extract prose words as (char_range, word). Skips commands, math, comments and
/// arguments of non-prose commands.
pub fn words(text: &str) -> Vec<(Range<usize>, String)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut i = 0;
    let mut math: Option<String> = None; // closing delimiter / env
    let mut skip_env: Option<String> = None;
    let starts_with = |i: usize, s: &str| -> bool {
        let mut k = i;
        for c in s.chars() {
            if k >= n || chars[k] != c {
                return false;
            }
            k += 1;
        }
        true
    };
    // Skip a balanced group starting at chars[i] == open; returns index after close.
    let skip_group = |mut i: usize, open: char, close: char| -> usize {
        let mut depth = 0i32;
        while i < n {
            let c = chars[i];
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            i += 1;
        }
        n
    };

    while i < n {
        let c = chars[i];
        // Inside a verbatim-like env: only look for its \end.
        if let Some(env) = &skip_env {
            let end = format!("\\end{{{env}}}");
            if starts_with(i, &end) {
                i += end.chars().count();
                skip_env = None;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(close) = &math {
            if c == '\\' && i + 1 < n && !chars[i + 1].is_alphabetic() {
                let two: String = chars[i..i + 2].iter().collect();
                if &two == close {
                    math = None;
                }
                i += 2;
                continue;
            }
            if c == '%' {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if close.starts_with("\\end{") {
                if starts_with(i, close) {
                    i += close.chars().count();
                    math = None;
                    continue;
                }
            } else if close == "$$" && starts_with(i, "$$") {
                math = None;
                i += 2;
                continue;
            } else if close == "$" && c == '$' {
                math = None;
                i += 1;
                continue;
            }
            i += 1;
            continue;
        }
        match c {
            '%' => {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
            }
            '$' => {
                if i + 1 < n && chars[i + 1] == '$' {
                    math = Some("$$".into());
                    i += 2;
                } else {
                    math = Some("$".into());
                    i += 1;
                }
            }
            '\\' => {
                i += 1;
                if i >= n {
                    break;
                }
                if chars[i] == '(' {
                    math = Some("\\)".into());
                    i += 1;
                    continue;
                }
                if chars[i] == '[' {
                    math = Some("\\]".into());
                    i += 1;
                    continue;
                }
                if !chars[i].is_ascii_alphabetic() {
                    i += 1;
                    continue;
                }
                let s = i;
                while i < n && (chars[i].is_ascii_alphabetic() || chars[i] == '@') {
                    i += 1;
                }
                let name: String = chars[s..i].iter().collect();
                if i < n && chars[i] == '*' {
                    i += 1;
                }
                if name == "begin" {
                    // read env name
                    let mut j = i;
                    while j < n && chars[j] == ' ' {
                        j += 1;
                    }
                    if j < n && chars[j] == '{' {
                        let e = skip_group(j, '{', '}');
                        let env: String = chars[j + 1..e.saturating_sub(1).max(j + 1)].iter().collect();
                        i = e;
                        if MATH_ENVS.contains(&env.as_str()) {
                            math = Some(format!("\\end{{{env}}}"));
                        } else if VERBATIM_ENVS.contains(&env.as_str()) {
                            skip_env = Some(env);
                        } else {
                            // Skip env arguments like {tabular}{|c|c|} or {figure}[htbp]
                            loop {
                                let mut k = i;
                                while k < n && chars[k] == ' ' {
                                    k += 1;
                                }
                                if k < n && chars[k] == '[' {
                                    i = skip_group(k, '[', ']');
                                } else if k < n && chars[k] == '{' && (env == "tabular" || env == "tabularx" || env == "array" || env == "longtable" || env == "minipage" || env == "wrapfigure" || env == "tabulary") {
                                    i = skip_group(k, '{', '}');
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                } else if SKIP_ARG_CMDS.contains(&name.as_str()) {
                    // skip following [..] and {..} groups
                    loop {
                        let mut k = i;
                        while k < n && chars[k] == ' ' {
                            k += 1;
                        }
                        if k < n && chars[k] == '[' {
                            i = skip_group(k, '[', ']');
                        } else if k < n && chars[k] == '{' {
                            i = skip_group(k, '{', '}');
                        } else {
                            break;
                        }
                    }
                } else {
                    // Skip a directly following optional argument like \item[...] or \section[...]
                    if i < n && chars[i] == '[' && !matches!(name.as_str(), "item") {
                        i = skip_group(i, '[', ']');
                    }
                }
            }
            c if c.is_alphabetic() => {
                let s = i;
                while i < n && (chars[i].is_alphabetic() || ((chars[i] == '\'' || chars[i] == '’') && i + 1 < n && chars[i + 1].is_alphabetic())) {
                    i += 1;
                }
                // Words glued to digits/underscores (identifiers) are skipped.
                let glued = (s > 0 && (chars[s - 1].is_ascii_digit() || chars[s - 1] == '_'))
                    || (i < n && (chars[i].is_ascii_digit() || chars[i] == '_'));
                if !glued && i - s > 1 {
                    out.push((s..i, chars[s..i].iter().collect()));
                }
            }
            _ => i += 1,
        }
    }
    out
}

pub struct Dicts {
    nl: Option<spellbook::Dictionary>,
    en: Option<spellbook::Dictionary>,
    user: HashSet<String>,
    pub loaded: bool,
}

impl Dicts {
    fn get(&self, l: SpellLang) -> Option<&spellbook::Dictionary> {
        match l {
            SpellLang::Nl => self.nl.as_ref(),
            SpellLang::En => self.en.as_ref(),
            SpellLang::Off => None,
        }
    }

    pub fn check(&self, l: SpellLang, w: &str) -> bool {
        if self.user.contains(w) || self.user.contains(&w.to_lowercase()) {
            return true;
        }
        // All-caps abbreviations (NASA, PDF) are fine.
        if w.chars().all(|c| c.is_uppercase()) {
            return true;
        }
        match self.get(l) {
            Some(d) => d.check(w) || d.check(&w.replace('’', "'")),
            None => true,
        }
    }

    pub fn suggest(&self, l: SpellLang, w: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(d) = self.get(l) {
            d.suggest(w, &mut out);
        }
        out.truncate(8);
        out
    }
}

fn user_dict_path() -> PathBuf {
    crate::config::config_dir().join("user_dictionary.txt")
}

pub fn assets_dir() -> PathBuf {
    // Next to the executable (release layout), else the source tree (cargo run).
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            let a = d.join("assets");
            if a.exists() {
                return a;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

pub struct CheckRequest {
    pub doc_id: u64,
    pub version: u64,
    pub text: String,
    pub lang: SpellLang,
}

pub struct CheckResult {
    pub doc_id: u64,
    pub version: u64,
    pub errors: Vec<Range<usize>>,
    pub word_count: usize,
}

pub struct SpellService {
    pub dicts: Arc<RwLock<Dicts>>,
    tx: Sender<CheckRequest>,
    pub rx: Receiver<CheckResult>,
}

impl SpellService {
    pub fn start(ctx: egui::Context) -> Self {
        let dicts = Arc::new(RwLock::new(Dicts { nl: None, en: None, user: HashSet::new(), loaded: false }));
        let (tx, req_rx) = std::sync::mpsc::channel::<CheckRequest>();
        let (res_tx, rx) = std::sync::mpsc::channel::<CheckResult>();
        let d2 = dicts.clone();
        std::thread::Builder::new()
            .name("spell".into())
            .spawn(move || {
                let dir = assets_dir().join("dict");
                let load = |name: &str| -> Option<spellbook::Dictionary> {
                    let aff = std::fs::read_to_string(dir.join(format!("{name}.aff"))).ok()?;
                    let dic = std::fs::read_to_string(dir.join(format!("{name}.dic"))).ok()?;
                    spellbook::Dictionary::new(&aff, &dic).ok()
                };
                let user: HashSet<String> = std::fs::read_to_string(user_dict_path())
                    .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
                    .unwrap_or_default();
                {
                    let mut d = d2.write().unwrap();
                    d.user = user;
                    d.loaded = true;
                }
                ctx.request_repaint();
                // Dictionaries are loaded lazily, only for languages actually used.
                let mut tried: HashSet<SpellLang> = HashSet::new();
                let mut ensure = |lang: SpellLang| {
                    if lang == SpellLang::Off || !tried.insert(lang) {
                        return;
                    }
                    let dict = load(if lang == SpellLang::Nl { "nl_NL" } else { "en_US" });
                    let mut d = d2.write().unwrap();
                    match lang {
                        SpellLang::Nl => d.nl = dict,
                        SpellLang::En => d.en = dict,
                        SpellLang::Off => {}
                    }
                };
                while let Ok(mut req) = req_rx.recv() {
                    ensure(req.lang);
                    // Only handle the newest request per document.
                    while let Ok(newer) = req_rx.try_recv() {
                        if newer.doc_id == req.doc_id {
                            req = newer;
                        } else {
                            ensure(req.lang);
                            let r = run_check(&d2, &req);
                            let _ = res_tx.send(r);
                            req = newer;
                        }
                    }
                    ensure(req.lang);
                    let r = run_check(&d2, &req);
                    let _ = res_tx.send(r);
                    ctx.request_repaint();
                }
            })
            .expect("spawn spell thread");
        Self { dicts, tx, rx }
    }

    pub fn request(&self, req: CheckRequest) {
        let _ = self.tx.send(req);
    }

    pub fn add_user_word(&self, w: &str) {
        let mut d = self.dicts.write().unwrap();
        d.user.insert(w.to_string());
        let mut words: Vec<&String> = d.user.iter().collect();
        words.sort();
        let s = words.iter().map(|w| w.as_str()).collect::<Vec<_>>().join("\n");
        let _ = std::fs::create_dir_all(crate::config::config_dir());
        let _ = std::fs::write(user_dict_path(), s);
    }

    pub fn ignore_word(&self, w: &str) {
        self.dicts.write().unwrap().user.insert(w.to_string());
    }

    pub fn is_loaded(&self) -> bool {
        self.dicts.read().map(|d| d.loaded).unwrap_or(false)
    }
}

fn run_check(dicts: &Arc<RwLock<Dicts>>, req: &CheckRequest) -> CheckResult {
    let ws = words(&req.text);
    let word_count = ws.len();
    let mut errors = Vec::new();
    if req.lang != SpellLang::Off {
        let d = dicts.read().unwrap();
        for (r, w) in ws {
            if !d.check(req.lang, &w) {
                // Hyphenated words / compounds: accept if each part is fine.
                errors.push(r);
            }
        }
    }
    CheckResult { doc_id: req.doc_id, version: req.version, errors, word_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(s: &str) -> Vec<String> {
        words(s).into_iter().map(|(_, w)| w).collect()
    }

    #[test]
    fn skips_latex() {
        let w = ws(r"\section{Inleiding} Dit is $x + fout$ een \cite{knuth84} test % comment wrng");
        assert_eq!(w, vec!["Inleiding", "Dit", "is", "een", "test"]);
    }

    #[test]
    fn skips_args_and_envs() {
        let w = ws("\\usepackage[dutch]{babel}\n\\begin{figure}[htbp] Hallo \\label{fig:abc}\\end{figure}\n\\begin{align} abc \\end{align} klaar");
        assert_eq!(w, vec!["Hallo", "klaar"]);
    }

    #[test]
    fn display_math() {
        let w = ws(r"voor \[ \alpha beta \] na \( x \) eind $$ yy $$ ok");
        assert_eq!(w, vec!["voor", "na", "eind", "ok"]);
    }

    #[test]
    fn char_ranges() {
        let s = "héllo wörld";
        let r = words(s);
        assert_eq!(r[1].0, 6..11);
    }

    #[test]
    fn detect() {
        assert_eq!(detect_lang("\\usepackage[english,dutch]{babel}\n\\begin{document}"), Some(SpellLang::Nl));
        assert_eq!(detect_lang("\\usepackage[english]{babel}"), Some(SpellLang::En));
        assert_eq!(detect_lang("\\documentclass{article}"), None);
    }
}
