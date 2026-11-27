//! Forward/inverse search through MiKTeX's `synctex` command line tool.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn run(args: &[String]) -> Option<String> {
    let mut c = Command::new("synctex");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Debug, Clone, Copy)]
pub struct ForwardHit {
    /// 0-based page.
    pub page: usize,
    /// Box in PDF points from the top-left of the page.
    pub h: f32,
    pub v: f32,
    pub w: f32,
    pub height: f32,
}

/// Source (1-based line) -> all PDF locations (a line can appear on several overlay pages).
pub fn forward_all(input: &Path, line: usize, pdf: &Path) -> Vec<ForwardHit> {
    let Some(out) = run(&["view".into(), "-i".into(), format!("{}:1:{}", line, input.display()), "-o".into(), pdf.display().to_string()]) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    let mut cur: Option<ForwardHit> = None;
    for l in out.lines() {
        let Some((k, val)) = l.split_once(':') else { continue };
        let v: f32 = val.trim().parse().unwrap_or(0.0);
        match k {
            "Page" => {
                if let Some(h) = cur.take() {
                    hits.push(h);
                }
                let p = val.trim().parse::<usize>().unwrap_or(0);
                if p > 0 {
                    cur = Some(ForwardHit { page: p - 1, h: 0.0, v: 0.0, w: 0.0, height: 0.0 });
                }
            }
            "h" => cur.iter_mut().for_each(|c| c.h = v),
            "v" => cur.iter_mut().for_each(|c| c.v = v),
            "W" => cur.iter_mut().for_each(|c| c.w = v),
            "H" => cur.iter_mut().for_each(|c| c.height = v),
            _ => {}
        }
    }
    hits.extend(cur);
    hits
}

/// Source (1-based line) -> PDF location.
pub fn forward(input: &Path, line: usize, col: usize, pdf: &Path) -> Option<ForwardHit> {
    let out = run(&[
        "view".into(),
        "-i".into(),
        format!("{}:{}:{}", line, col, input.display()),
        "-o".into(),
        pdf.display().to_string(),
    ])?;
    let mut page = None;
    let (mut h, mut v, mut w, mut hh) = (0.0, 0.0, 0.0, 0.0);
    for l in out.lines() {
        let (k, val) = match l.split_once(':') {
            Some(x) => x,
            None => continue,
        };
        match k {
            "Page" => {
                if page.is_some() {
                    break; // only first record
                }
                page = val.trim().parse::<usize>().ok();
            }
            "h" => h = val.trim().parse().unwrap_or(0.0),
            "v" => v = val.trim().parse().unwrap_or(0.0),
            "W" => w = val.trim().parse().unwrap_or(0.0),
            "H" => hh = val.trim().parse().unwrap_or(0.0),
            _ => {}
        }
    }
    Some(ForwardHit { page: page?.checked_sub(1)?, h, v, w, height: hh })
}

/// PDF location (0-based page, points from top-left) -> (source file, 1-based line).
pub fn inverse(pdf: &Path, page: usize, x: f32, y: f32) -> Option<(PathBuf, usize)> {
    let out = run(&["edit".into(), "-o".into(), format!("{}:{}:{}:{}", page + 1, x, y, pdf.display())])?;
    let mut input = None;
    let mut line = None;
    for l in out.lines() {
        if let Some(v) = l.strip_prefix("Input:") {
            input = Some(PathBuf::from(v.trim()));
        } else if let Some(v) = l.strip_prefix("Line:") {
            line = v.trim().parse::<usize>().ok();
            break;
        }
    }
    let line = line?;
    let input = input?;
    // Normalise "dir\./x.tex" and "dir\.folio/shadow\x.tex" forms.
    let s = input.to_string_lossy().replace('/', "\\").replace("\\.\\", "\\");
    Some((PathBuf::from(s), line.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs against examples/ after it has been compiled once (skipped otherwise).
    #[test]
    fn roundtrip_on_example() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
        let pdf = root.join(".folio").join("build").join("test.pdf");
        if !pdf.exists() {
            return;
        }
        let src = root.join("test.tex");
        let hit = forward(&src, 22, 1, &pdf).expect("forward search");
        assert_eq!(hit.page, 0);
        assert!(hit.v > 0.0);
        let (file, line) = inverse(&pdf, hit.page, hit.h + 5.0, hit.v - 2.0).expect("inverse search");
        assert!(file.to_string_lossy().ends_with("test.tex"), "{file:?}");
        assert!((20..=24).contains(&line), "line {line}");
        // Forward search from an \input'ed chapter works; TeX attributes a paragraph to the
        // file where it *ends*, so the inverse may point at either file.
        let ch = root.join("chapters").join("extra.tex");
        let hit = forward(&ch, 1, 1, &pdf).expect("forward in chapter");
        let (file, _) = inverse(&pdf, hit.page, hit.h + 5.0, hit.v - 2.0).unwrap();
        assert!(file.to_string_lossy().ends_with(".tex"), "{file:?}");
    }
}
