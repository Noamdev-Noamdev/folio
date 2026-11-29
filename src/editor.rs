//! The code editor widget: TextEdit + highlighting + gutter + squiggles + autocomplete,
//! bracket auto-close, snippets, auto-indent and `\begin`/`\end` completion.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{
    Align, Color32, Event, Galley, Id, Key, Modifiers, Order, Pos2, Rect, Sense, Shape, Stroke, TextEdit, Vec2,
};

use crate::compile::Severity;
use crate::completion::{self, Context, Item};
use crate::doc::{byte_to_char, char_to_byte, Document, SnippetSession};
use crate::highlight;
use crate::spell::{SpellLang, SpellService};
use crate::theme::{self, Palette};

pub struct LineMark {
    /// 0-based line
    pub line: usize,
    pub severity: Severity,
    pub message: String,
}

pub struct EditorCtx<'a> {
    pub pal: &'a Palette,
    pub font_size: f32,
    pub word_wrap: bool,
    pub auto_close: bool,
    pub autocomplete: bool,
    pub marks: &'a [LineMark],
    pub labels: &'a [String],
    pub bib: &'a [(String, String)],
    pub files: &'a [String],
    pub find_matches: &'a [Range<usize>],
    pub find_current: Option<usize>,
    pub spell: &'a SpellService,
    pub lang: SpellLang,
    pub is_bib: bool,
}

#[derive(Default)]
pub struct EditorOutput {
    pub forward_sync: Option<(usize, usize)>,
    /// From the context menu: comment (Some(true)), uncomment (Some(false)), toggle (None).
    pub comment: Option<Option<bool>>,
    pub spell_changed: bool,
}

#[derive(Default)]
struct Compl {
    open: bool,
    items: Vec<Item>,
    sel: usize,
    ctx: Option<Context>,
    range: Range<usize>,
    dismissed_at: Option<usize>,
}

#[derive(Default)]
struct DocCache {
    hl_key: u64,
    job: Option<LayoutJob>,
    compl: Compl,
    ctx_word: Option<(Range<usize>, String, Vec<String>)>,
    last_cursor: usize,
}

#[derive(Default)]
pub struct Editor {
    caches: HashMap<u64, DocCache>,
}

pub fn editor_id(doc_id: u64) -> Id {
    Id::unique(("folio-editor", doc_id))
}

pub fn get_selection(ctx: &egui::Context, doc: &Document) -> Range<usize> {
    egui::text_edit::TextEditState::load(ctx, editor_id(doc.id))
        .and_then(|s| s.cursor.char_range())
        .map(|r| {
            let a = r.primary.index.0;
            let b = r.secondary.index.0;
            a.min(b)..a.max(b)
        })
        .unwrap_or(doc.selection.clone())
}

fn set_cursor(ctx: &egui::Context, id: Id, range: Range<usize>) {
    let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end))));
    st.store(ctx, id);
}

fn line_start_char(text: &str, ci: usize) -> usize {
    let b = char_to_byte(text, ci);
    byte_to_char(text, text[..b].rfind('\n').map_or(0, |i| i + 1))
}

fn indent_of_line_at(text: &str, ci: usize) -> String {
    let b = char_to_byte(text, ci);
    let ls = text[..b].rfind('\n').map_or(0, |i| i + 1);
    text[ls..].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

fn char_at(text: &str, ci: usize) -> Option<char> {
    text.chars().nth(ci)
}

/// Bracket matching: the bracket right before the cursor (or else right after it) and
/// its partner, as char indices `(at_cursor, partner)`. Brackets in `%` comments and
/// escaped ones (`\{`, `\}`) don't count. Only the same kind is counted, so an
/// interval like `[0,1)` or `\left[ … \right)` doesn't throw off the other kinds.
pub fn matching_bracket(text: &str, cursor: usize) -> Option<(usize, usize)> {
    /// How far to look (in chars) on either side of the cursor.
    const WINDOW: usize = 20_000;
    let start = cursor.saturating_sub(WINDOW);
    let mut chars: Vec<char> = text.chars().skip(start).take(cursor - start + WINDOW).collect();
    let mut base = start;
    // Start at a line start, so comments on the first line are recognised.
    if start > 0 {
        if let Some(nl) = chars.iter().take(cursor - start).position(|&c| c == '\n') {
            chars.drain(..=nl);
            base += nl + 1;
        }
    }
    let cur = cursor.checked_sub(base)?;
    // Which chars are code (not escaped, not in a comment).
    let mut code = vec![true; chars.len()];
    let mut in_comment = false;
    let mut backslashes = 0usize;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            in_comment = false;
            code[i] = false;
            backslashes = 0;
            continue;
        }
        let escaped = backslashes % 2 == 1;
        if !in_comment && c == '%' && !escaped {
            in_comment = true;
        }
        code[i] = !in_comment && !escaped;
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
    }
    let pair = |c: char| match c {
        '(' => Some((')', true)),
        '[' => Some((']', true)),
        '{' => Some(('}', true)),
        ')' => Some(('(', false)),
        ']' => Some(('[', false)),
        '}' => Some(('{', false)),
        _ => None,
    };
    let at = [cur.checked_sub(1), Some(cur)].into_iter().flatten().find(|&i| i < chars.len() && code[i] && pair(chars[i]).is_some())?;
    let me = chars[at];
    let (other, forward) = pair(me)?;
    let mut depth = 0usize;
    let mut step = |i: usize| -> Option<bool> {
        if !code[i] {
            return None;
        }
        if chars[i] == me {
            depth += 1;
        } else if chars[i] == other {
            if depth == 0 {
                return Some(true);
            }
            depth -= 1;
        }
        None
    };
    let found = if forward { (at + 1..chars.len()).find(|&i| step(i) == Some(true)) } else { (0..at).rev().find(|&i| step(i) == Some(true)) };
    found.map(|i| (base + at, base + i))
}

