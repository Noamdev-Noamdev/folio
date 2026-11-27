//! Persistent settings stored in %APPDATA%\Folio\config.toml

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::compile::bib::BibTool;
use crate::compile::Engine;
use crate::spell::SpellLang;

/// Fast preview: while typing, compile only the slide/section at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FastPreview {
    /// Only for documents that take ≥ 1.2 s per pass.
    Auto,
    Always,
    Off,
}

impl FastPreview {
    pub const ALL: [FastPreview; 3] = [FastPreview::Auto, FastPreview::Always, FastPreview::Off];
    pub fn label(self) -> &'static str {
        match self {
            FastPreview::Auto => "Automatisch (grote documenten)",
            FastPreview::Always => "Altijd",
            FastPreview::Off => "Uit",
        }
    }
}

/// What the right-hand panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightPane {
    Pdf,
    /// A second editor, for working in two files side by side.
    Editor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Follow the Windows light/dark setting.
    System,
    Dark,
    Light,
}

impl ThemeChoice {
    /// Dark or not, given what the OS reports (None = unknown → dark).
    pub fn is_dark(self, system: Option<egui::Theme>) -> bool {
        match self {
            ThemeChoice::System => system != Some(egui::Theme::Light),
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoCompileConfig {
    pub enabled: bool,
    /// Compile after the user has stopped typing for this long.
    pub debounce_ms: u64,
    /// While typing continuously: compile at most every
    /// clamp(factor * last_compile_time, min, max).
    pub min_interval_ms: u64,
    pub max_interval_ms: u64,
    pub factor: f32,
}

impl Default for AutoCompileConfig {
    fn default() -> Self {
        Self { enabled: true, debounce_ms: 500, min_interval_ms: 1500, max_interval_ms: 10_000, factor: 1.5 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemeChoice,
    pub editor_font_size: f32,
    pub word_wrap: bool,
    pub engine: Engine,
    /// BibTeX / Biber / automatic.
    pub bib_tool: BibTool,
    pub autocompile: AutoCompileConfig,
    pub fast_preview: FastPreview,
    /// Precompile the preamble, for fast previews and full builds (pdfLaTeX + MiKTeX).
    pub preamble_format: bool,
    /// Start the next LaTeX process ahead of time (saves its startup time per pass).
    pub warm_tex: bool,
    pub compile_on_save: bool,
    /// Save changed files automatically: on every autocompile, every
    /// `autosave_interval_s` seconds, and when the window loses focus.
    pub autosave: bool,
    pub autosave_interval_s: u64,
    pub spell_enabled: bool,
    pub spell_default: SpellLang,
    pub auto_close_brackets: bool,
    pub autocomplete: bool,
    pub show_sidebar: bool,
    pub show_pdf: bool,
    pub show_bottom: bool,
    pub right_pane: RightPane,
    /// After a compile, scroll the PDF to the place you just edited.
    pub pdf_follow_edits: bool,
    /// Files for which autocompile is switched off (normalized paths).
    pub autocompile_off: Vec<String>,
    pub recent_files: Vec<PathBuf>,
    pub session_files: Vec<PathBuf>,
    pub session_active: usize,
    pub master_file: Option<PathBuf>,
    /// Folders folded in the Files panel (normalized paths).
    pub collapsed_dirs: Vec<String>,
    /// Look for a new version on GitHub at startup.
    pub check_updates: bool,
    /// Version the user chose to skip (no automatic popup for it).
    pub skipped_version: Option<String>,
    /// Settings format version, for one-time migrations (0 = before 0.5).
    #[serde(default)]
    pub config_version: u32,
}

/// Current `Config::config_version`.
const CONFIG_VERSION: u32 = 1;

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            editor_font_size: 14.0,
            word_wrap: true,
            engine: Engine::PdfLatex,
            bib_tool: BibTool::Auto,
            autocompile: AutoCompileConfig::default(),
            fast_preview: FastPreview::Auto,
            preamble_format: true,
            warm_tex: true,
            compile_on_save: true,
            autosave: true,
            autosave_interval_s: 30,
            spell_enabled: true,
            spell_default: SpellLang::Nl,
            auto_close_brackets: true,
            autocomplete: true,
            show_sidebar: true,
            show_pdf: true,
            show_bottom: true,
            right_pane: RightPane::Pdf,
            pdf_follow_edits: true,
            autocompile_off: Vec::new(),
            recent_files: Vec::new(),
            session_files: Vec::new(),
            session_active: 0,
            master_file: None,
            collapsed_dirs: Vec::new(),
            check_updates: true,
            skipped_version: None,
            config_version: CONFIG_VERSION,
        }
    }
}

pub fn config_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "Folio")
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Config {
    pub fn load() -> Self {
        let p = config_dir().join("config.toml");
        let mut c: Config = std::fs::read_to_string(p).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default();
        c.migrate();
        c
    }

    /// One-time updates of settings saved by older versions.
    fn migrate(&mut self) {
        if self.config_version < 1 {
            // Compiles got much faster (precompiled preamble + warm process), so the old
            // default wait of 0.8 s became the larger part of the delay.
            if self.autocompile.debounce_ms == 800 {
                self.autocompile.debounce_ms = 500;
            }
        }
        self.config_version = CONFIG_VERSION;
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(s) = toml::to_string_pretty(self) {
            let _ = std::fs::write(dir.join("config.toml"), s);
        }
    }

    pub fn push_recent(&mut self, p: PathBuf) {
        self.recent_files.retain(|x| x != &p);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_old_debounce_default() {
        // A config saved before config_version existed, with the old default.
        let old = toml::to_string(&Config::default()).unwrap().replace("debounce_ms = 500", "debounce_ms = 800").replace("config_version = 1\n", "");
        let mut c: Config = toml::from_str(&old).unwrap();
        assert_eq!(c.config_version, 0);
        c.migrate();
        assert_eq!(c.autocompile.debounce_ms, 500);
        // A value the user picked stays, also when it happens to be 800 later on.
        let mut c: Config = toml::from_str(&old.replace("debounce_ms = 800", "debounce_ms = 1200")).unwrap();
        c.migrate();
        assert_eq!(c.autocompile.debounce_ms, 1200);
        c.autocompile.debounce_ms = 800;
        c.migrate();
        assert_eq!(c.autocompile.debounce_ms, 800);
    }
}
