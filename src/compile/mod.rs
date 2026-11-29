//! Running LaTeX: shadow copies of unsaved buffers, engine runs, bibtex/biber, reruns.

pub mod bib;
pub mod format;
pub mod log_parser;
pub mod scheduler;
pub mod unit;
pub mod warm;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub use log_parser::{Problem, Severity};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    PdfLatex,
    XeLatex,
    LuaLatex,
}

impl Engine {
    pub const ALL: [Engine; 3] = [Engine::PdfLatex, Engine::XeLatex, Engine::LuaLatex];
    pub fn exe(self) -> &'static str {
        match self {
            Engine::PdfLatex => "pdflatex",
            Engine::XeLatex => "xelatex",
            Engine::LuaLatex => "lualatex",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Engine::PdfLatex => "pdfLaTeX",
            Engine::XeLatex => "XeLaTeX",
            Engine::LuaLatex => "LuaLaTeX",
        }
    }
    /// `% !TEX program = xelatex` magic comment.
    pub fn from_magic(text: &str) -> Option<Engine> {
        for line in text.lines().take(30) {
            let l = line.trim().to_ascii_lowercase();
            if l.starts_with('%') && l.contains("!tex") && (l.contains("program") || l.contains("ts-program")) {
                let v = l.split('=').nth(1)?.trim().to_string();
                return match v.as_str() {
                    "pdflatex" => Some(Engine::PdfLatex),
                    "xelatex" => Some(Engine::XeLatex),
                    "lualatex" => Some(Engine::LuaLatex),
                    _ => None,
                };
            }
        }
        None
    }
}

/// `% !TEX root = main.tex` magic comment.
pub fn magic_root(text: &str) -> Option<String> {
    for line in text.lines().take(30) {
        let l = line.trim();
        let low = l.to_ascii_lowercase();
        if low.starts_with('%') && low.contains("!tex") && low.contains("root") {
            return l.split('=').nth(1).map(|s| s.trim().to_string());
        }
    }
    None
}

pub struct CompileJob {
    /// Main .tex file (real path on disk, must exist or be in `dirty`).
    pub root: PathBuf,
    /// Unsaved buffers (absolute real path, content).
    pub dirty: Vec<(PathBuf, String)>,
    pub engine: Engine,
    pub bib: bib::BibTool,
    pub full: bool,
    pub auto: bool,
    /// Fast preview: compile only this small document (preamble + one slide/section).
    pub preview: Option<PreviewJob>,
    /// Use a precompiled preamble (pdfLaTeX + MiKTeX), for previews and full builds.
    pub use_format: bool,
    /// Start the next engine process ahead of time (hides its startup time).
    pub warm: bool,
}

pub struct PreviewJob {
    /// The partial document (preamble + counters + unit).
    pub text: String,
    /// File the unit was taken from, and its 1-based first/last line there.
    pub src_file: PathBuf,
    pub src_first_line: usize,
    pub src_last_line: usize,
    /// 1-based line in 	ext where the unit starts; lines before that up to
    /// preamble_lines are the root's preamble.
    pub unit_first_line: usize,
    pub preamble_lines: usize,
    pub label: String,
}

/// Maps lines of the partial document back to the real files.
#[derive(Clone, Debug)]
pub struct PreviewMap {
    pub partial: PathBuf,
    pub root: PathBuf,
    pub preamble_lines: usize,
    pub unit_first_line: usize,
    pub src_file: PathBuf,
    pub src_first_line: usize,
}

impl PreviewMap {
    pub fn is_partial(&self, p: &Path) -> bool {
        same_path(p, &self.partial)
    }
    /// 1-based line in the partial document -> (file, 1-based line).
    pub fn map(&self, line: usize) -> (PathBuf, usize) {
        if line <= self.preamble_lines {
            (self.root.clone(), line)
        } else if line >= self.unit_first_line {
            (self.src_file.clone(), line - self.unit_first_line + self.src_first_line)
        } else {
            (self.src_file.clone(), self.src_first_line)
        }
    }
}

pub struct PreviewResult {
    pub pdf: PathBuf,
    /// Pages (0-based start, count) of this unit in the last full PDF, if known.
    pub range: Option<(usize, usize)>,
    pub map: PreviewMap,
}

pub struct CompileOutcome {
    pub auto: bool,
    pub ok: bool,
    /// PDF to show (None = keep showing the previous one).
    pub show_pdf: Option<PathBuf>,
    /// PDF + synctex in the build dir.
    pub build_pdf: PathBuf,
    pub log: String,
    pub problems: Vec<Problem>,
    pub duration: Duration,
    /// Number of LaTeX passes (n is based on one pass).
    pub passes: u32,
    pub summary: String,
    /// Real paths of files that were compiled from their shadow copy.
    pub shadowed: Vec<PathBuf>,
    pub shadow_dir: PathBuf,
    pub cwd: PathBuf,
    pub cancelled: bool,
    pub preview: Option<PreviewResult>,
}

pub fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    s.to_lowercase()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    norm(a) == norm(b)
}

pub struct Compiler {
    tx: Sender<CompileOutcome>,
    pub rx: Receiver<CompileOutcome>,
    cancel: Option<Arc<AtomicBool>>,
    running: bool,
}

impl Compiler {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx, cancel: None, running: false }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn mark_finished(&mut self) {
        self.running = false;
        self.cancel = None;
    }

    pub fn cancel(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    pub fn start(&mut self, job: CompileJob, ctx: egui::Context) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.running = true;
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("compile".into())
            .spawn(move || {
                let out = run_job(job, &cancel);
                let _ = tx.send(out);
                ctx.request_repaint();
            })
            .expect("spawn compile thread");
    }
}

