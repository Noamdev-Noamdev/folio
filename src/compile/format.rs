//! Precompiled preamble (pdfLaTeX + MiKTeX, via `mylatexformat`): class, packages and
//! fonts of the preamble are loaded once and dumped to a `.fmt`; every compile (fast
//! preview and full build alike) then starts from that dump.
//!
//! * One format per preamble, named after a hash of the preamble text, the local
//!   files it loads (`\input`, own `.sty`/`.cls`, beamer themes) and the engine version.
//! * A new format is built in the background, in parallel with the compile that
//!   noticed the new preamble, so it costs no waiting time. It is used from the next
//!   compile on.
//! * A new format is "unverified" until a compile with it succeeds (or fails with the
//!   same error as without it). Only then are errors trusted to be the user's own;
//!   before that a failed run is repeated without the format. A format that breaks
//!   the document is remembered as broken and not built again.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Format {
    pub path: PathBuf,
    pub hash: u64,
    pub verified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Unverified,
    Ok,
    Broken,
}

/// What `prepare` found.
#[derive(Debug)]
pub enum Prepared {
    Ready(Format),
    /// Being built in the background; compile without it this time.
    Building,
    /// Not possible or remembered as broken.
    None,
}

struct Building {
    build: PathBuf,
    stem: String,
    hash: u64,
    child: Child,
}

static BUILDING: Mutex<Vec<Building>> = Mutex::new(Vec::new());

/// Preambles a format can't reproduce: write streams opened in the preamble
/// (index, glossaries) aren't part of a dump, so the output would silently differ.
pub fn usable(preamble: &str) -> bool {
    const NO: &[&str] = &["\\makeindex", "\\makeglossaries", "\\makenomenclature", "\\makenoidxglossaries", "\\nofiles"];
    preamble.contains("\\documentclass") && !NO.iter().any(|c| preamble.contains(c))
}

fn engine_version(exe: &str) -> String {
    static V: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, s)) = v.iter().find(|(e, _)| e == exe) {
        return s.clone();
    }
    let mut c = super::hidden_command(exe);
    c.arg("--version").stdout(Stdio::piped());
    let s = c.output().map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or_default().to_string()).unwrap_or_default();
    v.push((exe.to_string(), s.clone()));
    s
}

/// Names of local files a piece of TeX loads: `\input{a}`, `\usepackage{b,c}`, …
fn referenced(text: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"\\(input|include|usepackage|RequirePackage|documentclass|LoadClass|usetheme|usecolortheme|usefonttheme|useinnertheme|useoutertheme)\s*(?:\[[^\]]*\]\s*)?\{([^}]*)\}").unwrap()
    });
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let cmd = &c[1];
        for name in c[2].split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match cmd {
                "usetheme" => out.push(format!("beamertheme{name}.sty")),
                "usecolortheme" => out.push(format!("beamercolortheme{name}.sty")),
                "usefonttheme" => out.push(format!("beamerfonttheme{name}.sty")),
                "useinnertheme" => out.push(format!("beamerinnertheme{name}.sty")),
                "useoutertheme" => out.push(format!("beameroutertheme{name}.sty")),
                "usepackage" | "RequirePackage" => out.push(format!("{name}.sty")),
                "documentclass" | "LoadClass" => out.push(format!("{name}.cls")),
                _ => {
                    out.push(name.to_string());
                    out.push(format!("{name}.tex"));
                }
            }
        }
    }
    out
}

/// Hash of everything the format depends on.
pub fn hash(exe: &str, preamble: &str, cwd: &Path, shadow: &Path) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    "folio-fmt-2".hash(&mut h);
    exe.hash(&mut h);
    engine_version(exe).hash(&mut h);
    preamble.hash(&mut h);
    // Local files loaded by the preamble (and by those files), unsaved copies first.
    let mut seen = HashSet::new();
    let mut todo: Vec<(String, usize)> = referenced(preamble).into_iter().map(|n| (n, 0)).collect();
    while let Some((name, depth)) = todo.pop() {
        if name.contains("..") && depth > 0 {
            continue;
        }
        for base in [shadow, cwd] {
            let p = base.join(&name);
            if !p.is_file() {
                continue;
            }
            if seen.insert(super::norm(&p)) {
                if let Ok(bytes) = std::fs::read(&p) {
                    name.hash(&mut h);
                    bytes.hash(&mut h);
                    if depth < 3 {
                        let text = String::from_utf8_lossy(&bytes);
                        todo.extend(referenced(&text).into_iter().map(|n| (n, depth + 1)));
                    }
                }
            }
            break;
        }
    }
    h.finish()
}

