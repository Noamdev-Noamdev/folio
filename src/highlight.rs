//! LaTeX syntax highlighting -> egui LayoutJob.

use egui::epaint::text::ByteIndex;
use egui::text::{LayoutJob, LayoutSection, TextFormat};
use egui::{Color32, FontId};

use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Text,
    Command,
    Section,
    Env,
    Math,
    Comment,
    Bracket,
    Arg,
}

pub const MATH_ENVS: &[&str] = &[
    "equation", "equation*", "align", "align*", "gather", "gather*", "multline", "multline*", "flalign",
    "flalign*", "eqnarray", "eqnarray*", "displaymath", "math", "alignat", "alignat*",
];

const SECTION_CMDS: &[&str] =
    &["part", "chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph", "title", "maketitle"];

/// Commands whose first braced argument is a key/name (colored as `Arg`).
const KEY_ARG_CMDS: &[&str] = &[
    "label", "ref", "eqref", "cref", "Cref", "autoref", "pageref", "cite", "citep", "citet", "parencite",
    "textcite", "autocite", "usepackage", "documentclass", "input", "include", "includegraphics",
    "bibliography", "addbibresource", "bibliographystyle", "nameref",
];

/// Produces (byte_range, token) spans covering the whole text.
pub fn tokenize(text: &str) -> Vec<(usize, usize, Tok)> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out: Vec<(usize, usize, Tok)> = Vec::with_capacity(n / 8);
    let push = |out: &mut Vec<(usize, usize, Tok)>, s: usize, e: usize, t: Tok| {
        if e <= s {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.2 == t && last.1 == s {
                last.1 = e;
                return;
            }
        }
        out.push((s, e, t));
    };

    // Math state: None, or the closing delimiter we wait for.
    #[derive(PartialEq)]
    enum M {
        No,
        Dollar,
        DDollar,
        Paren,
        Bracket,
        Env(String),
    }
    let mut math = M::No;
    let mut i = 0;
    // Pending: next `{...}` is an env name or key argument.
    let mut pending_arg: Option<Tok> = None;
    let mut pending_env_begin = false;
    let mut pending_env_end = false;

    while i < n {
        let c = b[i];
        let in_math = math != M::No;
        match c {
            b'%' => {
                let e = text[i..].find('\n').map_or(n, |k| i + k);
                push(&mut out, i, e, Tok::Comment);
                i = e;
            }
            b'\\' => {
                let s = i;
                i += 1;
                if i < n && b[i].is_ascii_alphabetic() {
                    while i < n && (b[i].is_ascii_alphabetic() || b[i] == b'@') {
                        i += 1;
                    }
                    if i < n && b[i] == b'*' {
                        i += 1;
                    }
                    let name = &text[s + 1..i];
                    let name_nostar = name.trim_end_matches('*');
                    let tok = if in_math {
                        Tok::Math
                    } else if SECTION_CMDS.contains(&name_nostar) {
                        Tok::Section
                    } else if name == "begin" || name == "end" {
                        Tok::Env
                    } else {
                        Tok::Command
                    };
                    push(&mut out, s, i, tok);
                    if name == "begin" {
                        pending_env_begin = true;
                        pending_arg = Some(Tok::Env);
                    } else if name == "end" {
                        pending_env_end = true;
                        pending_arg = Some(Tok::Env);
                    } else if KEY_ARG_CMDS.contains(&name_nostar) {
                        pending_arg = Some(Tok::Arg);
                    } else if !in_math {
                        pending_arg = None;
                    }
                } else if i < n {
                    let ch = text[i..].chars().next().unwrap();
                    let e = i + ch.len_utf8();
                    match (ch, &math) {
                        ('(', M::No) => {
                            math = M::Paren;
                            push(&mut out, s, e, Tok::Math);
                        }
                        ('[', M::No) => {
                            math = M::Bracket;
                            push(&mut out, s, e, Tok::Math);
                        }
                        (')', M::Paren) | (']', M::Bracket) => {
                            push(&mut out, s, e, Tok::Math);
                            math = M::No;
                        }
                        _ => push(&mut out, s, e, if in_math { Tok::Math } else { Tok::Command }),
                    }
                    i = e;
                } else {
                    push(&mut out, s, i, Tok::Command);
                }
            }
            b'$' => {
                let dbl = i + 1 < n && b[i + 1] == b'$';
                let len = if dbl { 2 } else { 1 };
                match math {
                    M::No => math = if dbl { M::DDollar } else { M::Dollar },
                    M::Dollar if !dbl => {
                        push(&mut out, i, i + 1, Tok::Math);
                        math = M::No;
                        i += 1;
                        continue;
                    }
                    M::DDollar if dbl => {
                        push(&mut out, i, i + 2, Tok::Math);
                        math = M::No;
                        i += 2;
                        continue;
                    }
                    _ => {}
                }
                push(&mut out, i, i + len, Tok::Math);
                i += len;
            }
            b'{' if pending_arg.is_some() => {
                let tok = pending_arg.take().unwrap();
                push(&mut out, i, i + 1, Tok::Bracket);
                let close = text[i + 1..].find(['}', '\n']).map_or(n, |k| i + 1 + k);
                let name = &text[i + 1..close];
                push(&mut out, i + 1, close, if in_math && tok == Tok::Arg { Tok::Math } else { tok });
                if pending_env_begin && MATH_ENVS.contains(&name) && math == M::No {
                    math = M::Env(name.to_string());
                } else if pending_env_end {
                    if let M::Env(env) = &math {
                        if env == name {
                            math = M::No;
                        }
                    }
                }
                pending_env_begin = false;
                pending_env_end = false;
                i = close;
                if i < n && b[i] == b'}' {
                    push(&mut out, i, i + 1, Tok::Bracket);
                    i += 1;
                }
            }
            b'{' | b'}' | b'[' | b']' => {
                // An optional argument [..] keeps a pending key arg alive (\usepackage[x]{y}).
                if c == b'{' {
                    pending_arg = None;
                    pending_env_begin = false;
                    pending_env_end = false;
                }
                push(&mut out, i, i + 1, if in_math { Tok::Math } else { Tok::Bracket });
                i += 1;
            }
            _ => {
                let ch_len = text[i..].chars().next().map_or(1, |c| c.len_utf8());
                push(&mut out, i, i + ch_len, if in_math { Tok::Math } else { Tok::Text });
                i += ch_len;
            }
        }
    }
    out
}