/// Insert a snippet (with tab stops) replacing `range`.
pub fn insert_snippet(doc: &mut Document, range: Range<usize>, src: &str) {
    let indent = indent_of_line_at(&doc.text, range.start);
    let sn = completion::expand(src, &indent);
    doc.replace_chars(range.clone(), &sn.text);
    let base = range.start;
    let stops: Vec<Range<usize>> = sn.stops.iter().map(|r| r.start + base..r.end + base).collect();
    let end = base + sn.text.chars().count();
    if let Some(first) = stops.first().cloned() {
        doc.pending_select = Some(first);
        if stops.len() > 1 {
            doc.snippet = Some(SnippetSession { stops, current: 0 });
        } else {
            doc.snippet = None;
        }
    } else {
        doc.pending_select = Some(end..end);
        doc.snippet = None;
    }
    doc.after_edit();
}

/// Wrap the selection with pre/post (e.g. \textbf{ ... }).
pub fn wrap_selection(doc: &mut Document, sel: Range<usize>, pre: &str, post: &str) {
    let inner: String = doc.text.chars().skip(sel.start).take(sel.len()).collect();
    let new = format!("{pre}{inner}{post}");
    doc.replace_chars(sel.clone(), &new);
    let s = sel.start + pre.chars().count();
    doc.pending_select = Some(s..s + inner.chars().count());
    doc.after_edit();
}

/// Comment (`Some(true)`), uncomment (`Some(false)`) or toggle (`None`) all lines
/// touched by the selection (the line with the cursor when nothing is selected).
pub fn set_comment(doc: &mut Document, sel: Range<usize>, add: Option<bool>) {
    let first = doc.line_of_char(sel.start);
    let mut last = doc.line_of_char(sel.end);
    if sel.end > sel.start && doc.col_of_char(sel.end) == 0 && last > first {
        last -= 1;
    }
    let lines: Vec<String> = doc.text.split('\n').map(|s| s.to_string()).collect();
    let all_commented = (first..=last).all(|l| lines.get(l).is_none_or(|s| s.trim_start().starts_with('%') || s.trim().is_empty()));
    let uncomment = match add {
        Some(a) => !a,
        None => all_commented,
    };
    let mut out = Vec::with_capacity(lines.len());
    for (i, l) in lines.into_iter().enumerate() {
        if i >= first && i <= last && !l.trim().is_empty() {
            if uncomment {
                let ws: String = l.chars().take_while(|c| c.is_whitespace()).collect();
                let rest = &l[ws.len()..];
                let rest = rest.strip_prefix("% ").or_else(|| rest.strip_prefix('%')).unwrap_or(rest);
                out.push(format!("{ws}{rest}"));
            } else {
                let ws: String = l.chars().take_while(|c| c.is_whitespace()).collect();
                out.push(format!("{ws}% {}", &l[ws.len()..]));
            }
        } else {
            out.push(l);
        }
    }
    doc.text = out.join("\n");
    let s = doc.char_of_line(first);
    let total_lines = doc.text.split('\n').count();
    let e = if last + 1 < total_lines { doc.char_of_line(last + 1) - 1 } else { doc.text.chars().count() };
    doc.pending_select = Some(s..e);
    doc.after_edit();
}

fn wavy(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    let mut pts = Vec::new();
    let step = 2.0;
    let mut x = x0;
    let mut up = true;
    while x <= x1 {
        pts.push(Pos2::new(x, if up { y } else { y + 2.0 }));
        up = !up;
        x += step;
    }
    if pts.len() >= 2 {
        painter.add(Shape::line(pts, Stroke::new(1.0, color)));
    }
}

fn consume_key(ui: &egui::Ui, key: Key) -> bool {
    ui.input_mut(|i| i.consume_key(Modifiers::NONE, key))
}

