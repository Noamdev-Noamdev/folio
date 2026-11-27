//! Application state, layout and glue between editor, compiler, PDF viewer and spell checker.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use egui::{Align, Color32, Key, KeyboardShortcut, Layout, Modifiers, RichText, Sense, Vec2};

use crate::compile::bib::BibTool;
use crate::compile::scheduler::{Decision, Scheduler};
use crate::compile::{self, norm, same_path, CompileJob, Compiler, Engine, Problem, Severity};
use crate::compile::{unit, PreviewJob, PreviewMap};
use crate::config::{Config, FastPreview, RightPane, ThemeChoice};
use crate::doc::Document;
use crate::editor::{self, Editor, EditorCtx, LineMark};
use crate::outline;
use crate::project::{self, TreeEntry};
use crate::pdf::{PdfAction, PdfViewer, Src};
use crate::spell::{self, CheckRequest, SpellLang, SpellService};
use crate::synctex;
use crate::templates::TEMPLATES;
use crate::theme::{self, Palette};
use crate::update::{self, Updater};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    New,
    NewBib,
    Template(usize),
    Open,
    Save,
    SaveAs,
    SaveAll,
    CloseTab,
    NextTab,
    PrevTab,
    Compile,
    Stop,
    ToggleAuto,
    ToggleAutoFile,
    ForwardSync,
    PrevPage,
    NextPage,
    SplitEditor,
    Find,
    Replace,
    ToggleComment,
    Comment,
    Uncomment,
    Bold,
    Italic,
    Emph,
    ToggleSidebar,
    TogglePdf,
    ToggleBottom,
    ToggleTheme,
    Settings,
    SetMaster,
    ClearMaster,
    OpenPdfExternal,
    OpenFolder,
    CleanBuild,
    Shortcuts,
    CheckUpdates,
    Palette,
    Quit,
}

const PALETTE_ITEMS: &[(&str, &str, Action)] = &[
    ("Nieuw document", "Ctrl+N", Action::New),
    ("Nieuw .bib-bestand (bronnen)", "", Action::NewBib),
    ("Openen…", "Ctrl+O", Action::Open),
    ("Opslaan", "Ctrl+S", Action::Save),
    ("Opslaan als…", "Ctrl+Shift+S", Action::SaveAs),
    ("Alles opslaan", "", Action::SaveAll),
    ("Tab sluiten", "Ctrl+W", Action::CloseTab),
    ("Compileren (volledig)", "F5", Action::Compile),
    ("Compileren stoppen", "", Action::Stop),
    ("Autocompile aan/uit", "Ctrl+Shift+A", Action::ToggleAuto),
    ("Autocompile voor dit bestand aan/uit", "", Action::ToggleAutoFile),
    ("Tweede bestand openen naast dit (in plaats van PDF)", "", Action::SplitEditor),
    ("PDF: vorige pagina", "", Action::PrevPage),
    ("PDF: volgende pagina", "", Action::NextPage),
    ("Toon positie in PDF (SyncTeX)", "Ctrl+J", Action::ForwardSync),
    ("Zoeken", "Ctrl+F", Action::Find),
    ("Zoeken en vervangen", "Ctrl+H", Action::Replace),
    ("Commentaar aan/uit", "Ctrl+/", Action::ToggleComment),
    ("Commentaar toevoegen (selectie)", "Ctrl+T", Action::Comment),
    ("Commentaar verwijderen (selectie)", "Ctrl+U", Action::Uncomment),
    ("Vet (\\textbf)", "Ctrl+B", Action::Bold),
    ("Cursief (\\textit)", "Ctrl+I", Action::Italic),
    ("Nadruk (\\emph)", "Ctrl+E", Action::Emph),
    ("Zijbalk tonen/verbergen", "", Action::ToggleSidebar),
    ("PDF-paneel tonen/verbergen", "", Action::TogglePdf),
    ("Problemen/log tonen/verbergen", "", Action::ToggleBottom),
    ("Licht/donker thema", "", Action::ToggleTheme),
    ("Instellingen", "Ctrl+,", Action::Settings),
    ("Huidig bestand als hoofddocument instellen", "", Action::SetMaster),
    ("Hoofddocument loslaten", "", Action::ClearMaster),
    ("PDF openen in externe viewer", "", Action::OpenPdfExternal),
    ("Projectmap openen in Verkenner", "", Action::OpenFolder),
    ("Build-map opschonen (.folio)", "", Action::CleanBuild),
    ("Sneltoetsen", "", Action::Shortcuts),
    ("Controleren op updates", "", Action::CheckUpdates),
    ("Afsluiten", "", Action::Quit),
];

/// How the main document was found.
#[derive(Clone, Copy, PartialEq, Debug)]
enum RootSource {
    /// Set by the user (Build → "Huidig bestand als hoofddocument").
    Explicit,
    /// `% !TEX root = ...`
    Magic,
    /// The document itself.
    Own,
    /// Found automatically: a file that includes this one.
    Auto,
}

#[derive(PartialEq, Clone, Copy)]
enum SideTab {
    Outline,
    Files,
    Symbols,
}

#[derive(PartialEq, Clone, Copy)]
enum BottomTab {
    Problems,
    Log,
}

#[derive(Default)]
struct FindState {
    open: bool,
    replace: bool,
    query: String,
    replacement: String,
    case: bool,
    regex: bool,
    matches: Vec<Range<usize>>,
    current: Option<usize>,
    key: (u64, u64, String, bool, bool),
    focus: bool,
    error: bool,
}

struct LastBuild {
    build_pdf: PathBuf,
    shadowed: Vec<PathBuf>,
    shadow_dir: PathBuf,
    cwd: PathBuf,
}

struct Status {
    ok: bool,
    auto: bool,
    duration: Duration,
    summary: String,
    errors: usize,
    warnings: usize,
    cancelled: bool,
}