pub fn color_for(t: Tok, p: &Palette) -> Color32 {
    match t {
        Tok::Text => p.text,
        Tok::Command => p.command,
        Tok::Section => p.section,
        Tok::Env => p.env,
        Tok::Math => p.math,
        Tok::Comment => p.comment,
        Tok::Bracket => p.bracket,
        Tok::Arg => p.arg,
    }
}

/// .bib files: @type (section colour), field = (command colour), braces, comments.
pub fn tokenize_bib(text: &str) -> Vec<(usize, usize, Tok)> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out: Vec<(usize, usize, Tok)> = Vec::new();
    let mut i = 0;
    let mut depth = 0i32;
    let mut text_start = 0;
    let flush = |out: &mut Vec<(usize, usize, Tok)>, s: usize, e: usize| {
        if e > s {
            out.push((s, e, Tok::Text));
        }
    };
    while i < n {
        let c = b[i];
        if c == b'@' && depth == 0 {
            flush(&mut out, text_start, i);
            let s = i;
            i += 1;
            while i < n && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push((s, i, Tok::Section));
            // key after the opening brace
            if i < n && (b[i] == b'{' || b[i] == b'(') {
                out.push((i, i + 1, Tok::Bracket));
                depth = 1;
                i += 1;
                let ks = i;
                while i < n && b[i] != b',' && b[i] != b'\n' && b[i] != b'}' {
                    i += 1;
                }
                out.push((ks, i, Tok::Arg));
            }
            text_start = i;
        } else if c == b'%' && depth == 0 {
            flush(&mut out, text_start, i);
            let e = text[i..].find('\n').map_or(n, |k| i + k);
            out.push((i, e, Tok::Comment));
            i = e;
            text_start = i;
        } else if c == b'{' || c == b'}' {
            flush(&mut out, text_start, i);
            if c == b'{' {
                depth += 1;
            } else {
                depth = (depth - 1).max(0);
            }
            out.push((i, i + 1, Tok::Bracket));
            i += 1;
            text_start = i;
        } else if depth == 1 && c.is_ascii_alphabetic() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            // field name followed by '='
            let s = i;
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'-') {
                i += 1;
            }
            let mut k = i;
            while k < n && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            if k < n && b[k] == b'=' {
                flush(&mut out, text_start, s);
                out.push((s, i, Tok::Command));
                text_start = i;
            }
        } else {
            i += text[i..].chars().next().map_or(1, |ch| ch.len_utf8());
        }
    }
    flush(&mut out, text_start, n);
    out
}