impl Editor {
    pub fn forget(&mut self, doc_id: u64) {
        self.caches.remove(&doc_id);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, doc: &mut Document, ec: &EditorCtx) -> EditorOutput {
        let mut out = EditorOutput::default();
        let id = editor_id(doc.id);
        let cache = self.caches.entry(doc.id).or_default();
        let ctx = ui.ctx().clone();
        let has_focus = ctx.memory(|m| m.has_focus(id));
        let font = theme::mono(ec.font_size);

        // ---------- pending programmatic selection ----------
        if let Some(sel) = doc.pending_select.take() {
            set_cursor(&ctx, id, sel.clone());
            doc.pending_scroll = Some(sel.start);
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if doc.request_focus {
            doc.request_focus = false;
            ctx.memory_mut(|m| m.request_focus(id));
        }

        // ---------- pre-input handling (before TextEdit sees events) ----------
        // PageUp/PageDown (TextEdit ignores them): (direction, extend selection).
        let mut page_move: Option<(f32, bool)> = None;
        if has_focus {
            if !cache.compl.open {
                ui.input_mut(|i| {
                    i.events.retain(|e| match e {
                        Event::Key { key: k @ (Key::PageUp | Key::PageDown), pressed, modifiers, .. } if !modifiers.ctrl && !modifiers.alt => {
                            if *pressed {
                                page_move = Some((if *k == Key::PageDown { 1.0 } else { -1.0 }, modifiers.shift));
                            }
                            false
                        }
                        _ => true,
                    })
                });
            }
            self_handle_input(ui, doc, cache, ec, id);
        }

        // ---------- layout ----------
        let hl_key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            doc.text.hash(&mut h);
            ec.pal.dark.hash(&mut h);
            ec.is_bib.hash(&mut h);
            ec.font_size.to_bits().hash(&mut h);
            h.finish()
        };
        let line_count = doc.text.bytes().filter(|&b| b == b'\n').count() + 1;
        let digits = (line_count as f32).log10().floor() as usize + 1;
        let char_w = ec.font_size * 0.6;
        let gutter_w = (digits.max(2) as f32) * char_w + 28.0;
        let word_wrap = ec.word_wrap;
        let is_bib = ec.is_bib;

        let scroll_out = egui::ScrollArea::both()
            .id_salt(("ed-scroll", doc.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_h = ui.available_height();
                let avail_w = ui.available_width();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (gutter_rect, _) = ui.allocate_exact_size(Vec2::new(gutter_w, avail_h.max(10.0)), Sense::hover());
                    let bg_slot = ui.painter().add(Shape::Noop);

                    let pal = *ec.pal;
                    let font2 = font.clone();
                    let job_cache = &mut cache.job;
                    let key_cache = &mut cache.hl_key;
                    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| -> Arc<Galley> {
                        let wrap_w = if word_wrap { wrap } else { f32::INFINITY };
                        let need = job_cache.is_none() || *key_cache != hl_key;
                        if need {
                            *job_cache = Some(highlight::layout_job(buf.as_str(), font2.clone(), &pal, wrap_w, is_bib));
                            *key_cache = hl_key;
                        }
                        let mut job = job_cache.as_ref().unwrap().clone();
                        if job.text != buf.as_str() {
                            // Text changed during this frame's input handling: re-highlight.
                            job = highlight::layout_job(buf.as_str(), font2.clone(), &pal, wrap_w, is_bib);
                        }
                        job.wrap.max_width = wrap_w;
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    let te_width = if word_wrap { (avail_w - gutter_w - 8.0).max(50.0) } else { f32::INFINITY };
                    let output = TextEdit::multiline(&mut doc.text)
                        .id(id)
                        .font(font.clone())
                        .frame(egui::Frame::NONE)
                        .margin(Vec2::new(6.0, 6.0))
                        .lock_focus(true)
                        .desired_width(te_width)
                        .min_size(Vec2::new(if word_wrap { avail_w - gutter_w } else { 200.0 }, avail_h))
                        .layouter(&mut layouter)
                        .show(ui);

                    let galley = output.galley.clone();
                    let gpos = output.galley_pos;
                    let resp = output.response.response.clone();
                    let painter = ui.painter().clone();
                    let clip = ui.clip_rect();

                    // Drag-selecting past the edge of the view: scroll along (faster the further out).
                    if resp.dragged_by(egui::PointerButton::Primary) {
                        if let Some(p) = ctx.pointer_latest_pos() {
                            let edge = 12.0;
                            let speed = |out: f32| (out * 0.35).clamp(3.0, 60.0);
                            let mut d = Vec2::ZERO;
                            if p.y > clip.max.y - edge {
                                d.y = -speed(p.y - (clip.max.y - edge));
                            } else if p.y < clip.min.y + edge {
                                d.y = speed(clip.min.y + edge - p.y);
                            }
                            if !word_wrap {
                                if p.x > clip.max.x - edge {
                                    d.x = -speed(p.x - (clip.max.x - edge));
                                } else if p.x < gutter_rect.right() {
                                    d.x = speed(gutter_rect.right() - p.x);
                                }
                            }
                            if d != Vec2::ZERO {
                                ui.scroll_with_delta_animation(d, egui::style::ScrollAnimation::none());
                                ctx.request_repaint();
                            }
                        }
                    }

                    // cursor
                    let cursor = output.cursor_range.map(|r| (r.primary.index.0, r.secondary.index.0));
                    if let Some((p, s)) = cursor {
                        doc.cursor = p;
                        doc.selection = p.min(s)..p.max(s);
                    }

                    // visible char range
                    let vis_top = galley.cursor_from_pos((clip.min - gpos) + Vec2::new(0.0, -20.0)).index.0;
                    let vis_bot = galley.cursor_from_pos((clip.max - gpos) + Vec2::new(0.0, 20.0)).index.0;
                    let visible = |r: &Range<usize>| r.end >= vis_top && r.start <= vis_bot;

                    // background: current line, error lines, find matches
                    let mut bg = Vec::new();
                    let cur_rect = galley.pos_from_cursor(CCursor::new(doc.cursor)).translate(gpos.to_vec2());
                    if resp.has_focus() || has_focus {
                        bg.push(Shape::rect_filled(
                            Rect::from_x_y_ranges(gutter_rect.left()..=clip.right().max(gpos.x + galley.size().x), cur_rect.y_range()),
                            0.0,
                            ec.pal.current_line,
                        ));
                    }
                    // Line jumped to from the PDF (Ctrl+click): solid for 2 s, then fades out.
                    if let Some((line, t0)) = doc.flash_line {
                        let age = t0.elapsed().as_secs_f32();
                        if age < 3.0 {
                            let a = if age < 2.0 { 1.0 } else { 3.0 - age };
                            let start = doc.char_of_line(line);
                            let end = start + doc.text.chars().skip(start).take_while(|c| *c != '\n').count();
                            let ra = galley.pos_from_cursor(CCursor::new(start)).translate(gpos.to_vec2());
                            let rb = galley.pos_from_cursor(CCursor::new(end)).translate(gpos.to_vec2());
                            let rect = Rect::from_x_y_ranges(gutter_rect.left()..=clip.right().max(gpos.x + galley.size().x), ra.min.y..=rb.max.y);
                            bg.push(Shape::rect_filled(rect, 0.0, ec.pal.accent.gamma_multiply(0.22 * a)));
                            bg.push(Shape::rect_filled(
                                Rect::from_x_y_ranges(gutter_rect.left()..=gutter_rect.left() + 3.0, rect.y_range()),
                                0.0,
                                ec.pal.accent.gamma_multiply(a),
                            ));
                            ctx.request_repaint();
                        } else {
                            doc.flash_line = None;
                        }
                    }
                    // Bracket next to the cursor and its partner.
                    if (resp.has_focus() || has_focus) && doc.selection.is_empty() {
                        if let Some((a, b)) = matching_bracket(&doc.text, doc.cursor) {
                            for ci in [a, b] {
                                if !visible(&(ci..ci + 1)) {
                                    continue;
                                }
                                let r0 = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                                let r1 = galley.pos_from_cursor(CCursor::new(ci + 1)).translate(gpos.to_vec2());
                                let x1 = if (r0.min.y - r1.min.y).abs() < 1.0 && r1.min.x > r0.min.x { r1.min.x } else { r0.min.x + char_w };
                                let rect = Rect::from_x_y_ranges(r0.min.x - 0.5..=x1 + 0.5, r0.y_range());
                                bg.push(Shape::rect_filled(rect, 2.0, ec.pal.accent.gamma_multiply(0.22)));
                                bg.push(Shape::rect_stroke(rect, 2.0, egui::Stroke::new(1.0, ec.pal.accent.gamma_multiply(0.8)), egui::StrokeKind::Inside));
                            }
                        }
                    }
                    for (mi, m) in ec.find_matches.iter().enumerate() {
                        if !visible(m) {
                            continue;
                        }
                        let a = galley.pos_from_cursor(CCursor::new(m.start)).translate(gpos.to_vec2());
                        let b = galley.pos_from_cursor(CCursor::new(m.end)).translate(gpos.to_vec2());
                        if (a.min.y - b.min.y).abs() < 1.0 {
                            let col = if Some(mi) == ec.find_current { ec.pal.find_hl.gamma_multiply(2.2) } else { ec.pal.find_hl };
                            bg.push(Shape::rect_filled(Rect::from_min_max(a.min, Pos2::new(b.max.x.max(a.min.x + 2.0), a.max.y)), 2.0, col));
                        }
                    }

                    // gutter: line numbers + markers
                    let cur_line = doc.line_of_char(doc.cursor);
                    let mut logical = 0usize;
                    let mut new_line = true;
                    let num_font = theme::mono(ec.font_size * 0.86);
                    let mut mark_by_line: HashMap<usize, (Severity, Vec<&str>)> = HashMap::new();
                    for m in ec.marks {
                        let e = mark_by_line.entry(m.line).or_insert((m.severity, Vec::new()));
                        if m.severity < e.0 {
                            e.0 = m.severity;
                        }
                        e.1.push(&m.message);
                    }
                    for prow in &galley.rows {
                        let r = prow.rect().translate(gpos.to_vec2());
                        if new_line && r.max.y >= clip.min.y && r.min.y <= clip.max.y {
                            let active = logical == cur_line;
                            let color = if active { ec.pal.gutter_fg_active } else { ec.pal.gutter_fg };
                            painter.text(
                                Pos2::new(gutter_rect.right() - 10.0, r.center().y),
                                egui::Align2::RIGHT_CENTER,
                                format!("{}", logical + 1),
                                num_font.clone(),
                                color,
                            );
                            if let Some((sev, msgs)) = mark_by_line.get(&logical) {
                                let col = match sev {
                                    Severity::Error => ec.pal.error,
                                    Severity::Warning => ec.pal.warning,
                                    Severity::BadBox => ec.pal.weak,
                                };
                                let c = Pos2::new(gutter_rect.left() + 8.0, r.center().y);
                                painter.circle_filled(c, 3.5, col);
                                if *sev != Severity::BadBox {
                                    bg.push(Shape::rect_filled(
                                        Rect::from_x_y_ranges(gutter_rect.right()..=clip.right(), r.y_range()),
                                        0.0,
                                        col.gamma_multiply(0.08),
                                    ));
                                }
                                let hr = Rect::from_center_size(c, Vec2::splat(14.0));
                                let tip = msgs.join("\n");
                                ui.interact(hr, id.with(("mark", logical)), Sense::hover()).on_hover_text(tip);
                            }
                        }
                        if new_line {
                            logical += 1;
                        }
                        new_line = prow.ends_with_newline;
                        if r.min.y > clip.max.y {
                            break;
                        }
                    }
                    // Line-number hidden after break: fine.
                    painter.set(bg_slot, Shape::Vec(bg));

                    // spell squiggles
                    if ec.lang != SpellLang::Off {
                        for r in &doc.spell_errors {
                            if !visible(r) {
                                continue;
                            }
                            let a = galley.pos_from_cursor(CCursor::new(r.start)).translate(gpos.to_vec2());
                            let b = galley.pos_from_cursor(CCursor::new(r.end)).translate(gpos.to_vec2());
                            if (a.min.y - b.min.y).abs() < 1.0 && b.min.x > a.min.x {
                                wavy(&painter, a.min.x, b.min.x, a.max.y - 2.0, ec.pal.error);
                            }
                        }
                    }

                    // PageUp/PageDown: move the cursor one screen (minus two lines) and
                    // scroll the view along by the same amount.
                    if let Some((dir, extend)) = page_move {
                        let row_h = ec.font_size * 1.3;
                        let step = (clip.height() - 2.0 * row_h).max(row_h);
                        let target = cur_rect.center() + Vec2::new(0.0, dir * step);
                        let ci = galley.cursor_from_pos(target - gpos).index.0;
                        let anchor = if extend {
                            egui::text_edit::TextEditState::load(&ctx, id).and_then(|s| s.cursor.char_range()).map(|r| r.secondary.index.0).unwrap_or(doc.cursor)
                        } else {
                            ci
                        };
                        set_cursor(&ctx, id, anchor..ci);
                        doc.cursor = ci;
                        doc.selection = anchor.min(ci)..anchor.max(ci);
                        ui.scroll_with_delta_animation(Vec2::new(0.0, -dir * step), egui::style::ScrollAnimation::none());
                        ctx.request_repaint();
                    }

                    // scroll to pending position
                    if let Some(ci) = doc.pending_scroll.take() {
                        let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                        ui.scroll_to_rect(r.expand2(Vec2::new(40.0, 60.0)), Some(Align::Center));
                    }

                    // Ctrl+click: forward search
                    if resp.clicked() && ui.input(|i| i.modifiers.command) {
                        if let Some(p) = resp.interact_pointer_pos() {
                            let ci = galley.cursor_from_pos(p - gpos).index.0;
                            out.forward_sync = Some((doc.line_of_char(ci), doc.col_of_char(ci)));
                        }
                    }

                    // context menu (spelling)
                    if resp.secondary_clicked() {
                        cache.ctx_word = None;
                        if let Some(p) = resp.interact_pointer_pos() {
                            let ci = galley.cursor_from_pos(p - gpos).index.0;
                            if let Some(r) = doc.spell_errors.iter().find(|r| r.start <= ci && ci <= r.end).cloned() {
                                let w: String = doc.text.chars().skip(r.start).take(r.len()).collect();
                                let sugg = ec.spell.dicts.read().map(|d| d.suggest(ec.lang, &w)).unwrap_or_default();
                                cache.ctx_word = Some((r, w, sugg));
                            }
                        }
                    }
                    let mut replace: Option<(Range<usize>, String)> = None;
                    resp.context_menu(|ui| {
                        if let Some((r, w, sugg)) = &cache.ctx_word {
                            ui.label(egui::RichText::new(format!("“{w}”")).strong());
                            if sugg.is_empty() {
                                ui.label(egui::RichText::new("Geen suggesties").weak());
                            }
                            for s in sugg {
                                if ui.button(s).clicked() {
                                    replace = Some((r.clone(), s.clone()));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Toevoegen aan woordenboek").clicked() {
                                ec.spell.add_user_word(w);
                                out.spell_changed = true;
                                ui.close();
                            }
                            if ui.button("Negeren (deze sessie)").clicked() {
                                ec.spell.ignore_word(w);
                                out.spell_changed = true;
                                ui.close();
                            }
                            ui.separator();
                        }
                        if ui.button("Toon in PDF  (Ctrl+J)").clicked() {
                            out.forward_sync = Some((doc.line_of_char(doc.cursor), doc.col_of_char(doc.cursor)));
                            ui.close();
                        }
                        ui.separator();
                        if ui.add(egui::Button::new("Commentaar toevoegen").shortcut_text("Ctrl+T")).clicked() {
                            out.comment = Some(Some(true));
                            ui.close();
                        }
                        if ui.add(egui::Button::new("Commentaar verwijderen").shortcut_text("Ctrl+U")).clicked() {
                            out.comment = Some(Some(false));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Knippen").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestCut);
                            ui.close();
                        }
                        if ui.button("Kopiëren").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                            ui.close();
                        }
                        if ui.button("Plakken").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                            ui.close();
                        }
                    });
                    if let Some((r, s)) = replace {
                        doc.replace_chars(r.clone(), &s);
                        let e = r.start + s.chars().count();
                        doc.pending_select = Some(e..e);
                        doc.spell_errors.retain(|x| x != &r);
                    }

                    (resp, cur_rect)
                })
                .inner
            });
        let (resp, cur_rect) = scroll_out.inner;
        let changed = doc.after_edit();

        // ---------- autocomplete ----------
        let focused = resp.has_focus();
        if !focused || !ec.autocomplete {
            cache.compl.open = false;
        } else if changed || cache.compl.open || doc.cursor != cache.last_cursor {
            let mut opened = false;
            if changed || cache.compl.open {
                let found = if ec.is_bib { completion::bib_context_at(&doc.text, doc.cursor) } else { None }.or_else(|| completion::context_at(&doc.text, doc.cursor));
                if let Some((cctx, range, prefix)) = found {
                    let ok_len = !matches!(cctx, Context::Command | Context::BibEntry) || prefix.chars().count() >= 2;
                    if ok_len && cache.compl.dismissed_at != Some(range.start) {
                        let items = candidates(&cctx, &prefix, ec);
                        if !items.is_empty() && !(items.len() == 1 && items[0].label == prefix && cctx == Context::Command) {
                            if cache.compl.range.start != range.start || cache.compl.ctx.as_ref() != Some(&cctx) {
                                cache.compl.sel = 0;
                            }
                            cache.compl.sel = cache.compl.sel.min(items.len() - 1);
                            cache.compl.items = items;
                            cache.compl.ctx = Some(cctx);
                            cache.compl.range = range;
                            opened = true;
                        }
                    }
                } else {
                    cache.compl.dismissed_at = None;
                }
            }
            if opened && !cache.compl.open {
                ctx.request_repaint();
            }
            cache.compl.open = opened;
        }
        cache.last_cursor = doc.cursor;

        if cache.compl.open {
            let screen = ctx.content_rect();
            let below = cur_rect.bottom() + 280.0 < screen.bottom();
            let (pos, pivot) = if below {
                (cur_rect.left_bottom() + Vec2::new(-4.0, 2.0), egui::Align2::LEFT_TOP)
            } else {
                (cur_rect.left_top() + Vec2::new(-4.0, -2.0), egui::Align2::LEFT_BOTTOM)
            };
            let mut clicked = None;
            egui::Area::new(id.with("completion"))
                .order(Order::Foreground)
                .pivot(pivot)
                .fixed_pos(pos)
                .constrain(true)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).inner_margin(4.0).show(ui, |ui| {
                        ui.set_min_width(280.0);
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            for (i, it) in cache.compl.items.iter().enumerate() {
                                let selected = i == cache.compl.sel;
                                let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(280.0), 22.0), Sense::click());
                                if selected {
                                    ui.painter().rect_filled(rect, 4.0, ec.pal.accent.gamma_multiply(0.3));
                                    r.scroll_to_me(None);
                                } else if r.hovered() {
                                    ui.painter().rect_filled(rect, 4.0, ec.pal.accent.gamma_multiply(0.12));
                                }
                                ui.painter().text(rect.left_center() + Vec2::new(8.0, 0.0), egui::Align2::LEFT_CENTER, &it.label, theme::mono(13.0), ec.pal.text);
                                if !it.detail.is_empty() {
                                    let mut d = it.detail.clone();
                                    if d.chars().count() > 34 {
                                        d = d.chars().take(33).collect::<String>() + "…";
                                    }
                                    ui.painter().text(rect.right_center() - Vec2::new(8.0, 0.0), egui::Align2::RIGHT_CENTER, d, egui::FontId::proportional(12.0), ec.pal.weak);
                                }
                                if r.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                    });
                });
            if let Some(i) = clicked {
                cache.compl.sel = i;
                accept_completion(doc, cache);
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        out
    }
}

