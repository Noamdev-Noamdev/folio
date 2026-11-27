//! Autocomplete: commands, environments, labels, citations, packages, files.
//! Snippets use `$1`, `$2`, â€¦ tab stops and `$0` as the final cursor position.

use std::ops::Range;

pub struct Snippet {
    pub text: String,
    /// Tab stops as char ranges into `text` (ordered; final `$0` last).
    pub stops: Vec<Range<usize>>,
}

/// Expand `$1`, `${1:default}`, `$0`. Each line after the first gets `indent` prepended.
pub fn expand(src: &str, indent: &str) -> Snippet {
    let mut text = String::new();
    let mut numbered: Vec<(u32, Range<usize>)> = Vec::new();
    let mut chars = src.chars().peekable();
    let mut n = 0usize; // char count of text
    while let Some(c) = chars.next() {
        if c == '$' {
            if chars.peek() == Some(&'{') {
                chars.next();
                let mut num = String::new();
                while let Some(&d) = chars.peek() {
                    if d.is_ascii_digit() {
                        num.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let mut default = String::new();
                if chars.peek() == Some(&':') {
                    chars.next();
                    for d in chars.by_ref() {
                        if d == '}' {
                            break;
                        }
                        default.push(d);
                    }
                } else {
                    chars.next();
                }
                let start = n;
                text.push_str(&default);
                n += default.chars().count();
                numbered.push((num.parse().unwrap_or(0), start..n));
                continue;
            }
            if let Some(&d) = chars.peek() {
                if d.is_ascii_digit() {
                    chars.next();
                    numbered.push((d.to_digit(10).unwrap(), n..n));
                    continue;
                }
            }
        }
        text.push(c);
        n += 1;
        if c == '\n' {
            text.push_str(indent);
            n += indent.chars().count();
        }
    }
    numbered.sort_by_key(|(k, _)| if *k == 0 { u32::MAX } else { *k });
    let stops = numbered.into_iter().map(|(_, r)| r).collect();
    Snippet { text, stops }
}

/// (trigger, snippet, description)
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("\\section", "\\section{$1}$0", "sectie"),
    ("\\section*", "\\section*{$1}$0", "sectie zonder nummer"),
    ("\\subsection", "\\subsection{$1}$0", "subsectie"),
    ("\\subsection*", "\\subsection*{$1}$0", ""),
    ("\\subsubsection", "\\subsubsection{$1}$0", ""),
    ("\\chapter", "\\chapter{$1}$0", "hoofdstuk"),
    ("\\part", "\\part{$1}$0", ""),
    ("\\paragraph", "\\paragraph{$1}$0", ""),
    ("\\begin", "\\begin{", "omgeving"),
    ("\\textbf", "\\textbf{$1}$0", "vet"),
    ("\\textit", "\\textit{$1}$0", "cursief"),
    ("\\emph", "\\emph{$1}$0", "nadruk"),
    ("\\underline", "\\underline{$1}$0", ""),
    ("\\texttt", "\\texttt{$1}$0", "monospace"),
    ("\\textsc", "\\textsc{$1}$0", "kleinkapitaal"),
    ("\\textsf", "\\textsf{$1}$0", ""),
    ("\\textrm", "\\textrm{$1}$0", ""),
    ("\\text", "\\text{$1}$0", "tekst in wiskunde"),
    ("\\mathrm", "\\mathrm{$1}$0", ""),
    ("\\mathbf", "\\mathbf{$1}$0", ""),
    ("\\mathbb", "\\mathbb{$1}$0", "â„, â„•, â€¦"),
    ("\\mathcal", "\\mathcal{$1}$0", ""),
    ("\\mathit", "\\mathit{$1}$0", ""),
    ("\\boldsymbol", "\\boldsymbol{$1}$0", ""),
    ("\\vec", "\\vec{$1}$0", ""),
    ("\\hat", "\\hat{$1}$0", ""),
    ("\\bar", "\\bar{$1}$0", ""),
    ("\\overline", "\\overline{$1}$0", ""),
    ("\\tilde", "\\tilde{$1}$0", ""),
    ("\\dot", "\\dot{$1}$0", ""),
    ("\\ddot", "\\ddot{$1}$0", ""),
    ("\\frac", "\\frac{$1}{$2}$0", "breuk"),
    ("\\dfrac", "\\dfrac{$1}{$2}$0", ""),
    ("\\tfrac", "\\tfrac{$1}{$2}$0", ""),
    ("\\sqrt", "\\sqrt{$1}$0", "wortel"),
    ("\\binom", "\\binom{$1}{$2}$0", ""),
    ("\\sum", "\\sum_{${1:i=1}}^{${2:n}} $0", "som"),
    ("\\prod", "\\prod_{${1:i=1}}^{${2:n}} $0", "product"),
    ("\\int", "\\int_{${1:a}}^{${2:b}} $3 \\,\\mathrm{d}${4:x}$0", "integraal"),
    ("\\iint", "\\iint $0", ""),
    ("\\oint", "\\oint $0", ""),
    ("\\lim", "\\lim_{${1:x \\to \\infty}} $0", "limiet"),
    ("\\left(", "\\left( $1 \\right)$0", ""),
    ("\\left[", "\\left[ $1 \\right]$0", ""),
    ("\\left\\{", "\\left\\{ $1 \\right\\}$0", ""),
    ("\\left|", "\\left| $1 \\right|$0", ""),
    ("\\langle", "\\langle $1 \\rangle$0", ""),
    ("\\label", "\\label{$1}$0", "label"),
    ("\\ref", "\\ref{$1}$0", "verwijzing"),
    ("\\eqref", "\\eqref{$1}$0", "vergelijking-verwijzing"),
    ("\\autoref", "\\autoref{$1}$0", ""),
    ("\\cref", "\\cref{$1}$0", ""),
    ("\\pageref", "\\pageref{$1}$0", ""),
    ("\\cite", "\\cite{$1}$0", "citaat"),
    ("\\citep", "\\citep{$1}$0", ""),
    ("\\citet", "\\citet{$1}$0", ""),
    ("\\parencite", "\\parencite{$1}$0", ""),
    ("\\textcite", "\\textcite{$1}$0", ""),
    ("\\footnote", "\\footnote{$1}$0", "voetnoot"),
    ("\\url", "\\url{$1}$0", ""),
    ("\\href", "\\href{$1}{$2}$0", ""),
    ("\\includegraphics", "\\includegraphics[width=${1:0.8}\\textwidth]{$2}$0", "afbeelding"),
    ("\\caption", "\\caption{$1}$0", "bijschrift"),
    ("\\centering", "\\centering", ""),
    ("\\item", "\\item $0", ""),
    ("\\usepackage", "\\usepackage{$1}$0", "pakket"),
    ("\\documentclass", "\\documentclass[${1:11pt}]{${2:article}}$0", ""),
    ("\\title", "\\title{$1}$0", ""),
    ("\\author", "\\author{$1}$0", ""),
    ("\\date", "\\date{${1:\\today}}$0", ""),
    ("\\maketitle", "\\maketitle", ""),
    ("\\tableofcontents", "\\tableofcontents", "inhoudsopgave"),
    ("\\listoffigures", "\\listoffigures", ""),
    ("\\listoftables", "\\listoftables", ""),
    ("\\newpage", "\\newpage", ""),
    ("\\clearpage", "\\clearpage", ""),
    ("\\noindent", "\\noindent", ""),
    ("\\newline", "\\newline", ""),
    ("\\linebreak", "\\linebreak", ""),
    ("\\hspace", "\\hspace{$1}$0", ""),
    ("\\vspace", "\\vspace{$1}$0", ""),
    ("\\hfill", "\\hfill", ""),
    ("\\vfill", "\\vfill", ""),
    ("\\textwidth", "\\textwidth", ""),
    ("\\linewidth", "\\linewidth", ""),
    ("\\input", "\\input{$1}$0", ""),
    ("\\include", "\\include{$1}$0", ""),
    ("\\bibliography", "\\bibliography{$1}$0", ""),
    ("\\bibliographystyle", "\\bibliographystyle{${1:plain}}$0", ""),
    ("\\addbibresource", "\\addbibresource{$1.bib}$0", ""),
    ("\\printbibliography", "\\printbibliography", ""),
    ("\\newcommand", "\\newcommand{\\$1}[$2]{$3}$0", ""),
    ("\\renewcommand", "\\renewcommand{\\$1}{$2}$0", ""),
    ("\\DeclareMathOperator", "\\DeclareMathOperator{\\$1}{$2}$0", ""),
    ("\\hline", "\\hline", ""),
    ("\\toprule", "\\toprule", ""),
    ("\\midrule", "\\midrule", ""),
    ("\\bottomrule", "\\bottomrule", ""),
    ("\\multicolumn", "\\multicolumn{$1}{${2:c}}{$3}$0", ""),
    ("\\textcolor", "\\textcolor{$1}{$2}$0", ""),
    ("\\today", "\\today", ""),
    ("\\LaTeX", "\\LaTeX", ""),
    ("\\ldots", "\\ldots", "â€¦"),
    ("\\cdots", "\\cdots", "â‹¯"),
    ("\\cdot", "\\cdot", "Â·"),
    ("\\times", "\\times", "Ã—"),
    ("\\div", "\\div", "Ã·"),
    ("\\pm", "\\pm", "Â±"),
    ("\\mp", "\\mp", "âˆ“"),
    ("\\leq", "\\leq", "â‰¤"),
    ("\\geq", "\\geq", "â‰¥"),
    ("\\neq", "\\neq", "â‰ "),
    ("\\approx", "\\approx", "â‰ˆ"),
    ("\\equiv", "\\equiv", "â‰¡"),
    ("\\sim", "\\sim", "âˆ¼"),
    ("\\propto", "\\propto", "âˆ"),
    ("\\infty", "\\infty", "âˆž"),
    ("\\partial", "\\partial", "âˆ‚"),
    ("\\nabla", "\\nabla", "âˆ‡"),
    ("\\forall", "\\forall", "âˆ€"),
    ("\\exists", "\\exists", "âˆƒ"),
    ("\\in", "\\in", "âˆˆ"),
    ("\\notin", "\\notin", "âˆ‰"),
    ("\\subset", "\\subset", "âŠ‚"),
    ("\\subseteq", "\\subseteq", "âŠ†"),
    ("\\cup", "\\cup", "âˆª"),
    ("\\cap", "\\cap", "âˆ©"),
    ("\\emptyset", "\\emptyset", "âˆ…"),
    ("\\setminus", "\\setminus", "âˆ–"),
    ("\\to", "\\to", "â†’"),
    ("\\rightarrow", "\\rightarrow", "â†’"),
    ("\\leftarrow", "\\leftarrow", "â†"),
    ("\\Rightarrow", "\\Rightarrow", "â‡’"),
    ("\\Leftarrow", "\\Leftarrow", "â‡"),
    ("\\Leftrightarrow", "\\Leftrightarrow", "â‡”"),
    ("\\iff", "\\iff", "âŸº"),
    ("\\implies", "\\implies", "âŸ¹"),
    ("\\mapsto", "\\mapsto", "â†¦"),
    ("\\alpha", "\\alpha", "Î±"),
    ("\\beta", "\\beta", "Î²"),
    ("\\gamma", "\\gamma", "Î³"),
    ("\\Gamma", "\\Gamma", "Î“"),
    ("\\delta", "\\delta", "Î´"),
    ("\\Delta", "\\Delta", "Î”"),
    ("\\epsilon", "\\epsilon", "Ïµ"),
    ("\\varepsilon", "\\varepsilon", "Îµ"),
    ("\\zeta", "\\zeta", "Î¶"),
    ("\\eta", "\\eta", "Î·"),
    ("\\theta", "\\theta", "Î¸"),
    ("\\Theta", "\\Theta", "Î˜"),
    ("\\vartheta", "\\vartheta", "Ï‘"),
    ("\\iota", "\\iota", "Î¹"),
    ("\\kappa", "\\kappa", "Îº"),
    ("\\lambda", "\\lambda", "Î»"),
    ("\\Lambda", "\\Lambda", "Î›"),
    ("\\mu", "\\mu", "Î¼"),
    ("\\nu", "\\nu", "Î½"),
    ("\\xi", "\\xi", "Î¾"),
    ("\\Xi", "\\Xi", "Îž"),
    ("\\pi", "\\pi", "Ï€"),
    ("\\Pi", "\\Pi", "Î "),
    ("\\rho", "\\rho", "Ï"),
    ("\\sigma", "\\sigma", "Ïƒ"),
    ("\\Sigma", "\\Sigma", "Î£"),
    ("\\tau", "\\tau", "Ï„"),
    ("\\upsilon", "\\upsilon", "Ï…"),
    ("\\phi", "\\phi", "Ï•"),
    ("\\varphi", "\\varphi", "Ï†"),
    ("\\Phi", "\\Phi", "Î¦"),
    ("\\chi", "\\chi", "Ï‡"),
    ("\\psi", "\\psi", "Ïˆ"),
    ("\\Psi", "\\Psi", "Î¨"),
    ("\\omega", "\\omega", "Ï‰"),
    ("\\Omega", "\\Omega", "Î©"),
    ("\\sin", "\\sin", ""),
    ("\\cos", "\\cos", ""),
    ("\\tan", "\\tan", ""),
    ("\\log", "\\log", ""),
    ("\\ln", "\\ln", ""),
    ("\\exp", "\\exp", ""),
    ("\\max", "\\max", ""),
    ("\\min", "\\min", ""),
    ("\\det", "\\det", ""),
    ("\\quad", "\\quad", ""),
    ("\\qquad", "\\qquad", ""),
];

/// (name, body snippet inside the environment, description)
pub const ENVIRONMENTS: &[(&str, &str, &str)] = &[
    ("itemize", "\t\\item $0", "opsomming"),
    ("enumerate", "\t\\item $0", "genummerde lijst"),
    ("description", "\t\\item[$1] $0", ""),
    ("equation", "\t$0", "vergelijking"),
    ("equation*", "\t$0", ""),
    ("align", "\t$0", "uitgelijnde vergelijkingen"),
    ("align*", "\t$0", ""),
    ("gather", "\t$0", ""),
    ("multline", "\t$0", ""),
    ("cases", "\t$1 & \\text{als } $2 \\\\\n\t$0", ""),
    ("matrix", "\t$0", ""),
    ("pmatrix", "\t$0", ""),
    ("bmatrix", "\t$0", ""),
    ("figure", "\t\\centering\n\t\\includegraphics[width=${2:0.8}\\textwidth]{$3}\n\t\\caption{$4}\n\t\\label{fig:$5}$0", "figuur"),
    ("table", "\t\\centering\n\t\\caption{$2}\n\t\\label{tab:$3}\n\t\\begin{tabular}{${4:lll}}\n\t\t\\hline\n\t\t$0\n\t\t\\hline\n\t\\end{tabular}", "tabel"),
    ("tabular", "\t$0", ""),
    ("center", "\t$0", ""),
    ("flushleft", "\t$0", ""),
    ("flushright", "\t$0", ""),
    ("minipage", "\t$0", ""),
    ("abstract", "\t$0", "samenvatting"),
    ("quote", "\t$0", ""),
    ("verbatim", "$0", ""),
    ("lstlisting", "$0", "code"),
    ("theorem", "\t$0", ""),
    ("lemma", "\t$0", ""),
    ("proof", "\t$0", "bewijs"),
    ("definition", "\t$0", ""),
    ("frame", "\t\\frametitle{$1}\n\t$0", "beamer-slide"),
    ("tikzpicture", "\t$0", ""),
    ("document", "$0", ""),
];

pub const PACKAGES: &[&str] = &[
    "amsmath", "amssymb", "amsthm", "mathtools", "graphicx", "hyperref", "geometry", "babel", "inputenc",
    "fontenc", "lmodern", "microtype", "booktabs", "tabularx", "longtable", "multirow", "xcolor", "tikz",
    "pgfplots", "siunitx", "biblatex", "natbib", "cleveref", "caption", "subcaption", "float", "listings",
    "minted", "enumitem", "fancyhdr", "titlesec", "csquotes", "physics", "bm", "url", "parskip", "setspace",
    "appendix", "pdfpages", "wrapfig", "chemformula", "mhchem", "algorithm2e", "algorithmicx", "todonotes",
    "lipsum", "blindtext", "fontspec", "polyglossia", "xspace", "array", "makecell", "tcolorbox",
];

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub detail: String,
    /// Snippet source to insert in place of the typed word.
    pub insert: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Context {
    Command,
    Env,
    Ref,
    Cite,
    Package,
    File,
    /// @article etc. in a .bib file
    BibEntry,
}

/// Figure out what is being completed at char index `cursor`.
/// Returns (context, char range of the word to replace, prefix typed so far).
/// In a .bib file: @art| at the start of an entry.
pub fn bib_context_at(text: &str, cursor: usize) -> Option<(Context, Range<usize>, String)> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    let n = before.len();
    let mut i = n;
    while i > 0 && before[i - 1].is_ascii_alphabetic() {
        i -= 1;
    }
    if i > 0 && before[i - 1] == '@' {
        let prefix: String = before[i - 1..n].iter().collect();
        return Some((Context::BibEntry, i - 1..n, prefix));
    }
    None
}

