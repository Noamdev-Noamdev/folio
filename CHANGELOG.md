# Changelog

## Folio 0.5.2

- Added bracket matching: with the cursor next to a brace, bracket or parenthesis, it lights up together with its partner.
- Escaped braces such as `\{` and brackets inside comments are skipped, so the match is always the one LaTeX sees.

## Folio 0.5.1

- Fixed the table of contents not showing a new chapter or section until the next compile, also when it was added in a subdocument (`\include` or `\input`).
- Fixed the same delay for the list of figures and list of tables after adding a caption.
- Improved the first compile of a document with a table of contents: it is filled in right away.

## Folio 0.5.0

- Improved autocompile speed for every document: a short article now compiles in about 0.2 s instead of 0.9 s.
- Improved fast preview: a single slide of a large presentation now appears in about a third of a second.
- Improved the full PDF build: packages and fonts of your preamble are prepared once and reused, and are refreshed in the background when you change the preamble.
- Changed the autocompile wait after you stop typing from 0.8 s to 0.5 s (Settings → Autocompile).
- Added two switches under Settings → Compileren: "Preamble voorcompileren" and "LaTeX alvast opstarten".

## Folio 0.4.0

- Added support for a main document with chapter files: Folio finds the main file by itself and always compiles that. The status bar shows which file it is.
- Improved the Structure panel: it shows the whole document, including included files, and keeps the current section highlighted as you move.
- Added Ctrl+T / Ctrl+U to comment and uncomment the selected lines (also under Bewerken and the right-click menu).
- Added PageUp/PageDown in the editor and the PDF viewer (plus Home/End in the PDF).
- Added collapsible folders in the Files panel; the file of the \include under your cursor is highlighted there.
- Improved autocompile speed for large documents: only the part around your cursor is compiled while you type.
- Fixed the theme looking mixed on first start; Folio now follows the Windows light/dark setting by default.
- Fixed symbols such as ℝ, ℕ and ℏ not showing in the Symbols panel.

## Folio 0.3.1

- Test release for the in-app updater.

## Folio 0.3.0

- Added in-app updates: Folio tells you when a new version is available and installs it for you.
- Fixed the Settings window not fitting on the screen; it now scrolls and uses two columns when there is room.