pub fn layout_job(text: &str, font: FontId, p: &Palette, wrap_width: f32, is_bib: bool) -> LayoutJob {
    let mut job = LayoutJob { text: text.to_owned(), ..Default::default() };
    job.wrap.max_width = wrap_width;
    let spans = if is_bib { tokenize_bib(text) } else { tokenize(text) };
    for (s, e, t) in spans {
        let mut fmt = TextFormat::simple(font.clone(), color_for(t, p));
        if t == Tok::Comment {
            fmt.italics = true;
        }
        job.sections.push(LayoutSection { leading_space: 0.0, byte_range: ByteIndex(s)..ByteIndex(e), format: fmt });
    }
    if job.sections.is_empty() {
        job.sections.push(LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(0)..ByteIndex(0),
            format: TextFormat::simple(font, p.text),
        });
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<(String, Tok)> {
        tokenize(s).into_iter().map(|(a, b, t)| (s[a..b].to_string(), t)).collect()
    }

    #[test]
    fn basic() {
        let t = toks(r"\section{Intro} $x^2$ % c");
        assert_eq!(t[0], (r"\section".into(), Tok::Section));
        assert!(t.contains(&("$x^2$".into(), Tok::Math)));
        assert_eq!(t.last().unwrap(), &("% c".into(), Tok::Comment));
    }

    #[test]
    fn env_math() {
        let t = toks("\\begin{equation}a+b\\end{equation} c");
        assert!(t.iter().any(|(s, k)| s.contains("a+b") && *k == Tok::Math));
        assert_eq!(t.last().unwrap().1, Tok::Text);
    }

    #[test]
    fn bib_tokens() {
        let s = "% c\n@article{knuth84,\n  title = {The {T}eX},\n}\n";
        let spans = tokenize_bib(s);
        let mut pos = 0;
        for (a, b, _) in &spans {
            assert_eq!(*a, pos);
            pos = *b;
        }
        assert_eq!(pos, s.len());
        let t: Vec<(String, Tok)> = spans.iter().map(|(a, b, t)| (s[*a..*b].to_string(), *t)).collect();
        assert!(t.contains(&("@article".into(), Tok::Section)));
        assert!(t.contains(&("knuth84".into(), Tok::Arg)));
        assert!(t.contains(&("title".into(), Tok::Command)));
    }

    #[test]
    fn covers_all() {
        let s = "héllo \\textbf{wörld} \\[ \\alpha \\] {x}";
        let spans = tokenize(s);
        let mut pos = 0;
        for (a, b, _) in spans {
            assert_eq!(a, pos);
            pos = b;
        }
        assert_eq!(pos, s.len());
    }
}