fn hidden_command(exe: &str) -> Command {
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// Runs a command with cancellation and a timeout. Returns exit success, or Err(message).
fn run_cmd(mut cmd: Command, cancel: &AtomicBool, timeout: Duration) -> Result<bool, String> {
    let child = cmd.spawn().map_err(|e| format!("Kon {:?} niet starten: {e}", cmd.get_program()))?;
    wait_child(child, cancel, timeout)
}

/// Waits for a started process, with cancellation and a timeout.
fn wait_child(mut child: std::process::Child, cancel: &AtomicBool, timeout: Duration) -> Result<bool, String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Timeout na {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn mirror_dirs(src: &Path, dst: &Path, depth: usize) {
    if depth == 0 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(src) {
        for e in rd.flatten() {
            let name = e.file_name();
            let name_s = name.to_string_lossy();
            if name_s.starts_with('.') || name_s == "node_modules" || name_s == "target" {
                continue;
            }
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let d = dst.join(&name);
                let _ = std::fs::create_dir_all(&d);
                mirror_dirs(&e.path(), &d, depth - 1);
            }
        }
    }
}

fn is_miktex() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let mut c = hidden_command("pdflatex");
        c.arg("--version").stdout(Stdio::piped());
        c.output().map(|o| String::from_utf8_lossy(&o.stdout).contains("MiKTeX")).unwrap_or(false)
    })
}

/// First error in a log: (message, line).
fn first_error(log: &str) -> Option<(String, Option<usize>)> {
    log_parser::parse(log).into_iter().find(|p| p.severity == Severity::Error).map(|p| (p.message, p.line))
}

fn mtime(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Runs the engine for one job: through a warm process when possible, from the
/// precompiled preamble when there is one, and again without it when a format that
/// hasn't proven itself yet makes the run fail.
struct Tex<'a> {
    exe: &'static str,
    cwd: &'a Path,
    build: &'a Path,
    stem: &'a str,
    texinputs: String,
    /// Engine options (without `-undump` and the input file).
    args: Vec<String>,
    /// Log file of this job name.
    log: PathBuf,
    warm: bool,
    cancel: &'a AtomicBool,
    timeout: Duration,
}

impl Tex<'_> {
    fn spec(&self, fmt: Option<&Path>) -> warm::TexSpec {
        let mut args = self.args.clone();
        if let Some(f) = fmt {
            args.push(format!("-undump={}", f.display()));
        }
        warm::TexSpec {
            exe: self.exe.to_string(),
            cwd: self.cwd.to_path_buf(),
            env: vec![("TEXINPUTS".into(), self.texinputs.clone()), ("max_print_line".into(), "1000".into())],
            args,
        }
    }

    fn plain(&self, input: &str) -> Result<bool, String> {
        warm::run(&self.spec(None), input, self.cancel, self.timeout, self.warm)
    }

    /// One engine run. Returns the result and whether the format was used.
    /// `before_retry` runs before a repeat without the format (restore aux files).
    fn run(&self, fmt: &mut Option<format::Format>, input: &str, before_retry: &dyn Fn(&Result<bool, String>)) -> (Result<bool, String>, bool) {
        let Some(f) = fmt.clone() else { return (self.plain(input), false) };
        let t0 = std::time::SystemTime::now();
        let r = warm::run(&self.spec(Some(&f.path)), input, self.cancel, self.timeout, self.warm);
        if matches!(r, Ok(true)) {
            if !f.verified {
                format::mark_ok(self.build, self.stem, f.hash);
                if let Some(f) = fmt.as_mut() {
                    f.verified = true;
                }
            }
            return (r, true);
        }
        if matches!(&r, Err(e) if e == "cancelled") {
            return (r, true);
        }
        // No new log: the engine stopped before it got going (format unreadable).
        let log_written = mtime(&self.log).is_some_and(|m| m >= t0);
        if f.verified && log_written {
            return (r, true); // a proven format: the error is in the document
        }
        // Not proven yet: compare with a run without the format.
        let err_with = first_error(&read_lossy(&self.log));
        before_retry(&r);
        let plain = self.plain(input);
        if matches!(plain, Ok(true)) || !log_written {
            format::mark_broken(self.build, self.stem, f.hash);
            *fmt = None;
        } else if err_with.is_some() && err_with == first_error(&read_lossy(&self.log)) {
            // Same error either way: the format is fine, the document has an error.
            format::mark_ok(self.build, self.stem, f.hash);
            if let Some(f) = fmt.as_mut() {
                f.verified = true;
            }
        }
        (plain, false)
    }
}

/// The precompiled preamble for this job, if enabled and possible. The second value
/// says a new one is being built in the background.
fn job_format(job: &CompileJob, root_text: &str, cwd: &Path, build: &Path, shadow: &Path, stem: &str, texinputs: &str) -> (Option<format::Format>, bool) {
    if !job.use_format || job.engine != Engine::PdfLatex || !is_miktex() {
        return (None, false);
    }
    let Some((pre, _)) = unit::preamble(root_text) else { return (None, false) };
    match format::prepare(job.engine.exe(), cwd, build, shadow, stem, pre, texinputs) {
        format::Prepared::Ready(f) => (Some(f), false),
        format::Prepared::Building => (None, true),
        format::Prepared::None => (None, false),
    }
}

