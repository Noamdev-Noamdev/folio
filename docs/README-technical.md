# Folio

A lightweight, modern LaTeX editor written in Rust (egui + pdfium), inspired by Texmaker, Overleaf and the discontinued Gummi.

## Features

- **Editor**: syntax highlighting, line numbers, tabs, find/replace (with regex; the search box keeps focus, Esc puts the current match in the selection), comment the selected lines (Ctrl+T), uncomment (Ctrl+U) or toggle (Ctrl+/), PageUp/PageDown, auto-indent, auto-scroll while selecting with the mouse.
- **Two files side by side**: the right panel shows either the PDF or a second editor (switch *PDF | Bestand* at the top of the panel).
- **Autocomplete**:
  - `\commands` with snippets and tab stops, e.g. `\frac` → `\frac{|}{}`, then Tab jumps to the next stop.
  - Environments, plus `\ref{`/`\eqref{` (your `\label`s), `\cite{` (keys from your `.bib`), `\usepackage{` and file names.
- **Automatic closing**: `{ [ ( $` are closed automatically, and Enter after `\begin{x}` adds `\end{x}`.
- **Bracket matching**: with the cursor next to `{ } [ ] ( )`, that bracket and its partner light up. Escaped braces (`\{`) and brackets in comments are skipped.
- **Spell checking**: Dutch and English (Hunspell dictionaries). The language is detected from `\usepackage[dutch]{babel}`. Right-click a word for suggestions or *Add to dictionary*. LaTeX commands, math and `\cite`/`\ref` arguments are skipped.
- **Built-in PDF viewer** with zoom, fit-to-width and previous/next page buttons. There's no flicker on reload: the old page stays visible until the new one is rendered.
- **PDF follows your edits**: after a compile the PDF scrolls to the place you just changed, if it isn't visible yet (Settings → PDF).
- **SyncTeX**: Ctrl+J or Ctrl+click in the editor jumps to the PDF. Ctrl+click in the PDF jumps to the source, including `\input` files, and highlights that line.
- **Errors**: markers in the gutter, a *Problems* panel (click to jump to the line), and the raw log.
- **Full build**: pdfLaTeX/XeLaTeX/LuaLaTeX, plus BibTeX or Biber when needed, plus reruns until references are resolved.
  - Magic comments `% !TEX program = xelatex` and `% !TEX root = main.tex` are supported.
  - Auxiliary files go to `.folio/build/`, so your folder stays clean. The PDF ends up next to your `.tex`.
- **Main document and child files** (as in TeXstudio): see below.
- **Other**:
  - Structure tree of the whole document, file tree with collapsible folders, symbols panel, templates, command palette (Ctrl+Shift+P).
  - The PDF scrolls with PageUp/PageDown and Home/End after you click it.
  - Dark and light themes, or follow Windows (default), session restore, and detection of external changes.

## Main document and child files

A large document is usually split up: `main.tex` has the preamble and `\begin{document}`, and pulls in chapters with `\include{chapters/intro}`, `\input{...}`, `\subfile{...}` or `\import{dir}{file}`. The chapter files are *child files*; `main.tex` is the *main* (root) document.

- **Automatic**: when you work in a child file, Folio finds the file that includes it (also through several levels, and in the folders above). Compiling, fast preview and SyncTeX then always go through the main document. The status bar shows *Hoofddocument: main.tex*; click it to open the main document.
- **Magic comment**: `% !TEX root = ../main.tex` at the top of a child file sets the main document by hand.
- **Explicit**: *Build → Huidig bestand als hoofddocument instellen* pins the current file as main document (📌 in the status bar); it wins over the other two, but only for files in its own folder. *Hoofddocument loslaten* switches back to automatic.
- **Structure** shows the whole document: the sections of the main document with every included file as a 📄 node and its sections below it. The section your cursor is in is highlighted (also in child files) and scrolled into view; click an entry to open that file at that line.
- **Files**: with the cursor on an `\include`/`\input` line, the included file is highlighted in the Files panel. Folders fold open/closed with a click (⊟/⊞ fold all).

## Autocompile: what is "n"?

A fixed timer ("every n seconds") isn't a good fit: it compiles even when nothing has changed, and on a large document it falls behind. Folio does this instead:

1. **Compile 0.5 s after you stop typing** (debounce).
2. **While typing continuously**, compile at most every **n = clamp(1.5 × last compile time, 1.5 s, 10 s)**. A short document (≈0.6 s per pass) refreshes every 1.5 s. A thesis that takes 4 s refreshes every 6 s, so your CPU never fills up.
3. **Never two compiles at once.** If you type during a compile, exactly one follow-up runs afterwards.
4. **Fast mode**: autocompile does a single pass, plus BibTeX/Biber and extra passes only when your citations or `.bib` changed, and one extra pass when the table of contents or a list of figures/tables changed (a new heading or caption, also in an `\include`d or `\input` file). A full build (everything, always) runs on Ctrl+S or F5.
5. **The last good PDF stays visible** while your document temporarily has an error (as in Gummi). The status bar turns orange and the error shows in the gutter.
6. **No need to save**: unsaved buffers are written to `.folio/shadow/` and compiled via `TEXINPUTS`.

### Autosave

On by default. Changed files that have been saved once are written to disk on every autocompile, 30 s after the first unsaved change (also with autocompile off), when the window loses focus, and when you close Folio. Files changed by another program are never overwritten. Interval and on/off under Settings → Autosave.

You can change all values under Settings (Ctrl+,). Autocompile can also be switched off for a single file (▾ next to the Auto button); for the main document that stops autocompile for the whole project.

### Fast preview for large documents

