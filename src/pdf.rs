//! Built-in PDF viewer: pdfium renders pages in a worker thread; the UI shows a
//! continuous, zoomable page list. Old page textures stay visible until the new
//! render arrives, so autocompile reloads don't flicker.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2};

use crate::theme::Palette;

/// Which document: the full PDF, or the fast-preview PDF (one slide/section) that
/// is spliced into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Src {
    Base,
    Preview,
}

impl Src {
    fn idx(self) -> usize {
        match self {
            Src::Base => 0,
            Src::Preview => 1,
        }
    }
}

enum Cmd {
    Load { src: Src, gen: u64, path: PathBuf },
    Render { src: Src, gen: u64, page: usize, width: u32 },
}

enum Msg {
    Loaded { src: Src, gen: u64, sizes: Vec<Vec2> },
    Failed { src: Src, gen: u64, err: String },
    Rendered { src: Src, gen: u64, page: usize, width: u32, image: ColorImage },
}
fn pdfium_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            v.push(d.join("pdfium.dll"));
            v.push(d.join("assets").join("pdfium").join("pdfium.dll"));
        }
    }
    v.push(crate::spell::assets_dir().join("pdfium").join("pdfium.dll"));
    v
}

fn worker(rx: Receiver<Cmd>, tx: Sender<Msg>, ctx: egui::Context) {
    use pdfium_render::prelude::*;
    let bindings = pdfium_paths()
        .into_iter()
        .filter(|p| p.exists())
        .find_map(|p| Pdfium::bind_to_library(&p).ok())
        .or_else(|| Pdfium::bind_to_system_library().ok());
    let Some(bindings) = bindings else {
        // Report failure for every load request.
        while let Ok(cmd) = rx.recv() {
            if let Cmd::Load { src, gen, .. } = cmd {
                let _ = tx.send(Msg::Failed { src, gen, err: "pdfium.dll niet gevonden".into() });
                ctx.request_repaint();
            }
        }
        return;
    };
    let pdfium = Pdfium::new(bindings);
    let mut docs: [Option<(u64, PdfDocument)>; 2] = [None, None];

    while let Ok(first) = rx.recv() {
        let mut queue = vec![first];
        while let Ok(c) = rx.try_recv() {
            queue.push(c);
        }
        let mut seen = HashSet::new();
        for (i, cmd) in queue.iter().enumerate() {
            match cmd {
                Cmd::Load { src, gen, path } => {
                    // Skip if a newer load for the same document is queued.
                    if queue[i + 1..].iter().any(|c| matches!(c, Cmd::Load { src: s, .. } if s == src)) {
                        continue;
                    }
                    docs[src.idx()] = None;
                    match std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
                        pdfium.load_pdf_from_byte_vec(bytes, None).map_err(|e| format!("{e:?}"))
                    }) {
                        Ok(d) => {
                            let sizes = d.pages().iter().map(|p| Vec2::new(p.width().value, p.height().value)).collect();
                            docs[src.idx()] = Some((*gen, d));
                            let _ = tx.send(Msg::Loaded { src: *src, gen: *gen, sizes });
                        }
                        Err(err) => {
                            let _ = tx.send(Msg::Failed { src: *src, gen: *gen, err });
                        }
                    }
                    ctx.request_repaint();
                }
                Cmd::Render { src, gen, page, width } => {
                    if !seen.insert((*src, *gen, *page, *width)) {
                        continue;
                    }
                    let Some((dgen, d)) = &docs[src.idx()] else { continue };
                    if dgen != gen {
                        continue;
                    }
                    let Ok(p) = d.pages().get(*page as _) else { continue };
                    let cfg = PdfRenderConfig::new()
                        .set_target_width(*width as i32)
                        .render_form_data(true)
                        .set_clear_color(PdfColor::WHITE);
                    let rendered = p.render_with_config(&cfg);
                    if let Ok(bmp) = rendered {
                        let (w, h) = (bmp.width() as usize, bmp.height() as usize);
                        let bytes = bmp.as_rgba_bytes();
                        if bytes.len() == w * h * 4 {
                            let image = ColorImage::from_rgba_unmultiplied([w, h], &bytes);
                            let _ = tx.send(Msg::Rendered { src: *src, gen: *gen, page: *page, width: *width, image });
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
    }
}
struct PageTex {
    gen: u64,
    width: u32,
    tex: TextureHandle,
}

#[derive(Default)]
struct Source {
    gen: u64,
    loaded_gen: u64,
    sizes: Vec<Vec2>,
    textures: HashMap<usize, PageTex>,
}

pub struct PdfViewer {
    tx: Sender<Cmd>,
    rx: Receiver<Msg>,
    base: Source,
    preview: Source,
    /// Fast preview spliced in: replaces `replace` base pages starting at `start`.
    /// `None` while active = show only the preview.
    splice: Option<(usize, usize)>,
    pending_splice: Option<Option<(usize, usize)>>,
    preview_active: bool,
    pub path: Option<PathBuf>,
    in_flight: HashSet<(Src, u64, usize, u32)>,
    pub zoom: f32,
    pub fit_width: bool,
    /// (display index, y in points, how)
    scroll_to: Option<(usize, f32, Scroll)>,
    /// Reveal waiting for a PDF that is still loading: (src, generation, page in src, rect, quiet).
    pending_reveal: Option<(Src, u64, usize, Rect, bool)>,
    /// Visible area in content coordinates, from the last frame.
    last_viewport: Rect,
    highlight: Option<(usize, Rect, Instant)>,
    pub error: Option<String>,
    pub current_page: usize,
    last_viewport_h: f32,
    /// The PDF was clicked last, so PageUp/PageDown/Home/End scroll it.
    kb_active: bool,
    /// Scroll by this many points next frame (PageUp/PageDown).
    scroll_by: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Scroll {
    /// Target at 30% from the top (SyncTeX jumps).
    Reveal,
    /// Like `Reveal`, but only when the target is not visible yet (following edits).
    IfHidden,
    /// Page top at the top of the view (page buttons).
    PageTop,
}

pub enum PdfAction {
    /// Ctrl+click: document, page, x, y in PDF points from top-left.
    Inverse(Src, usize, f32, f32),
}

impl PdfViewer {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, wrx) = std::sync::mpsc::channel();
        let (wtx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("pdf".into()).spawn(move || worker(wrx, wtx, ctx)).expect("spawn pdf thread");
        Self {
            tx,
            rx,
            base: Source::default(),
            preview: Source::default(),
            splice: None,
            pending_splice: None,
            preview_active: false,
            path: None,
            in_flight: HashSet::new(),
            zoom: 1.0,
            fit_width: true,
            scroll_to: None,
            pending_reveal: None,
            last_viewport: Rect::NOTHING,
            highlight: None,
            error: None,
            current_page: 0,
            last_viewport_h: 600.0,
            kb_active: false,
            scroll_by: 0.0,
        }
    }

    /// Load the full PDF (replaces any fast preview once it has loaded).
    pub fn load(&mut self, path: &Path) {
        self.base.gen += 1;
        self.path = Some(path.to_path_buf());
        let _ = self.tx.send(Cmd::Load { src: Src::Base, gen: self.base.gen, path: path.to_path_buf() });
    }

    /// Show a fast-preview PDF in place of base pages `splice` = (start, count).
    pub fn set_preview(&mut self, path: &Path, splice: Option<(usize, usize)>) {
        self.preview.gen += 1;
        self.pending_splice = Some(splice);
        let _ = self.tx.send(Cmd::Load { src: Src::Preview, gen: self.preview.gen, path: path.to_path_buf() });
    }

    pub fn preview_active(&self) -> bool {
        self.preview_active
    }

    /// The pages as shown: (document, page index).
    fn display(&self) -> Vec<(Src, usize)> {
        let nb = self.base.sizes.len();
        if self.preview_active && !self.preview.sizes.is_empty() {
            let (start, replace) = match self.splice {
                Some((s, r)) if s <= nb => (s, r.min(nb - s)),
                _ => (0, nb),
            };
            let mut v: Vec<(Src, usize)> = (0..start).map(|i| (Src::Base, i)).collect();
            v.extend((0..self.preview.sizes.len()).map(|i| (Src::Preview, i)));
            v.extend((start + replace..nb).map(|i| (Src::Base, i)));
            v
        } else {
            (0..nb).map(|i| (Src::Base, i)).collect()
        }
    }

    pub fn page_count(&self) -> usize {
        self.display().len()
    }

    /// Display index of a page of the full PDF.
    fn base_to_display(&self, page: usize) -> usize {
        if !self.preview_active || self.preview.sizes.is_empty() {
            return page;
        }
        let nb = self.base.sizes.len();
        let np = self.preview.sizes.len();
        match self.splice {
            Some((s, r)) if s <= nb => {
                if page < s {
                    page
                } else if page < s + r {
                    s + (page - s).min(np - 1)
                } else {
                    page - r + np
                }
            }
            _ => page.min(np - 1),
        }
    }

    /// Scroll so that (full-PDF page, y points) is in view and flash a highlight box.
    pub fn reveal(&mut self, page: usize, rect_pts: Rect) {
        let d = self.base_to_display(page);
        self.scroll_to = Some((d, rect_pts.min.y, Scroll::Reveal));
        self.highlight = Some((d, rect_pts, Instant::now()));
    }

    /// Generation of the most recently requested load of `src`.
    pub fn generation(&self, src: Src) -> u64 {
        match src {
            Src::Base => self.base.gen,
            Src::Preview => self.preview.gen,
        }
    }

    /// Display index of `page` of `src`, if that document is currently shown.
    fn src_to_display(&self, src: Src, page: usize) -> Option<usize> {
        match src {
            Src::Base => (page < self.base.sizes.len()).then(|| self.base_to_display(page)),
            Src::Preview => {
                if !self.preview_active || page >= self.preview.sizes.len() {
                    return None;
                }
                let start = match self.splice {
                    Some((s, _)) if s <= self.base.sizes.len() => s,
                    _ => 0,
                };
                Some(start + page)
            }
        }
    }

    /// Follow an edit: show (page, rect) of `src` once load generation `gen` is on
    /// screen. `quiet`: don't scroll if it is already visible.
    pub fn reveal_in(&mut self, src: Src, gen: u64, page: usize, rect_pts: Rect, quiet: bool) {
        let loaded = match src {
            Src::Base => self.base.loaded_gen,
            Src::Preview => self.preview.loaded_gen,
        };
        if loaded >= gen {
            self.pending_reveal = None;
            if let Some(d) = self.src_to_display(src, page) {
                self.scroll_to = Some((d, rect_pts.min.y, if quiet { Scroll::IfHidden } else { Scroll::Reveal }));
                self.highlight = Some((d, rect_pts, Instant::now()));
            }
        } else {
            self.pending_reveal = Some((src, gen, page, rect_pts, quiet));
        }
    }

    pub fn next_page(&mut self) {
        let n = self.page_count();
        if n > 0 {
            self.scroll_to = Some(((self.current_page + 1).min(n - 1), 0.0, Scroll::PageTop));
        }
    }

    pub fn prev_page(&mut self) {
        if self.page_count() > 0 {
            self.scroll_to = Some((self.current_page.saturating_sub(1), 0.0, Scroll::PageTop));
        }
    }

    fn src_mut(&mut self, s: Src) -> &mut Source {
        match s {
            Src::Base => &mut self.base,
            Src::Preview => &mut self.preview,
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Loaded { src, gen, sizes } => {
                    if gen != self.src_mut(src).gen {
                        continue;
                    }
                    let s = self.src_mut(src);
                    if sizes.len() < s.sizes.len() {
                        s.textures.retain(|k, _| *k < sizes.len());
                    }
                    s.sizes = sizes;
                    s.loaded_gen = gen;
                    match src {
                        Src::Base => {
                            // A newer full PDF replaces the preview.
                            self.preview_active = false;
                            self.error = None;
                        }
                        Src::Preview => {
                            self.splice = self.pending_splice.take().unwrap_or(None);
                            self.preview_active = true;
                        }
                    }
                    if let Some((rs, rg, page, rect, quiet)) = self.pending_reveal {
                        if rs == src && gen >= rg {
                            self.reveal_in(rs, rg, page, rect, quiet);
                        }
                    }
                }
                Msg::Failed { src, gen, err } => {
                    if self.pending_reveal.is_some_and(|r| r.0 == src && r.1 == gen) {
                        self.pending_reveal = None;
                    }
                    if src == Src::Base && gen == self.base.gen {
                        self.error = Some(err);
                    }
                }
                Msg::Rendered { src, gen, page, width, image } => {
                    self.in_flight.remove(&(src, gen, page, width));
                    let s = self.src_mut(src);
                    if gen != s.loaded_gen {
                        continue;
                    }
                    match s.textures.get_mut(&page) {
                        Some(t) => {
                            t.tex.set(image, TextureOptions::LINEAR);
                            t.gen = gen;
                            t.width = width;
                        }
                        None => {
                            let name = format!("pdf-{src:?}-{page}");
                            let tex = ctx.load_texture(name, image, TextureOptions::LINEAR);
                            s.textures.insert(page, PageTex { gen, width, tex });
                        }
                    }
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette) -> Option<PdfAction> {
        self.poll(ui.ctx());
        let mut action = None;
        let display = self.display();

        if display.is_empty() {
            ui.centered_and_justified(|ui| {
                let msg = match &self.error {
                    Some(e) => format!("PDF kon niet geladen worden:\n{e}"),
                    None if self.path.is_some() => "PDF laden…".to_string(),
                    None => "Nog geen PDF.\nCompileer met F5 of zet Autocompile aan.".to_string(),
                };
                ui.label(egui::RichText::new(msg).color(pal.weak));
            });
            return None;
        }
        let sizes: Vec<Vec2> = display
            .iter()
            .map(|(s, p)| match s {
                Src::Base => self.base.sizes[*p],
                Src::Preview => self.preview.sizes[*p],
            })
            .collect();

        let gap = 12.0;
        let margin = 16.0;
        let max_w = sizes.iter().map(|s| s.x).fold(0.0, f32::max).max(1.0);
        let avail = ui.available_size();
        if self.fit_width {
            self.zoom = ((avail.x - 2.0 * margin - 14.0) / max_w).clamp(0.1, 8.0);
        }
        // Ctrl + wheel zoom when hovering.
        if ui.rect_contains_pointer(ui.max_rect()) {
            let zd = ui.input(|i| i.zoom_delta());
            if zd != 1.0 {
                self.zoom = (self.zoom * zd).clamp(0.1, 8.0);
                self.fit_width = false;
            }
        }
        let zoom = self.zoom;
        let ppp = ui.ctx().pixels_per_point();

        let mut tops = Vec::with_capacity(sizes.len());
        let mut y = margin;
        for s in &sizes {
            tops.push(y);
            y += s.y * zoom + gap;
        }
        let content = Vec2::new(max_w * zoom + 2.0 * margin, y + margin - gap);

        // Keyboard: PageUp/PageDown scroll one screen, Home/End jump to the start/end.
        // Active after clicking the PDF (or while the mouse is over it), as long as
        // no text field has the keyboard.
        let area = ui.max_rect();
        let hovered = ui.rect_contains_pointer(area);
        if ui.input(|i| i.pointer.any_pressed()) {
            self.kb_active = hovered;
        }
        let nothing_focused = ui.ctx().memory(|m| m.focused().is_none());
        if nothing_focused && (self.kb_active || hovered) {
            let step = (self.last_viewport_h - 40.0).max(40.0);
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown) {
                    self.scroll_by += step;
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp) {
                    self.scroll_by -= step;
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                    self.scroll_by = f32::NEG_INFINITY;
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                    self.scroll_by = f32::INFINITY;
                }
            });
        }

        let mut sa = egui::ScrollArea::both().id_salt("pdf_scroll").auto_shrink([false, false]);
        if self.scroll_by != 0.0 && self.last_viewport.is_positive() {
            let max = (content.y - self.last_viewport_h).max(0.0);
            sa = sa.vertical_scroll_offset((self.last_viewport.min.y + self.scroll_by).clamp(0.0, max));
            self.scroll_by = 0.0;
        }
        if let Some((page, ypts, how)) = self.scroll_to.take() {
            if let Some(top) = tops.get(page) {
                let y = top + ypts * zoom;
                let vp = self.last_viewport;
                let visible = vp.is_positive() && y >= vp.min.y + 20.0 && y <= vp.max.y - 40.0;
                match how {
                    Scroll::PageTop => sa = sa.vertical_scroll_offset((top - margin * 0.5).max(0.0)),
                    Scroll::IfHidden if visible => {}
                    _ => sa = sa.vertical_scroll_offset((y - self.last_viewport_h * 0.3).max(0.0)),
                }
            }
        }

        let mut requests = Vec::new();
        sa.show_viewport(ui, |ui, viewport| {
            self.last_viewport_h = viewport.height();
            self.last_viewport = viewport;
            let (resp_rect, resp) = ui.allocate_exact_size(content, Sense::click_and_drag());
            let origin = resp_rect.min;
            // Hand tool (as in Texmaker): grab the page and drag it around.
            if resp.dragged() {
                ui.scroll_with_delta_animation(resp.drag_delta(), egui::style::ScrollAnimation::none());
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            let painter = ui.painter();
            let mut best_page = 0;
            let mut best_vis = 0.0;
            for (i, s) in sizes.iter().enumerate() {
                let (src, page) = display[i];
                let w = s.x * zoom;
                let h = s.y * zoom;
                let x = (content.x - w) / 2.0;
                let local = Rect::from_min_size(Pos2::new(x, tops[i]), Vec2::new(w, h));
                if !local.intersects(viewport.expand(viewport.height() * 0.5)) {
                    continue;
                }
                let vis = local.intersect(viewport).height().max(0.0);
                if vis > best_vis {
                    best_vis = vis;
                    best_page = i;
                }
                let r = local.translate(origin.to_vec2());
                painter.rect_filled(r.translate(Vec2::new(0.0, 2.0)).expand(1.5), 3.0, Color32::from_black_alpha(40));
                painter.rect_filled(r, 0.0, Color32::WHITE);
                let want = ((w * ppp).round() as u32).clamp(16, 6000);
                let source = match src {
                    Src::Base => &self.base,
                    Src::Preview => &self.preview,
                };
                let needs = match source.textures.get(&page) {
                    Some(t) => {
                        painter.image(t.tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        t.gen != source.loaded_gen || (t.width as f32) < want as f32 * 0.9 || (t.width as f32) > want as f32 * 1.6
                    }
                    None => true,
                };
                if needs && local.intersects(viewport.expand(viewport.height() * 0.3)) {
                    requests.push((src, source.loaded_gen, page, want));
                }
                if src == Src::Preview {
                    // Mark freshly previewed pages.
                    painter.rect_stroke(r.expand(2.0), 3.0, egui::Stroke::new(2.0, pal.accent.gamma_multiply(0.8)), egui::StrokeKind::Outside);
                }
                if let Some((hp, hr, t0)) = &self.highlight {
                    if *hp == i {
                        let age = t0.elapsed().as_secs_f32();
                        if age < 1.6 {
                            let a = (1.0 - age / 1.6).clamp(0.0, 1.0);
                            let hrect = Rect::from_min_max(r.min + hr.min.to_vec2() * zoom, r.min + hr.max.to_vec2() * zoom).expand(3.0);
                            painter.rect_filled(hrect, 3.0, pal.accent.gamma_multiply(0.25 * a));
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            self.current_page = best_page;

            // Ctrl+click: inverse search.
            if resp.clicked() && ui.input(|i| i.modifiers.command) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let local = pos - origin;
                    for (i, s) in sizes.iter().enumerate() {
                        let w = s.x * zoom;
                        let x = (content.x - w) / 2.0;
                        let top = tops[i];
                        if local.y >= top && local.y <= top + s.y * zoom {
                            let px = ((local.x - x) / zoom).clamp(0.0, s.x);
                            let py = (local.y - top) / zoom;
                            let (src, page) = display[i];
                            action = Some(PdfAction::Inverse(src, page, px, py));
                            break;
                        }
                    }
                }
            }
        });

        for (src, gen, page, width) in requests {
            if self.in_flight.insert((src, gen, page, width)) {
                let _ = self.tx.send(Cmd::Render { src, gen, page, width });
            }
        }
        if !self.in_flight.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        action
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splice_mapping() {
        let mut v = PdfViewer::new(egui::Context::default());
        v.base.sizes = vec![Vec2::new(100.0, 75.0); 10];
        v.preview.sizes = vec![Vec2::new(100.0, 75.0); 2];
        v.preview_active = true;
        // Preview of a slide that had 3 pages (4,5,6) in the full PDF and now has 2.
        v.splice = Some((4, 3));
        let d = v.display();
        assert_eq!(d.len(), 9);
        assert_eq!(d[3], (Src::Base, 3));
        assert_eq!(d[4], (Src::Preview, 0));
        assert_eq!(d[5], (Src::Preview, 1));
        assert_eq!(d[6], (Src::Base, 7));
        assert_eq!(v.base_to_display(2), 2);
        assert_eq!(v.base_to_display(6), 5); // inside the replaced range -> last preview page
        assert_eq!(v.base_to_display(9), 8);
        // Unknown position: only the preview is shown.
        v.splice = None;
        assert_eq!(v.display().len(), 2);
        v.preview_active = false;
        assert_eq!(v.display().len(), 10);
    }

    #[test]
    fn follow_and_page_buttons() {
        let mut v = PdfViewer::new(egui::Context::default());
        v.base.sizes = vec![Vec2::new(100.0, 75.0); 10];
        v.base.loaded_gen = 1;
        v.base.gen = 1;
        // PDF of this generation is on screen: scroll at once (quietly).
        v.reveal_in(Src::Base, 1, 3, Rect::from_min_size(Pos2::new(0.0, 20.0), Vec2::splat(10.0)), true);
        assert_eq!(v.scroll_to, Some((3, 20.0, Scroll::IfHidden)));
        assert!(v.pending_reveal.is_none());
        // Newer PDF still loading: wait for it.
        v.scroll_to = None;
        v.reveal_in(Src::Base, 2, 5, Rect::from_min_size(Pos2::ZERO, Vec2::splat(10.0)), true);
        assert!(v.scroll_to.is_none());
        assert!(v.pending_reveal.is_some());
        // Preview pages are spliced in at the start of the replaced range.
        v.preview.sizes = vec![Vec2::new(100.0, 75.0); 2];
        v.preview_active = true;
        v.splice = Some((4, 3));
        assert_eq!(v.src_to_display(Src::Preview, 1), Some(5));
        v.preview_active = false;
        assert_eq!(v.src_to_display(Src::Preview, 1), None);
        // Page buttons clamp at both ends.
        v.current_page = 9;
        v.next_page();
        assert_eq!(v.scroll_to, Some((9, 0.0, Scroll::PageTop)));
        v.current_page = 0;
        v.prev_page();
        assert_eq!(v.scroll_to, Some((0, 0.0, Scroll::PageTop)));
    }
}