/// Fast preview: compile preamble + one unit, optionally with a precompiled preamble.
#[allow(clippy::too_many_arguments)]
fn run_preview(
    job: &CompileJob,
    pv: &PreviewJob,
    out: &mut CompileOutcome,
    cwd: &Path,
    build: &Path,
    shadow: &Path,
    stem: &str,
    cancel: &AtomicBool,
    started: Instant,
    mut fmt: Option<format::Format>,
    fmt_building: bool,
) {
    let pjob = format!("{stem}-preview");
    let partial = shadow.join("__folio_preview.tex");
    let _ = std::fs::write(&partial, &pv.text);
    let partial_rel = ".folio/shadow/__folio_preview.tex";
    // Reuse cross-reference data of the last full build so \ref/\cite/navigation work.
    let copy_aux = || {
        for ext in ["aux", "bbl", "toc", "nav", "snm", "out", "lof", "lot"] {
            let src = build.join(format!("{stem}.{ext}"));
            let dst = build.join(format!("{pjob}.{ext}"));
            if src.exists() {
                let _ = std::fs::copy(&src, &dst);
            } else {
                let _ = std::fs::remove_file(&dst);
            }
        }
    };
    copy_aux();
    let tex = Tex {
        exe: job.engine.exe(),
        cwd,
        build,
        stem,
        texinputs: format!("{};", shadow.display()),
        args: [
            "-interaction=nonstopmode",
            "-file-line-error",
            "-synctex=1",
            "-max-print-line=1000",
            "-halt-on-error",
            "-output-directory=.folio/build",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([format!("-jobname={pjob}")])
        .collect(),
        log: build.join(format!("{pjob}.log")),
        warm: job.warm,
        cancel,
        timeout: Duration::from_secs(120),
    };

    let mut steps = Vec::new();
    let (result, used_fmt) = tex.run(&mut fmt, partial_rel, &|_| copy_aux());
    if used_fmt {
        steps.push("voorgecompileerde preamble".to_string());
    } else if fmt_building {
        steps.push("preamble wordt voorbereid".to_string());
    }

    let map = PreviewMap {
        partial: partial.clone(),
        root: job.root.clone(),
        preamble_lines: pv.preamble_lines,
        unit_first_line: pv.unit_first_line,
        src_file: pv.src_file.clone(),
        src_first_line: pv.src_first_line,
    };
    out.log = read_lossy(&build.join(format!("{pjob}.log")));
    let mut problems = log_parser::parse(&out.log);
    for p in &mut problems {
        if let Some(f) = &p.file {
            let abs = log_parser::resolve(f, cwd);
            if map.is_partial(&abs) {
                match p.line {
                    Some(l) => {
                        let (file, line) = map.map(l);
                        p.file = Some(file);
                        p.line = Some(line);
                    }
                    None => p.file = Some(pv.src_file.clone()),
                }
            } else {
                p.file = Some(match abs.strip_prefix(shadow) {
                    Ok(rel) => cwd.join(rel),
                    Err(_) => abs,
                });
            }
        }
    }
    let pdf = build.join(format!("{pjob}.pdf"));
    out.cancelled = matches!(&result, Err(e) if e == "cancelled");
    if let Err(e) = &result {
        if !out.cancelled {
            problems.insert(0, Problem { severity: Severity::Error, file: None, line: None, message: e.clone() });
        }
    }
    if problems.iter().filter(|p| p.severity == Severity::Error).count() > 1 {
        problems.retain(|p| !p.message.contains("==> Fatal error occurred"));
    }
    let has_errors = problems.iter().any(|p| p.severity == Severity::Error);
    out.ok = matches!(result, Ok(true)) && !has_errors && pdf.exists();
    out.problems = problems;
    out.duration = started.elapsed();
    out.passes = 1;
    out.summary = if steps.is_empty() { format!("snelle preview ({})", pv.label) } else { format!("snelle preview ({}) · {}", pv.label, steps.join(" · ")) };

    if out.ok {
        // Where is this unit in the last full PDF? (so the viewer can swap just those pages)
        let full_pdf = build.join(format!("{stem}.pdf"));
        let mut range = None;
        if full_pdf.exists() {
            let candidates = |p: &Path| -> Vec<PathBuf> {
                let mut v = vec![p.to_path_buf()];
                if let Ok(rel) = p.strip_prefix(cwd) {
                    v.push(shadow.join(rel));
                }
                v
            };
            let pages_of = |line: usize| -> Vec<usize> {
                for input in candidates(&pv.src_file) {
                    let hits = synctex_pages(&input, line, &full_pdf);
                    if !hits.is_empty() {
                        return hits;
                    }
                }
                Vec::new()
            };
            // Use non-blank lines *inside* the unit: SyncTeX attributes \begin{frame} /
            // \end{frame} lines partly to neighbouring pages.
            let n = pv.src_last_line + 1 - pv.src_first_line;
            let unit_lines: Vec<&str> = pv.text.lines().skip(pv.unit_first_line - 1).take(n).collect();
            let delim = regex::Regex::new(r"^\\(begin|end)\{[^}]*\}(\{[^}]*\}|\[[^\]]*\])*\s*(%.*)?$").unwrap();
            let is_content = |l: &str| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with('%') && !delim.is_match(t)
            };
            let mut inner: Vec<usize> = (0..n).filter(|&k| unit_lines.get(k).is_some_and(|l| is_content(l))).map(|k| pv.src_first_line + k).collect();
            if inner.is_empty() {
                inner = (pv.src_first_line..=pv.src_last_line).collect();
            }
            let first = inner.iter().take(3).map(|&l| pages_of(l)).find(|v| !v.is_empty());
            let last = inner.iter().rev().take(3).map(|&l| pages_of(l)).find(|v| !v.is_empty());
            if let (Some(a), Some(b)) = (first, last) {
                let s = *a.iter().min().unwrap();
                let e = *b.iter().max().unwrap();
                if e >= s {
                    range = Some((s, e - s + 1));
                }
            }
        }
        out.preview = Some(PreviewResult { pdf, range, map });
    }
}

fn synctex_pages(input: &Path, line: usize, pdf: &Path) -> Vec<usize> {
    crate::synctex::forward_all(input, line, pdf).into_iter().map(|h| h.page).collect()
}