LaTeX itself is single-threaded (each page depends on the previous one), so a large document doesn't get faster with more cores. Folio gives LaTeX less work instead:

- **While you type**, only the **slide** (beamer) or the smallest **(sub)section** your cursor is in gets compiled: preamble + that piece. In a long section (or text without sections) it is just the block of about 80 lines around the cursor, cut at blank lines outside environments, so a list or table is never split. Folio swaps it into the PDF in place of the old pages (outlined in blue). Counters such as the slide number continue correctly, and `\ref`/`\cite` use the data of the last full build.
- **As soon as you pause** (≈2.5 s), the full PDF is built in the background. If you start typing again, that build stops right away and you get a fast preview again.
- *Automatic*: only for documents that take ≥ 1.2 s per pass (measured on the last successful full build). Choose *Always* or *Off* under Settings → Fast preview.

Measured on a presentation with 100 slides (200 pages): full document 5.6 s; one slide 1.3 s; one slide with precompiled preamble and a warm LaTeX process **0.36 s**.

### Faster compiles for every document

Two things make every pass faster, for fast previews and full builds alike (Settings → Compileren):

- **Precompiled preamble** (pdfLaTeX + MiKTeX, via `mylatexformat`): the document class, packages and fonts are loaded once and dumped to a format file in `.folio/build/`, and every pass starts from that. Folio rebuilds it **in the background** (in parallel with the compile, so you never wait for it) when the preamble changes, including files the preamble `\input`s and your own `.sty`/`.cls` files or beamer themes. A new format has to prove itself first: until a compile with it succeeds, a failed pass is repeated without it, and a format that breaks your document is dropped for that preamble. Preambles with `\makeindex`, `\makeglossaries` and the like are always compiled the normal way.
- **Warm LaTeX process**: MiKTeX needs about 0.3 s just to start `pdflatex`. Folio starts the next process ahead of time; it waits for the file name, which Folio sends the moment a compile is due. A process that isn't used within 90 s is stopped.

Measured on a short article with `amsmath`, `tikz` and `hyperref`: **870 ms → 410 ms** with the precompiled preamble, **→ 210 ms** with the warm process on top of that.

## Bibliography (BibTeX / Biber)

LaTeX can't read a `.bib` file by itself. For that it needs a helper program:

- **BibTeX**: the classic one, for documents with `\bibliographystyle{plain}` + `\bibliography{refs}`.
- **Biber**: the modern one, for documents with `\usepackage[backend=biber]{biblatex}` + `\addbibresource{refs.bib}`. It supports more styles (APA, authoryear, …), UTF-8 and websites (`@online`).

You don't have to choose: Folio **detects automatically** which one your document needs. It runs it **only when your citations or your `.bib` file change**, including during autocompile and including unsaved changes. After that it compiles again until all references are resolved.

- Errors in the `.bib` file, or unknown keys, appear in *Problems* (click to jump to the line in the `.bib`).
- Under **Build → Bibliography** or Settings you can force BibTeX or Biber, or turn the step off. Per document you can also use `% !BIB program = biber`.
- **File → New .bib file** creates a sources file. Type `@` in it for templates (`@article`, `@book`, `@online`, …). In your `.tex`, `\cite{` completes the keys from your `.bib`.
- Template: **File → New from template → Article with bibliography (biblatex + Biber)**.
- The first time, MiKTeX may need to install biblatex/biber; that can take a minute.

## Shortcuts

| Key | Action |
|---|---|
| F5 / Ctrl+Enter | Compile (full) |
| Ctrl+Shift+A | Autocompile on/off |
| Ctrl+S | Save (+ compile) |
| Ctrl+J / Ctrl+click | Show in PDF |
| Ctrl+click in PDF | Jump to source |
| Ctrl+F / Ctrl+H / F3 | Find / replace / next |
| Ctrl+/ | Comment on/off |
| Ctrl+B / I / E | `\textbf` / `\textit` / `\emph` |
| Ctrl+Shift+P | Command palette |

## Building

Requirements: Rust (`rustup`, the `stable-x86_64-pc-windows-gnu` toolchain works without Visual Studio) and MiKTeX or TeX Live on your PATH.

```bash
cargo build --release
```

The `dist/` folder contains a ready-to-run version: `Folio.exe` + `pdfium.dll` + `assets/dict/`. Copy that whole folder to wherever you want to keep it.

Tests: `cargo test` covers the log parser, autocompile scheduler, spell tokenizer, snippets, SyncTeX and the compile pipeline. The last two need MiKTeX.

## Releases and in-app updates

Folio updates itself from **GitHub Releases** (repository set in `REPO` in `src/update.rs`).

1. Raise `version` in `Cargo.toml`.
2. Run `powershell -ExecutionPolicy Bypass -File .
elease.ps1`. It builds, refreshes `dist/` and creates `Folio-<version>-windows.zip`.
3. On GitHub: *Releases → Draft a new release*, tag `v<version>`, write what's new in the description, attach the zip, publish (not as pre-release).

At startup (release builds only) Folio asks the GitHub API for the latest release. If it's newer, a window shows the release notes with *Download and install*. The zip is downloaded (SHA-256 checked when GitHub provides it) and the files next to `Folio.exe` are replaced: files in use are renamed to `*.folio-old` first and removed on the next start. If anything fails, the old files are put back. Help → *Check for updates* checks by hand; Settings → Updates turns the startup check off.

## Licenses of bundled parts

- pdfium (BSD), from bblanchon/pdfium-binaries
- Inter and JetBrains Mono (SIL OFL)
- Dictionaries: en_US (LibreOffice), nl_NL (OpenTaal, BSD/CC-BY)
