//! Colors and egui styling.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};


#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub editor_bg: Color32,
    pub gutter_fg: Color32,
    pub gutter_fg_active: Color32,
    pub current_line: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub command: Color32,
    pub section: Color32,
    pub env: Color32,
    pub math: Color32,
    pub comment: Color32,
    pub bracket: Color32,
    pub arg: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub ok: Color32,
    pub busy: Color32,
    pub find_hl: Color32,
    pub pdf_bg: Color32,
}

impl Palette {
    pub fn get(dark: bool) -> Self {
        match dark {
            true => Self {
                dark: true,
                bg: Color32::from_rgb(0x17, 0x19, 0x1e),
                panel: Color32::from_rgb(0x1e, 0x21, 0x27),
                editor_bg: Color32::from_rgb(0x1a, 0x1c, 0x22),
                // Contrast against panel/editor bg (WCAG): text ≈ 14:1, weak ≈ 7:1,
                // comment/gutter ≈ 4.8:1, syntax colors ≥ 7:1.
                gutter_fg: Color32::from_rgb(0x76, 0x7f, 0x92),
                gutter_fg_active: Color32::from_rgb(0xd0, 0xd6, 0xe0),
                current_line: Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                text: Color32::from_rgb(0xe6, 0xe9, 0xef),
                weak: Color32::from_rgb(0xa8, 0xb0, 0xbf),
                accent: Color32::from_rgb(0x7d, 0xa8, 0xff),
                command: Color32::from_rgb(0x8c, 0xb6, 0xff),
                section: Color32::from_rgb(0xf5, 0xbf, 0x7a),
                env: Color32::from_rgb(0xd2, 0xa2, 0xfa),
                math: Color32::from_rgb(0x7d, 0xdc, 0xb0),
                comment: Color32::from_rgb(0x8a, 0x94, 0xa6),
                bracket: Color32::from_rgb(0xec, 0xcb, 0x8a),
                arg: Color32::from_rgb(0xf0, 0xa6, 0x9f),
                error: Color32::from_rgb(0xff, 0x7a, 0x7a),
                warning: Color32::from_rgb(0xff, 0xc0, 0x5e),
                ok: Color32::from_rgb(0x5c, 0xd9, 0x96),
                busy: Color32::from_rgb(0x7d, 0xa8, 0xff),
                find_hl: Color32::from_rgba_unmultiplied(255, 200, 60, 50),
                pdf_bg: Color32::from_rgb(0x2a, 0x2d, 0x35),
            },
            false => Self {
                dark: false,
                bg: Color32::from_rgb(0xf3, 0xf4, 0xf7),
                panel: Color32::from_rgb(0xfa, 0xfa, 0xfc),
                editor_bg: Color32::from_rgb(0xff, 0xff, 0xff),
                gutter_fg: Color32::from_rgb(0xb0, 0xb6, 0xc2),
                gutter_fg_active: Color32::from_rgb(0x40, 0x46, 0x52),
                current_line: Color32::from_rgba_unmultiplied(0, 40, 120, 10),
                text: Color32::from_rgb(0x24, 0x29, 0x33),
                weak: Color32::from_rgb(0x6b, 0x72, 0x80),
                accent: Color32::from_rgb(0x2f, 0x6f, 0xeb),
                command: Color32::from_rgb(0x1f, 0x5f, 0xd6),
                section: Color32::from_rgb(0xb3, 0x5c, 0x00),
                env: Color32::from_rgb(0x86, 0x3c, 0xc9),
                math: Color32::from_rgb(0x0b, 0x8a, 0x5a),
                comment: Color32::from_rgb(0x8a, 0x93, 0xa3),
                bracket: Color32::from_rgb(0x9a, 0x6b, 0x00),
                arg: Color32::from_rgb(0xc2, 0x41, 0x3a),
                error: Color32::from_rgb(0xdc, 0x26, 0x26),
                warning: Color32::from_rgb(0xd9, 0x7b, 0x00),
                ok: Color32::from_rgb(0x16, 0xa3, 0x4a),
                busy: Color32::from_rgb(0x2f, 0x6f, 0xeb),
                find_hl: Color32::from_rgba_unmultiplied(255, 190, 0, 70),
                pdf_bg: Color32::from_rgb(0xe4, 0xe6, 0xeb),
            },
        }
    }
}