fn candidates(cctx: &Context, prefix: &str, ec: &EditorCtx) -> Vec<Item> {
    let mk = |label: &str, detail: &str| Item { label: label.to_string(), detail: detail.to_string(), insert: label.to_string() };
    match cctx {
        Context::Command => completion::rank(completion::command_items(), prefix, 40),
        Context::Env => completion::rank(completion::env_items(), prefix, 40),
        Context::Ref => completion::rank(ec.labels.iter().map(|l| mk(l, "label")), prefix, 60),
        Context::Cite => completion::rank(ec.bib.iter().map(|(k, t)| mk(k, t)), prefix, 60),
        Context::Package => completion::rank(completion::PACKAGES.iter().map(|p| mk(p, "")), prefix, 40),
        Context::File => completion::rank(ec.files.iter().map(|f| mk(f, "")), prefix, 60),
        Context::BibEntry => completion::rank(completion::bib_entry_items(), prefix, 20),
    }
}

fn accept_completion(doc: &mut Document, cache: &mut DocCache) {
    let Some(item) = cache.compl.items.get(cache.compl.sel).cloned() else { return };
    let Some(cctx) = cache.compl.ctx.clone() else { return };
    let range = cache.compl.range.clone();
    cache.compl.open = false;
    match cctx {
        Context::Command | Context::BibEntry => insert_snippet(doc, range, &item.insert),
        Context::Env => {
            // Was it \begin{ or \end{ ?
            let b = char_to_byte(&doc.text, range.start);
            let before = &doc.text[..b];
            let is_begin = before.trim_end_matches(|c: char| c != '{').ends_with("\\begin{");
            let mut r = range.clone();
            if char_at(&doc.text, r.end) == Some('}') {
                r.end += 1;
            }
            if is_begin {
                let src = format!("{}}}\n{}\n\\end{{{}}}", item.label, item.insert, item.label);
                insert_snippet(doc, r, &src);
            } else {
                insert_snippet(doc, r, &format!("{}}}$0", item.label));
            }
        }
        _ => {
            let mut r = range.clone();
            let has_close = char_at(&doc.text, r.end) == Some('}');
            if has_close && cctx != Context::Cite {
                r.end += 1;
            }
            let ins = if cctx == Context::Cite { item.label.clone() } else { format!("{}}}", item.label) };
            insert_snippet(doc, r, &format!("{}$0", ins.replace('$', "\\$")));
            if cctx == Context::Cite && has_close {
                // jump over the closing brace
                if let Some(s) = doc.pending_select.clone() {
                    doc.pending_select = Some(s.start + 1..s.end + 1);
                }
            }
        }
    }
    cache.compl.dismissed_at = None;
}