/// (type, snippet, description) for .bib entries; \ is the citation key.
pub const BIB_ENTRIES: &[(&str, &str, &str)] = &[
    ("@article", "@article{${1:sleutel},\n  author  = {$2},\n  title   = {$3},\n  journal = {$4},\n  year    = {$5},\n  volume  = {$6},\n  number  = {$7},\n  pages   = {$8},\n  doi     = {$9},\n}\n$0", "tijdschriftartikel"),
    ("@book", "@book{${1:sleutel},\n  author    = {$2},\n  title     = {$3},\n  publisher = {$4},\n  year      = {$5},\n  edition   = {$6},\n}\n$0", "boek"),
    ("@incollection", "@incollection{${1:sleutel},\n  author    = {$2},\n  title     = {$3},\n  booktitle = {$4},\n  editor    = {$5},\n  publisher = {$6},\n  year      = {$7},\n  pages     = {$8},\n}\n$0", "hoofdstuk in bundel"),
    ("@inproceedings", "@inproceedings{${1:sleutel},\n  author    = {$2},\n  title     = {$3},\n  booktitle = {$4},\n  year      = {$5},\n  pages     = {$6},\n}\n$0", "conferentiepaper"),
    ("@online", "@online{${1:sleutel},\n  author  = {$2},\n  title   = {$3},\n  url     = {$4},\n  urldate = {$5},\n  year    = {$6},\n}\n$0", "website (biblatex)"),
    ("@misc", "@misc{${1:sleutel},\n  author       = {$2},\n  title        = {$3},\n  howpublished = {\\url{$4}},\n  note         = {Geraadpleegd op $5},\n  year         = {$6},\n}\n$0", "overig / website (BibTeX)"),
    ("@phdthesis", "@phdthesis{${1:sleutel},\n  author = {$2},\n  title  = {$3},\n  school = {$4},\n  year   = {$5},\n}\n$0", "proefschrift"),
    ("@mastersthesis", "@mastersthesis{${1:sleutel},\n  author = {$2},\n  title  = {$3},\n  school = {$4},\n  year   = {$5},\n}\n$0", "masterscriptie"),
    ("@techreport", "@techreport{${1:sleutel},\n  author      = {$2},\n  title       = {$3},\n  institution = {$4},\n  year        = {$5},\n  number      = {$6},\n}\n$0", "rapport"),
    ("@manual", "@manual{${1:sleutel},\n  title        = {$2},\n  organization = {$3},\n  year         = {$4},\n}\n$0", "handleiding"),
];