/// WCAG 2 contrast ratio between two opaque colors.
#[cfg(test)]
fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let ch = |v: u8| {
            let s = v as f32 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (x, y) = (lum(a) + 0.05, lum(b) + 0.05);
    x.max(y) / x.min(y)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dark_theme_is_readable() {
        let p = Palette::get(true);
        for bg in [p.panel, p.editor_bg, p.bg] {
            assert!(contrast(p.text, bg) >= 12.0);
            assert!(contrast(p.weak, bg) >= 7.0, "weak {}", contrast(p.weak, bg));
            for c in [p.command, p.section, p.env, p.math, p.bracket, p.arg, p.error, p.warning] {
                assert!(contrast(c, bg) >= 6.0, "{c:?} {}", contrast(c, bg));
            }
            assert!(contrast(p.comment, bg) >= 4.5, "comment {}", contrast(p.comment, bg));
            assert!(contrast(p.gutter_fg, bg) >= 4.0, "gutter {}", contrast(p.gutter_fg, bg));
        }
    }
}

pub const MONO: &str = "mono";

pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf"))),
    );
    fonts.font_data.insert(
        "jbmono".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"))),
    );
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    // Hack covers geometric shapes (◨ ◧ ▭ ▾ ▸) that Inter lacks.
    fonts.families.entry(FontFamily::Proportional).or_default().push("Hack".into());
    // Math symbols that neither Inter nor egui's fonts have (ℝ ℕ ℏ ≪ ⊥ ∮ …): use the
    // symbol fonts every Windows installation ships, if present.
    let windir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    for (name, file, index) in [("segoe-symbol", "seguisym.ttf", 0u32), ("cambria-math", "cambria.ttc", 1u32)] {
        if let Ok(bytes) = std::fs::read(windir.join("Fonts").join(file)) {
            let mut data = egui::FontData::from_owned(bytes);
            data.index = index;
            fonts.font_data.insert(name.into(), std::sync::Arc::new(data));
            fonts.families.entry(FontFamily::Proportional).or_default().push(name.into());
        }
    }
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "jbmono".into());
    // Fallbacks (symbols/emoji) from the default proportional list.
    let mut mono = vec!["jbmono".to_string()];
    mono.extend(fonts.families[&FontFamily::Proportional].iter().filter(|n| *n != "inter").cloned());
    fonts.families.insert(FontFamily::Name(MONO.into()), mono);
    fonts
}

#[cfg(test)]
mod font_tests {
    use super::*;
    /// Every glyph of the symbol panel must exist in the proportional fallback chain.
    #[test]
    fn symbol_glyphs_present() {
        let ctx = egui::Context::default();
        ctx.set_fonts(font_definitions());
        let mut missing = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.ctx().fonts_mut(|f| {
                for (_, syms) in crate::symbols::GROUPS {
                    for (g, cmd) in *syms {
                        for c in g.chars() {
                            if !f.has_glyph(&FontId::proportional(16.0), c) {
                                missing.push(format!("{g} ({cmd}) U+{:04X}", c as u32));
                            }
                        }
                    }
                }
            });
        });
        out.textures_delta.clear();
        assert!(missing.is_empty(), "missing glyphs: {missing:#?}");
    }
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MONO.into()))
}

/// `follow_system`: the user chose "Systeem" (egui then follows Windows itself).
pub fn apply(ctx: &egui::Context, p: &Palette, follow_system: bool) {
    let mut visuals = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = p.panel;
    visuals.window_fill = p.panel;
    visuals.extreme_bg_color = p.editor_bg;
    visuals.faint_bg_color = p.bg;
    visuals.override_text_color = Some(p.text);
    // `.weak()` text would otherwise be text × 0.6 alpha, which is too dim on dark.
    visuals.weak_text_color = Some(p.weak);
    visuals.selection.bg_fill = p.accent.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.hyperlink_color = p.accent;
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    let r = CornerRadius::same(6);
    visuals.widgets.noninteractive.corner_radius = r;
    visuals.widgets.inactive.corner_radius = r;
    visuals.widgets.hovered.corner_radius = r;
    visuals.widgets.active.corner_radius = r;
    visuals.widgets.open.corner_radius = r;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, if p.dark { Color32::from_gray(40) } else { Color32::from_gray(222) });
    // egui keeps a dark and a light style and picks one itself (following the OS
    // by default). Folio used to style only the current one, so when Windows'
    // theme arrived just after startup egui switched to its own default colors
    // under Folio's panels: the "glitched" mix on first start. Now both slots get
    // our visuals. An explicit choice is pinned; "Systeem" keeps following the OS
    // (pinning would also force the window's title bar, which then reports that
    // theme back as the system theme).
    ctx.options_mut(|o| {
        o.theme_preference = match (follow_system, p.dark) {
            (true, _) => egui::ThemePreference::System,
            (false, true) => egui::ThemePreference::Dark,
            (false, false) => egui::ThemePreference::Light,
        }
    });
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(18.0));
        s.text_styles.insert(TextStyle::Monospace, mono(13.0));
    });
}