#[derive(Default, Clone)]
struct ProjectInfo {
    dir: PathBuf,
    labels: Vec<String>,
    bib: Vec<(String, String)>,
    files: Vec<String>,
    tree: Vec<(PathBuf, usize, bool)>, // path, depth, is_dir
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum RunKind {
    Manual,
    Auto,
    Preview,
    /// Full build in the background after fast previews.
    Catchup,
}

enum Pending {
    CloseTab(usize),
    Quit,
}

pub struct App {
    cfg: Config,
    pal: Palette,
    docs: Vec<Document>,
    active: usize,
    editor: Editor,
    spell: SpellService,
    compiler: Compiler,
    scheduler: Scheduler,
    pdf: PdfViewer,
    problems: Vec<Problem>,
    log: String,
    /// Autosave: when saveable changes first appeared, focus last frame, error toast shown.
    dirty_since: Option<Instant>,
    was_focused: bool,
    autosave_error_shown: bool,
    /// Colored layout of `log`, keyed by (len, wrap width, dark).
    log_job: Option<((usize, u32, bool), egui::text::LayoutJob)>,
    status: Option<Status>,
    last_build: Option<LastBuild>,
    queued_manual: Option<bool>,
    side_tab: SideTab,
    bottom_tab: BottomTab,
    find: FindState,
    palette_open: bool,
    palette_query: String,
    palette_sel: usize,
    settings_open: bool,
    shortcuts_open: bool,
    project: ProjectInfo,
    project_rx: Receiver<ProjectInfo>,
    project_tx: Sender<ProjectInfo>,
    project_scan_at: Instant,
    project_scanning: bool,
    last_edit: Instant,
    last_disk_check: Instant,
    toasts: Vec<(String, Instant, bool)>,
    pending: Option<Pending>,
    allow_close: bool,
    title: String,
    langs: HashMap<u64, (u64, SpellLang)>,
    outline_cache: (u64, u64, Vec<outline::Entry>),
    compile_started: Instant,
    run_kind: RunKind,
    catchup_pending: bool,
    /// Seconds per LaTeX pass of the last full build, per root (decides fast preview).
    full_pass: HashMap<String, Duration>,
    preview_map: Option<(PathBuf, PreviewMap)>,
    /// Last edited spot (file, 1-based line, 1-based column) the PDF should show after the next compile.
    follow: Option<(PathBuf, usize, usize)>,
    follow_tx: Sender<(Src, u64, synctex::ForwardHit)>,
    follow_rx: Receiver<(Src, u64, synctex::ForwardHit)>,
    /// Document (id) shown in the right-hand editor.
    right_doc: Option<u64>,
    /// The right-hand editor had keyboard focus last (Ctrl+S etc. act on it).
    focus_right: bool,
    last_active_id: u64,
    pdf_ctx: egui::Context,
    updater: Updater,
    update_window: bool,
    root_cache: RefCell<Option<(String, Instant, Option<(PathBuf, RootSource)>)>>,
    disk_cache: RefCell<HashMap<String, (std::time::SystemTime, String)>>,
    /// Project-wide structure: (root, sum of doc versions), built at, entries.
    struct_tree: (Option<(PathBuf, u64)>, Instant, Vec<TreeEntry>),
    /// Row highlighted in the structure last frame (scroll to it when it changes).
    struct_current: Option<(PathBuf, usize)>,
    /// File the \include under the cursor points to (highlighted in Files).
    include_target: Option<PathBuf>,
    include_target_prev: Option<PathBuf>,
    /// Start the freshly installed version once this one has exited.
    restart_after_exit: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install_fonts(&ctx);
        let cfg = Config::load();
        let pal = Palette::get(cfg.theme.is_dark(ctx.system_theme()));
        theme::apply(&ctx, &pal, cfg.theme == ThemeChoice::System);
        let (ptx, prx) = std::sync::mpsc::channel();
        let (ftx, frx) = std::sync::mpsc::channel();
        let mut app = Self {
            scheduler: Scheduler::new(&cfg.autocompile),
            pal,
            docs: Vec::new(),
            active: 0,
            editor: Editor::default(),
            spell: SpellService::start(ctx.clone()),
            compiler: Compiler::new(),
            pdf: PdfViewer::new(ctx.clone()),
            problems: Vec::new(),
            log: String::new(),
            log_job: None,
            dirty_since: None,
            was_focused: true,
            autosave_error_shown: false,
            status: None,
            last_build: None,
            queued_manual: None,
            side_tab: SideTab::Outline,
            bottom_tab: BottomTab::Problems,
            find: FindState::default(),
            palette_open: false,
            palette_query: String::new(),
            palette_sel: 0,
            settings_open: false,
            shortcuts_open: false,
            project: ProjectInfo::default(),
            project_rx: prx,
            project_tx: ptx,
            project_scan_at: Instant::now() - Duration::from_secs(60),
            project_scanning: false,
            last_edit: Instant::now(),
            last_disk_check: Instant::now(),
            toasts: Vec::new(),
            pending: None,
            allow_close: false,
            title: String::new(),
            langs: HashMap::new(),
            outline_cache: (0, 0, Vec::new()),
            compile_started: Instant::now(),
            run_kind: RunKind::Manual,
            catchup_pending: false,
            full_pass: HashMap::new(),
            preview_map: None,
            follow: None,
            follow_tx: ftx,
            follow_rx: frx,
            right_doc: None,
            focus_right: false,
            last_active_id: 0,
            pdf_ctx: ctx.clone(),
            updater: Updater::new(),
            update_window: false,
            root_cache: RefCell::new(None),
            disk_cache: RefCell::new(HashMap::new()),
            struct_tree: (None, Instant::now(), Vec::new()),
            struct_current: None,
            include_target: None,
            include_target_prev: None,
            restart_after_exit: false,
            cfg,
        };
        update::cleanup_old_files();
        if app.cfg.check_updates && !cfg!(debug_assertions) && update::repo_configured() {
            app.updater.check(&ctx, false);
        }
        // Files from the command line, else restore the last session.
        let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).filter(|p| p.exists()).collect();
        let from_session = args.is_empty();
        let files = if from_session { app.cfg.session_files.clone() } else { args };
        for f in files {
            app.open_path(&f);
        }
        if from_session && app.cfg.session_active < app.docs.len() {
            app.active = app.cfg.session_active;
        }
        // Show the existing PDF of the main document right away, or build it once.
        if let Some(root) = app.root_path() {
            let pdf = root.with_extension("pdf");
            let cwd = root.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let stem = root.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let build_pdf = cwd.join(".folio").join("build").join(format!("{stem}.pdf"));
            if build_pdf.exists() {
                app.last_build = Some(LastBuild { build_pdf, shadowed: Vec::new(), shadow_dir: cwd.join(".folio").join("shadow"), cwd });
            }
            if pdf.exists() {
                app.pdf.load(&pdf);
            } else if app.cfg.autocompile.enabled {
                app.start_compile(&ctx, false, true);
            }
        }
        app
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toasts.push((msg.into(), Instant::now(), error));
    }

    fn doc(&self) -> Option<&Document> {
        self.docs.get(self.active)
    }

    fn doc_mut(&mut self) -> Option<&mut Document> {
        self.docs.get_mut(self.active)
    }

    // ------------------------------------------------------------------ files

    /// Index of the document shown in the right-hand editor (if that pane is open).
    fn right_idx(&self) -> Option<usize> {
        if !self.cfg.show_pdf || self.cfg.right_pane != RightPane::Editor {
            return None;
        }
        let id = self.right_doc?;
        self.docs.iter().position(|d| d.id == id).filter(|&i| i != self.active)
    }

    /// The document keyboard commands (Ctrl+S, Ctrl+B, symbols, …) act on.
    fn focused_idx(&self) -> usize {
        match self.right_idx() {
            Some(r) if self.focus_right => r,
            _ => self.active,
        }
    }

    fn auto_off_for(&self, p: &Path) -> bool {
        let n = norm(p);
        self.cfg.autocompile_off.iter().any(|x| *x == n)
    }

    /// Autocompile may run for the document being compiled (switched off per file
    /// for the edited file or the main document).
    fn auto_root_allowed(&self) -> bool {
        self.root_path().is_none_or(|r| !self.auto_off_for(&r))
    }

    fn open_path(&mut self, p: &Path) {
        let p = std::fs::canonicalize(p).map(|c| PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(p.to_path_buf());
        if let Some(i) = self.docs.iter().position(|d| d.path.as_deref().is_some_and(|dp| same_path(dp, &p))) {
            self.active = i;
            return;
        }
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "pdf" {
            self.pdf.load(&p);
            self.cfg.show_pdf = true;
            return;
        }
        if !matches!(ext.as_str(), "tex" | "bib" | "sty" | "cls" | "txt" | "bst" | "ltx" | "dtx" | "md" | "tikz" | "csv" | "dat" | "bbx" | "cbx" | "") {
            open_external(&p);
            return;
        }
        match Document::open(&p) {
            Ok(d) => {
                // Replace a pristine untitled doc.
                if self.docs.len() == 1 && self.docs[0].path.is_none() && self.docs[0].text.trim().is_empty() {
                    let id = self.docs[0].id;
                    self.editor.forget(id);
                    self.docs.clear();
                }
                self.docs.push(d);
                self.active = self.docs.len() - 1;
                self.cfg.push_recent(p.clone());
                self.project_scan_at = Instant::now() - Duration::from_secs(60);
            }
            Err(e) => self.toast(format!("Kon {} niet openen: {e}", p.display()), true),
        }
    }

    fn open_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new().add_filter("LaTeX", &["tex", "bib", "sty", "cls"]).add_filter("Alle bestanden", &["*"]);
        if let Some(d) = self.doc().and_then(|d| d.dir()) {
            dlg = dlg.set_directory(d);
        }
        if let Some(files) = dlg.pick_files() {
            for f in files {
                self.open_path(&f);
            }
        }
    }

    fn save_doc(&mut self, idx: usize, ctx: &egui::Context) -> bool {
        if idx >= self.docs.len() {
            return false;
        }
        if self.docs[idx].path.is_none() && !self.save_as(idx) {
            return false;
        }
        match self.docs[idx].save() {
            Ok(()) => {
                let is_tex = self.docs[idx].path.as_ref().is_some_and(|p| p.extension().is_some_and(|e| e == "tex" || e == "bib"));
                if self.cfg.compile_on_save && is_tex {
                    self.start_compile(ctx, false, true);
                }
                self.project_scan_at = Instant::now() - Duration::from_secs(60);
                true
            }
            Err(e) => {
                self.toast(format!("Opslaan mislukt: {e}"), true);
                false
            }
        }
    }

    fn save_as(&mut self, idx: usize) -> bool {
        let d = &self.docs[idx];
        let is_bib = d.title().ends_with(".bib");
        let mut dlg = if is_bib {
            rfd::FileDialog::new().add_filter("Bibliografie", &["bib"]).add_filter("LaTeX", &["tex"])
        } else {
            rfd::FileDialog::new().add_filter("LaTeX", &["tex"]).add_filter("Bibliografie", &["bib"])
        }
        .set_file_name(d.title());
        if let Some(dir) = d.dir().or_else(|| self.doc().and_then(|d| d.dir())) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(p) = dlg.save_file() {
            let d = &mut self.docs[idx];
            d.path = Some(p.clone());
            let r = d.save();
            self.cfg.push_recent(p);
            if let Err(e) = r {
                self.toast(format!("Opslaan mislukt: {e}"), true);
                return false;
            }
            true
        } else {
            false
        }
    }

    fn close_tab(&mut self, idx: usize, force: bool) {
        if idx >= self.docs.len() {
            return;
        }
        if !force && self.docs[idx].is_dirty() {
            self.pending = Some(Pending::CloseTab(idx));
            return;
        }
        let d = self.docs.remove(idx);
        self.editor.forget(d.id);
        if self.right_doc == Some(d.id) {
            self.right_doc = None;
            self.focus_right = false;
        }
        if idx < self.active {
            self.active -= 1;
        }
        if self.active >= self.docs.len() {
            self.active = self.docs.len().saturating_sub(1);
        }
    }

    fn new_doc(&mut self, text: &str) {
        let d = Document::new_untitled(text.to_string());
        self.docs.push(d);
        self.active = self.docs.len() - 1;
    }

    // ------------------------------------------------------------- compiling

    /// Main document for compiling (see `project.rs`).
    fn root_path(&self) -> Option<PathBuf> {
        self.root_info().map(|r| r.0)
    }

    /// Main document and how it was found. Cached for 2 s: automatic detection
    /// reads .tex files near the current one.
    fn root_info(&self) -> Option<(PathBuf, RootSource)> {
        let d = self.doc()?;
        let key = format!("{}|{:?}|{:?}", d.id, d.path, self.cfg.master_file);
        if let Some((k, t, v)) = &*self.root_cache.borrow() {
            if *k == key && t.elapsed() < Duration::from_secs(2) {
                return v.clone();
            }
        }
        let v = self.compute_root();
        *self.root_cache.borrow_mut() = Some((key, Instant::now(), v.clone()));
        v
    }

    /// Explicit main document > `% !TEX root` > the file itself (if it has
    /// \documentclass) > a file that includes it (automatic, like TeXstudio).
    fn compute_root(&self) -> Option<(PathBuf, RootSource)> {
        let d = self.doc()?;
        let path = d.path.clone();
        // The explicit main document only counts within its own project folder, so
        // it doesn't hijack compiling unrelated documents.
        if let Some(m) = &self.cfg.master_file {
            let in_project = match (&path, m.parent()) {
                (Some(p), Some(md)) => same_path(p, m) || p.parent().is_some_and(|pd| norm(pd).starts_with(&norm(md))),
                _ => false,
            };
            if m.exists() && in_project {
                return Some((m.clone(), RootSource::Explicit));
            }
        }
        if let (Some(r), Some(dir)) = (compile::magic_root(&d.text), d.dir()) {
            let p = dir.join(r);
            if p.exists() {
                return Some((p, RootSource::Magic));
            }
        }
        let path = path?;
        let is_tex = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex"));
        if is_tex && project::is_main_document(&d.text) {
            return Some((path, RootSource::Own));
        }
        // Automatic: open documents plus the .tex files in this folder and up to two above.
        let mut cands: Vec<PathBuf> = self.docs.iter().filter_map(|o| o.path.clone()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex"))).collect();
        let dir = d.dir()?;
        for cd in dir.ancestors().take(3) {
            if let Ok(rd) = std::fs::read_dir(cd) {
                cands.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex"))).take(200));
            }
        }
        cands.sort_by_key(|p| norm(p));
        cands.dedup_by(|a, b| same_path(a, b));
        let read = |p: &Path| self.read_text(p);
        if let Some(r) = project::find_root(&path, &cands, &read) {
            return Some((r, RootSource::Auto));
        }
        if is_tex {
            Some((path, RootSource::Own))
        } else {
            None
        }
    }

    /// Text of a file: the open (possibly unsaved) document, else from disk (cached by mtime).
    fn read_text(&self, p: &Path) -> Option<String> {
        if let Some(d) = self.docs.iter().find(|d| d.path.as_deref().is_some_and(|dp| same_path(dp, p))) {
            return Some(d.text.clone());
        }
        let mt = crate::doc::mtime(p)?;
        let key = norm(p);
        if let Some((t, s)) = self.disk_cache.borrow().get(&key) {
            if *t == mt {
                return Some(s.clone());
            }
        }
        let s = std::fs::read_to_string(p).ok()?;
        self.disk_cache.borrow_mut().insert(key, (mt, s.clone()));
        Some(s)
    }

    fn start_compile(&mut self, ctx: &egui::Context, auto: bool, full: bool) {
        let kind = if auto { RunKind::Auto } else { RunKind::Manual };
        self.start_compile_kind(ctx, kind, full);
    }

    /// Fast preview job for the unit at the cursor, if worthwhile.
    fn preview_job(&self, root: &Path, root_text: &str) -> Option<PreviewJob> {
        match self.cfg.fast_preview {
            FastPreview::Off => return None,
            FastPreview::Auto => {
                let pass = self.full_pass.get(&norm(root))?;
                if pass.as_secs_f32() < 1.2 {
                    return None;
                }
            }
            FastPreview::Always => {}
        }
        // Splicing needs a full build to put the preview into.
        let stem = root.file_stem()?.to_string_lossy().into_owned();
        if !root.parent()?.join(".folio").join("build").join(format!("{stem}.pdf")).exists() {
            return None;
        }
        // The file being typed in (may be the second editor on the right).
        let d = self.docs.get(self.focused_idx())?;
        let path = d.path.clone()?;
        let is_root = same_path(&path, root);
        if !is_root && !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex")) {
            return None;
        }
        let text = if is_root { root_text } else { d.text.as_str() };
        let u = unit::find(text, d.line_of_char(d.cursor), unit::is_beamer(root_text), !is_root)?;
        let (pre, pre_lines) = unit::preamble(root_text)?;
        let (partial, first) = unit::build_partial(pre, &unit::lines_text(text, u.start, u.end), &u.counters);
        Some(PreviewJob {
            text: partial,
            src_file: path,
            src_first_line: u.start + 1,
            src_last_line: u.end + 1,
            unit_first_line: first,
            preamble_lines: pre_lines,
            label: u.label,
        })
    }

    fn start_compile_kind(&mut self, ctx: &egui::Context, kind: RunKind, full: bool) {
        let auto = matches!(kind, RunKind::Auto | RunKind::Preview | RunKind::Catchup);
        if self.compiler.is_running() {
            if !auto {
                self.compiler.cancel();
                self.queued_manual = Some(full);
            }
            return;
        }
        let Some(root) = self.root_path() else {
            if !auto {
                if self.doc().is_some_and(|d| d.path.is_none()) {
                    let a = self.active;
                    if self.save_as(a) {
                        self.start_compile(ctx, auto, full);
                    }
                } else {
                    self.toast("Geen .tex-document om te compileren", true);
                }
            }
            return;
        };
        // Autosave: every autocompile also writes the changed files to disk.
        if auto && self.cfg.autosave {
            self.autosave_all();
        }
        let dirty: Vec<(PathBuf, String)> =
            self.docs.iter().filter(|d| d.path.is_some() && d.is_dirty()).map(|d| (d.path.clone().unwrap(), d.text.clone())).collect();
        let root_text = self
            .docs
            .iter()
            .find(|d| d.path.as_deref().is_some_and(|p| same_path(p, &root)))
            .map(|d| d.text.clone())
            .or_else(|| std::fs::read_to_string(&root).ok())
            .unwrap_or_default();
        let engine = Engine::from_magic(&root_text).unwrap_or(self.cfg.engine);
        let bib = BibTool::from_magic(&root_text).unwrap_or(self.cfg.bib_tool);
        let preview = if kind == RunKind::Auto { self.preview_job(&root, &root_text) } else { None };
        self.run_kind = if preview.is_some() { RunKind::Preview } else { kind };
        if kind == RunKind::Manual || kind == RunKind::Catchup || (kind == RunKind::Auto && preview.is_none()) {
            self.catchup_pending = false;
        }
        let job = CompileJob { root, dirty, engine, bib, full, auto, preview, use_format: self.cfg.preamble_format, warm: self.cfg.warm_tex };
        self.scheduler.on_started();
        self.compile_started = Instant::now();
        self.compiler.start(job, ctx.clone());
    }

    fn poll_compile(&mut self, ctx: &egui::Context) {
        while let Ok(out) = self.compiler.rx.try_recv() {
            self.compiler.mark_finished();
            let kind = self.run_kind;
            if kind == RunKind::Catchup {
                self.scheduler.on_finished_keep();
                if out.cancelled {
                    self.catchup_pending = true;
                }
            } else {
                self.scheduler.on_finished(if out.cancelled { Duration::from_millis(500) } else { out.duration / out.passes });
            }
            // Only successful builds say how long the document takes: a build that
            // stops at an early error is short and would switch fast preview off.
            if !out.cancelled && out.ok && kind != RunKind::Preview {
                if let Some(root) = self.root_path() {
                    self.full_pass.insert(norm(&root), out.duration / out.passes);
                }
            }
            if !out.cancelled {
                if let Some(p) = &out.show_pdf {
                    self.pdf.load(p);
                    self.preview_map = None;
                }
                if let Some(pv) = &out.preview {
                    self.pdf.set_preview(&pv.pdf, pv.range);
                    self.preview_map = Some((pv.pdf.clone(), pv.map.clone()));
                }
                if kind == RunKind::Preview {
                    self.catchup_pending = true;
                }
                let errors = out.problems.iter().filter(|p| p.severity == Severity::Error).count();
                let warnings = out.problems.iter().filter(|p| p.severity == Severity::Warning).count();
                // Autocompile errors with the last good PDF still showing: keep it calm.
                if !out.auto && errors > 0 && self.cfg.show_bottom {
                    self.bottom_tab = BottomTab::Problems;
                }
                self.problems = out.problems;
                self.log = out.log;
                self.status = Some(Status {
                    ok: out.ok,
                    auto: out.auto,
                    duration: out.duration,
                    summary: out.summary,
                    errors,
                    warnings,
                    cancelled: false,
                });
                if kind != RunKind::Preview {
                    self.last_build = Some(LastBuild { build_pdf: out.build_pdf, shadowed: out.shadowed, shadow_dir: out.shadow_dir, cwd: out.cwd });
                }
                self.follow_edit(out.show_pdf.is_some(), out.preview.as_ref().map(|p| (p.pdf.clone(), p.map.clone())));
            }
            if let Some(full) = self.queued_manual.take() {
                self.start_compile(ctx, false, full);
            }
        }
    }

    // --------------------------------------------------------------- synctex

    /// After a compile: show the spot that was just edited in the new PDF (setting
    /// "PDF volgt je wijzigingen"). Runs SyncTeX in the background; the viewer scrolls
    /// once the new PDF is on screen, and only if that spot is not visible already.
    fn follow_edit(&mut self, new_full_pdf: bool, preview: Option<(PathBuf, PreviewMap)>) {
        if !self.cfg.pdf_follow_edits || !self.cfg.show_pdf || self.cfg.right_pane != RightPane::Pdf {
            self.follow = None;
            return;
        }
        let Some((file, line, col)) = self.follow.take() else { return };
        let job = if let Some((pdf, map)) = preview {
            if same_path(&file, &map.src_file) && line >= map.src_first_line {
                Some((Src::Preview, map.partial.clone(), map.unit_first_line + (line - map.src_first_line), pdf))
            } else {
                None
            }
        } else if new_full_pdf {
            self.last_build.as_ref().map(|lb| (Src::Base, synctex_input(lb, &file), line, lb.build_pdf.clone()))
        } else {
            None
        };
        let Some((src, input, line, pdf)) = job else {
            // Nothing new to show for that spot (error, or edit outside the preview): try after the next build.
            self.follow = Some((file, line, col));
            return;
        };
        let gen = self.pdf.generation(src);
        let tx = self.follow_tx.clone();
        let ctx = self.pdf_ctx.clone();
        std::thread::spawn(move || {
            if let Some(hit) = synctex::forward(&input, line, col, &pdf) {
                let _ = tx.send((src, gen, hit));
                ctx.request_repaint();
            }
        });
    }

    fn forward_sync(&mut self) {
        let Some(lb) = &self.last_build else {
            self.toast("Compileer eerst om SyncTeX te gebruiken", true);
            return;
        };
        let Some(d) = self.doc() else { return };
        let Some(path) = d.path.clone() else { return };
        let line = d.line_of_char(d.cursor) + 1;
        let col = d.col_of_char(d.cursor) + 1;
        let input = synctex_input(lb, &path);
        match synctex::forward(&input, line, col, &lb.build_pdf) {
            Some(hit) => {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(hit.h, hit.v - hit.height),
                    Vec2::new(hit.w.max(40.0), hit.height.max(10.0)),
                );
                self.cfg.show_pdf = true;
                self.cfg.right_pane = RightPane::Pdf;
                self.pdf.reveal(hit.page, rect);
            }
            None => self.toast("Geen SyncTeX-positie gevonden", true),
        }
    }

    fn inverse_sync_preview(&mut self, page: usize, x: f32, y: f32) {
        let Some((pdf, map)) = self.preview_map.clone() else { return };
        let Some((file, line)) = synctex::inverse(&pdf, page, x, y) else {
            self.toast("Geen bronpositie gevonden", true);
            return;
        };
        let (real, line) = if map.is_partial(&file) { map.map(line) } else { (file, line) };
        let real = match (&self.last_build, real.clone()) {
            (Some(lb), r) if norm(&r).starts_with(&norm(&lb.shadow_dir)) => {
                let rel = &r.to_string_lossy()[lb.shadow_dir.to_string_lossy().len()..];
                lb.cwd.join(rel.trim_start_matches(['\\', '/']))
            }
            _ => real,
        };
        self.open_path(&real);
        self.jump_to_line(line.saturating_sub(1));
    }

    fn inverse_sync(&mut self, page: usize, x: f32, y: f32) {
        let Some(lb) = &self.last_build else { return };
        let Some((file, line)) = synctex::inverse(&lb.build_pdf, page, x, y) else {
            self.toast("Geen bronpositie gevonden", true);
            return;
        };
        let shadow = norm(&lb.shadow_dir);
        let f = norm(&file);
        let real = if f.starts_with(&shadow) {
            let rel = &file.to_string_lossy()[lb.shadow_dir.to_string_lossy().len()..];
            lb.cwd.join(rel.trim_start_matches(['\\', '/']))
        } else {
            file
        };
        self.open_path(&real);
        self.jump_to_line(line.saturating_sub(1));
    }

    fn jump_to_line(&mut self, line0: usize) {
        if let Some(d) = self.doc_mut() {
            let c = d.char_of_line(line0);
            let ls = d.text.chars().skip(c).take_while(|c| *c == ' ' || *c == '\t').count();
            d.pending_select = Some(c + ls..c + ls);
            // Make the exact line easy to spot (Ctrl+click in the PDF, Problems panel).
            d.flash_line = Some((line0, Instant::now()));
        }
    }

    // ----------------------------------------------------------------- spell

    fn lang_for(&mut self, idx: usize) -> SpellLang {
        let d = &self.docs[idx];
        if !self.cfg.spell_enabled {
            return SpellLang::Off;
        }
        if let Some(l) = d.lang_override {
            return l;
        }
        if let Some((v, l)) = self.langs.get(&d.id) {
            if *v == d.version {
                return *l;
            }
        }
        let is_tex = d.path.as_ref().is_none_or(|p| p.extension().is_some_and(|e| e == "tex"));
        let l = if is_tex { spell::detect_lang(&d.text).unwrap_or(self.cfg.spell_default) } else { SpellLang::Off };
        self.langs.insert(d.id, (d.version, l));
        l
    }

    fn update_spell(&mut self) {
        while let Ok(r) = self.spell.rx.try_recv() {
            if let Some(d) = self.docs.iter_mut().find(|d| d.id == r.doc_id) {
                if d.version == r.version {
                    d.spell_errors = r.errors;
                    d.word_count = r.word_count;
                }
            }
        }
        if !self.spell.is_loaded() || self.docs.is_empty() {
            return;
        }
        let idle = self.last_edit.elapsed() > Duration::from_millis(350);
        let a = self.active.min(self.docs.len() - 1);
        for i in std::iter::once(a).chain(self.right_idx()) {
            let lang = self.lang_for(i);
            let d = &mut self.docs[i];
            if d.spell_version != d.version && (idle || d.spell_version == 0) {
                d.spell_version = d.version;
                self.spell.request(CheckRequest { doc_id: d.id, version: d.version, text: d.text.clone(), lang });
            }
        }
    }

    // ------------------------------------------------------------ project

    fn update_project(&mut self) {
        while let Ok(p) = self.project_rx.try_recv() {
            self.project = p;
            self.project_scanning = false;
        }
        if self.project_scanning || self.project_scan_at.elapsed() < Duration::from_secs(5) {
            return;
        }
        let Some(dir) = self.root_path().and_then(|r| r.parent().map(|p| p.to_path_buf())).or_else(|| self.doc().and_then(|d| d.dir())) else {
            return;
        };
        self.project_scan_at = Instant::now();
        self.project_scanning = true;
        let open: Vec<(PathBuf, String)> = self.docs.iter().filter_map(|d| d.path.clone().map(|p| (p, d.text.clone()))).collect();
        let tx = self.project_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(scan_project(&dir, &open));
        });
    }

    // ------------------------------------------------------------- actions

    fn run(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::New => self.new_doc(TEMPLATES[0].1),
            Action::NewBib => {
                self.new_doc(crate::templates::NEW_BIB);
                if let Some(d) = self.docs.last_mut() {
                    d.untitled_name = "bronnen.bib".into();
                }
            }
            Action::Template(i) => self.new_doc(TEMPLATES[i].1),
            Action::Open => self.open_dialog(),
            Action::Save => {
                let a = self.focused_idx();
                self.save_doc(a, ctx);
            }
            Action::SaveAs => {
                let a = self.active;
                if a < self.docs.len() {
                    self.save_as(a);
                }
            }
            Action::SaveAll => {
                for i in 0..self.docs.len() {
                    if self.docs[i].is_dirty() && self.docs[i].path.is_some() {
                        let _ = self.docs[i].save();
                    }
                }
            }
            Action::CloseTab => {
                let a = self.active;
                self.close_tab(a, false);
            }
            Action::NextTab => {
                if !self.docs.is_empty() {
                    self.active = (self.active + 1) % self.docs.len();
                }
            }
            Action::PrevTab => {
                if !self.docs.is_empty() {
                    self.active = (self.active + self.docs.len() - 1) % self.docs.len();
                }
            }
            Action::Compile => self.start_compile(ctx, false, true),
            Action::Stop => self.compiler.cancel(),
            Action::ToggleAuto => {
                self.cfg.autocompile.enabled = !self.cfg.autocompile.enabled;
                self.toast(if self.cfg.autocompile.enabled { "Autocompile aan" } else { "Autocompile uit" }, false);
            }
            Action::ToggleAutoFile => match self.doc().and_then(|d| d.path.clone()) {
                Some(p) => {
                    let n = norm(&p);
                    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                    if self.auto_off_for(&p) {
                        self.cfg.autocompile_off.retain(|x| *x != n);
                        self.toast(format!("Autocompile weer aan voor {name}"), false);
                    } else {
                        self.cfg.autocompile_off.push(n);
                        self.toast(format!("Autocompile uit voor {name}"), false);
                    }
                }
                None => self.toast("Sla het bestand eerst op", true),
            },
            Action::PrevPage => self.pdf.prev_page(),
            Action::NextPage => self.pdf.next_page(),
            Action::SplitEditor => {
                self.cfg.show_pdf = true;
                self.cfg.right_pane = RightPane::Editor;
                if self.right_idx().is_none() {
                    let active_id = self.doc().map(|d| d.id);
                    self.right_doc = self.docs.iter().map(|d| d.id).find(|id| Some(*id) != active_id);
                }
            }
            Action::ForwardSync => self.forward_sync(),
            Action::Find | Action::Replace => {
                self.find.open = true;
                self.find.replace = a == Action::Replace;
                self.find.focus = true;
                if let Some(d) = self.doc() {
                    let sel = editor::get_selection(ctx, d);
                    if !sel.is_empty() && sel.len() < 200 {
                        let s: String = d.text.chars().skip(sel.start).take(sel.len()).collect();
                        if !s.contains('\n') {
                            self.find.query = s;
                        }
                    }
                }
            }
            Action::ToggleComment | Action::Comment | Action::Uncomment => {
                let add = match a {
                    Action::Comment => Some(true),
                    Action::Uncomment => Some(false),
                    _ => None,
                };
                let t = self.focused_idx();
                if let Some(d) = self.docs.get_mut(t) {
                    let sel = editor::get_selection(ctx, d);
                    editor::set_comment(d, sel, add);
                }
            }
            Action::Bold | Action::Italic | Action::Emph => {
                let pre = match a {
                    Action::Bold => "\\textbf{",
                    Action::Italic => "\\textit{",
                    _ => "\\emph{",
                };
                let t = self.focused_idx();
                if let Some(d) = self.docs.get_mut(t) {
                    let sel = editor::get_selection(ctx, d);
                    editor::wrap_selection(d, sel, pre, "}");
                }
            }
            Action::ToggleSidebar => self.cfg.show_sidebar = !self.cfg.show_sidebar,
            Action::TogglePdf => {
                if self.cfg.show_pdf && self.cfg.right_pane == RightPane::Editor {
                    self.cfg.right_pane = RightPane::Pdf;
                } else {
                    self.cfg.show_pdf = !self.cfg.show_pdf;
                    self.cfg.right_pane = RightPane::Pdf;
                }
            }
            Action::ToggleBottom => self.cfg.show_bottom = !self.cfg.show_bottom,
            Action::ToggleTheme => {
                self.cfg.theme = if self.pal.dark { ThemeChoice::Light } else { ThemeChoice::Dark };
                self.pal = Palette::get(!self.pal.dark);
                theme::apply(ctx, &self.pal, self.cfg.theme == ThemeChoice::System);
            }
            Action::Settings => self.settings_open = true,
            Action::SetMaster => {
                if let Some(p) = self.doc().and_then(|d| d.path.clone()) {
                    self.toast(format!("Hoofddocument: {}", p.file_name().unwrap_or_default().to_string_lossy()), false);
                    self.cfg.master_file = Some(p);
                }
            }
            Action::ClearMaster => {
                self.cfg.master_file = None;
                self.toast("Hoofddocument losgelaten: Folio zoekt het weer automatisch", false);
            }
            Action::OpenPdfExternal => {
                if let Some(p) = self.pdf.path.clone() {
                    open_external(&p);
                }
            }
            Action::OpenFolder => {
                if let Some(d) = self.root_path().and_then(|r| r.parent().map(|p| p.to_path_buf())) {
                    open_external(&d);
                }
            }
            Action::CleanBuild => {
                if let Some(d) = self.root_path().and_then(|r| r.parent().map(|p| p.to_path_buf())) {
                    let _ = std::fs::remove_dir_all(d.join(".folio"));
                    self.toast("Build-map verwijderd", false);
                }
            }
            Action::Shortcuts => self.shortcuts_open = true,
            Action::CheckUpdates => {
                self.update_window = true;
                self.updater.check(ctx, true);
            }
            Action::Palette => {
                self.palette_open = true;
                self.palette_query.clear();
                self.palette_sel = 0;
            }
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let c = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let table: &[(KeyboardShortcut, Action)] = &[
            (sc(cs, Key::S), Action::SaveAs),
            (sc(cs, Key::A), Action::ToggleAuto),
            (sc(cs, Key::P), Action::Palette),
            (sc(cs, Key::Tab), Action::PrevTab),
            (sc(c, Key::S), Action::Save),
            (sc(c, Key::O), Action::Open),
            (sc(c, Key::N), Action::New),
            (sc(c, Key::W), Action::CloseTab),
            (sc(c, Key::Tab), Action::NextTab),
            (sc(c, Key::Enter), Action::Compile),
            (sc(Modifiers::NONE, Key::F5), Action::Compile),
            (sc(c, Key::J), Action::ForwardSync),
            (sc(c, Key::F), Action::Find),
            (sc(c, Key::H), Action::Replace),
            (sc(c, Key::Slash), Action::ToggleComment),
            (sc(c, Key::T), Action::Comment),
            (sc(c, Key::U), Action::Uncomment),
            (sc(c, Key::B), Action::Bold),
            (sc(c, Key::I), Action::Italic),
            (sc(c, Key::E), Action::Emph),
            (sc(c, Key::Comma), Action::Settings),
        ];
        let mut fired = Vec::new();
        ctx.input_mut(|i| {
            for (s, a) in table {
                if i.consume_shortcut(s) {
                    fired.push(*a);
                }
            }
        });
        for a in fired {
            self.run(ctx, a);
        }
        // F3 / Shift+F3 in find
        if self.find.open {
            let (next, prev) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::F3), i.consume_key(Modifiers::SHIFT, Key::F3)));
            if prev {
                self.find_step(false);
            } else if next {
                self.find_step(true);
            }
        }
    }

    // ---------------------------------------------------------------- find

    fn update_find(&mut self) {
        if !self.find.open || self.find.query.is_empty() {
            self.find.matches.clear();
            self.find.current = None;
            return;
        }
        let Some(d) = self.docs.get(self.active) else { return };
        let key = (d.id, d.version, self.find.query.clone(), self.find.case, self.find.regex);
        if key == self.find.key {
            return;
        }
        let pat = if self.find.regex { self.find.query.clone() } else { regex::escape(&self.find.query) };
        let re = regex::RegexBuilder::new(&pat).case_insensitive(!self.find.case).build();
        let mut matches = Vec::new();
        self.find.error = re.is_err();
        if let Ok(re) = re {
            let text = &d.text;
            let mut last_b = 0;
            let mut last_c = 0;
            for m in re.find_iter(text).take(5000) {
                if m.start() == m.end() {
                    continue;
                }
                let sc = last_c + text[last_b..m.start()].chars().count();
                let ec = sc + text[m.start()..m.end()].chars().count();
                matches.push(sc..ec);
                last_b = m.end();
                last_c = ec;
            }
        }
        let cursor = d.cursor;
        let query_changed = (&self.find.key.2, self.find.key.3, self.find.key.4) != (&key.2, key.3, key.4) || self.find.key.0 != key.0;
        self.find.current = matches.iter().position(|m| m.start >= cursor).or(if matches.is_empty() { None } else { Some(0) });
        self.find.matches = matches;
        self.find.key = key;
        // Typing in the search box: show the first hit (without taking focus from the box).
        if query_changed {
            if let Some(c) = self.find.current {
                let at = self.find.matches[c].start;
                if let Some(d) = self.doc_mut() {
                    d.pending_scroll = Some(at);
                }
            }
        }
    }

    /// Make match `idx` the current one and scroll to it. The search box keeps focus:
    /// selecting the match in the editor would move focus there, and the next Enter
    /// would then replace the match with a line break.
    fn find_goto(&mut self, idx: usize) {
        self.find.current = Some(idx);
        let at = self.find.matches[idx].start;
        if let Some(d) = self.doc_mut() {
            d.pending_scroll = Some(at);
        }
    }

    /// Close the search bar; the current match becomes the editor selection.
    fn close_find(&mut self) {
        self.find.open = false;
        if let Some(r) = self.find.current.and_then(|c| self.find.matches.get(c)).cloned() {
            if let Some(d) = self.doc_mut() {
                d.pending_select = Some(r);
            }
        } else if let Some(d) = self.doc_mut() {
            d.request_focus = true;
        }
    }

    fn find_step(&mut self, forward: bool) {
        self.update_find();
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let idx = match self.find.current {
            Some(c) if forward => (c + 1) % n,
            Some(c) => (c + n - 1) % n,
            None => 0,
        };
        self.find_goto(idx);
    }

    fn replace_current(&mut self) {
        self.update_find();
        let Some(r) = self.find.current.and_then(|i| self.find.matches.get(i)).cloned() else { return };
        let rep = self.replacement_for(&r);
        if let Some(d) = self.doc_mut() {
            d.replace_chars(r.clone(), &rep);
            d.after_edit();
        }
        // Continue with the first match after the replaced text.
        let after = r.start + rep.chars().count();
        self.update_find();
        if let Some(i) = self.find.matches.iter().position(|m| m.start >= after).or(if self.find.matches.is_empty() { None } else { Some(0) }) {
            self.find_goto(i);
        } else {
            self.find.current = None;
        }
    }

    fn replacement_for(&self, r: &Range<usize>) -> String {
        if !self.find.regex {
            return self.find.replacement.clone();
        }
        let Some(d) = self.doc() else { return String::new() };
        let s: String = d.text.chars().skip(r.start).take(r.len()).collect();
        regex::RegexBuilder::new(&self.find.query)
            .case_insensitive(!self.find.case)
            .build()
            .map(|re| re.replace(&s, self.find.replacement.as_str()).into_owned())
            .unwrap_or(s)
    }

    fn replace_all(&mut self) {
        if self.find.query.is_empty() {
            return;
        }
        let pat = if self.find.regex { self.find.query.clone() } else { regex::escape(&self.find.query) };
        let Ok(re) = regex::RegexBuilder::new(&pat).case_insensitive(!self.find.case).build() else { return };
        let rep = if self.find.regex { self.find.replacement.clone() } else { self.find.replacement.replace('$', "$$") };
        let mut count = 0;
        if let Some(d) = self.doc_mut() {
            count = re.find_iter(&d.text).filter(|m| !m.is_empty()).count();
            if count > 0 {
                d.text = re.replace_all(&d.text, rep.as_str()).into_owned();
                d.after_edit();
            }
        }
        self.toast(format!("{count} vervangen"), false);
    }

    // ----------------------------------------------------------------- UI

    fn ui_menu(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut act: Option<Action> = None;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Bestand", |ui| {
                if ui.add(egui::Button::new("Nieuw").shortcut_text("Ctrl+N")).clicked() {
                    act = Some(Action::New);
                }
                if ui.button("Nieuw .bib-bestand (bronnen)").clicked() {
                    act = Some(Action::NewBib);
                }
                ui.menu_button("Nieuw van sjabloon", |ui| {
                    for (i, (name, _)) in TEMPLATES.iter().enumerate() {
                        if ui.button(*name).clicked() {
                            act = Some(Action::Template(i));
                        }
                    }
                });
                if ui.add(egui::Button::new("Openen…").shortcut_text("Ctrl+O")).clicked() {
                    act = Some(Action::Open);
                }
                ui.menu_button("Recent", |ui| {
                    let recent = self.cfg.recent_files.clone();
                    if recent.is_empty() {
                        ui.label(RichText::new("Leeg").weak());
                    }
                    for p in recent {
                        if ui.button(p.display().to_string()).clicked() {
                            self.open_path(&p);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.add(egui::Button::new("Opslaan").shortcut_text("Ctrl+S")).clicked() {
                    act = Some(Action::Save);
                }
                if ui.add(egui::Button::new("Opslaan als…").shortcut_text("Ctrl+Shift+S")).clicked() {
                    act = Some(Action::SaveAs);
                }
                if ui.button("Alles opslaan").clicked() {
                    act = Some(Action::SaveAll);
                }
                ui.separator();
                if ui.button("Als hoofddocument instellen").clicked() {
                    act = Some(Action::SetMaster);
                }
                if self.cfg.master_file.is_some() && ui.button("Hoofddocument loslaten").clicked() {
                    act = Some(Action::ClearMaster);
                }
                ui.separator();
                if ui.add(egui::Button::new("Tab sluiten").shortcut_text("Ctrl+W")).clicked() {
                    act = Some(Action::CloseTab);
                }
                if ui.button("Afsluiten").clicked() {
                    act = Some(Action::Quit);
                }
            });
            ui.menu_button("Bewerken", |ui| {
                if ui.add(egui::Button::new("Zoeken").shortcut_text("Ctrl+F")).clicked() {
                    act = Some(Action::Find);
                }
                if ui.add(egui::Button::new("Vervangen").shortcut_text("Ctrl+H")).clicked() {
                    act = Some(Action::Replace);
                }
                ui.separator();
                if ui.add(egui::Button::new("Commentaar aan/uit").shortcut_text("Ctrl+/")).clicked() {
                    act = Some(Action::ToggleComment);
                }
                if ui.add(egui::Button::new("Commentaar toevoegen").shortcut_text("Ctrl+T")).on_hover_text("Zet % voor alle geselecteerde regels").clicked() {
                    act = Some(Action::Comment);
                }
                if ui.add(egui::Button::new("Commentaar verwijderen").shortcut_text("Ctrl+U")).on_hover_text("Haalt % weg bij alle geselecteerde regels").clicked() {
                    act = Some(Action::Uncomment);
                }
                if ui.add(egui::Button::new("Vet").shortcut_text("Ctrl+B")).clicked() {
                    act = Some(Action::Bold);
                }
                if ui.add(egui::Button::new("Cursief").shortcut_text("Ctrl+I")).clicked() {
                    act = Some(Action::Italic);
                }
                if ui.add(egui::Button::new("Nadruk").shortcut_text("Ctrl+E")).clicked() {
                    act = Some(Action::Emph);
                }
                ui.separator();
                if ui.add(egui::Button::new("Instellingen").shortcut_text("Ctrl+,")).clicked() {
                    act = Some(Action::Settings);
                }
            });
            ui.menu_button("Bouwen", |ui| {
                if ui.add(egui::Button::new("Compileren").shortcut_text("F5")).clicked() {
                    act = Some(Action::Compile);
                }
                if ui.button("Stoppen").clicked() {
                    act = Some(Action::Stop);
                }
                if ui.add(egui::Button::new(if self.cfg.autocompile.enabled { "Autocompile uitzetten" } else { "Autocompile aanzetten" }).shortcut_text("Ctrl+Shift+A")).clicked() {
                    act = Some(Action::ToggleAuto);
                }
                let file_off = self.doc().and_then(|d| d.path.as_deref().map(|p| self.auto_off_for(p))).unwrap_or(false);
                if ui.button(if file_off { "Autocompile aanzetten voor dit bestand" } else { "Autocompile uitzetten voor dit bestand" }).clicked() {
                    act = Some(Action::ToggleAutoFile);
                }
                ui.menu_button("Bibliografie", |ui| {
                    for b in BibTool::ALL {
                        ui.selectable_value(&mut self.cfg.bib_tool, b, b.label());
                    }
                    ui.separator();
                    ui.label(RichText::new("Wordt automatisch uitgevoerd wanneer\ncitaties of .bib-bestanden veranderen.").size(12.0).weak());
                });
                ui.separator();
                if ui.add(egui::Button::new("Toon in PDF (SyncTeX)").shortcut_text("Ctrl+J")).clicked() {
                    act = Some(Action::ForwardSync);
                }
                if ui.button("PDF openen in externe viewer").clicked() {
                    act = Some(Action::OpenPdfExternal);
                }
                ui.separator();
                if ui.button("Build-map opschonen").clicked() {
                    act = Some(Action::CleanBuild);
                }
            });
            ui.menu_button("Beeld", |ui| {
                let mut s = self.cfg.show_sidebar;
                if ui.checkbox(&mut s, "Zijbalk").changed() {
                    act = Some(Action::ToggleSidebar);
                }
                let mut p = self.cfg.show_pdf;
                if ui.checkbox(&mut p, "PDF-paneel").changed() {
                    act = Some(Action::TogglePdf);
                }
                let mut b = self.cfg.show_bottom;
                if ui.checkbox(&mut b, "Problemen / log").changed() {
                    act = Some(Action::ToggleBottom);
                }
                ui.checkbox(&mut self.cfg.word_wrap, "Regelterugloop");
                ui.separator();
                if ui.button("Licht / donker thema").clicked() {
                    act = Some(Action::ToggleTheme);
                }
                if ui.add(egui::Button::new("Opdrachtenpalet").shortcut_text("Ctrl+Shift+P")).clicked() {
                    act = Some(Action::Palette);
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Sneltoetsen").clicked() {
                    act = Some(Action::Shortcuts);
                }
                if ui.button("Controleren op updates…").clicked() {
                    act = Some(Action::CheckUpdates);
                }
                ui.separator();
                ui.label(RichText::new(format!("Folio {}", update::CURRENT)).color(self.pal.weak));
            });
        });
        if let Some(a) = act {
            self.run(&ctx, a);
        }
    }

    fn ui_toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let running = self.compiler.is_running();
            let btn = egui::Button::new(RichText::new(if running { "■  Stop" } else { "▶  Compileer" }).color(Color32::WHITE).strong())
                .fill(if running { pal.error } else { pal.accent })
                .corner_radius(6.0)
                .min_size(Vec2::new(116.0, 28.0));
            if ui.add(btn).on_hover_text("F5 / Ctrl+Enter — volledige build (met bibliografie)").clicked() {
                if running {
                    self.compiler.cancel();
                } else {
                    self.start_compile(&ctx, false, true);
                }
            }

            // Autocompile pill
            let file_path = self.doc().and_then(|d| d.path.clone());
            let file_off = file_path.as_deref().is_some_and(|p| self.auto_off_for(p)) || !self.auto_root_allowed();
            let on = self.cfg.autocompile.enabled && !file_off;
            let n = self.scheduler.interval().as_secs_f32();
            let label = RichText::new(if on {
                format!("⚡ Auto  ·  {n:.1} s")
            } else if self.cfg.autocompile.enabled {
                "⚡ Auto  ·  uit voor dit bestand".to_string()
            } else {
                "⚡ Auto  ·  uit".to_string()
            })
            .color(if on { pal.accent } else { pal.weak });
            let pill = egui::Button::new(label)
                .fill(if on { pal.accent.gamma_multiply(0.15) } else { Color32::TRANSPARENT })
                .stroke(egui::Stroke::new(1.0, if on { pal.accent.gamma_multiply(0.6) } else { pal.weak.gamma_multiply(0.4) }))
                .corner_radius(14.0)
                .min_size(Vec2::new(0.0, 28.0));
            if ui
                .add(pill)
                .on_hover_text(format!(
                    "Autocompile (Ctrl+Shift+A)\nCompileert {:.1} s nadat je stopt met typen,\nen tijdens doortypen hooguit elke n = clamp({:.1} × compileertijd, {:.1}–{:.0} s).\nHuidige n: {n:.1} s",
                    self.cfg.autocompile.debounce_ms as f32 / 1000.0,
                    self.cfg.autocompile.factor,
                    self.cfg.autocompile.min_interval_ms as f32 / 1000.0,
                    self.cfg.autocompile.max_interval_ms as f32 / 1000.0
                ))
                .clicked()
            {
                self.run(&ctx, Action::ToggleAuto);
            }
            // ▾ menu: global and per-file switch.
            ui.menu_button("▾", |ui| {
                let mut global = self.cfg.autocompile.enabled;
                if ui.checkbox(&mut global, "Autocompile (alle bestanden)").changed() {
                    self.run(&ctx, Action::ToggleAuto);
                }
                match &file_path {
                    Some(p) => {
                        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                        let mut this = !self.auto_off_for(p);
                        if ui.add_enabled(self.cfg.autocompile.enabled, egui::Checkbox::new(&mut this, format!("Autocompile voor {name}"))).changed() {
                            self.run(&ctx, Action::ToggleAutoFile);
                        }
                        if let Some(r) = self.root_path().filter(|r| !same_path(r, p) && self.auto_off_for(r)) {
                            ui.label(RichText::new(format!("Uit voor hoofddocument {}", r.file_name().unwrap_or_default().to_string_lossy())).size(12.0).color(pal.weak));
                        }
                    }
                    None => {
                        ui.label(RichText::new("Sla het bestand op om autocompile\nper bestand in te stellen.").size(12.0).color(pal.weak));
                    }
                }
            });

            egui::ComboBox::from_id_salt("engine").selected_text(self.cfg.engine.label()).width(96.0).show_ui(ui, |ui| {
                for e in Engine::ALL {
                    ui.selectable_value(&mut self.cfg.engine, e, e.label());
                }
            });

            // Spell language for the active doc
            if !self.docs.is_empty() {
                let a = self.active;
                let cur = self.lang_for(a);
                let ov = self.docs[a].lang_override;
                let text = match ov {
                    None => format!("Spelling: auto ({})", cur.short()),
                    Some(l) => format!("Spelling: {}", l.short()),
                };
                let mut choice = ov;
                egui::ComboBox::from_id_salt("spell-lang").selected_text(text).width(150.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, None, "Automatisch (babel)");
                    for l in [SpellLang::Nl, SpellLang::En, SpellLang::Off] {
                        ui.selectable_value(&mut choice, Some(l), l.label());
                    }
                });
                if choice != ov {
                    self.docs[a].lang_override = choice;
                    self.docs[a].spell_version = 0;
                    self.docs[a].spell_errors.clear();
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let icon = |ui: &mut egui::Ui, s: &str, on: bool, tip: &str| -> bool {
                    ui.add(egui::Button::new(RichText::new(s).size(15.0).color(if on { pal.text } else { pal.weak })).frame(false).min_size(Vec2::new(28.0, 28.0)))
                        .on_hover_text(tip)
                        .clicked()
                };
                if icon(ui, "⚙", true, "Instellingen") {
                    self.settings_open = true;
                }
                if icon(ui, if self.pal.dark { "☀" } else { "🌙" }, true, "Thema wisselen") {
                    self.run(&ctx, Action::ToggleTheme);
                }
                if icon(ui, "◨", self.cfg.show_pdf, "PDF-paneel") {
                    self.cfg.show_pdf = !self.cfg.show_pdf;
                }
                if icon(ui, "⬓", self.cfg.show_bottom, "Problemen / log") {
                    self.cfg.show_bottom = !self.cfg.show_bottom;
                }
                if icon(ui, "◧", self.cfg.show_sidebar, "Zijbalk") {
                    self.cfg.show_sidebar = !self.cfg.show_sidebar;
                }
                if icon(ui, "🔍", self.find.open, "Zoeken (Ctrl+F)") {
                    self.run(&ctx, Action::Find);
                }
            });
        });
    }

    fn ui_status(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let (col, text) = if self.compiler.is_running() {
                (pal.busy, format!("Compileren… {:.1} s", self.compile_started.elapsed().as_secs_f32()))
            } else if let Some(s) = &self.status {
                if s.cancelled {
                    (pal.weak, "Gestopt".into())
                } else if s.ok {
                    (
                        pal.ok,
                        format!(
                            "Klaar in {:.2} s  ·  {}{}",
                            s.duration.as_secs_f32(),
                            s.summary,
                            if s.warnings > 0 { format!("  ·  {} waarschuwingen", s.warnings) } else { String::new() }
                        ) + if self.pdf.preview_active() { "  ·  volledige PDF volgt zodra je pauzeert" } else { "" },
                    )
                } else {
                    let what = if s.errors > 0 { format!("{} fout(en)", s.errors) } else { "Mislukt".into() };
                    let keep = if s.auto { "  ·  laatste goede PDF blijft staan" } else { "" };
                    let keep = if self.pdf.preview_active() { "  ·  laatste goede preview blijft staan" } else { keep };
                    (pal.warning, format!("{what}{keep}"))
                }
            } else {
                (pal.weak, "Nog niet gecompileerd".into())
            };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, col);
            if ui.add(egui::Label::new(RichText::new(text).size(12.0)).sense(Sense::click())).clicked() {
                self.cfg.show_bottom = true;
            }
            // Main document of a multi-file project (when it isn't the file you're in).
            if let Some((root, how)) = self.root_info() {
                let here = self.doc().and_then(|d| d.path.clone()).is_some_and(|p| same_path(&p, &root));
                if !here || how == RootSource::Explicit {
                    let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let (icon, why) = match how {
                        RootSource::Explicit => ("📌", "Vastgezet hoofddocument (Bouwen → Hoofddocument loslaten om het weer automatisch te laten zoeken)"),
                        RootSource::Magic => ("📄", "Hoofddocument via % !TEX root in dit bestand"),
                        _ => ("📄", "Hoofddocument, automatisch gevonden: het bevat (via \\input/\\include) dit bestand"),
                    };
                    let r = ui.add(egui::Label::new(RichText::new(format!("{icon} Hoofddocument: {name}")).size(12.0).color(pal.weak)).sense(Sense::click()));
                    if r.on_hover_text(format!("{why}\nCompileren gebeurt altijd vanuit dit bestand. Klik om het te openen.")).clicked() {
                        self.open_path(&root);
                    }
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(d) = self.doc() {
                    let line = d.line_of_char(d.cursor) + 1;
                    let col = d.col_of_char(d.cursor) + 1;
                    let lang = self.langs.get(&d.id).map(|x| x.1).unwrap_or(SpellLang::Off);
                    let spell_state = if !self.spell.is_loaded() { "woordenboeken laden…".to_string() } else { format!("{} spelfouten", d.spell_errors.len()) };
                    ui.label(RichText::new(format!("Rg {line}, Kol {col}   ·   {} woorden   ·   {}   ·   {}   ·   UTF-8", d.word_count, lang.short(), spell_state)).size(12.0).color(pal.weak));
                }
            });
        });
    }

    fn ui_bottom(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let errors = self.problems.iter().filter(|p| p.severity == Severity::Error).count();
        let warns = self.problems.iter().filter(|p| p.severity == Severity::Warning).count();
        let boxes = self.problems.iter().filter(|p| p.severity == Severity::BadBox).count();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.bottom_tab, BottomTab::Problems, format!("Problemen  {errors} ✖  {warns} ⚠  {boxes} ▭"));
            ui.selectable_value(&mut self.bottom_tab, BottomTab::Log, "Log");
        });
        ui.separator();
        let mut jump: Option<(PathBuf, usize)> = None;
        match self.bottom_tab {
            BottomTab::Problems => {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if self.problems.is_empty() {
                        ui.label(RichText::new("Geen problemen 🎉").color(pal.weak));
                    }
                    for p in &self.problems {
                        let (icon, col) = match p.severity {
                            Severity::Error => ("✖", pal.error),
                            Severity::Warning => ("⚠", pal.warning),
                            Severity::BadBox => ("▭", pal.weak),
                        };
                        let loc = match (&p.file, p.line) {
                            (Some(f), Some(l)) => format!("{}:{l}", f.file_name().unwrap_or_default().to_string_lossy()),
                            (Some(f), None) => f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                            (None, Some(l)) => format!("regel {l}"),
                            _ => String::new(),
                        };
                        let r = ui
                            .horizontal(|ui| {
                                ui.label(RichText::new(icon).color(col));
                                ui.add(egui::Label::new(RichText::new(&p.message).size(12.5)).truncate().sense(Sense::click()))
                                    | ui.label(RichText::new(loc).size(12.0).color(pal.weak))
                            })
                            .inner;
                        if r.clicked() {
                            if let (Some(f), Some(l)) = (&p.file, p.line) {
                                jump = Some((f.clone(), l));
                            } else if let Some(l) = p.line {
                                if let Some(root) = self.root_path() {
                                    jump = Some((root, l));
                                }
                            }
                        }
                        r.on_hover_text(&p.message);
                    }
                });
            }
            BottomTab::Log => {
                let cache = &mut self.log_job;
                egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                    let mut s = self.log.as_str();
                    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| -> std::sync::Arc<egui::Galley> {
                        let key = (buf.as_str().len(), wrap.to_bits(), pal.dark);
                        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
                            *cache = Some((key, log_layout_job(buf.as_str(), &pal, wrap)));
                        }
                        ui.fonts_mut(|f| f.layout_job(cache.as_ref().unwrap().1.clone()))
                    };
                    ui.add(
                        egui::TextEdit::multiline(&mut s)
                            .font(theme::mono(12.5))
                            .desired_width(f32::INFINITY)
                            .frame(egui::Frame::NONE)
                            .layouter(&mut layouter),
                    );
                });
            }
        }
        if let Some((f, l)) = jump {
            self.open_path(&f);
            self.jump_to_line(l.saturating_sub(1));
        }
    }

    fn ui_sidebar(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.side_tab, SideTab::Outline, "Structuur");
            ui.selectable_value(&mut self.side_tab, SideTab::Files, "Bestanden");
            ui.selectable_value(&mut self.side_tab, SideTab::Symbols, "Symbolen");
        });
        ui.separator();
        match self.side_tab {
            SideTab::Outline => self.ui_structure(ui),
            SideTab::Files => self.ui_files(ui),
            SideTab::Symbols => {
                let mut insert: Option<&str> = None;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (group, syms) in crate::symbols::GROUPS {
                        ui.label(RichText::new(*group).size(11.5).color(pal.weak));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(3.0);
                            for (glyph, cmd) in *syms {
                                if ui.add(egui::Button::new(RichText::new(*glyph).size(16.0)).min_size(Vec2::splat(30.0))).on_hover_text(*cmd).clicked() {
                                    insert = Some(cmd);
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
                if let Some(cmd) = insert {
                    let ctx = ui.ctx().clone();
                    let t = self.focused_idx();
                    if let Some(d) = self.docs.get_mut(t) {
                        let sel = editor::get_selection(&ctx, d);
                        let src = if cmd.ends_with("{}") { format!("{}$1}}$0", &cmd[..cmd.len() - 1]) } else { format!("{cmd} $0") };
                        editor::insert_snippet(d, sel, &src);
                    }
                }
            }
        }
    }

    /// Structure tab: the whole document (root + included files) when the file you
    /// work in belongs to a multi-file project, else just this file.
    fn ui_structure(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let fi = self.focused_idx();
        let Some(d) = self.docs.get(fi) else { return };
        let (doc_id, doc_ver) = (d.id, d.version);
        let focused_path = d.path.clone();
        let cur_line = d.line_of_char(d.cursor);
        let is_bib = d.path.as_ref().is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bib"))) || d.untitled_name.ends_with(".bib");

        // Project tree (rebuilt on edits, at most every 300 ms; every 3 s for disk changes).
        let root = if is_bib { None } else { self.root_path() };
        let versions: u64 = self.docs.iter().map(|d| d.version).sum();
        if let Some(r) = &root {
            let key = (r.clone(), versions);
            let stale = self.struct_tree.0.as_ref() != Some(&key);
            let age = self.struct_tree.1.elapsed();
            let same_root = self.struct_tree.0.as_ref().is_some_and(|(p, _)| same_path(p, r));
            if (stale && (!same_root || age >= Duration::from_millis(300))) || age >= Duration::from_secs(3) {
                let read = |p: &Path| self.read_text(p);
                let t = project::tree(r, &read);
                self.struct_tree = (Some(key), Instant::now(), t);
            } else if stale {
                ui.ctx().request_repaint_after(Duration::from_millis(300) - age);
            }
        }
        let in_tree = |e: &TreeEntry| focused_path.as_ref().is_some_and(|p| same_path(p, &e.file));
        // Show the whole project when the file you're in is part of it.
        let focused_name = focused_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let is_root = root.as_ref().zip(focused_path.as_ref()).is_some_and(|(r, f)| same_path(r, f));
        let use_tree = root.is_some()
            && self.struct_tree.0.as_ref().is_some_and(|(p, _)| root.as_ref().is_some_and(|r| same_path(r, p)))
            && (is_root
                || self.struct_tree.2.iter().any(|e| in_tree(e) || (e.entry.kind == outline::Kind::Include && Some(&e.entry.title) == focused_name.as_ref())));
        let entries: Vec<TreeEntry> = if use_tree {
            self.struct_tree.2.clone()
        } else {
            if self.outline_cache.0 != doc_id || self.outline_cache.1 != doc_ver {
                let d = &self.docs[fi];
                self.outline_cache = (doc_id, doc_ver, if is_bib { outline::build_bib(&d.text) } else { outline::build(&d.text) });
            }
            let file = focused_path.clone().unwrap_or_default();
            self.outline_cache.2.iter().map(|e| TreeEntry { file: file.clone(), entry: e.clone(), depth: 0 }).collect()
        };

        // Current row: the last section at or above the cursor in the file you're in;
        // before the first section of an included file: that file's node.
        let mine = |e: &TreeEntry| if use_tree { in_tree(e) } else { true };
        let mut current = entries.iter().rposition(|e| mine(e) && e.entry.kind == outline::Kind::Section && e.entry.line <= cur_line);
        if current.is_none() {
            if let Some(f) = &focused_path {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                current = entries.iter().position(|e| e.entry.kind == outline::Kind::Include && e.entry.title == name);
            }
        }
        let current_key = current.map(|i| (entries[i].file.clone(), entries[i].entry.line));
        let scroll_to_current = current_key != self.struct_current;
        self.struct_current = current_key;

        let mut jump: Option<(PathBuf, usize)> = None;
        let mut open_file: Option<PathBuf> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if entries.is_empty() {
                ui.label(RichText::new("Geen secties gevonden").color(pal.weak));
            }
            if use_tree {
                if let Some(r) = &root {
                    ui.label(RichText::new(format!("HOOFDDOCUMENT: {}", r.file_name().unwrap_or_default().to_string_lossy())).size(11.0).color(pal.weak));
                }
            }
            let mut last_level: u8 = 0;
            for (i, te) in entries.iter().enumerate() {
                let e = &te.entry;
                let (txt, col, size) = match e.kind {
                    outline::Kind::Section => (e.title.clone(), if e.level <= 2 { pal.text } else { pal.weak }, if e.level <= 1 { 13.5 } else { 13.0 }),
                    outline::Kind::Label => (format!("🏷 {}", e.title), pal.weak, 11.5),
                    outline::Kind::Float => (format!("▣ {}", e.title), pal.weak, 11.5),
                    outline::Kind::Include => (format!("📄 {}", e.title), pal.accent.gamma_multiply(0.85), 12.0),
                };
                let indent = match e.kind {
                    outline::Kind::Section => {
                        last_level = e.level;
                        e.level.saturating_sub(1) as f32 * 12.0
                    }
                    outline::Kind::Include => last_level as f32 * 12.0,
                    _ => 3.0 * 12.0,
                };
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    let rt = RichText::new(txt).size(size).color(col);
                    let rt = if Some(i) == current { rt.color(pal.accent).strong() } else { rt };
                    let mut r = ui.add(egui::Label::new(rt).truncate().sense(Sense::click()));
                    if use_tree && e.kind != outline::Kind::Include {
                        r = r.on_hover_text(te.file.file_name().unwrap_or_default().to_string_lossy());
                    }
                    if Some(i) == current && scroll_to_current {
                        r.scroll_to_me(Some(Align::Center));
                    }
                    if r.clicked() {
                        if e.kind == outline::Kind::Include {
                            // Open the included file (path resolved again, it may be new).
                            let text = self.read_text(&te.file).unwrap_or_default();
                            let root_dir = root.as_ref().and_then(|r| r.parent().map(Path::to_path_buf)).unwrap_or_default();
                            let dir = te.file.parent().map(Path::to_path_buf).unwrap_or_default();
                            if let Some(inc) = project::includes(&text).into_iter().find(|inc| inc.line == e.line) {
                                open_file = project::resolve(&inc, &dir, &root_dir);
                            }
                            if open_file.is_none() {
                                jump = Some((te.file.clone(), e.line));
                            }
                        } else {
                            jump = Some((te.file.clone(), e.line));
                        }
                    }
                });
            }
        });
        if let Some(p) = open_file {
            self.open_path(&p);
        }
        if let Some((f, l)) = jump {
            if f.as_os_str().is_empty() || !use_tree {
                if fi != self.active {
                    if let Some(d) = self.docs.get_mut(fi) {
                        let c = d.char_of_line(l);
                        d.pending_select = Some(c..c);
                        d.flash_line = Some((l, Instant::now()));
                    }
                } else {
                    self.jump_to_line(l);
                }
            } else {
                self.open_path(&f);
                self.jump_to_line(l);
            }
        }
    }

    /// Files tab: the project folder as a tree with collapsible folders. The file an
    /// \include under the cursor points to is highlighted.
    fn ui_files(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let tree = self.project.tree.clone();
        let dir = self.project.dir.clone();
        let active_path = self.doc().and_then(|d| d.path.clone());
        let mut open = None;
        let mut toggle: Option<String> = None;
        let target = self.include_target.clone();
        let scroll_target = target.is_some() && target != self.include_target_prev;
        self.include_target_prev = target.clone();
        let collapsed: HashSet<String> = self.cfg.collapsed_dirs.iter().cloned().collect();
        let mut collapse_all = false;
        let mut expand_all = false;
        if !tree.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(dir.file_name().unwrap_or_default().to_string_lossy().to_uppercase()).size(11.0).color(pal.weak));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if ui.add(egui::Button::new(RichText::new("⊞").size(13.0)).frame(false)).on_hover_text("Alle mappen uitklappen").clicked() {
                        expand_all = true;
                    }
                    if ui.add(egui::Button::new(RichText::new("⊟").size(13.0)).frame(false)).on_hover_text("Alle mappen inklappen").clicked() {
                        collapse_all = true;
                    }
                });
            });
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if tree.is_empty() {
                ui.label(RichText::new("Open of sla een document op om de projectmap te zien").color(pal.weak));
            }
            // Depth of a collapsed folder whose contents are being skipped.
            let mut hide_below: Option<usize> = None;
            for (p, depth, is_dir) in &tree {
                if let Some(h) = hide_below {
                    if *depth > h {
                        continue;
                    }
                    hide_below = None;
                }
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let key = norm(p);
                let r = ui.horizontal(|ui| {
                    ui.add_space(*depth as f32 * 12.0);
                    if *is_dir {
                        let closed = collapsed.contains(&key);
                        if closed {
                            hide_below = Some(*depth);
                        }
                        let rt = RichText::new(format!("{} 📁 {name}", if closed { "▸" } else { "▾" })).color(pal.weak);
                        if ui.add(egui::Label::new(rt).truncate().sense(Sense::click())).on_hover_text(if closed { "Uitklappen" } else { "Inklappen" }).clicked() {
                            toggle = Some(key.clone());
                        }
                        false
                    } else {
                        let is_active = active_path.as_ref().is_some_and(|a| same_path(a, p));
                        let is_target = target.as_ref().is_some_and(|t| same_path(t, p));
                        let icon = match p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
                            Some("tex") => "📄",
                            Some("bib") => "📚",
                            Some("pdf") => "📕",
                            Some("png" | "jpg" | "jpeg" | "svg" | "eps") => "🖼",
                            _ => "📃",
                        };
                        let col = if is_active || is_target { pal.accent } else { pal.text };
                        let mut rt = RichText::new(format!("    {icon} {name}")).color(col);
                        if is_target {
                            rt = rt.strong();
                        }
                        let lr = ui.add(egui::Label::new(rt).truncate().sense(Sense::click()));
                        if lr.clicked() {
                            open = Some(p.clone());
                        }
                        is_target
                    }
                });
                if r.inner {
                    // Highlight bar behind the included file.
                    let rect = r.response.rect.expand2(Vec2::new(4.0, 1.0));
                    ui.painter().rect_filled(rect, 4.0, pal.accent.gamma_multiply(0.18));
                    if scroll_target {
                        ui.scroll_to_rect(rect, Some(Align::Center));
                    }
                }
            }
        });
        if let Some(k) = toggle {
            if let Some(i) = self.cfg.collapsed_dirs.iter().position(|c| *c == k) {
                self.cfg.collapsed_dirs.remove(i);
            } else {
                self.cfg.collapsed_dirs.push(k);
            }
        }
        if collapse_all {
            for (p, _, is_dir) in &tree {
                let k = norm(p);
                if *is_dir && !self.cfg.collapsed_dirs.contains(&k) {
                    self.cfg.collapsed_dirs.push(k);
                }
            }
        }
        if expand_all {
            let keys: HashSet<String> = tree.iter().filter(|t| t.2).map(|t| norm(&t.0)).collect();
            self.cfg.collapsed_dirs.retain(|k| !keys.contains(k));
        }
        if let Some(p) = open {
            self.open_path(&p);
        }
    }

    /// Which file the \input/\include under the cursor points to.
    fn update_include_target(&mut self) {
        let fi = self.focused_idx();
        let Some(d) = self.docs.get(fi) else {
            self.include_target = None;
            return;
        };
        let line = d.line_of_char(d.cursor);
        let col = d.col_of_char(d.cursor);
        let Some(inc) = project::include_at(&d.text, line, col) else {
            self.include_target = None;
            return;
        };
        let dir = d.dir().unwrap_or_default();
        let root_dir = self.root_path().and_then(|r| r.parent().map(Path::to_path_buf)).unwrap_or_else(|| dir.clone());
        self.include_target = project::resolve(&inc, &dir, &root_dir);
    }

    fn ui_pdf(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.ui_pane_switch(ui);
            let n = self.pdf.page_count();
            if n > 0 {
                if ui.add_enabled(self.pdf.current_page > 0, egui::Button::new("◀").small()).on_hover_text("Vorige pagina").clicked() {
                    self.pdf.prev_page();
                }
                ui.label(RichText::new(format!("{} / {n}", self.pdf.current_page + 1)).size(12.0).color(pal.weak));
                if ui.add_enabled(self.pdf.current_page + 1 < n, egui::Button::new("▶").small()).on_hover_text("Volgende pagina").clicked() {
                    self.pdf.next_page();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("↗").on_hover_text("Openen in externe viewer").clicked() {
                    self.run(&ctx, Action::OpenPdfExternal);
                }
                if ui.selectable_label(self.pdf.fit_width, "↔").on_hover_text("Paginabreedte").clicked() {
                    self.pdf.fit_width = !self.pdf.fit_width;
                }
                if ui.small_button("+").clicked() {
                    self.pdf.fit_width = false;
                    self.pdf.zoom = (self.pdf.zoom * 1.15).min(8.0);
                }
                ui.label(RichText::new(format!("{:.0}%", self.pdf.zoom * 100.0)).size(12.0).color(pal.weak));
                if ui.small_button("−").clicked() {
                    self.pdf.fit_width = false;
                    self.pdf.zoom = (self.pdf.zoom / 1.15).max(0.1);
                }
            });
        });
        let frame = egui::Frame::NONE.fill(pal.pdf_bg);
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            match self.pdf.show(ui, &pal) {
                Some(PdfAction::Inverse(Src::Base, p, x, y)) => self.inverse_sync(p, x, y),
                Some(PdfAction::Inverse(Src::Preview, p, x, y)) => self.inverse_sync_preview(p, x, y),
                None => {}
            }
        });
    }

    fn ui_tabs(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let mut close = None;
        let mut activate = None;
        let right_id = self.right_idx().map(|i| self.docs[i].id);
        egui::ScrollArea::horizontal().id_salt("tabs").auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, d) in self.docs.iter().enumerate() {
                    let active = i == self.active;
                    let on_right = Some(d.id) == right_id;
                    let title = format!("{}{}{}", d.title(), if d.is_dirty() { "  ●" } else { "" }, if on_right { "  ◨" } else { "" });
                    let fill = if active { pal.editor_bg } else { Color32::TRANSPARENT };
                    egui::Frame::NONE.fill(fill).corner_radius(egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let r = ui.add(egui::Label::new(RichText::new(title).size(13.0).color(if active { pal.text } else { pal.weak })).sense(Sense::click()));
                            if r.clicked() {
                                activate = Some(i);
                            }
                            if r.middle_clicked() {
                                close = Some(i);
                            }
                            if let Some(p) = &d.path {
                                let tip = p.display().to_string();
                                r.on_hover_text(if on_right { format!("{tip}
(staat in het rechterpaneel)") } else { tip });
                            }
                            if ui.add(egui::Button::new(RichText::new("×").size(13.0).color(pal.weak)).frame(false).small()).clicked() {
                                close = Some(i);
                            }
                        });
                    });
                }
                if ui.add(egui::Button::new(RichText::new("+").size(15.0).color(pal.weak)).frame(false)).on_hover_text("Nieuw (Ctrl+N)").clicked() {
                    self.new_doc(TEMPLATES[0].1);
                }
            });
        });
        if let Some(i) = activate {
            self.active = i;
        }
        if let Some(i) = close {
            self.close_tab(i, false);
        }
    }

    fn ui_find(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let mut step: Option<bool> = None;
        let mut replace_one = false;
        let mut replace_all = false;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let id = egui::Id::unique("find-query");
            let r = ui.add(egui::TextEdit::singleline(&mut self.find.query).id(id).hint_text("Zoeken…").desired_width(220.0).text_color_opt(if self.find.error { Some(pal.error) } else { None }));
            if self.find.focus {
                r.request_focus();
                self.find.focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = Some(!ui.input(|i| i.modifiers.shift));
                r.request_focus();
            }
            if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            ui.toggle_value(&mut self.find.case, "Aa").on_hover_text("Hoofdlettergevoelig");
            ui.toggle_value(&mut self.find.regex, ".*").on_hover_text("Reguliere expressie");
            let n = self.find.matches.len();
            let cur = self.find.current.map(|c| c + 1).unwrap_or(0);
            ui.label(RichText::new(if n == 0 { "geen resultaten".to_string() } else { format!("{cur} van {n}") }).size(12.0).color(pal.weak));
            if ui.small_button("↑").clicked() {
                step = Some(false);
            }
            if ui.small_button("↓").clicked() {
                step = Some(true);
            }
            if ui.small_button(if self.find.replace { "▾ vervangen" } else { "▸ vervangen" }).clicked() {
                self.find.replace = !self.find.replace;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new("×").frame(false)).on_hover_text("Sluiten (Esc)").clicked() {
                    close = true;
                }
            });
        });
        if self.find.replace {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(egui::TextEdit::singleline(&mut self.find.replacement).hint_text("Vervangen door…").desired_width(220.0));
                if ui.button("Vervang").clicked() {
                    replace_one = true;
                }
                if ui.button("Alles").clicked() {
                    replace_all = true;
                }
            });
        }
        self.update_find();
        if let Some(f) = step {
            self.find_step(f);
        }
        if replace_one {
            self.replace_current();
        }
        if replace_all {
            self.replace_all();
        }
        if close {
            self.close_find();
        }
    }

    fn ui_editor_area(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        if self.docs.is_empty() {
            self.ui_welcome(ui);
            return;
        }
        self.ui_tabs(ui);
        if self.find.open {
            egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| self.ui_find(ui));
        }
        let a = self.active;
        self.show_doc_editor(ui, a, false);
    }

    /// Editor for document `idx` (external-change banner + editor). `right`: the
    /// second editor in the right-hand pane (no search highlights there).
    fn show_doc_editor(&mut self, ui: &mut egui::Ui, a: usize, right: bool) {
        let pal = self.pal;
        if self.docs[a].external_change {
            let mut reload = false;
            let mut dismiss = false;
            egui::Frame::NONE.fill(pal.warning.gamma_multiply(0.15)).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Dit bestand is buiten Folio gewijzigd.");
                    reload = ui.button("Herladen").clicked();
                    dismiss = ui.button("Mijn versie houden").clicked();
                });
            });
            if reload {
                let _ = self.docs[a].reload_from_disk();
            }
            if dismiss {
                let d = &mut self.docs[a];
                d.external_change = false;
                d.disk_mtime = d.path.as_deref().and_then(crate::doc::mtime);
            }
        }

        let lang = self.lang_for(a);
        let marks: Vec<LineMark> = match &self.docs[a].path {
            Some(p) => self
                .problems
                .iter()
                .filter(|pr| pr.line.is_some() && pr.file.as_ref().is_some_and(|f| same_path(f, p)))
                .map(|pr| LineMark { line: pr.line.unwrap() - 1, severity: pr.severity, message: pr.message.clone() })
                .collect(),
            None => Vec::new(),
        };
        let find_matches = if self.find.open && !right { self.find.matches.clone() } else { Vec::new() };
        let ec = EditorCtx {
            pal: &self.pal,
            font_size: self.cfg.editor_font_size,
            word_wrap: self.cfg.word_wrap,
            auto_close: self.cfg.auto_close_brackets,
            autocomplete: self.cfg.autocomplete,
            marks: &marks,
            labels: &self.project.labels,
            bib: &self.project.bib,
            files: &self.project.files,
            find_matches: &find_matches,
            find_current: if right { None } else { self.find.current },
            spell: &self.spell,
            lang,
            is_bib: self.docs[a].path.as_ref().is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bib"))) || self.docs[a].untitled_name.ends_with(".bib"),
        };
        let frame = egui::Frame::NONE.fill(pal.editor_bg);
        let mut eo = None;
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            eo = Some(self.editor.show(ui, &mut self.docs[a], &ec));
        });
        // Remember which editor is being typed in.
        if ui.ctx().memory(|m| m.has_focus(editor::editor_id(self.docs[a].id))) {
            self.focus_right = right;
        }
        if let Some(eo) = eo {
            if let Some((_l, _c)) = eo.forward_sync {
                let prev = self.active;
                self.active = a;
                self.forward_sync();
                if right {
                    self.active = prev;
                }
            }
            if let Some(add) = eo.comment {
                let sel = editor::get_selection(ui.ctx(), &self.docs[a]);
                editor::set_comment(&mut self.docs[a], sel, add);
            }
            if eo.spell_changed {
                self.docs[a].spell_version = 0;
            }
        }
    }

    /// Right-hand pane: the PDF, or a second editor.
    fn ui_right(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        if self.cfg.right_pane == RightPane::Pdf {
            self.ui_pdf(ui);
            return;
        }
        let active_id = self.docs.get(self.active).map(|d| d.id);
        if self.right_idx().is_none() {
            self.right_doc = self.docs.iter().map(|d| d.id).find(|id| Some(*id) != active_id);
        }
        let mut open_other = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.ui_pane_switch(ui);
            let cur = self.right_idx().map(|i| self.docs[i].title()).unwrap_or_else(|| "Kies een bestand".into());
            egui::ComboBox::from_id_salt("right-doc").selected_text(cur).width(180.0).show_ui(ui, |ui| {
                for d in &self.docs {
                    if Some(d.id) == active_id {
                        continue;
                    }
                    let mut sel = self.right_doc;
                    ui.selectable_value(&mut sel, Some(d.id), d.title());
                    if sel != self.right_doc {
                        self.right_doc = sel;
                    }
                }
            });
            if ui.small_button("Openen…").on_hover_text("Een ander bestand openen in dit paneel").clicked() {
                open_other = true;
            }
        });
        if open_other {
            let active = self.active;
            let mut dlg = rfd::FileDialog::new().add_filter("LaTeX", &["tex", "bib", "sty", "cls"]).add_filter("Alle bestanden", &["*"]);
            if let Some(d) = self.doc().and_then(|d| d.dir()) {
                dlg = dlg.set_directory(d);
            }
            if let Some(f) = dlg.pick_file() {
                self.open_path(&f);
                if let Some(d) = self.docs.get(self.active) {
                    self.right_doc = Some(d.id);
                }
                self.active = active;
                self.last_active_id = self.docs.get(active).map_or(0, |d| d.id);
            }
        }
        match self.right_idx() {
            Some(r) => self.show_doc_editor(ui, r, true),
            None => {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Open een tweede bestand om naast elkaar te werken.\n(Het bestand in de linkertab kan hier niet ook staan.)").color(pal.weak));
                });
            }
        }
    }

    /// "PDF | Bestand" switch at the top of the right-hand pane.
    fn ui_pane_switch(&mut self, ui: &mut egui::Ui) {
        if ui.selectable_label(self.cfg.right_pane == RightPane::Pdf, "📄 PDF").on_hover_text("PDF tonen").clicked() {
            self.cfg.right_pane = RightPane::Pdf;
        }
        if ui.selectable_label(self.cfg.right_pane == RightPane::Editor, "✎ Bestand").on_hover_text("Een tweede .tex-bestand tonen (multitasken)").clicked() {
            self.cfg.right_pane = RightPane::Editor;
        }
        ui.separator();
    }

    fn ui_welcome(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        let ctx = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.18);
            ui.label(RichText::new("Folio").size(40.0).strong().color(pal.text));
            ui.label(RichText::new("Een lichte, moderne LaTeX-editor met live preview").size(14.0).color(pal.weak));
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                let w = 360.0;
                ui.add_space((ui.available_width() - w) / 2.0);
                if ui.add(egui::Button::new(RichText::new("+  Nieuw document").size(14.0)).min_size(Vec2::new(170.0, 36.0))).clicked() {
                    self.run(&ctx, Action::New);
                }
                if ui.add(egui::Button::new(RichText::new("📂  Openen…").size(14.0)).min_size(Vec2::new(170.0, 36.0))).clicked() {
                    self.run(&ctx, Action::Open);
                }
            });
            ui.add_space(24.0);
            if !self.cfg.recent_files.is_empty() {
                ui.label(RichText::new("RECENT").size(11.0).color(pal.weak));
                for p in self.cfg.recent_files.clone().into_iter().take(8) {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
                    if ui.add(egui::Label::new(RichText::new(format!("{name}   ")).color(pal.accent)).sense(Sense::click())).on_hover_text(&dir).clicked() {
                        self.open_path(&p);
                    }
                }
            }
            ui.add_space(24.0);
            ui.label(RichText::new("Tip: Ctrl+Shift+P opent het opdrachtenpalet").size(12.0).color(pal.weak));
        });
    }

    /// Left settings column: editor, spelling, autosave, PDF, updates.
    fn settings_general(&mut self, ui: &mut egui::Ui, theme_changed: &mut bool) {
        ui.heading("Editor");
        ui.add(egui::Slider::new(&mut self.cfg.editor_font_size, 10.0..=24.0).text("Lettergrootte"));
        ui.checkbox(&mut self.cfg.word_wrap, "Regelterugloop");
        ui.checkbox(&mut self.cfg.auto_close_brackets, "Haakjes en $ automatisch sluiten");
        ui.checkbox(&mut self.cfg.autocomplete, "Autocomplete");
        ui.horizontal_wrapped(|ui| {
            ui.label("Thema");
            *theme_changed |= ui.selectable_value(&mut self.cfg.theme, ThemeChoice::System, "Systeem").on_hover_text("Volgt de licht/donker-instelling van Windows").changed();
            *theme_changed |= ui.selectable_value(&mut self.cfg.theme, ThemeChoice::Dark, "Donker").changed();
            *theme_changed |= ui.selectable_value(&mut self.cfg.theme, ThemeChoice::Light, "Licht").changed();
        });
        ui.add_space(8.0);
        ui.heading("Spellingcontrole");
        ui.checkbox(&mut self.cfg.spell_enabled, "Spellingcontrole aan");
        ui.horizontal_wrapped(|ui| {
            ui.label("Standaardtaal (als babel niets zegt)");
            ui.selectable_value(&mut self.cfg.spell_default, SpellLang::Nl, "NL");
            ui.selectable_value(&mut self.cfg.spell_default, SpellLang::En, "EN");
        });
        ui.add_space(8.0);
        ui.heading("Automatisch opslaan");
        ui.checkbox(&mut self.cfg.autosave, "Automatisch opslaan aan");
        ui.add_enabled(
            self.cfg.autosave,
            egui::Slider::new(&mut self.cfg.autosave_interval_s, 5..=300).suffix(" s").text("Opslaan na (zonder autocompile)"),
        );
        ui.label(
            RichText::new("Gewijzigde bestanden worden opgeslagen bij elke autocompile, na de ingestelde tijd en wanneer je naar een ander venster gaat. Nieuwe documenten moet je één keer zelf opslaan (Ctrl+S) zodat Folio weet waar ze horen.")
                .size(12.0)
                .color(self.pal.weak),
        );
        ui.add_space(8.0);
        ui.heading("PDF");
        ui.checkbox(&mut self.cfg.pdf_follow_edits, "PDF volgt je wijzigingen");
        ui.label(
            RichText::new("Na elke compilatie scrollt de PDF naar de plek die je net hebt aangepast (alleen als die niet al in beeld is).")
                .size(12.0)
                .color(self.pal.weak),
        );
        ui.add_space(8.0);
        self.settings_updates(ui);
    }

    /// Right settings column: compiling, autocompile, fast preview.
    fn settings_compile(&mut self, ui: &mut egui::Ui) {
        ui.heading("Compileren");
        ui.horizontal_wrapped(|ui| {
            ui.label("Standaard engine");
            for e in Engine::ALL {
                ui.selectable_value(&mut self.cfg.engine, e, e.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Bibliografie");
            for b in BibTool::ALL {
                ui.selectable_value(&mut self.cfg.bib_tool, b, b.label());
            }
        });
        ui.label(
            RichText::new("Automatisch: Biber bij \\usepackage{biblatex}, BibTeX bij \\bibliography{…}. Draait alleen als citaties of het .bib-bestand veranderen. Per document te forceren met % !BIB program = biber")
                .size(12.0)
                .color(self.pal.weak),
        );
        ui.checkbox(&mut self.cfg.compile_on_save, "Volledig compileren bij opslaan (Ctrl+S)");
        ui.checkbox(&mut self.cfg.preamble_format, "Preamble voorcompileren (pdfLaTeX + MiKTeX)");
        ui.label(
            RichText::new("Packages, documentklasse en fonts worden één keer geladen en bewaard; elke compileerslag (preview én volledige PDF) start daarvandaan. Na een wijziging in de preamble wordt die op de achtergrond opnieuw voorbereid.")
                .size(12.0)
                .color(self.pal.weak),
        );
        if ui.checkbox(&mut self.cfg.warm_tex, "LaTeX alvast opstarten").changed() && !self.cfg.warm_tex {
            compile::warm::clear();
        }
        ui.label(
            RichText::new("MiKTeX heeft ±0,3 s nodig om op te starten. Folio start het volgende LaTeX-proces al terwijl je typt, zodat die tijd bij elke compileerslag wegvalt.")
                .size(12.0)
                .color(self.pal.weak),
        );
        ui.add_space(8.0);
        ui.heading("Autocompile");
        let ac = &mut self.cfg.autocompile;
        ui.checkbox(&mut ac.enabled, "Autocompile aan");
        ui.add(egui::Slider::new(&mut ac.debounce_ms, 200..=3000).suffix(" ms").text("Wachten na stoppen met typen"));
        ui.add(egui::Slider::new(&mut ac.factor, 1.0..=4.0).text("n = factor × compileertijd"));
        ui.add(egui::Slider::new(&mut ac.min_interval_ms, 500..=10_000).suffix(" ms").text("Minimale n"));
        ui.add(egui::Slider::new(&mut ac.max_interval_ms, 2000..=60_000).suffix(" ms").text("Maximale n"));
        ui.label(
            RichText::new(format!(
                "Tijdens doortypen wordt hooguit elke n = {:.1} s gecompileerd (laatste compileertijd × {:.1}, begrensd).",
                self.scheduler.interval().as_secs_f32(),
                ac.factor
            ))
            .size(12.0)
            .color(self.pal.weak),
        );
        if ui.button("Standaardwaarden").clicked() {
            *ac = crate::config::AutoCompileConfig::default();
        }
        if !self.cfg.autocompile_off.is_empty() {
            ui.label(RichText::new("Autocompile staat uit voor:").size(12.0).color(self.pal.weak));
            let mut remove = None;
            for (i, f) in self.cfg.autocompile_off.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = Path::new(f).file_name().unwrap_or_default().to_string_lossy().to_string();
                    ui.label(name).on_hover_text(f);
                    if ui.small_button("weer aanzetten").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.cfg.autocompile_off.remove(i);
            }
        }
        ui.add_space(8.0);
        ui.heading("Snelle preview");
        ui.horizontal_wrapped(|ui| {
            for fp in FastPreview::ALL {
                ui.selectable_value(&mut self.cfg.fast_preview, fp, fp.label());
            }
        });
        ui.label(
            RichText::new("Tijdens het typen wordt alleen de slide (beamer) of de kleinste (sub)sectie waar je cursor staat gecompileerd, bij lange stukken alleen de ±80 regels rond je cursor, en in de PDF vervangen (blauw omrand). Zodra je even pauzeert volgt de volledige PDF. Automatisch: alleen bij documenten die ≥ 1,2 s per compileerslag duren.")
                .size(12.0)
                .color(self.pal.weak),
        );
    }

    fn poll_updates(&mut self) {
        let Some(ev) = self.updater.poll() else { return };
        match ev {
            update::Event::Available => {
                let skipped = matches!(&self.updater.state, update::State::Available(r) if self.cfg.skipped_version.as_deref() == Some(r.version.as_str()));
                if self.updater.manual || !skipped {
                    self.update_window = true;
                }
            }
            update::Event::UpToDate => {
                if self.updater.manual {
                    self.update_window = false;
                    self.toast(format!("Je hebt de nieuwste versie (Folio {})", update::CURRENT), false);
                }
            }
            // Automatic background checks fail silently (offline etc.); the window shows the rest.
            update::Event::Failed(e) => {
                if !self.update_window && self.updater.manual {
                    self.toast(e, true);
                }
            }
            update::Event::Installed => self.update_window = true,
        }
    }

    fn settings_updates(&mut self, ui: &mut egui::Ui) {
        ui.heading("Updates");
        ui.label(format!("Je gebruikt Folio {}.", update::CURRENT));
        ui.checkbox(&mut self.cfg.check_updates, "Bij het opstarten controleren op een nieuwe versie");
        ui.horizontal_wrapped(|ui| {
            let busy = self.updater.busy();
            if ui.add_enabled(!busy, egui::Button::new("Nu controleren")).clicked() {
                self.update_window = true;
                self.updater.check(ui.ctx(), true);
            }
            if busy {
                ui.spinner();
            }
            if let Some(v) = self.cfg.skipped_version.clone() {
                if ui.small_button(format!("Overgeslagen versie {v} toch weer melden")).clicked() {
                    self.cfg.skipped_version = None;
                }
            }
        });
    }

    fn ui_update_window(&mut self, ctx: &egui::Context) {
        if !self.update_window {
            return;
        }
        let mut open = true;
        let mut install = false;
        let mut restart = false;
        let mut later = false;
        let mut skip = None;
        let mut retry = false;
        let pal = self.pal;
        egui::Window::new("Update")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                match &self.updater.state {
                    update::State::Idle => {
                        ui.label(format!("Je hebt de nieuwste versie (Folio {}).", update::CURRENT));
                    }
                    update::State::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Controleren op een nieuwe versie…");
                        });
                    }
                    update::State::Available(r) => {
                        ui.heading(format!("Folio {} is beschikbaar", r.version));
                        ui.label(RichText::new(format!("Je gebruikt nu versie {}.", update::CURRENT)).color(pal.weak));
                        if !r.notes.is_empty() {
                            ui.add_space(6.0);
                            ui.label(RichText::new("Wat is er nieuw").strong());
                            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                ui.label(&r.notes);
                            });
                        }
                        if !r.page.is_empty() {
                            ui.hyperlink_to("Bekijk de release op GitHub", &r.page);
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new("Folio downloadt de update en vervangt de programmabestanden. Je documenten worden niet aangeraakt.").size(12.0).color(pal.weak));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Downloaden en installeren").strong()).clicked() {
                                install = true;
                            }
                            if ui.button("Later").clicked() {
                                later = true;
                            }
                            if ui.button("Deze versie overslaan").clicked() {
                                skip = Some(r.version.clone());
                            }
                        });
                    }
                    update::State::Downloading { release, done, total } => {
                        ui.label(format!("Folio {} downloaden…", release.version));
                        let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                        let mb = |b: u64| b as f32 / 1_048_576.0;
                        ui.add(egui::ProgressBar::new(frac).text(format!("{:.1} / {:.1} MB", mb(*done), mb(*total))).animate(true));
                    }
                    update::State::Installed(r) => {
                        ui.heading(format!("Folio {} is geïnstalleerd", r.version));
                        ui.label("Start Folio opnieuw om de nieuwe versie te gebruiken. Je open bestanden worden eerst opgeslagen en daarna weer geopend.");
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Nu herstarten").strong()).clicked() {
                                restart = true;
                            }
                            if ui.button("Later (bij de volgende start)").clicked() {
                                later = true;
                            }
                        });
                    }
                    update::State::Failed(e) => {
                        ui.label(RichText::new("De update is niet gelukt").strong().color(pal.error));
                        ui.label(e);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Opnieuw proberen").clicked() {
                                retry = true;
                            }
                            if ui.button("Sluiten").clicked() {
                                later = true;
                            }
                        });
                    }
                }
            });
        if install {
            self.updater.install(ctx);
        }
        if retry {
            self.updater.check(ctx, true);
        }
        if let Some(v) = skip {
            self.cfg.skipped_version = Some(v);
            self.cfg.save();
            later = true;
        }
        if restart {
            self.restart_after_exit = true;
            self.update_window = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Closing the window never cancels a running download.
        if later || !open {
            self.update_window = false;
        }
    }

    fn ui_windows(&mut self, ctx: &egui::Context) {
        self.ui_update_window(ctx);
        // Settings
        if self.settings_open {
            let mut open = true;
            let mut theme_changed = false;
            // Never taller than the screen (the content scrolls instead), and two
            // columns side by side when there is room for them.
            let screen = ctx.content_rect();
            let width = (screen.width() - 40.0).clamp(360.0, 900.0);
            egui::Window::new("Instellingen")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .vscroll(true)
                .default_width(width)
                .default_height(screen.height() - 80.0)
                .max_height(screen.height() - 60.0)
                .show(ctx, |ui| {
                    if ui.available_width() >= 700.0 {
                        ui.columns(2, |cols| {
                            self.settings_general(&mut cols[0], &mut theme_changed);
                            self.settings_compile(&mut cols[1]);
                        });
                    } else {
                        self.settings_general(ui, &mut theme_changed);
                        ui.add_space(8.0);
                        self.settings_compile(ui);
                    }
                });
            self.scheduler.configure(&self.cfg.autocompile);
            if theme_changed {
                self.pal = Palette::get(self.cfg.theme.is_dark(ctx.system_theme()));
                theme::apply(ctx, &self.pal, self.cfg.theme == ThemeChoice::System);
            }
            if !open {
                self.settings_open = false;
                self.cfg.save();
            }
        }

        if self.shortcuts_open {
            let mut open = true;
            egui::Window::new("Sneltoetsen").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                egui::Grid::new("sc").striped(true).show(ui, |ui| {
                    for (k, v) in [
                        ("F5 / Ctrl+Enter", "Compileren (volledig)"),
                        ("Ctrl+Shift+A", "Autocompile aan/uit"),
                        ("Ctrl+S", "Opslaan (+ compileren)"),
                        ("Ctrl+J / Ctrl+klik in editor", "Toon in PDF"),
                        ("Ctrl+klik in PDF", "Spring naar de bron"),
                        ("Ctrl+F / Ctrl+H", "Zoeken / vervangen"),
                        ("F3 / Shift+F3", "Volgende / vorige"),
                        ("Ctrl+/", "Commentaar aan/uit"),
                        ("Ctrl+T / Ctrl+U", "Commentaar toevoegen / verwijderen (selectie)"),
                        ("PageUp / PageDown", "Een scherm omhoog / omlaag (editor en PDF)"),
                        ("Ctrl+B / I / E", "\\textbf / \\textit / \\emph"),
                        ("Tab", "Autocomplete accepteren / volgende snippet-positie"),
                        ("Ctrl+Shift+P", "Opdrachtenpalet"),
                        ("Ctrl+Tab", "Volgende tab"),
                        ("Ctrl+scroll (PDF)", "Zoomen"),
                        ("Ctrl + / Ctrl −", "Interface zoomen"),
                    ] {
                        ui.label(RichText::new(k).strong());
                        ui.label(v);
                        ui.end_row();
                    }
                });
            });
            self.shortcuts_open = open;
        }

        // Command palette
        if self.palette_open {
            let mut run = None;
            let modal = egui::Modal::new(egui::Id::unique("palette")).show(ctx, |ui| {
                ui.set_width(460.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.palette_query).hint_text("Typ een opdracht…").desired_width(f32::INFINITY));
                r.request_focus();
                let q = self.palette_query.to_lowercase();
                let items: Vec<&(&str, &str, Action)> = PALETTE_ITEMS.iter().filter(|(n, _, _)| q.split_whitespace().all(|w| n.to_lowercase().contains(w))).collect();
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                    self.palette_sel = (self.palette_sel + 1).min(items.len().saturating_sub(1));
                }
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                    self.palette_sel = self.palette_sel.saturating_sub(1);
                }
                self.palette_sel = self.palette_sel.min(items.len().saturating_sub(1));
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    run = items.get(self.palette_sel).map(|x| x.2);
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (i, (name, key, a)) in items.iter().enumerate() {
                        let r = ui.add(egui::Button::selectable(i == self.palette_sel, *name).shortcut_text(*key).min_size(Vec2::new(ui.available_width(), 26.0)));
                        if i == self.palette_sel {
                            r.scroll_to_me(None);
                        }
                        if r.clicked() {
                            run = Some(*a);
                        }
                    }
                });
            });
            if modal.should_close() || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.palette_open = false;
            }
            if let Some(a) = run {
                self.palette_open = false;
                self.run(ctx, a);
            }
        }

        // Unsaved changes dialog
        if let Some(p) = &self.pending {
            let name = match p {
                Pending::CloseTab(i) => self.docs.get(*i).map(|d| d.title()).unwrap_or_default(),
                Pending::Quit => {
                    let n = self.docs.iter().filter(|d| d.is_dirty()).count();
                    format!("{n} document(en)")
                }
            };
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Niet-opgeslagen wijzigingen");
                ui.label(format!("Wil je de wijzigingen in {name} opslaan?"));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Opslaan").clicked() {
                        choice = Some(0);
                    }
                    if ui.button("Niet opslaan").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("Annuleren").clicked() {
                        choice = Some(2);
                    }
                });
            });
            if let Some(c) = choice {
                let p = self.pending.take().unwrap();
                match (p, c) {
                    (Pending::CloseTab(i), 0) => {
                        if self.save_doc(i, ctx) {
                            self.close_tab(i, true);
                        }
                    }
                    (Pending::CloseTab(i), 1) => self.close_tab(i, true),
                    (Pending::Quit, 0) => {
                        let mut ok = true;
                        for i in 0..self.docs.len() {
                            if self.docs[i].is_dirty() {
                                ok &= self.save_doc(i, ctx);
                            }
                        }
                        if ok {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    (Pending::Quit, 1) => {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    (Pending::Quit, _) => self.restart_after_exit = false,
                    _ => {}
                }
            }
        }

        // Toasts
        self.toasts.retain(|t| t.1.elapsed() < Duration::from_secs(4));
        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -40.0)).order(egui::Order::Foreground).show(ctx, |ui| {
                for (msg, _, err) in &self.toasts {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(msg).color(if *err { self.pal.error } else { self.pal.text }));
                    });
                }
            });
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn check_disk(&mut self) {
        if self.last_disk_check.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_disk_check = Instant::now();
        for d in &mut self.docs {
            let Some(p) = &d.path else { continue };
            let m = crate::doc::mtime(p);
            if m.is_some() && m != d.disk_mtime && !d.external_change {
                if d.is_dirty() {
                    d.external_change = true;
                } else {
                    let _ = d.reload_from_disk();
                }
            }
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let t = match self.doc() {
            Some(d) => format!("{}{} — Folio", d.title(), if d.is_dirty() { " ●" } else { "" }),
            None => "Folio".into(),
        };
        if t != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
            self.title = t;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // "Systeem": follow Windows (also when it switches while Folio runs).
        let want_dark = self.cfg.theme.is_dark(ctx.system_theme());
        if want_dark != self.pal.dark {
            self.pal = Palette::get(want_dark);
            theme::apply(&ctx, &self.pal, self.cfg.theme == ThemeChoice::System);
        }
        let pal = self.pal;

        // Close request with unsaved docs (with autosave on, only untitled or
        // externally changed docs still need a question).
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.cfg.autosave {
            self.autosave_all();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.docs.iter().any(|d| d.is_dirty()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Quit);
        }

        // Dropped files
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in dropped {
            self.open_path(&p);
        }

        if !self.palette_open && self.pending.is_none() {
            self.handle_shortcuts(&ctx);
        }
        self.poll_compile(&ctx);
        self.poll_updates();
        self.update_project();
        self.check_disk();

        self.update_include_target();
        let cursor_before = self.docs.get(self.focused_idx()).map(|d| (d.id, d.cursor));
        let versions_before: u64 = self.docs.iter().map(|d| d.version).sum();
        let doc_versions: Vec<(u64, u64)> = self.docs.iter().map(|d| (d.id, d.version)).collect();
        // Keep the two editors on different documents: activating the file shown on
        // the right swaps it with the one that was on the left.
        if let Some(d) = self.docs.get(self.active) {
            if self.right_doc == Some(d.id) && self.last_active_id != d.id {
                self.right_doc = Some(self.last_active_id).filter(|id| self.docs.iter().any(|x| x.id == *id));
            }
            self.last_active_id = d.id;
        }

        egui::Panel::top("top").frame(egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 6 })).show(ui, |ui| {
            self.ui_menu(ui);
            ui.add_space(2.0);
            self.ui_toolbar(ui);
        });
        egui::Panel::bottom("status").exact_size(26.0).frame(egui::Frame::NONE.fill(pal.bg).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| {
            self.ui_status(ui);
        });
        if self.cfg.show_bottom {
            egui::Panel::bottom("bottom")
                .resizable(true)
                .default_size(150.0)
                .size_range(60.0..=600.0)
                .frame(egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin::symmetric(8, 6)))
                .show(ui, |ui| self.ui_bottom(ui));
        }
        if self.cfg.show_sidebar {
            egui::Panel::left("sidebar")
                .resizable(true)
                .default_size(220.0)
                .size_range(150.0..=480.0)
                .frame(egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin::symmetric(8, 6)))
                .show(ui, |ui| self.ui_sidebar(ui));
        }
        if self.cfg.show_pdf {
            let w = ctx.content_rect().width();
            egui::Panel::right("pdf")
                .resizable(true)
                .default_size((w * 0.42).max(320.0))
                .size_range(220.0..=w * 0.8)
                .frame(egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin { left: 4, right: 0, top: 4, bottom: 0 }))
                .show(ui, |ui| self.ui_right(ui));
        }
        egui::CentralPanel::no_frame().frame(egui::Frame::NONE.fill(pal.bg)).show(ui, |ui| {
            self.ui_editor_area(ui);
        });

        self.ui_windows(&ctx);

        // The side panel was drawn before the editor handled this frame's clicks and
        // keys: draw once more so structure/files reflect the new cursor at once.
        if self.docs.get(self.focused_idx()).map(|d| (d.id, d.cursor)) != cursor_before {
            ctx.request_repaint();
        }

        // Edits → autocompile + spell timing
        let versions_after: u64 = self.docs.iter().map(|d| d.version).sum();
        let now = Instant::now();
        if versions_after != versions_before {
            self.last_edit = now;
            let changed: Vec<usize> =
                (0..self.docs.len()).filter(|&i| !doc_versions.contains(&(self.docs[i].id, self.docs[i].version))).collect();
            let root_ok = self.auto_root_allowed();
            for i in changed {
                let Some(p) = self.docs[i].path.clone() else { continue };
                if root_ok && !self.auto_off_for(&p) {
                    self.scheduler.on_edit(now);
                }
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex")) {
                    let d = &self.docs[i];
                    self.follow = Some((p, d.line_of_char(d.cursor) + 1, d.col_of_char(d.cursor) + 1));
                }
            }
        }
        // SyncTeX answers for "follow edits" (computed off the UI thread).
        while let Ok((src, gen, hit)) = self.follow_rx.try_recv() {
            let rect = egui::Rect::from_min_size(egui::pos2(hit.h, hit.v - hit.height), Vec2::new(hit.w.max(40.0), hit.height.max(10.0)));
            self.pdf.reveal_in(src, gen, hit.page, rect, true);
        }
        self.update_spell();
        if self.last_edit.elapsed() < Duration::from_millis(400) {
            ctx.request_repaint_after(Duration::from_millis(400));
        }

        // New edits make a running background full build pointless: stop it,
        // the next fast preview follows right away.
        if versions_after != versions_before && self.run_kind == RunKind::Catchup && self.compiler.is_running() {
            self.compiler.cancel();
        }
        if self.cfg.autocompile.enabled && self.catchup_pending && !self.compiler.is_running() && !self.scheduler.has_pending() && self.auto_root_allowed() {
            let idle = Duration::from_millis((self.cfg.autocompile.debounce_ms * 3).max(2500));
            let since = self.last_edit.elapsed();
            if since >= idle {
                self.start_compile_kind(&ctx, RunKind::Catchup, false);
            } else {
                ctx.request_repaint_after(idle - since);
            }
        }
        if self.cfg.autocompile.enabled {
            match self.scheduler.poll(now) {
                Decision::Compile if self.auto_root_allowed() => self.start_compile(&ctx, true, false),
                Decision::Compile => {}
                Decision::WaitUntil(t) => ctx.request_repaint_after(t.saturating_duration_since(now)),
                Decision::Idle => {}
            }
        }
        if self.compiler.is_running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.autosave_tick(&ctx);
        self.update_title(&ctx);
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.persist_session();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_session();
        if self.restart_after_exit {
            update::spawn_new_instance();
        }
    }
}