fn state_path(build: &Path, stem: &str) -> PathBuf {
    build.join(format!("{stem}-preamble.state"))
}

fn read_state(build: &Path, stem: &str) -> Option<(u64, Status)> {
    let s = std::fs::read_to_string(state_path(build, stem)).ok()?;
    let mut it = s.split_whitespace();
    let hash = u64::from_str_radix(it.next()?, 16).ok()?;
    let st = match it.next()? {
        "ok" => Status::Ok,
        "broken" => Status::Broken,
        _ => Status::Unverified,
    };
    Some((hash, st))
}

fn write_state(build: &Path, stem: &str, hash: u64, st: Status) {
    let word = match st {
        Status::Ok => "ok",
        Status::Broken => "broken",
        Status::Unverified => "unverified",
    };
    let _ = std::fs::write(state_path(build, stem), format!("{hash:016x} {word}\n"));
}

fn job_name(stem: &str, hash: u64) -> String {
    format!("{stem}-preamble-{hash:016x}")
}

pub fn fmt_path(build: &Path, stem: &str, hash: u64) -> PathBuf {
    build.join(format!("{}.fmt", job_name(stem, hash)))
}

/// Remove formats (and their logs/sources) of other preambles, and the files of
/// older Folio versions. Files still in use simply stay until next time.
fn cleanup(build: &Path, stem: &str, keep: u64) {
    let prefix = format!("{stem}-preamble");
    let keep_name = job_name(stem, keep);
    let Ok(rd) = std::fs::read_dir(build) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix) else { continue };
        if rest == ".state" || name.starts_with(&keep_name) {
            continue;
        }
        if [".fmt", ".hash", ".log", ".tex"].iter().any(|x| rest.ends_with(x)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn mark_ok(build: &Path, stem: &str, hash: u64) {
    write_state(build, stem, hash, Status::Ok);
}

pub fn mark_broken(build: &Path, stem: &str, hash: u64) {
    write_state(build, stem, hash, Status::Broken);
    let _ = std::fs::remove_file(fmt_path(build, stem, hash));
}

/// Pick up a finished background build for this document.
fn collect(build: &Path, stem: &str, current: u64) -> Option<Prepared> {
    let mut list = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    let i = list.iter().position(|b| b.stem == stem && super::same_path(&b.build, build))?;
    match list[i].child.try_wait() {
        Ok(None) if list[i].hash == current => Some(Prepared::Building),
        Ok(None) => {
            // The preamble changed again: that format is no longer wanted.
            let mut b = list.remove(i);
            let _ = b.child.kill();
            let _ = b.child.wait();
            None
        }
        Ok(Some(status)) => {
            let b = list.remove(i);
            let ok = status.success() && fmt_path(build, stem, b.hash).exists();
            write_state(build, stem, b.hash, if ok { Status::Unverified } else { Status::Broken });
            if ok {
                cleanup(build, stem, b.hash);
            }
            None
        }
        Err(_) => {
            list.remove(i);
            None
        }
    }
}

/// Wait for a background build of this document (tests).
#[cfg(test)]
pub fn wait_for_build(build: &Path, stem: &str) {
    loop {
        let busy = BUILDING.lock().unwrap().iter_mut().any(|b| b.stem == stem && super::same_path(&b.build, build) && matches!(b.child.try_wait(), Ok(None)));
        if !busy {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The format for `preamble` (text before `\begin{document}` of the root file), or
/// start building it in the background. `texinputs` as for the compile itself.
pub fn prepare(exe: &str, cwd: &Path, build: &Path, shadow: &Path, stem: &str, preamble: &str, texinputs: &str) -> Prepared {
    if !usable(preamble) {
        return Prepared::None;
    }
    let h = hash(exe, preamble, cwd, shadow);
    if let Some(p) = collect(build, stem, h) {
        return p;
    }
    let path = fmt_path(build, stem, h);
    match read_state(build, stem) {
        Some((sh, Status::Broken)) if sh == h => return Prepared::None,
        Some((sh, st)) if sh == h && path.exists() => return Prepared::Ready(Format { path, hash: h, verified: st == Status::Ok }),
        _ => {}
    }
    // Build it: a small source with just this preamble, so the build never depends
    // on files that the next compile rewrites.
    let job = job_name(stem, h);
    let src = build.join(format!("{job}.tex"));
    if std::fs::write(&src, format!("{preamble}\\begin{{document}}\n\\end{{document}}\n")).is_err() {
        return Prepared::None;
    }
    let src_rel = match src.strip_prefix(cwd) {
        Ok(r) => r.to_string_lossy().replace('\\', "/"),
        Err(_) => src.to_string_lossy().replace('\\', "/"),
    };
    let out_rel = match build.strip_prefix(cwd) {
        Ok(r) => r.to_string_lossy().replace('\\', "/"),
        Err(_) => build.to_string_lossy().into_owned(),
    };
    let mut c = super::hidden_command(exe);
    c.current_dir(cwd)
        .env("TEXINPUTS", texinputs)
        .arg("-ini")
        .arg("-interaction=nonstopmode")
        .arg(format!("-output-directory={out_rel}"))
        .arg(format!("-jobname={job}"))
        .arg(format!("&{exe}"))
        .arg("mylatexformat.ltx")
        .arg(src_rel);
    match c.spawn() {
        Ok(child) => {
            write_state(build, stem, h, Status::Unverified);
            BUILDING.lock().unwrap_or_else(|e| e.into_inner()).push(Building { build: build.to_path_buf(), stem: stem.to_string(), hash: h, child });
            Prepared::Building
        }
        Err(_) => {
            write_state(build, stem, h, Status::Broken);
            Prepared::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references() {
        let r = referenced("\\documentclass[11pt]{article}\n\\usepackage{amsmath, mystyle}\n\\input{macros}\n\\usetheme{Folio}");
        assert!(r.contains(&"article.cls".to_string()));
        assert!(r.contains(&"mystyle.sty".to_string()));
        assert!(r.contains(&"macros.tex".to_string()));
        assert!(r.contains(&"beamerthemeFolio.sty".to_string()));
    }

    #[test]
    fn hash_follows_local_files() {
        let dir = std::env::temp_dir().join(format!("folio-fmt-hash-{}", std::process::id()));
        let shadow = dir.join(".folio/shadow");
        std::fs::create_dir_all(&shadow).unwrap();
        let pre = "\\documentclass{article}\n\\input{macros}\n";
        std::fs::write(dir.join("macros.tex"), "\\newcommand\\x{1}\\input{deeper}").unwrap();
        std::fs::write(dir.join("deeper.tex"), "a").unwrap();
        let h1 = hash("pdflatex", pre, &dir, &shadow);
        assert_eq!(h1, hash("pdflatex", pre, &dir, &shadow));
        std::fs::write(dir.join("deeper.tex"), "b").unwrap();
        let h2 = hash("pdflatex", pre, &dir, &shadow);
        assert_ne!(h1, h2, "nested \\input file not part of the hash");
        // An unsaved copy in the shadow dir wins over the file on disk.
        std::fs::write(shadow.join("macros.tex"), "\\newcommand\\x{2}").unwrap();
        assert_ne!(h2, hash("pdflatex", pre, &dir, &shadow));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unusable_preambles() {
        assert!(usable("\\documentclass{article}\n\\usepackage{amsmath}\n"));
        assert!(!usable("\\documentclass{article}\n\\usepackage{makeidx}\\makeindex\n"));
        assert!(!usable("\\usepackage{amsmath}\n"));
    }
}