fn snapshot_aux(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| matches!(x.to_string_lossy().as_ref(), "aux" | "toc" | "lof" | "lot" | "out" | "nav" | "snm" | "bcf")) {
                if let Ok(b) = std::fs::read(&p) {
                    out.push((p, b));
                }
            }
        }
    }
    out
}

/// Files LaTeX reads at the start of a run and rewrites at its end (table of contents,
/// lists of figures/tables; beamer navigation and hyperref bookmarks on full builds).
/// LaTeX doesn't ask for a rerun when these change, so a new \section — also one in an
/// \include'd or \input file — would only reach the table of contents a compile later.
fn table_exts(full: bool) -> &'static [&'static str] {
    if full {
        &["toc", "lof", "lot", "nav", "snm", "out"]
    } else {
        &["toc", "lof", "lot"]
    }
}

/// Contents of those files for this job name (None = file doesn't exist).
fn table_files(build: &Path, stem: &str, exts: &[&str]) -> Vec<Option<Vec<u8>>> {
    exts.iter().map(|ext| std::fs::read(build.join(format!("{stem}.{ext}"))).ok()).collect()
}

fn read_lossy(p: &Path) -> String {
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn run_job(job: CompileJob, cancel: &AtomicBool) -> CompileOutcome {
    let started = Instant::now();
    let cwd = job.root.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let folio = cwd.join(".folio");
    let build = folio.join("build");
    let shadow = folio.join("shadow");
    let stem = job.root.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "main".into());
    let build_pdf = build.join(format!("{stem}.pdf"));

    let mut out = CompileOutcome {
        auto: job.auto,
        ok: false,
        show_pdf: None,
        build_pdf: build_pdf.clone(),
        log: String::new(),
        problems: Vec::new(),
        duration: Duration::ZERO,
        passes: 1,
        summary: String::new(),
        shadowed: Vec::new(),
        shadow_dir: shadow.clone(),
        cwd: cwd.clone(),
        cancelled: false,
        preview: None,
    };

    let _ = std::fs::create_dir_all(&build);
    mirror_dirs(&cwd, &build, 4);
    // Fresh shadow tree with the current unsaved buffers.
    let _ = std::fs::remove_dir_all(&shadow);
    let _ = std::fs::create_dir_all(&shadow);
    let _ = std::fs::write(folio.join(".gitignore"), "*\n");
    let mut main_input = job.root.file_name().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("main.tex"));
    for (path, content) in &job.dirty {
        let Ok(rel) = path.strip_prefix(&cwd) else { continue };
        let target = shadow.join(rel);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&target, content).is_ok() {
            out.shadowed.push(path.clone());
            if same_path(path, &job.root) {
                main_input = PathBuf::from(".folio").join("shadow").join(rel);
            }
        }
    }

    let texinputs = format!("{};", shadow.display());
    // Precompiled preamble: the root's preamble as it is being compiled now.
    let root_text = read_lossy(&cwd.join(&main_input));
    let (fmt, fmt_building) = job_format(&job, &root_text, &cwd, &build, &shadow, &stem, &texinputs);

    if let Some(pv) = &job.preview {
        run_preview(&job, pv, &mut out, &cwd, &build, &shadow, &stem, cancel, started, fmt, fmt_building);
        return out;
    }
    let mut fmt = fmt;

    let log_path = build.join(format!("{stem}.log"));
    let mut args: Vec<String> = ["-interaction=nonstopmode", "-file-line-error", "-synctex=1", "-max-print-line=1000", "-output-directory=.folio/build"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.push(format!("-jobname={stem}"));
    if job.auto {
        args.push("-halt-on-error".into());
    }
    let tex = Tex {
        exe: job.engine.exe(),
        cwd: &cwd,
        build: &build,
        stem: &stem,
        texinputs: texinputs.clone(),
        args,
        log: log_path.clone(),
        warm: job.warm,
        cancel,
        timeout: Duration::from_secs(180),
    };
    let input = main_input.to_string_lossy().replace('\\', "/");

    let mut steps: Vec<String> = Vec::new();
    let pdf_before = std::fs::metadata(&build_pdf).and_then(|m| m.modified()).ok();

    // A run that stops on an error leaves truncated .aux/.toc files behind, which would
    // break references in the next run. Autocompile restores them on failure.
    let snapshot = if job.auto { snapshot_aux(&build) } else { Vec::new() };
    let restore = |result: &Result<bool, String>| {
        if job.auto && !matches!(result, Ok(true)) {
            for (p, bytes) in &snapshot {
                let _ = std::fs::write(p, bytes);
            }
        }
    };
    // Table of contents & co. as the next run will read them; a run that changes them
    // means the PDF it produced still shows the old version.
    let exts = table_exts(job.full);
    let mut tables = table_files(&build, &stem, exts);
    let mut used_fmt = false;
    // One engine run; also says whether it changed those files.
    let mut latex = || -> (Result<bool, String>, bool) {
        let (r, used) = tex.run(&mut fmt, &input, &restore);
        used_fmt |= used;
        restore(&r);
        let now = table_files(&build, &stem, exts);
        let changed = now != tables;
        tables = now;
        (r, changed)
    };
    let (mut result, mut tables_changed) = latex();
    steps.push(job.engine.label().to_string());
    let mut log = read_lossy(&log_path);

    // Bibliography: run BibTeX/Biber when the document needs it and the cited keys,
    // style or .bib files changed since the last successful run (or always on a full build).
    let mut bib_problems: Vec<Problem> = Vec::new();
    let mut bib_ran = false;
    let latex_ok = if job.auto { matches!(result, Ok(true)) } else { result.is_ok() };
    if latex_ok {
        let (need, hint) = bib::detect(&build, &stem, &log, job.bib);
        if let Some(h) = hint {
            bib_problems.push(Problem { severity: Severity::Warning, file: None, line: None, message: h });
        }
        if let Some(tool) = need {
            let fp = bib::fingerprint(tool, &build, &stem, &cwd, &shadow);
            let fp_path = build.join(format!("{stem}.folio-bib"));
            let stored = std::fs::read_to_string(&fp_path).ok().and_then(|s| s.trim().parse::<u64>().ok());
            let bbl = build.join(format!("{stem}.bbl"));
            if job.full || !bbl.exists() || stored != Some(fp) {
                let dirty_bibs: Vec<(PathBuf, String)> =
                    job.dirty.iter().filter(|(p, _)| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bib"))).cloned().collect();
                let r = bib::run(
                    tool,
                    &build,
                    &stem,
                    &cwd,
                    &shadow,
                    &dirty_bibs,
                    &|c| run_cmd(c, cancel, Duration::from_secs(120)),
                    &hidden_command,
                );
                steps.push(tool.label().into());
                bib_ran = true;
                if r.ok {
                    let _ = std::fs::write(&fp_path, fp.to_string());
                } else {
                    let _ = std::fs::remove_file(&fp_path);
                }
                bib_problems.extend(r.problems);
            }
        }
    }
    let mut runs = 1;
    if bib_ran && !cancel.load(Ordering::Relaxed) {
        (result, tables_changed) = latex();
        steps.push(job.engine.label().into());
        log = read_lossy(&log_path);
        runs += 1;
    }
    // Reruns until cross-references are stable. Autocompile only follows the log's
    // rerun requests after a bibliography run (to keep it fast); a full build always
    // does. Both rerun when the table of contents (or a list of figures/tables) changed,
    // which only happens when headings or captions change.
    let max_runs = if job.full { 5 } else if bib_ran { 3 } else { 2 };
    let follow_log = job.full || bib_ran;
    loop {
        let run_ok = if job.auto { matches!(result, Ok(true)) } else { result.is_ok() };
        let wanted = tables_changed || (follow_log && log_parser::needs_rerun(&log));
        if runs >= max_runs || !run_ok || !wanted || cancel.load(Ordering::Relaxed) {
            break;
        }
        (result, tables_changed) = latex();
        steps.push(job.engine.label().into());
        log = read_lossy(&log_path);
        runs += 1;
    }
    let _ = &snapshot;

    out.duration = started.elapsed();
    out.log = log;
    out.summary = steps.join(" → ");
    if used_fmt {
        out.summary.push_str(" · voorgecompileerde preamble");
    } else if fmt_building {
        out.summary.push_str(" · preamble wordt voorbereid");
    }
    out.passes = (steps.iter().filter(|s| *s == job.engine.label()).count() as u32).max(1);

    let mut problems = log_parser::parse(&out.log);
    for p in &mut problems {
        if let Some(f) = &p.file {
            let abs = log_parser::resolve(f, &cwd);
            let mapped = match abs.strip_prefix(&shadow) {
                Ok(rel) => cwd.join(rel),
                Err(_) => abs,
            };
            p.file = Some(mapped);
        }
    }

    let exit_ok = match &result {
        Ok(ok) => *ok,
        Err(e) if e == "cancelled" => {
            out.cancelled = true;
            false
        }
        Err(e) => {
            problems.insert(0, Problem { severity: Severity::Error, file: None, line: None, message: e.clone() });
            false
        }
    };
    if problems.iter().filter(|p| p.severity == Severity::Error).count() > 1 {
        problems.retain(|p| !p.message.contains("==> Fatal error occurred"));
    }
    // Bibliography errors are reported but don't block the preview.
    let has_errors = problems.iter().any(|p| p.severity == Severity::Error);
    problems.extend(bib_problems);
    out.problems = problems;

    let pdf_after = std::fs::metadata(&build_pdf).and_then(|m| m.modified()).ok();
    let pdf_new = pdf_after.is_some() && pdf_after != pdf_before;
    out.ok = exit_ok && !has_errors && pdf_after.is_some();

    // Keep the last good PDF on autocompile errors (Gummi behaviour);
    // on a manual compile show whatever was produced.
    let show = if job.auto { out.ok && pdf_new } else { pdf_new && !out.cancelled };
    if show {
        let target = cwd.join(format!("{stem}.pdf"));
        out.show_pdf = Some(if std::fs::copy(&build_pdf, &target).is_ok() { target } else { build_pdf.clone() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pipeline tests share the warm-process pool and the CPU: run them one at a time.
    static PIPELINE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        PIPELINE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("folio-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Needs pdflatex on PATH; skipped otherwise.
    #[test]
    fn shadow_buffers_and_aux_restore() {
        let _serial = serial();
        if Command::new("pdflatex").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
            return;
        }
        let dir = tmpdir("pipeline");
        let root = dir.join("main.tex");
        let good = "\\documentclass{article}\\begin{document}\\section{A}\\label{sec:a} See \\ref{sec:a}. ON DISK\\end{document}\n";
        std::fs::write(&root, good).unwrap();
        let cancel = AtomicBool::new(false);
        // Full build from disk.
        let out = run_job(CompileJob { root: root.clone(), dirty: vec![], engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: true, auto: false, preview: None, use_format: true, warm: true }, &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert!(dir.join("main.pdf").exists());
        let aux = std::fs::read_to_string(dir.join(".folio/build/main.aux")).unwrap();
        assert!(aux.contains("newlabel{sec:a}"));

        // Unsaved buffer is compiled via the shadow dir, file on disk untouched.
        let edited = good.replace("ON DISK", "UNSAVED EDIT");
        let out = run_job(CompileJob { root: root.clone(), dirty: vec![(root.clone(), edited)], engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: false, auto: true, preview: None, use_format: true, warm: true }, &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.show_pdf.is_some());
        assert!(std::fs::read_to_string(&root).unwrap().contains("ON DISK"));

        // Broken autocompile: no new PDF shown, aux keeps the labels.
        let broken = good.replace("See", "\\undefinedcommand See");
        let out = run_job(CompileJob { root: root.clone(), dirty: vec![(root.clone(), broken)], engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: false, auto: true, preview: None, use_format: true, warm: true }, &cancel);
        assert!(!out.ok);
        assert!(out.show_pdf.is_none());
        let err = out.problems.iter().find(|p| p.severity == Severity::Error).expect("an error");
        assert_eq!(err.line, Some(1));
        assert!(err.file.as_ref().is_some_and(|f| same_path(f, &root)), "{:?}", err.file);
        let aux = std::fs::read_to_string(dir.join(".folio/build/main.aux")).unwrap();
        assert!(aux.contains("newlabel{sec:a}"), "aux was not restored: {aux}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn has_tool(exe: &str) -> bool {
        Command::new(exe).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
    }

    fn auto_job(root: &Path, dirty: Vec<(PathBuf, String)>) -> CompileJob {
        CompileJob { root: root.to_path_buf(), dirty, engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: false, auto: true, preview: None, use_format: true, warm: true }
    }

    const BIB: &str = "@book{knuth84, author={Donald Knuth}, title={The TeXbook}, year={1984}, publisher={AW}}\n@book{lamport94, author={Leslie Lamport}, title={LaTeX}, year={1994}, publisher={AW}}\n";

    fn check_bib_flow(name: &str, doc: &str, tool: &str) {
        let dir = tmpdir(name);
        let root = dir.join("main.tex");
        std::fs::write(&root, doc).unwrap();
        std::fs::write(dir.join("refs.bib"), BIB).unwrap();
        let cancel = AtomicBool::new(false);

        // Autocompile alone resolves citations (no full build needed).
        let out = run_job(auto_job(&root, vec![]), &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.summary.contains(tool), "{}", out.summary);
        assert!(!out.problems.iter().any(|p| p.message.contains("undefined")), "{:?}", out.problems);

        // Nothing changed: no bibliography run.
        let out = run_job(auto_job(&root, vec![]), &cancel);
        assert!(!out.summary.contains(tool), "{}", out.summary);

        // New citation in an unsaved buffer -> bibliography runs again.
        let edited = doc.replace("knuth84}", "knuth84,lamport94}");
        let out = run_job(auto_job(&root, vec![(root.clone(), edited.clone())]), &cancel);
        assert!(out.summary.contains(tool), "{}", out.summary);
        assert!(!out.problems.iter().any(|p| p.message.contains("undefined")), "{:?}", out.problems);

        // New entry in an unsaved .bib buffer is picked up.
        let bib2 = format!("{BIB}@book{{new2026, author={{A}}, title={{B}}, year={{2026}}, publisher={{C}}}}\n");
        let edited2 = edited.replace("lamport94}", "lamport94,new2026}");
        let out = run_job(auto_job(&root, vec![(root.clone(), edited2), (dir.join("refs.bib"), bib2)]), &cancel);
        assert!(out.summary.contains(tool), "{}", out.summary);
        assert!(!out.problems.iter().any(|p| p.message.contains("undefined")), "{:?}", out.problems);

        // Unknown key: warning shown, preview still updates.
        let bad = doc.replace("knuth84}", "doesnotexist}");
        let out = run_job(auto_job(&root, vec![(root.clone(), bad)]), &cancel);
        assert!(out.show_pdf.is_some());
        assert!(out.problems.iter().any(|p| p.message.contains("doesnotexist")), "{:?}", out.problems);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn beamer_doc(n: usize) -> String {
        let mut s = String::from("\\documentclass{beamer}\n\\usetheme{Madrid}\n\\usepackage{amsmath}\n\\begin{document}\n");
        for i in 1..=n {
            s.push_str(&format!("\\begin{{frame}}{{Slide {i}}}\n\\begin{{itemize}}\n\\item Punt {i}\n\\item<2-> Later $x^{i}$\n\\end{{itemize}}\n\\end{{frame}}\n\n"));
        }
        s.push_str("\\end{document}\n");
        s
    }

    fn preview_job(root: &Path, text: &str, line0: usize, use_format: bool) -> CompileJob {
        let u = unit::find(text, line0, unit::is_beamer(text), false).expect("unit");
        let (pre, pre_lines) = unit::preamble(text).unwrap();
        let (partial, first) = unit::build_partial(pre, &unit::lines_text(text, u.start, u.end), &u.counters);
        CompileJob {
            root: root.to_path_buf(),
            dirty: vec![(root.to_path_buf(), text.to_string())],
            engine: Engine::PdfLatex,
            bib: bib::BibTool::Auto,
            full: false,
            auto: true,
            preview: Some(PreviewJob {
                text: partial,
                src_file: root.to_path_buf(),
                src_first_line: u.start + 1,
                src_last_line: u.end + 1,
                unit_first_line: first,
                preamble_lines: pre_lines,
                label: u.label,
            }),
            use_format,
            warm: true,
        }
    }

    /// Fast preview on a 100-slide beamer deck (needs pdflatex; run with --nocapture for timings).
    #[test]
    fn fast_preview_beamer() {
        let _serial = serial();
        if !has_tool("pdflatex") {
            return;
        }
        let dir = tmpdir("preview");
        let root = dir.join("pres.tex");
        let text = beamer_doc(100);
        std::fs::write(&root, &text).unwrap();
        let cancel = AtomicBool::new(false);
        let full = run_job(CompileJob { root: root.clone(), dirty: vec![], engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: false, auto: true, preview: None, use_format: true, warm: true }, &cancel);
        assert!(full.ok, "{:?}", full.problems);
        eprintln!("full compile: {:.2} s", full.duration.as_secs_f32());
        // The full build started the preamble format in the background.
        format::wait_for_build(&dir.join(".folio/build"), "pres");
        let full = run_job(CompileJob { root: root.clone(), dirty: vec![], engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: false, auto: true, preview: None, use_format: true, warm: true }, &cancel);
        assert!(full.ok && full.summary.contains("voorgecompileerde preamble"), "{}", full.summary);
        eprintln!("full compile with format: {:.2} s", full.duration.as_secs_f32());

        // Slide 50: lines of its frame
        let line0 = text.lines().position(|l| l.contains("{Slide 50}")).unwrap() + 2;
        for round in 0..3 {
            let out = run_job(preview_job(&root, &text, line0, true), &cancel);
            assert!(out.ok, "{:?}\n{}", out.problems, out.log.lines().rev().take(20).collect::<Vec<_>>().join("\n"));
            let pv = out.preview.as_ref().unwrap();
            eprintln!("preview round {round}: {:.2} s  [{}]  range {:?}", out.duration.as_secs_f32(), out.summary, pv.range);
            assert!(out.summary.contains("slide 50"), "{}", out.summary);
            assert!(out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);
            // Slide 50 has 2 overlay pages: full PDF pages 99 and 100 (0-based 98, 99).
            assert_eq!(pv.range, Some((98, 2)));
        }
        // Without format
        let out = run_job(preview_job(&root, &text, line0, false), &cancel);
        eprintln!("preview without format: {:.2} s", out.duration.as_secs_f32());
        assert!(out.ok);

        // An error inside the frame is reported on the right line of pres.tex
        let bad_line = line0 + 1;
        let broken: String = text.lines().enumerate().map(|(i, l)| if i == bad_line { format!("{l} \\undefinedthing") } else { l.to_string() }).collect::<Vec<_>>().join("\n");
        let out = run_job(preview_job(&root, &broken, line0, true), &cancel);
        assert!(!out.ok);
        let e = out.problems.iter().find(|p| p.severity == Severity::Error).unwrap();
        // beamer reports errors at \end{frame}; it must be inside slide 50 in pres.tex
        let l = e.line.unwrap();
        assert!(l > line0 - 2 && l <= line0 + 4, "{:?}", out.problems);
        assert_eq!(out.problems.iter().filter(|p| p.severity == Severity::Error).count(), 1, "{:?}", out.problems);
        assert!(e.file.as_ref().is_some_and(|f| same_path(f, &root)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fmt_state(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(".folio/build/main-preamble.state")).unwrap_or_default()
    }

    /// Precompiled preamble + warm processes on full autocompiles (needs pdflatex + MiKTeX;
    /// run with --nocapture for timings).
    #[test]
    fn format_and_warm_full_builds() {
        let _serial = serial();
        if !has_tool("pdflatex") || !is_miktex() {
            return;
        }
        let dir = tmpdir("fmt-full");
        let build = dir.join(".folio/build");
        let root = dir.join("main.tex");
        let doc = "\\documentclass{article}\n\\usepackage{amsmath}\n\\usepackage{tikz}\n\\input{macros}\n\\begin{document}\n\\section{A}\\label{a}\nSee \\ref{a}, \\mymacro.\n\\end{document}\n";
        std::fs::write(&root, doc).unwrap();
        std::fs::write(dir.join("macros.tex"), "\\newcommand\\mymacro{MACRO1}\n").unwrap();
        let cancel = AtomicBool::new(false);
        let timed = |what: &str, dirty: Vec<(PathBuf, String)>| {
            let out = run_job(auto_job(&root, dirty), &cancel);
            eprintln!("{what}: {:.0} ms  [{}]", out.duration.as_secs_f32() * 1000.0, out.summary);
            out
        };

        // No format yet: it is built in the background while this compile runs.
        let out = timed("cold, no format", vec![]);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.summary.contains("preamble wordt voorbereid"), "{}", out.summary);
        format::wait_for_build(&build, "main");

        // From then on every compile starts from the format; the first success proves it.
        let out = timed("format", vec![]);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);
        assert!(fmt_state(&dir).ends_with("ok\n"), "{}", fmt_state(&dir));
        let hits = warm::hits();
        let out = timed("format + warm", vec![]);
        assert!(out.ok && out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);
        assert!(warm::hits() > hits, "no warm process was used");
        assert!(read_lossy(&build.join("main.aux")).contains("newlabel{a}"));

        // An error in the body with a proven format: reported on the right line, one run.
        let broken = doc.replace("See", "\\undefinedcmd See");
        let out = timed("error", vec![(root.clone(), broken)]);
        assert!(!out.ok);
        let err = out.problems.iter().find(|p| p.severity == Severity::Error).expect("an error");
        assert_eq!(err.line, Some(7), "{:?}", out.problems);
        assert!(err.file.as_ref().is_some_and(|f| same_path(f, &root)), "{:?}", err.file);
        assert!(out.summary.contains("voorgecompileerde preamble"), "fell back without format: {}", out.summary);

        // A change in a file the preamble \inputs means a new format; the old one is not used.
        std::fs::write(dir.join("macros.tex"), "\\newcommand\\mymacro{MACRO2}\n").unwrap();
        let out = timed("preamble file changed", vec![]);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.summary.contains("preamble wordt voorbereid"), "{}", out.summary);
        format::wait_for_build(&build, "main");
        let out = timed("new format", vec![]);
        assert!(out.ok && out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);

        // A format that doesn't work: the compile still succeeds and the format is dropped.
        let fmt = std::fs::read_dir(&build).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "fmt")).unwrap();
        std::fs::write(&fmt, b"garbage").unwrap();
        let out = timed("corrupt format", vec![]);
        assert!(out.ok, "{:?}", out.problems);
        assert!(fmt_state(&dir).ends_with("broken\n"), "{}", fmt_state(&dir));
        let out = timed("after broken format", vec![]);
        assert!(out.ok && !out.summary.contains("preamble"), "{}", out.summary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh format and an error in the document: the error is not blamed on the format.
    #[test]
    fn unproven_format_and_document_error() {
        let _serial = serial();
        if !has_tool("pdflatex") || !is_miktex() {
            return;
        }
        let dir = tmpdir("fmt-unproven");
        let build = dir.join(".folio/build");
        let root = dir.join("main.tex");
        let doc = "\\documentclass{article}\n\\usepackage{amsmath}\n\\begin{document}\nHello.\n\\end{document}\n";
        std::fs::write(&root, doc).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(run_job(auto_job(&root, vec![]), &cancel).ok);
        format::wait_for_build(&build, "main");
        let out = run_job(auto_job(&root, vec![]), &cancel);
        assert!(out.ok && out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);
        // Make the format unproven again and compile a document with an error.
        let st = fmt_state(&dir).replace("ok", "unverified");
        std::fs::write(build.join("main-preamble.state"), st).unwrap();
        let broken = doc.replace("Hello.", "Hello \\undefinedcmd.");
        let out = run_job(auto_job(&root, vec![(root.clone(), broken.clone())]), &cancel);
        assert!(!out.ok);
        let err = out.problems.iter().find(|p| p.severity == Severity::Error).expect("an error");
        assert_eq!(err.line, Some(4), "{:?}", out.problems);
        // Same error with and without the format: the format is proven, not broken.
        assert!(fmt_state(&dir).ends_with("ok\n"), "{}", fmt_state(&dir));
        // Next error compile uses the format directly.
        let out = run_job(auto_job(&root, vec![(root.clone(), broken)]), &cancel);
        assert!(out.summary.contains("voorgecompileerde preamble"), "{}", out.summary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new \section in a subdocument reaches the table of contents in the same compile,
    /// for autocompile (also with an unsaved buffer) and full builds.
    #[test]
    fn toc_follows_new_section_in_subdocument() {
        let _serial = serial();
        if !has_tool("pdflatex") {
            return;
        }
        let dir = tmpdir("toc-sub");
        let root = dir.join("main.tex");
        std::fs::create_dir_all(dir.join("chapters")).unwrap();
        std::fs::write(&root, "\\documentclass{report}\n\\begin{document}\n\\tableofcontents\n\\include{chapters/one}\n\\input{chapters/two}\n\\end{document}\n").unwrap();
        let one = dir.join("chapters/one.tex");
        let two = dir.join("chapters/two.tex");
        std::fs::write(&one, "\\chapter{Een}\nTekst.\n").unwrap();
        std::fs::write(&two, "\\chapter{Twee}\nTekst.\n").unwrap();
        let toc = || read_lossy(&dir.join(".folio/build/main.toc"));
        let cancel = AtomicBool::new(false);

        // First build: the .toc doesn't exist yet, the PDF still gets a filled-in TOC.
        let out = run_job(auto_job(&root, vec![]), &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert_eq!(out.passes, 2, "{}", out.summary);
        assert!(toc().contains("Een") && toc().contains("Twee"), "{}", toc());
        // Nothing changed: one pass is enough.
        let out = run_job(auto_job(&root, vec![]), &cancel);
        assert_eq!(out.passes, 1, "{}", out.summary);

        // New section in an \include'd file, unsaved: autocompile reruns once. The last
        // pass didn't change the .toc any more, so the PDF shows what it contains.
        let edited = "\\chapter{Een}\nTekst.\n\\section{Nieuwe sectie}\nMeer.\n".to_string();
        let out = run_job(auto_job(&root, vec![(one.clone(), edited)]), &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert_eq!(out.passes, 2, "{}", out.summary);
        assert!(toc().contains("Nieuwe sectie"), "{}", toc());

        // Saved new section in an \input file, full build (Ctrl+S / F5).
        std::fs::write(&two, "\\chapter{Twee}\nTekst.\n\\section{Nog een}\n").unwrap();
        let full = |dirty| CompileJob { root: root.clone(), dirty, engine: Engine::PdfLatex, bib: bib::BibTool::Auto, full: true, auto: false, preview: None, use_format: true, warm: true };
        let out = run_job(full(vec![]), &cancel);
        assert!(out.ok, "{:?}", out.problems);
        assert!(out.passes >= 2, "{}", out.summary);
        assert!(toc().contains("Nog een") && !toc().contains("Nieuwe sectie"), "{}", toc());
        let out = run_job(full(vec![]), &cancel);
        assert_eq!(out.passes, 1, "{}", out.summary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bibtex_in_autocompile() {
        let _serial = serial();
        if !has_tool("pdflatex") || !has_tool("bibtex") {
            return;
        }
        check_bib_flow("bibtex", "\\documentclass{article}\\begin{document}See \\cite{knuth84}.\\bibliographystyle{plain}\\bibliography{refs}\\end{document}\n", "BibTeX");
    }

    #[test]
    fn biber_in_autocompile() {
        let _serial = serial();
        if !has_tool("pdflatex") || !has_tool("biber") {
            return;
        }
        check_bib_flow("biber", "\\documentclass{article}\\usepackage[backend=biber]{biblatex}\\addbibresource{refs.bib}\\begin{document}See \\cite{knuth84}.\\printbibliography\\end{document}\n", "Biber");
    }
}