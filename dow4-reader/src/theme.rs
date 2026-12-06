//! Faction themes for the overlay. One original palette + Windows/Office system
//! font set per playable faction (KingArt.BattleLib.Config.Faction:
//! SpaceMarine, Ork, Necron, AdeptusMechanicus, ImperialGuard), plus the
//! neutral "Imperial" look used outside battles. No game assets are extracted
//! or reused. The active theme is picked from the local player's faction
//! (or a `theme` command override) on the render thread.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use hudhook::imgui::{Context, FontConfig, FontGlyphRanges, FontId, FontSource, Style, StyleColor};

pub type Rgba = [f32; 4];

const fn hex(rgb: u32) -> Rgba {
    [((rgb >> 16) & 0xFF) as f32 / 255.0, ((rgb >> 8) & 0xFF) as f32 / 255.0, (rgb & 0xFF) as f32 / 255.0, 1.0]
}

pub const fn with_alpha(c: Rgba, a: f32) -> Rgba {
    [c[0], c[1], c[2], a]
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Command/key name (`theme ork`).
    pub key: &'static str,
    /// Value of KingArt.BattleLib.Config.Faction this theme belongs to (None = neutral).
    pub faction: Option<&'static str>,
    /// Banner caption (left) and title (centre).
    pub caption: &'static str,
    pub title: &'static str,
    pub bg: Rgba,
    pub panel: Rgba,
    pub frame: Rgba,
    pub frame_hi: Rgba,
    pub frame_act: Rgba,
    /// Borders, separators, rivets.
    pub trim: Rgba,
    /// Headings, nav marker, corner brackets, banner title.
    pub accent: Rgba,
    /// Inactive title bar, selected rows, banner edge.
    pub header_dark: Rgba,
    /// Active title bar, buttons, gauge fill, banner centre.
    pub header: Rgba,
    pub header_hi: Rgba,
    pub header_act: Rgba,
    pub text: Rgba,
    pub dim: Rgba,
    /// Live values / readouts.
    pub value: Rgba,
    pub warn: Rgba,
    /// Font files tried in order (Windows\Fonts). Body text is always Consolas.
    pub heading_fonts: &'static [&'static str],
    pub banner_fonts: &'static [&'static str],
}

/// Neutral grimdark: iron, brass, crimson, parchment.
const IMPERIAL: Palette = Palette {
    key: "imperial",
    faction: None,
    caption: "DAWN OF WAR IV",
    title: "Auspex",
    bg: hex(0x121010),
    panel: hex(0x1C1816),
    frame: hex(0x2A2420),
    frame_hi: hex(0x3A2F28),
    frame_act: hex(0x4A3A2E),
    trim: hex(0xB08D57),
    accent: hex(0xD9B44A),
    header_dark: hex(0x4A0E0E),
    header: hex(0x8B1A1A),
    header_hi: hex(0xA52424),
    header_act: hex(0xA82820),
    text: hex(0xE8DCC0),
    dim: hex(0xA89B82),
    value: hex(0x86E08F),
    warn: hex(0xF0705F),
    heading_fonts: &["ENGR.TTF", "palab.ttf", "georgiab.ttf"],
    banner_fonts: &["OLDENGL.TTF", "palab.ttf", "georgiab.ttf"],
};

/// Adeptus Astartes: deep blue ceramite, gold aquila trim, white text.
const SPACE_MARINE: Palette = Palette {
    key: "spacemarine",
    faction: Some("SpaceMarine"),
    caption: "ADEPTUS ASTARTES",
    title: "Auspex",
    bg: hex(0x0E1118),
    panel: hex(0x151A24),
    frame: hex(0x1E2635),
    frame_hi: hex(0x283247),
    frame_act: hex(0x323F59),
    trim: hex(0xB89B5E),
    accent: hex(0xE0BC52),
    header_dark: hex(0x13254A),
    header: hex(0x1C3A74),
    header_hi: hex(0x234688),
    header_act: hex(0x284F96),
    text: hex(0xE8EBF2),
    dim: hex(0x9EA8BC),
    value: hex(0x86CBFF),
    warn: hex(0xF27466),
    heading_fonts: &["CASTELAR.TTF", "ENGR.TTF", "palab.ttf"],
    banner_fonts: &["OLDENGL.TTF", "CASTELAR.TTF", "palab.ttf"],
};