pub fn bib_entry_items() -> impl Iterator<Item = Item> {
    BIB_ENTRIES.iter().map(|(t, s, d)| Item { label: (*t).into(), detail: (*d).into(), insert: (*s).into() })
}

pub fn context_at(text: &str, cursor: usize) -> Option<(Context, Range<usize>, String)> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    let n = before.len();
    // Walk back over the word.
    let mut i = n;
    while i > 0 && (before[i - 1].is_alphanumeric() || matches!(before[i - 1], '*' | ':' | '-' | '_' | '.' | '/')) {
        i -= 1;
    }
    if i > 0 && before[i - 1] == '\\' {
        let word: String = before[i..n].iter().collect();
        if word.chars().all(|c| c.is_ascii_alphabetic() || c == '*') && !word.is_empty() {
            return Some((Context::Command, i - 1..n, format!("\\{word}")));
        }
        return None;
    }
    // Inside a {...} argument? Find the opening brace on this line.
    let mut j = n;
    while j > 0 && before[j - 1] != '{' && before[j - 1] != '}' && before[j - 1] != '\n' {
        j -= 1;
    }
    if j == 0 || before[j - 1] != '{' {
        return None;
    }
    // Command name before '{' (skipping one [..] optional arg).
    let mut k = j - 1;
    if k > 0 && before[k - 1] == ']' {
        while k > 0 && before[k - 1] != '[' {
            k -= 1;
        }
        k = k.saturating_sub(1);
    }
    let mut s = k;
    while s > 0 && (before[s - 1].is_ascii_alphabetic() || before[s - 1] == '*') {
        s -= 1;
    }
    if s == 0 || before[s - 1] != '\\' {
        return None;
    }
    let cmd: String = before[s..k].iter().collect();
    // Current item (after the last comma for \cite{a,b}).
    let mut w = n;
    while w > j && before[w - 1] != ',' {
        w -= 1;
    }
    while w < n && before[w] == ' ' {
        w += 1;
    }
    let prefix: String = before[w..n].iter().collect();
    let ctx = match cmd.as_str() {
        "begin" | "end" => Context::Env,
        "ref" | "eqref" | "autoref" | "cref" | "Cref" | "pageref" | "nameref" | "vref" => Context::Ref,
        "cite" | "citep" | "citet" | "parencite" | "textcite" | "autocite" | "footcite" | "nocite" | "citeauthor" | "citeyear" => Context::Cite,
        "usepackage" | "RequirePackage" => Context::Package,
        "includegraphics" | "input" | "include" | "includepdf" | "lstinputlisting" | "addbibresource" | "bibliography" => Context::File,
        _ => return None,
    };
    Some((ctx, w..n, prefix))
}