impl App {
    /// Documents autosave may write: saved before (have a path), changed, and not
    /// changed on disk by another program (the user decides about those).
    fn autosave_candidates(&self) -> impl Iterator<Item = usize> + '_ {
        self.docs.iter().enumerate().filter(|(_, d)| d.path.is_some() && d.is_dirty() && !d.external_change).map(|(i, _)| i)
    }

    /// Silently save every candidate (no compile, no dialogs). Returns how many were saved.
    fn autosave_all(&mut self) -> usize {
        let idx: Vec<usize> = self.autosave_candidates().collect();
        let mut saved = 0;
        for i in idx {
            match self.docs[i].save() {
                Ok(()) => saved += 1,
                Err(e) => {
                    if !self.autosave_error_shown {
                        self.autosave_error_shown = true;
                        let name = self.docs[i].title();
                        self.toast(format!("Automatisch opslaan van {name} mislukt: {e}"), true);
                    }
                }
            }
        }
        if saved > 0 {
            self.autosave_error_shown = false;
        }
        self.dirty_since = None;
        saved
    }

    /// Timer- and focus-based autosave (works with autocompile off as well).
    fn autosave_tick(&mut self, ctx: &egui::Context) {
        if !self.cfg.autosave {
            self.dirty_since = None;
            return;
        }
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        let lost_focus = self.was_focused && !focused;
        self.was_focused = focused;
        if self.autosave_candidates().next().is_none() {
            self.dirty_since = None;
            return;
        }
        let since = *self.dirty_since.get_or_insert_with(Instant::now);
        let interval = Duration::from_secs(self.cfg.autosave_interval_s.max(5));
        if lost_focus || since.elapsed() >= interval {
            self.autosave_all();
        } else {
            ctx.request_repaint_after(interval - since.elapsed());
        }
    }

    fn persist_session(&mut self) {
        self.cfg.session_files = self.docs.iter().filter_map(|d| d.path.clone()).collect();
        self.cfg.session_active = self.active;
        self.cfg.save();
    }
}