/// Handles completion keys, snippet Tab, bracket auto-close and Enter before the TextEdit.
fn self_handle_input(ui: &egui::Ui, doc: &mut Document, cache: &mut DocCache, ec: &EditorCtx, id: Id) {
    let ctx = ui.ctx().clone();

    // Completion popup keys
    if cache.compl.open {
        let n = cache.compl.items.len().max(1);
        if consume_key(ui, Key::ArrowDown) {
            cache.compl.sel = (cache.compl.sel + 1) % n;
        }
        if consume_key(ui, Key::ArrowUp) {
            cache.compl.sel = (cache.compl.sel + n - 1) % n;
        }
        if consume_key(ui, Key::Escape) {
            cache.compl.open = false;
            cache.compl.dismissed_at = Some(cache.compl.range.start);
        }
        if consume_key(ui, Key::Enter) || consume_key(ui, Key::Tab) {
            accept_completion(doc, cache);
            if let Some(sel) = doc.pending_select.take() {
                set_cursor(&ctx, id, sel);
            }
            return;
        }
    }

    // Snippet tab stops
    if let Some(sn) = &mut doc.snippet {
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            doc.snippet = None;
        } else if consume_key(ui, Key::Tab) {
            sn.current += 1;
            if let Some(r) = sn.stops.get(sn.current).cloned() {
                set_cursor(&ctx, id, r);
                if sn.current + 1 >= sn.stops.len() {
                    doc.snippet = None;
                }
            } else {
                doc.snippet = None;
            }
            return;
        }
    }

    let st = egui::text_edit::TextEditState::load(&ctx, id);
    let Some(range) = st.and_then(|s| s.cursor.char_range()) else { return };
    let mut sel = {
        let a = range.primary.index.0;
        let b = range.secondary.index.0;
        a.min(b)..a.max(b)
    };

    // Look at this frame's events.
    let events: Vec<Event> = ui.input(|i| i.events.clone());
    let special = |e: &Event| match e {
        Event::Text(t) => ec.auto_close && matches!(t.as_str(), "{" | "[" | "(" | "$" | "}" | "]" | ")"),
        Event::Key { key: Key::Enter, pressed: true, modifiers, .. } => modifiers.is_none(),
        Event::Key { key: Key::Backspace, pressed: true, modifiers, .. } => ec.auto_close && modifiers.is_none(),
        _ => false,
    };
    if !events.iter().any(special) {
        return;
    }

    let mut handled_any = false;
    let mut keep = Vec::with_capacity(events.len());
    for e in events {
        match &e {
            Event::Text(t) => {
                let t = t.clone();
                handled_any = true;
                let next = char_at(&doc.text, sel.end);
                let prev = if sel.start > 0 { char_at(&doc.text, sel.start - 1) } else { None };
                let next_ok = next.is_none_or(|c| c.is_whitespace() || ")]}$,.;:".contains(c));
                let pair = |o: &str| match o {
                    "{" => Some("}"),
                    "[" => Some("]"),
                    "(" => Some(")"),
                    "$" => Some("$"),
                    _ => None,
                };
                if ec.auto_close && sel.is_empty() && matches!(t.as_str(), "}" | "]" | ")" | "$") && next.map(|c| c.to_string()) == Some(t.clone()) && prev != Some('\\') {
                    // Type over the closing char.
                    sel = sel.end + 1..sel.end + 1;
                } else if ec.auto_close && pair(&t).is_some() && prev != Some('\\') && (!sel.is_empty() || next_ok) && !(t == "$" && prev == Some('$')) {
                    let close = pair(&t).unwrap();
                    let inner: String = doc.text.chars().skip(sel.start).take(sel.len()).collect();
                    let ins = format!("{t}{inner}{close}");
                    doc.replace_chars(sel.clone(), &ins);
                    let s = sel.start + 1;
                    sel = if inner.is_empty() { s..s } else { s..s + inner.chars().count() };
                } else {
                    doc.replace_chars(sel.clone(), &t);
                    let s = sel.start + t.chars().count();
                    sel = s..s;
                }
            }
            Event::Key { key: Key::Backspace, pressed: true, modifiers, .. } if modifiers.is_none() && ec.auto_close && sel.is_empty() && sel.start > 0 => {
                let prev = char_at(&doc.text, sel.start - 1);
                let next = char_at(&doc.text, sel.start);
                let is_pair = matches!((prev, next), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')) | (Some('$'), Some('$')));
                if is_pair {
                    handled_any = true;
                    doc.replace_chars(sel.start - 1..sel.start + 1, "");
                    sel = sel.start - 1..sel.start - 1;
                } else if handled_any {
                    // keep ordering consistent: do a normal backspace ourselves
                    doc.replace_chars(sel.start - 1..sel.start, "");
                    sel = sel.start - 1..sel.start - 1;
                } else {
                    keep.push(e);
                }
            }
            Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.is_none() => {
                handled_any = true;
                let indent = indent_of_line_at(&doc.text, sel.start);
                let ls = line_start_char(&doc.text, sel.start);
                let line_before: String = doc.text.chars().skip(ls).take(sel.start - ls).collect();
                let mut ins = format!("\n{indent}");
                let mut cursor_off = ins.chars().count();
                if let Some(env) = begin_env_at_end(&line_before) {
                    let begins = doc.text.matches(&format!("\\begin{{{env}}}")).count();
                    let ends = doc.text.matches(&format!("\\end{{{env}}}")).count();
                    if begins > ends {
                        ins = format!("\n{indent}\t\n{indent}\\end{{{env}}}");
                        cursor_off = 1 + indent.chars().count() + 1;
                    } else {
                        ins.push('\t');
                        cursor_off += 1;
                    }
                }
                doc.replace_chars(sel.clone(), &ins);
                let s = sel.start + cursor_off;
                sel = s..s;
            }
            _ => keep.push(e),
        }
    }
    if handled_any {
        ui.input_mut(|i| i.events = keep);
        set_cursor(&ctx, id, sel);
    }
}