/// Orks: rusted scrap, ork-hide green, glyph yellow, crude block letters.
const ORK: Palette = Palette {
    key: "ork",
    faction: Some("Ork"),
    caption: "ORK WARBAND",
    title: "WAAAGH!",
    bg: hex(0x14130B),
    panel: hex(0x1C1B10),
    frame: hex(0x2A2817),
    frame_hi: hex(0x38351E),
    frame_act: hex(0x464226),
    trim: hex(0xB06A2C),
    accent: hex(0xA6DC4E),
    header_dark: hex(0x26380F),
    header: hex(0x355A14),
    header_hi: hex(0x3C6617),
    header_act: hex(0x416E19),
    text: hex(0xEFE6C9),
    dim: hex(0xAAA284),
    value: hex(0xF4C93A),
    warn: hex(0xFF6E4E),
    heading_fonts: &["impact.ttf", "BERNHC.TTF", "segoeuib.ttf"],
    banner_fonts: &["SHOWG.TTF", "impact.ttf", "segoeuib.ttf"],
};

/// Necrons: black necrodermis, oxidised silver, gauss-green glow.
const NECRON: Palette = Palette {
    key: "necron",
    faction: Some("Necron"),
    caption: "NECRON DYNASTY",
    title: "Auspex",
    bg: hex(0x090B0A),
    panel: hex(0x0F1311),
    frame: hex(0x17201B),
    frame_hi: hex(0x202D26),
    frame_act: hex(0x2A3B32),
    trim: hex(0x7C968C),
    accent: hex(0x52F59C),
    header_dark: hex(0x0E281C),
    header: hex(0x124A33),
    header_hi: hex(0x15563B),
    header_act: hex(0x175F41),
    text: hex(0xDCE8E2),
    dim: hex(0x93A79E),
    value: hex(0x52F59C),
    warn: hex(0xFF6B5C),
    heading_fonts: &["AGENCYB.TTF", "bahnschrift.ttf", "segoeuib.ttf"],
    banner_fonts: &["AGENCYB.TTF", "bahnschrift.ttf", "segoeuib.ttf"],
};

/// Adeptus Mechanicus: rust-red robes, bronze cogs, noosphere teal, machine type.
const ADMECH: Palette = Palette {
    key: "admech",
    faction: Some("AdeptusMechanicus"),
    caption: "ADEPTUS MECHANICUS",
    title: "Auspex",
    bg: hex(0x140D0C),
    panel: hex(0x1C1312),
    frame: hex(0x2A1C1A),
    frame_hi: hex(0x382522),
    frame_act: hex(0x462E2A),
    trim: hex(0xB4813E),
    accent: hex(0x55DCCB),
    header_dark: hex(0x480D0B),
    header: hex(0x7A1611),
    header_hi: hex(0x8E1E18),
    header_act: hex(0x99241C),
    text: hex(0xEDDECB),
    dim: hex(0xAB998C),
    value: hex(0x63E6D5),
    warn: hex(0xFF8460),
    heading_fonts: &["OCRAEXT.TTF", "consolab.ttf", "bahnschrift.ttf"],
    banner_fonts: &["OLDENGL.TTF", "OCRAEXT.TTF", "palab.ttf"],
};

