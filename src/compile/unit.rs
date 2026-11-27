//! Fast preview: find the "unit" around the cursor (a beamer frame, or the chapter /
//! section in other documents) and build a small document from the preamble plus
//! that unit only. Compiling that takes a fraction of the time of the whole document.

/// Strip a `%` comment (not `\%`) from a line.
fn code(line: &str) -> &str {
    let b = line.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'%' && (i == 0 || b[i - 1] != b'\\') {
            return &line[..i];
        }
    }
    line
}

fn has_cmd(line: &str, cmd: &str) -> bool {
    // `\section{`, `\section*{`, `\section[`, but not `\sectionmark`
    let c = code(line);
    let mut rest = c;
    while let Some(p) = rest.find(cmd) {
        let after = &rest[p + cmd.len()..];
        if after.starts_with(['{', '*', '[', ' ']) {
            return true;
        }
        rest = after;
    }
    false
}

fn starred(line: &str, cmd: &str) -> bool {
    code(line).contains(&format!("{cmd}*"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    /// 0-based first and last line (inclusive) in the source text.
    pub start: usize,
    pub end: usize,
    /// Commands that put counters where they'd be in the full document.
    pub counters: String,
    /// Human-readable name for the status bar ("slide 12", "sectie 3").
    pub label: String,
}

pub fn is_beamer(root_text: &str) -> bool {
    root_text.lines().take(40).any(|l| {
        let c = code(l);
        c.contains("\\documentclass") && c.contains("{beamer}")
    })
}

/// First line index after `\begin{document}` (or 0 if the text has none, e.g. an \input file).
fn body_start(lines: &[&str]) -> Option<usize> {
    lines.iter().position(|l| code(l).contains("\\begin{document}")).map(|i| i + 1)
}

fn body_end(lines: &[&str]) -> usize {
    lines.iter().rposition(|l| code(l).contains("\\end{document}")).unwrap_or(lines.len())
}

/// Find the unit containing 0-based `cursor_line`.
/// `whole_file_fallback`: for \input files without sectioning, use the whole file.
pub fn find(text: &str, cursor_line: usize, beamer: bool, whole_file_fallback: bool) -> Option<Unit> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return None;
    }
    let cursor = cursor_line.min(lines.len() - 1);
    let start_body = body_start(&lines);
    let first = match start_body {
        Some(s) => {
            if cursor < s {
                return None; // cursor in the preamble: compile everything
            }
            s
        }
        None => 0,
    };
    let last = body_end(&lines).saturating_sub(1).max(first);
    if cursor > last {
        return None;
    }

    if beamer {
        // Frame around the cursor.
        let mut b = None;
        for i in (first..=cursor).rev() {
            if code(lines[i]).contains("\\end{frame}") && i < cursor && !code(lines[i]).contains("\\begin{frame}") {
                return None; // between two frames
            }
            if code(lines[i]).contains("\\begin{frame}") {
                b = Some(i);
                break;
            }
        }
        let b = b?;
        let e = (b..=last.max(b)).find(|&i| code(lines[i]).contains("\\end{frame}"))?;
        if e < cursor {
            return None;
        }
        let frames_before = lines[first..b].iter().map(|l| code(l).matches("\\begin{frame}").count()).sum::<usize>();
        let sections_before = lines[first..b].iter().filter(|l| has_cmd(l, "\\section") && !starred(l, "\\section")).count();
        return Some(Unit {
            start: b,
            end: e,
            counters: format!("\\setcounter{{section}}{{{sections_before}}}\\setcounter{{framenumber}}{{{frames_before}}}"),
            label: format!("slide {}", frames_before + 1),
        });
    }

    // Smallest sectioning unit around the cursor: every \part … \subsubsection is a
    // boundary, so you only ever compile the (sub)section you're in.
    let is_boundary = |l: &str| LEVELS.iter().any(|(c, _)| has_cmd(l, c));
    let mut start = (first..=cursor).rev().find(|&i| is_boundary(lines[i])).unwrap_or(first);
    let mut end = (start + 1..=last).find(|&i| is_boundary(lines[i])).map(|i| i - 1).unwrap_or(last);
    if start > cursor || end < cursor {
        return None;
    }
    if !whole_file_fallback && start_body.is_none() && !is_boundary(lines[start]) {
        return None;
    }
    // Still long (a big section, or text without sectioning): just the block of
    // about 80 lines around the cursor, cut at blank lines outside environments.
    let mut chunk = false;
    if end + 1 - start > MAX_UNIT_LINES {
        let (s, e) = chunk_around(&lines, start, end, cursor);
        chunk = (s, e) != (start, end);
        start = s;
        end = e;
    }
    // Not worth it when the unit is (almost) the whole body.
    let body_len = last + 1 - first;
    if start_body.is_some() && (end + 1 - start) * 10 > body_len * 8 {
        return None;
    }
    let has_chapters = lines[first..=last].iter().any(|l| has_cmd(l, "\\chapter"));
    let (counters, numbers) = counters_before(&lines[first..start], has_chapters);
    let label = if chunk {
        format!("regels {}–{}", start + 1, end + 1)
    } else if let Some((name, lvl)) = LEVELS.iter().find(|(c, _)| has_cmd(lines[start], c)) {
        let what = match *lvl {
            0 => "deel",
            1 => "hoofdstuk",
            2 => "sectie",
            _ => "subsectie",
        };
        if starred(lines[start], name) || *lvl == 0 {
            what.to_string()
        } else {
            // Number this unit will get: counters before it, +1 at its own level.
            let mut n: Vec<usize> = numbers.clone();
            let idx = (*lvl as usize) - if has_chapters { 1 } else { 2 };
            if idx < n.len() {
                n[idx] += 1;
                n.truncate(idx + 1);
                format!("{what} {}", n.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."))
            } else {
                what.to_string()
            }
        }
    } else if start_body.is_none() && start == 0 && end == last {
        "dit bestand".to_string()
    } else {
        format!("regels {}–{}", start + 1, end + 1)
    };
    Some(Unit { start, end, counters, label })
}

/// Units longer than this are cut down to a block around the cursor.
const MAX_UNIT_LINES: usize = 150;

const LEVELS: &[(&str, u8)] = &[("\\part", 0), ("\\chapter", 1), ("\\section", 2), ("\\subsection", 3), ("\\subsubsection", 4)];

/// `\setcounter` commands that put chapter/section/… numbers where they are just
/// before these lines in the full document, plus those numbers (chapter first, or
/// section first without chapters).
fn counters_before(lines: &[&str], has_chapters: bool) -> (String, Vec<usize>) {
    let names: &[&str] = if has_chapters { &["chapter", "section", "subsection", "subsubsection"] } else { &["section", "subsection", "subsubsection"] };
    let mut n = vec![0usize; names.len()];
    for l in lines {
        for (i, name) in names.iter().enumerate() {
            let cmd = format!("\\{name}");
            if has_cmd(l, &cmd) && !starred(l, &cmd) {
                n[i] += 1;
                for x in n.iter_mut().skip(i + 1) {
                    *x = 0;
                }
            }
        }
    }
    let s = names.iter().zip(&n).map(|(name, v)| format!("\\setcounter{{{name}}}{{{v}}}")).collect::<String>();
    (s, n)
}

/// Environment nesting change of one line (`\begin{document}` not counted).
fn env_delta(line: &str) -> i32 {
    let c = code(line);
    let b = c.matches("\\begin{").count() as i32 - c.matches("\\begin{document}").count() as i32;
    let e = c.matches("\\end{").count() as i32 - c.matches("\\end{document}").count() as i32;
    b - e
}

/// A block of roughly ±40 lines around `cursor` inside `start..=end`, starting
/// right after and ending right before a blank line that is outside any environment.
fn chunk_around(lines: &[&str], start: usize, end: usize, cursor: usize) -> (usize, usize) {
    const HALF: usize = 40;
    // depth[i] = environment depth before line i (relative to `start`).
    let mut depth = Vec::with_capacity(end + 2 - start);
    let mut d = 0i32;
    for l in &lines[start..=end] {
        depth.push(d);
        d = (d + env_delta(l)).max(0);
    }
    let blank_at_top = |i: usize| code(lines[i]).trim().is_empty() && depth[i - start] == 0;
    let s = (start..=cursor.saturating_sub(HALF).max(start)).rev().find(|&i| i > start && blank_at_top(i)).map(|i| i + 1).unwrap_or(start);
    let e = ((cursor + HALF).min(end)..=end).find(|&i| i > cursor && blank_at_top(i)).map(|i| i - 1).unwrap_or(end);
    (s.min(cursor), e.max(cursor))
}

/// Text before `\begin{document}` (including the newline before it), and its line count.
pub fn preamble(root_text: &str) -> Option<(&str, usize)> {
    let p = root_text.find("\\begin{document}")?;
    // Make sure it is not commented out: take the line start.
    let ls = root_text[..p].rfind('\n').map_or(0, |i| i + 1);
    if code(&root_text[ls..p + 16]).contains("\\begin{document}") {
        let pre = &root_text[..ls];
        Some((pre, pre.matches('\n').count()))
    } else {
        None
    }
}

/// Small document: preamble + counters + unit. Returns (text, 1-based line in the
/// partial document where the unit's first line ends up).
pub fn build_partial(preamble: &str, unit_text: &str, counters: &str) -> (String, usize) {
    let pre_lines = preamble.matches('\n').count();
    let mut s = String::with_capacity(preamble.len() + unit_text.len() + 64);
    s.push_str(preamble);
    s.push_str("\\begin{document}\n");
    s.push_str(counters);
    s.push('\n');
    s.push_str(unit_text);
    if !unit_text.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("\\end{document}\n");
    (s, pre_lines + 3)
}

/// The text of lines `start..=end` (0-based) of `text`.
pub fn lines_text(text: &str, start: usize, end: usize) -> String {
    text.lines().skip(start).take(end + 1 - start).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEAMER: &str = "\\documentclass{beamer}\n\\begin{document}\n\\section{A}\n\\begin{frame}{One}\nx\n\\end{frame}\n\n\\begin{frame}{Two}\ny\n% \\end{frame}\nz\n\\end{frame}\n\\end{document}\n";

    #[test]
    fn beamer_frames() {
        assert!(is_beamer(BEAMER));
        let u = find(BEAMER, 8, true, false).unwrap();
        assert_eq!((u.start, u.end), (7, 11));
        assert_eq!(u.label, "slide 2");
        assert!(u.counters.contains("{framenumber}{1}"));
        assert!(u.counters.contains("{section}{1}"));
        assert_eq!(find(BEAMER, 6, true, false), None); // between frames
        assert_eq!(find(BEAMER, 0, true, false), None); // preamble
        let u = find(BEAMER, 3, true, false).unwrap();
        assert_eq!((u.start, u.end), (3, 5));
    }

    const ARTICLE: &str = "\\documentclass{article}\n\\begin{document}\nIntro\n\\section{A}\na\n\\section*{B}\nb\n\\subsection{B1}\nbb\n\\section{C}\nc\n\\end{document}\n";

    #[test]
    fn sections() {
        // The subsection, not the whole section.
        let u = find(ARTICLE, 8, false, false).unwrap();
        assert_eq!((u.start, u.end), (7, 8));
        assert_eq!(u.counters, "\\setcounter{section}{1}\\setcounter{subsection}{0}\\setcounter{subsubsection}{0}");
        assert_eq!(u.label, "subsectie 1.1");
        let u = find(ARTICLE, 10, false, false).unwrap();
        assert_eq!((u.start, u.end), (9, 10));
        assert_eq!(u.label, "sectie 2");
        // Text before the first section is a unit of its own.
        let u = find(ARTICLE, 2, false, false).unwrap();
        assert_eq!((u.start, u.end), (2, 2));
    }

    #[test]
    fn chapters_and_inputs() {
        let rep = "\\documentclass{report}\n\\begin{document}\n\\chapter{A}\n\\section{x}\na\n\\chapter{B}\nb\n\\chapter{C}\nc\n\\end{document}";
        let u = find(rep, 4, false, false).unwrap();
        assert_eq!((u.start, u.end), (3, 4));
        assert!(u.counters.starts_with("\\setcounter{chapter}{1}\\setcounter{section}{0}"));
        assert_eq!(u.label, "sectie 1.1");
        // \input file without sectioning: whole file
        let u = find("just text\nmore", 1, false, true).unwrap();
        assert_eq!((u.start, u.end), (0, 1));
        // single section covering whole body: not worth it
        assert_eq!(find("\\documentclass{article}\n\\begin{document}\n\\section{A}\na\nb\n\\end{document}", 3, false, false), None);
    }

    #[test]
    fn long_sections_are_cut() {
        // One section of 400 lines in paragraphs of 5, with an itemize in the middle.
        let mut t = String::from("\\documentclass{article}\n\\begin{document}\n\\section{Big}\n");
        for p in 0..80 {
            if p == 40 {
                t.push_str("\\begin{itemize}\n\\item a\n\n\\item b\n\\end{itemize}\n");
            } else {
                t.push_str("line\nline\nline\nline\n\n");
            }
        }
        t.push_str("\\section{Next}\nx\n\\end{document}\n");
        let lines: Vec<&str> = t.lines().collect();
        let u = find(&t, 200, false, false).unwrap();
        assert!(u.start <= 200 && u.end >= 200);
        assert!(u.end - u.start < 120, "{u:?}");
        assert!(u.label.starts_with("regels"));
        // Cut right after / before a blank line.
        assert!(lines[u.start - 1].trim().is_empty());
        assert!(lines[u.end + 1].trim().is_empty());
        // The itemize is never cut in half.
        let open = (u.start..=u.end).filter(|&i| lines[i].contains("\\begin{itemize}")).count();
        let close = (u.start..=u.end).filter(|&i| lines[i].contains("\\end{itemize}")).count();
        assert_eq!(open, close);
        // Inside section 1 (the block doesn't start with \section itself).
        assert!(u.counters.contains("\\setcounter{section}{1}"));
    }

    #[test]
    fn partial() {
        let (pre, n) = preamble(ARTICLE).unwrap();
        assert_eq!(n, 1);
        let (doc, first) = build_partial(pre, &lines_text(ARTICLE, 9, 10), "\\setcounter{section}{2}");
        assert_eq!(doc.lines().nth(first - 1), Some("\\section{C}"));
        assert!(doc.ends_with("\\end{document}\n"));
    }
}