/// If the line (before the cursor) ends with \begin{env}[...]{...}, return env.
fn begin_env_at_end(line: &str) -> Option<String> {
    let p = line.rfind("\\begin{")?;
    let rest = &line[p + 7..];
    let close = rest.find('}')?;
    let env = rest[..close].to_string();
    let tail = rest[close + 1..].trim();
    // allow trailing [opts] / {args}
    let ok = tail.is_empty() || tail.starts_with('[') || tail.starts_with('{');
    if ok && !env.is_empty() && env != "document" {
        Some(env)
    } else if env == "document" && tail.is_empty() {
        Some(env)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_env() {
        assert_eq!(begin_env_at_end("  \\begin{itemize}"), Some("itemize".into()));
        assert_eq!(begin_env_at_end("\\begin{figure}[htbp]"), Some("figure".into()));
        assert_eq!(begin_env_at_end("\\begin{tabular}{cc}"), Some("tabular".into()));
        assert_eq!(begin_env_at_end("\\begin{x} text"), None);
    }

    #[test]
    fn bracket_matching() {
        let t = "\\frac{a}{b(c)}";
        // Cursor right after `{` (index 5) or right before it.
        assert_eq!(matching_bracket(t, 6), Some((5, 7)));
        assert_eq!(matching_bracket(t, 5), Some((5, 7)));
        // After a closing brace: back to its partner, nested ones skipped.
        assert_eq!(matching_bracket(t, 14), Some((13, 8)));
        assert_eq!(matching_bracket(t, 11), Some((10, 12)));
        // Bracket before the cursor wins over the one after it.
        assert_eq!(matching_bracket(t, 8), Some((7, 5)));
        // Not next to a bracket.
        assert_eq!(matching_bracket(t, 2), None);
        // Escaped braces and comments are ignored; `\\{` is a line break + a real brace.
        let t = "{ \\} % }\n}";
        assert_eq!(matching_bracket(t, 1), Some((0, 9)));
        assert_eq!(matching_bracket(t, 4), None);
        assert_eq!(matching_bracket("\\\\{x}", 3), Some((2, 4)));
        // Only the same kind counts: `[0,1)` doesn't break the braces around it.
        let t = "{[0,1)}";
        assert_eq!(matching_bracket(t, 1), Some((0, 6)));
        assert_eq!(matching_bracket(t, 2), None); // `[` without `]`
        // Unmatched: nothing.
        assert_eq!(matching_bracket("{ a", 1), None);
        // Multi-byte text before the brackets: char indices.
        let t = "é ü {x}";
        assert_eq!(matching_bracket(t, 5), Some((4, 6)));
        // Far apart and with a long text before (window starts mid-text at a line start).
        let mut long = "% {\n".repeat(10_000);
        let open = long.chars().count();
        long.push_str("{\n");
        long.push_str(&"x\n".repeat(5_000));
        long.push('}');
        let close = long.chars().count() - 1;
        assert_eq!(matching_bracket(&long, open + 1), Some((open, close)));
        assert_eq!(matching_bracket(&long, close + 1), Some((close, open)));
    }

    #[test]
    fn comment_toggle() {
        let mut d = Document::new_untitled("a\n  b\nc".into());
        d.after_edit();
        set_comment(&mut d, 0..4, None);
        assert_eq!(d.text, "% a\n  % b\nc");
        set_comment(&mut d, 0..6, None);
        assert_eq!(d.text, "a\n  b\nc");
        // Mixed selection: "add" comments every line, "remove" only strips existing ones.
        let mut d = Document::new_untitled("% a\nb\n%c".into());
        d.after_edit();
        set_comment(&mut d, 0..8, Some(true));
        assert_eq!(d.text, "% % a\n% b\n% %c");
        set_comment(&mut d, 0..14, Some(false));
        assert_eq!(d.text, "% a\nb\n%c");
        set_comment(&mut d, 0..8, Some(false));
        assert_eq!(d.text, "a\nb\nc");
    }
}