/// The file name SyncTeX knows a source file by (unsaved files were compiled from the shadow dir).
fn synctex_input(lb: &LastBuild, path: &Path) -> PathBuf {
    if lb.shadowed.iter().any(|p| same_path(p, path)) {
        match path.strip_prefix(&lb.cwd) {
            Ok(rel) => lb.shadow_dir.join(rel),
            Err(_) => path.to_path_buf(),
        }
    } else {
        path.to_path_buf()
    }
}

/// Log text with errors in red and warnings in orange, everything else in the normal text color.
fn log_layout_job(text: &str, pal: &Palette, wrap: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let font = theme::mono(12.5);
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let file_line_error = |l: &str| {
        // "./main.tex:12: Undefined control sequence."
        l.split(':').nth(1).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        let color = if t.starts_with('!') || file_line_error(t) || t.contains("Fatal error") || t.starts_with("ERROR") {
            pal.error
        } else if t.contains("Warning") || t.starts_with("WARN") || t.starts_with("Overfull") || t.starts_with("Underfull") {
            pal.warning
        } else {
            pal.text
        };
        job.append(line, 0.0, TextFormat::simple(font.clone(), color));
    }
    job
}

#[cfg(test)]
mod log_tests {
    use super::*;
    #[test]
    fn log_colors() {
        let pal = Palette::get(true);
        let job = log_layout_job("This is pdfTeX\n./main.tex:12: Undefined control sequence.\n! Emergency stop.\nLaTeX Warning: Citation `x' undefined\nOutput written\n", &pal, 400.0);
        let colors: Vec<_> = job.sections.iter().map(|s| s.format.color).collect();
        // Adjacent lines with the same color are merged into one section by egui.
        assert_eq!(colors, vec![pal.text, pal.error, pal.warning, pal.text]);    }
}