/// Astra Militarum: olive drab, khaki, hazard brass, stencilled type.
const GUARD: Palette = Palette {
    key: "guard",
    faction: Some("ImperialGuard"),
    caption: "ASTRA MILITARUM",
    title: "AUSPEX",
    bg: hex(0x12130E),
    panel: hex(0x1A1B14),
    frame: hex(0x28291E),
    frame_hi: hex(0x343628),
    frame_act: hex(0x404332),
    trim: hex(0xA49B6C),
    accent: hex(0xE2C65C),
    header_dark: hex(0x2A3017),
    header: hex(0x434D27),
    header_hi: hex(0x4C582C),
    header_act: hex(0x526030),
    text: hex(0xE6E4D4),
    dim: hex(0xA4A28E),
    value: hex(0xBCE27E),
    warn: hex(0xFF6C52),
    heading_fonts: &["STENCIL.TTF", "bahnschrift.ttf", "impact.ttf"],
    banner_fonts: &["STENCIL.TTF", "impact.ttf", "bahnschrift.ttf"],
};

pub const THEMES: [Palette; 6] = [IMPERIAL, SPACE_MARINE, ORK, NECRON, ADMECH, GUARD];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn current_index() -> usize {
    CURRENT.load(Ordering::Relaxed).min(THEMES.len() - 1)
}
pub fn current() -> &'static Palette {
    &THEMES[current_index()]
}
pub fn set_current(i: usize) {
    CURRENT.store(i.min(THEMES.len() - 1), Ordering::Relaxed);
}

/// Theme index for a decoded Faction name ("Ork", "SpaceMarine", …); neutral otherwise.
pub fn for_faction(name: &str) -> usize {
    THEMES.iter().position(|t| t.faction == Some(name)).unwrap_or(0)
}

/// Theme index for a command key ("ork", "necron", …).
pub fn by_key(key: &str) -> Option<usize> {
    let k = key.trim().to_ascii_lowercase();
    THEMES.iter().position(|t| t.key == k)
}

// Colour roles of the active theme (names kept from the original Imperial palette).
pub fn gold() -> Rgba {
    current().accent
}
pub fn brass() -> Rgba {
    current().trim
}
pub fn parchment() -> Rgba {
    current().text
}
pub fn bone() -> Rgba {
    current().dim
}
pub fn auspex() -> Rgba {
    current().value
}
pub fn warn() -> Rgba {
    current().warn
}
pub fn crimson() -> Rgba {
    current().header
}
pub fn blood_dark() -> Rgba {
    current().header_dark
}

pub fn apply_style(style: &mut Style, p: &Palette, scale: f32) {
    use StyleColor as C;
    let colors: &[(C, Rgba)] = &[
        (C::Text, p.text),
        (C::TextDisabled, p.dim),
        (C::WindowBg, with_alpha(p.bg, 0.96)),
        (C::ChildBg, with_alpha(p.panel, 0.70)),
        (C::PopupBg, with_alpha(p.bg, 0.98)),
        (C::Border, with_alpha(p.trim, 0.55)),
        (C::BorderShadow, [0.0; 4]),
        (C::FrameBg, p.frame),
        (C::FrameBgHovered, p.frame_hi),
        (C::FrameBgActive, p.frame_act),
        (C::TitleBg, p.header_dark),
        (C::TitleBgActive, p.header),
        (C::TitleBgCollapsed, with_alpha(p.header_dark, 0.75)),
        (C::MenuBarBg, p.panel),
        (C::ScrollbarBg, with_alpha(p.bg, 0.6)),
        (C::ScrollbarGrab, p.frame_act),
        (C::ScrollbarGrabHovered, with_alpha(p.trim, 0.75)),
        (C::ScrollbarGrabActive, p.accent),
        (C::CheckMark, p.accent),
        (C::SliderGrab, p.trim),
        (C::SliderGrabActive, p.accent),
        (C::Button, with_alpha(p.header, 0.90)),
        (C::ButtonHovered, p.header_hi),
        (C::ButtonActive, p.header_act),
        (C::Header, p.header_dark),
        (C::HeaderHovered, with_alpha(p.header, 0.80)),
        (C::HeaderActive, p.header_hi),
        (C::Separator, with_alpha(p.trim, 0.45)),
        (C::SeparatorHovered, p.trim),
        (C::SeparatorActive, p.accent),
        (C::ResizeGrip, with_alpha(p.trim, 0.25)),
        (C::ResizeGripHovered, with_alpha(p.trim, 0.70)),
        (C::ResizeGripActive, p.accent),
        (C::Tab, p.header_dark),
        (C::TabHovered, p.header_hi),
        (C::TabActive, p.header),
        (C::TabUnfocused, p.panel),
        (C::TabUnfocusedActive, p.header_dark),
        (C::PlotLines, p.trim),
        (C::PlotLinesHovered, p.accent),
        // Gauge fill: header colour so the overlay text stays readable.
        (C::PlotHistogram, p.header),
        (C::PlotHistogramHovered, p.header_hi),
        (C::TextSelectedBg, with_alpha(p.header, 0.55)),
        (C::NavHighlight, p.accent),
        (C::ModalWindowDimBg, with_alpha(p.bg, 0.6)),
    ];
    for &(c, v) in colors {
        style[c] = v;
    }

    // Hard-edged, armour-plate geometry.
    style.window_rounding = 2.0;
    style.child_rounding = 1.0;
    style.frame_rounding = 1.0;
    style.popup_rounding = 1.0;
    style.scrollbar_rounding = 0.0;
    style.grab_rounding = 0.0;
    style.tab_rounding = 1.0;
    style.window_border_size = 1.5;
    style.child_border_size = 1.0;
    style.frame_border_size = 1.0;
    style.tab_border_size = 1.0;
    style.window_title_align = [0.5, 0.5];
    style.window_padding = [10.0, 10.0];
    style.frame_padding = [8.0, 4.0];
    style.item_spacing = [8.0, 6.0];
    style.scrollbar_size = 12.0;
    style.scale_all_sizes(scale);
}