/// Simple fuzzy-ish ranking: prefix match first, then substring.
pub fn rank(cands: impl Iterator<Item = Item>, prefix: &str, limit: usize) -> Vec<Item> {
    let p = prefix.to_lowercase();
    let mut scored: Vec<(u8, usize, Item)> = cands
        .filter_map(|it| {
            let l = it.label.to_lowercase();
            if l == p {
                Some((0, l.len(), it))
            } else if l.starts_with(&p) {
                Some((1, l.len(), it))
            } else if p.len() >= 3 && l.contains(&p[1.min(p.len())..]) {
                Some((2, l.len(), it))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.label.cmp(&b.2.label)));
    scored.dedup_by(|a, b| a.2.label == b.2.label);
    scored.into_iter().take(limit).map(|(_, _, it)| it).collect()
}

pub fn command_items() -> impl Iterator<Item = Item> {
    COMMANDS.iter().map(|(t, s, d)| Item { label: (*t).into(), detail: (*d).into(), insert: (*s).into() })
}

pub fn env_items() -> impl Iterator<Item = Item> {
    ENVIRONMENTS.iter().map(|(n, body, d)| Item { label: (*n).into(), detail: (*d).into(), insert: (*body).into() })
}

/// Collect \label{...} keys from texts.
pub fn labels<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out = Vec::new();
    for t in texts {
        let mut rest = t;
        while let Some(p) = rest.find("\\label{") {
            rest = &rest[p + 7..];
            if let Some(e) = rest.find('}') {
                out.push(rest[..e].to_string());
                rest = &rest[e..];
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Collect @type{key, entries from .bib text.
pub fn bib_keys(bib: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = bib;
    while let Some(p) = rest.find('@') {
        rest = &rest[p + 1..];
        let Some(b) = rest.find(['{', '(']) else { break };
        let kind = rest[..b].trim().to_lowercase();
        if kind == "comment" || kind == "string" || kind == "preamble" || kind.contains(char::is_whitespace) {
            continue;
        }
        let after = &rest[b + 1..];
        let Some(c) = after.find(',') else { continue };
        let key = after[..c].trim().to_string();
        // title for the description
        let entry = &after[c..after.len().min(c + 800)];
        let title = entry
            .to_lowercase()
            .find("title")
            .and_then(|tp| {
                let seg = &entry[tp..];
                let s = seg.find(['{', '"'])?;
                let e = seg[s + 1..].find(['}', '"'])?;
                Some(seg[s + 1..s + 1 + e].to_string())
            })
            .unwrap_or(kind);
        if !key.is_empty() {
            out.push((key, title));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_expand() {
        let s = expand("\\frac{$1}{$2}$0", "");
        assert_eq!(s.text, "\\frac{}{}");
        assert_eq!(s.stops, vec![6..6, 8..8, 9..9]);
        let s = expand("\\sum_{${1:i=1}}^{${2:n}} $0", "");
        assert_eq!(s.text, "\\sum_{i=1}^{n} ");
        assert_eq!(s.stops[0], 6..9);
        let s = expand("\\begin{x}\n\t$0\n\\end{x}", "  ");
        assert_eq!(s.text, "\\begin{x}\n  \t\n  \\end{x}");
    }

    #[test]
    fn contexts() {
        let t = "hello \\sec";
        let (c, r, p) = context_at(t, t.chars().count()).unwrap();
        assert_eq!(c, Context::Command);
        assert_eq!(r, 6..10);
        assert_eq!(p, "\\sec");
        let t = "see \\ref{fig:";
        let (c, _, p) = context_at(t, t.chars().count()).unwrap();
        assert_eq!(c, Context::Ref);
        assert_eq!(p, "fig:");
        let t = "\\cite{a, kn";
        let (c, r, p) = context_at(t, t.chars().count()).unwrap();
        assert_eq!(c, Context::Cite);
        assert_eq!(p, "kn");
        assert_eq!(r, 9..11);
        let t = "\\usepackage[utf8]{inp";
        assert_eq!(context_at(t, t.chars().count()).unwrap().0, Context::Package);
        let t = "\\begin{ali";
        assert_eq!(context_at(t, t.chars().count()).unwrap().0, Context::Env);
        assert!(context_at("plain text", 10).is_none());
    }

    #[test]
    fn bib() {
        let k = bib_keys("@article{knuth84,\n title={The TeXbook},\n}\n@comment{x}\n@book{lamport, title = \"LaTeX\"}");
        assert_eq!(k[0], ("knuth84".into(), "The TeXbook".into()));
        assert_eq!(k[1].0, "lamport");
    }
}