pub fn open_external(p: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd").args(["/C", "start", ""]).arg(p).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(p).spawn();
    }
}

fn scan_project(dir: &Path, open: &[(PathBuf, String)]) -> ProjectInfo {
    let mut info = ProjectInfo { dir: dir.to_path_buf(), ..Default::default() };
    let mut tex_texts: Vec<String> = open.iter().map(|(_, t)| t.clone()).collect();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut count = 0;
    // depth-first, sorted (dirs first)
    fn walk(dir: &Path, depth: usize, info: &mut ProjectInfo, texts: &mut Vec<String>, open: &[(PathBuf, String)], root: &Path, count: &mut usize) {
        if depth > 4 || *count > 2000 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| (!e.file_type().map(|t| t.is_dir()).unwrap_or(false), e.file_name().to_string_lossy().to_lowercase()));
        for e in entries {
            *count += 1;
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" || name == "_minted" {
                continue;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                info.tree.push((p.clone(), depth, true));
                walk(&p, depth + 1, info, texts, open, root, count);
                continue;
            }
            let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            let skip = matches!(ext.as_str(), "aux" | "log" | "out" | "toc" | "synctex" | "gz" | "fls" | "fdb_latexmk" | "bbl" | "blg" | "bcf" | "xml" | "lof" | "lot" | "nav" | "snm" | "vrb");
            if skip {
                continue;
            }
            info.tree.push((p.clone(), depth, false));
            let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or(name.clone());
            match ext.as_str() {
                "tex" => {
                    info.files.push(rel.trim_end_matches(".tex").to_string());
                    if !open.iter().any(|(op, _)| same_path(op, &p)) {
                        if let Ok(t) = std::fs::read_to_string(&p) {
                            texts.push(t);
                        }
                    }
                }
                "bib" => {
                    info.files.push(rel.clone());
                    let text = open.iter().find(|(op, _)| same_path(op, &p)).map(|(_, t)| t.clone()).or_else(|| std::fs::read_to_string(&p).ok());
                    if let Some(t) = text {
                        info.bib.extend(crate::completion::bib_keys(&t));
                    }
                }
                "png" | "jpg" | "jpeg" | "pdf" | "eps" | "svg" => info.files.push(rel),
                _ => {}
            }
        }
    }
    if let Some((d, depth)) = stack.pop() {
        walk(&d, depth, &mut info, &mut tex_texts, open, dir, &mut count);
    }
    info.labels = crate::completion::labels(tex_texts.iter().map(|s| s.as_str()));
    info.bib.sort();
    info.bib.dedup_by(|a, b| a.0 == b.0);
    info
}