/// Font ids: one body font, plus heading/banner per theme (indexed like THEMES).
#[derive(Clone, Default)]
pub struct Fonts {
    pub body: Option<FontId>,
    pub themes: Vec<(Option<FontId>, Option<FontId>)>,
}

impl Fonts {
    pub fn heading(&self) -> Option<FontId> {
        self.themes.get(current_index()).and_then(|t| t.0)
    }
    pub fn banner(&self) -> Option<FontId> {
        self.themes.get(current_index()).and_then(|t| t.1)
    }
}

// SAFETY: FontId is a pointer into imgui's font atlas. Fonts are created and only
// used on the render thread inside hudhook's Present hook; the overlay struct just
// has to be Send + Sync to be handed to hudhook.
unsafe impl Send for Fonts {}
unsafe impl Sync for Fonts {}

/// Font file bytes, read off the render thread (in `Overlay::new`).
pub struct FontFiles {
    pub body: Option<(String, Vec<u8>)>,
    pub files: HashMap<String, Vec<u8>>,
}

fn read_font(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    std::fs::read(std::path::Path::new(&dir).join("Fonts").join(name)).ok().filter(|b| b.len() > 1024)
}

impl FontFiles {
    pub fn load() -> Self {
        let mut files = HashMap::new();
        for t in &THEMES {
            for &n in t.heading_fonts.iter().chain(t.banner_fonts) {
                if !files.contains_key(n) {
                    if let Some(b) = read_font(n) {
                        files.insert(n.to_string(), b);
                    }
                }
            }
        }
        let body = ["consola.ttf", "cour.ttf"].iter().find_map(|n| read_font(n).map(|b| (n.to_string(), b)));
        Self { body, files }
    }

    fn pick<'a>(&self, list: &[&'a str]) -> Option<&'a str> {
        list.iter().copied().find(|n| self.files.contains_key(*n))
    }

    pub fn describe(&self) -> String {
        let mut s = format!("body={}", self.body.as_ref().map(|b| b.0.as_str()).unwrap_or("built-in"));
        for t in &THEMES {
            s.push_str(&format!(
                " {}={}/{}",
                t.key,
                self.pick(t.heading_fonts).unwrap_or("built-in"),
                self.pick(t.banner_fonts).unwrap_or("built-in")
            ));
        }
        s
    }
}

// Basic Latin + Latin-1 + general punctuation (— … † ‡ •).
static GLYPHS: [u32; 5] = [0x0020, 0x00FF, 0x2010, 0x2027, 0];

fn add(ctx: &mut Context, data: &[u8], px: f32) -> FontId {
    let cfg = FontConfig {
        size_pixels: px,
        oversample_h: 2,
        oversample_v: 2,
        glyph_ranges: FontGlyphRanges::from_slice(&GLYPHS),
        ..FontConfig::default()
    };
    ctx.fonts().add_font(&[FontSource::TtfData { data, size_pixels: px, config: Some(cfg) }])
}

/// Adds fonts to the atlas (hudhook builds the atlas right after `initialize`).
/// Each (file, size) pair is added once and shared between themes.
pub fn add_fonts(ctx: &mut Context, files: &FontFiles, scale: f32) -> Fonts {
    let body = files.body.as_ref().map(|(_, d)| add(ctx, d, 15.0 * scale));
    if body.is_none() {
        // Keep a default font first so text still renders.
        ctx.fonts().add_font(&[FontSource::DefaultFontData { config: None }]);
    }
    let mut cache: HashMap<(String, u32), FontId> = HashMap::new();
    let mut get = |ctx: &mut Context, name: Option<&str>, px: f32| -> Option<FontId> {
        let name = name?;
        let key = (name.to_string(), px.to_bits());
        if let Some(id) = cache.get(&key) {
            return Some(*id);
        }
        let id = add(ctx, files.files.get(name)?, px);
        cache.insert(key, id);
        Some(id)
    };
    let themes = THEMES
        .iter()
        .map(|t| (get(ctx, files.pick(t.heading_fonts), 15.0 * scale), get(ctx, files.pick(t.banner_fonts), 28.0 * scale)))
        .collect();
    Fonts { body, themes }
}

/// UI scale from the game's backbuffer height (1080p = 1.0).
pub fn scale_for(display_h: f32) -> f32 {
    if display_h <= 0.0 { 1.0 } else { (display_h / 1080.0).clamp(1.0, 2.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lin(c: f32) -> f32 {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }
    fn lum(c: Rgba) -> f32 {
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// WCAG AA (4.5:1) for every text colour on every background it's drawn on, for every theme.
    #[test]
    fn text_contrast() {
        for t in &THEMES {
            let texts = [("text", t.text), ("dim", t.dim), ("value", t.value), ("warn", t.warn), ("accent", t.accent)];
            let bgs = [("bg", t.bg), ("panel", t.panel), ("frame", t.frame), ("header_dark", t.header_dark)];
            for (tn, tc) in texts {
                for (bn, bc) in bgs {
                    let r = contrast(tc, bc);
                    assert!(r >= 4.5, "{}: {tn} on {bn}: {r:.2}", t.key);
                }
            }
            // Button / title / gauge labels: text on header shades.
            for (bn, bc) in [("header", t.header), ("header_hi", t.header_hi), ("header_act", t.header_act)] {
                let r = contrast(t.text, bc);
                assert!(r >= 4.5, "{}: text on {bn}: {r:.2}", t.key);
            }
            // Banner title (large text) on the banner centre.
            let r = contrast(t.accent, t.header);
            assert!(r >= 3.0, "{}: accent on header {r:.2}", t.key);
        }
    }

    #[test]
    fn faction_mapping() {
        assert_eq!(THEMES[for_faction("Ork")].key, "ork");
        assert_eq!(THEMES[for_faction("SpaceMarine")].key, "spacemarine");
        assert_eq!(THEMES[for_faction("AdeptusMechanicus")].key, "admech");
        assert_eq!(THEMES[for_faction("ImperialGuard")].key, "guard");
        assert_eq!(THEMES[for_faction("Necron")].key, "necron");
        assert_eq!(THEMES[for_faction("Neutral")].key, "imperial");
        assert_eq!(by_key("ORK"), Some(2));
    }

    #[test]
    fn scale_bounds() {
        assert_eq!(scale_for(1080.0), 1.0);
        assert_eq!(scale_for(2160.0), 2.0);
        assert_eq!(scale_for(720.0), 1.0);
        assert_eq!(scale_for(0.0), 1.0);
    }
}
