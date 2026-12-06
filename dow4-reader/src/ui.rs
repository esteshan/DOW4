//! Dear ImGui overlay (render thread). Reads only cached index data plus
//! guarded memory reads; never calls into IL2CPP except trivial getters.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use hudhook::imgui::{Condition, Context, FontId, FontStackToken, Io, ListClipper, ProgressBar, Style, TreeNodeFlags, Ui};
use hudhook::windows::Win32::System::Threading::GetCurrentProcessId;
use hudhook::windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_INSERT};
use hudhook::windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use hudhook::{ImguiRenderLoop, MessageFilter, RenderContext};

use crate::index::{Kind, static_base};
use crate::shared::Shared;
use crate::theme::{self, FontFiles, Fonts};
use crate::{log, mem};

// Colour roles follow the active faction theme.
#[allow(non_snake_case)]
fn RED() -> [f32; 4] {
    theme::warn()
}
#[allow(non_snake_case)]
fn GREEN() -> [f32; 4] {
    theme::auspex()
}
#[allow(non_snake_case)]
fn DIM() -> [f32; 4] {
    theme::bone()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Player,
    Units,
    Buildings,
    Enemy,
    Wargear,
    Gamemaster,
    Map,
    Classes,
    Memory,
    Log,
}

const PAGES: [(Page, &str); 10] = [
    (Page::Player, "PLAYER"),
    (Page::Units, "UNITS"),
    (Page::Buildings, "BUILDINGS"),
    (Page::Enemy, "ENEMY"),
    (Page::Wargear, "WARGEAR"),
    (Page::Gamemaster, "GAMEMASTER"),
    (Page::Map, "MAP"),
    (Page::Classes, "CLASSES"),
    (Page::Memory, "MEMORY"),
    (Page::Log, "LOG"),
];

/// Page index by name (case-insensitive); the `page` command uses this same list.
pub fn page_index(name: &str) -> Option<usize> {
    PAGES.iter().position(|(_, n)| n.eq_ignore_ascii_case(name))
}

pub fn page_names() -> Vec<String> {
    PAGES.iter().map(|(_, n)| n.to_ascii_lowercase()).collect()
}

pub struct Overlay {
    sh: Arc<Shared>,
    page: Page,
    visible: bool,
    insert_was_down: bool,
    panicked: bool,
    filter: String,
    last_filter: String,
    last_class_count: usize,
    results: Vec<usize>,
    selected: Option<usize>,
    obj_input: String,
    obj_stack: Vec<usize>,
    mem_input: String,
    mem_len: i32,
    font_files: FontFiles,
    fonts: Fonts,
    /// Resolution scale (1080p = 1.0); fonts are rasterised at this size.
    auto_scale: f32,
    /// User multiplier currently applied to style + fonts.
    user_scale: f32,
    /// User multiplier the font atlas was rasterised at (native-sharp at this size).
    font_bake_user: f32,
    /// Slider value in percent (committed on release).
    scale_edit: i32,
    /// Auto-retreat threshold being typed (applied on Enter / focus loss).
    retreat_edit: i32,
    /// WARGEAR > AUTO reserves being typed (-1 = follow the stored value).
    wg_req_edit: i32,
    wg_pow_edit: i32,
    ar_req_edit: i32,
    ar_pow_edit: i32,
    au_req_edit: i32,
    au_pow_edit: i32,
    base_style: Option<Style>,
    main_size: [f32; 2],
    insp_size: [f32; 2],
    resize_main: Option<f32>,
    resize_insp: Option<f32>,
    /// Theme index applied to the imgui style (None until initialize).
    applied_theme: Option<usize>,
}

impl Overlay {
    pub fn new(sh: Arc<Shared>) -> Self {
        Self {
            sh,
            page: Page::Player,
            visible: true,
            insert_was_down: false,
            panicked: false,
            filter: String::new(),
            last_filter: String::from("\u{0}"),
            last_class_count: 0,
            results: Vec::new(),
            selected: None,
            obj_input: String::new(),
            obj_stack: Vec::new(),
            mem_input: String::new(),
            mem_len: 256,
            // Font files are read here, off the render thread.
            font_files: FontFiles::load(),
            fonts: Fonts::default(),
            auto_scale: 1.0,
            user_scale: 1.0,
            font_bake_user: 1.0,
            scale_edit: 100,
            retreat_edit: -1,
            wg_req_edit: -1,
            wg_pow_edit: -1,
            ar_req_edit: -1,
            ar_pow_edit: -1,
            au_req_edit: -1,
            au_pow_edit: -1,
            base_style: None,
            main_size: [0.0; 2],
            insp_size: [0.0; 2],
            resize_main: None,
            resize_insp: None,
            applied_theme: None,
        }
    }

    /// Theme to show: a `theme` command override, else the local player's faction
    /// from the PLAYER snapshot, else the neutral Imperial look.
    fn wanted_theme(&self) -> usize {
        match self.sh.theme_override.load(Ordering::Relaxed) {
            0 => self
                .sh
                .player
                .lock()
                .ok()
                .and_then(|p| p.clone())
                .filter(|s| s.battle != 0)
                .map(|s| theme::for_faction(&s.faction))
                .unwrap_or(0),
            i => (i as usize - 1).min(theme::THEMES.len() - 1),
        }
    }

    /// Scale a 1080p pixel size to the game's resolution and the user's UI scale.
    fn s(&self, px: f32) -> f32 {
        px * self.auto_scale * self.user_scale
    }

    /// Re-apply style sizes and font scale for a new user scale.
    fn apply_scale(&mut self, ctx: &mut Context, user: f32) {
        if let Some(base) = self.base_style {
            let st = ctx.style_mut();
            *st = base;
            st.scale_all_sizes(self.auto_scale * user);
        }
        // Atlas is baked at auto_scale * font_bake_user; only live changes are interpolated.
        ctx.io_mut().font_global_scale = user / self.font_bake_user;
        self.user_scale = user;
        self.scale_edit = (user * 100.0).round() as i32;
    }

    fn scale_controls(&mut self, ui: &Ui) {
        let cur = self.sh.ui_scale();
        ui.text_colored(DIM(), "SCALE");
        ui.same_line();
        if ui.small_button(" - ") {
            self.sh.set_ui_scale(cur - 0.1);
        }
        ui.same_line();
        ui.set_next_item_width(self.s(110.0));
        ui.slider_config("##uiscale", (crate::shared::UI_SCALE_MIN * 100.0) as i32, (crate::shared::UI_SCALE_MAX * 100.0) as i32)
            .display_format("%d%%")
            .build(&mut self.scale_edit);
        // Commit on release so the slider doesn't resize under the cursor while dragging.
        if ui.is_item_deactivated_after_edit() {
            self.sh.set_ui_scale(self.scale_edit as f32 / 100.0);
        }
        ui.same_line();
        if ui.small_button(" + ") {
            self.sh.set_ui_scale(cur + 0.1);
        }
    }

    fn font<'u>(&self, ui: &'u Ui, f: Option<FontId>) -> Option<FontStackToken<'u>> {
        f.map(|id| ui.push_font(id))
    }

    fn heading(&self, ui: &Ui, text: &str) -> bool {
        let _f = self.font(ui, self.fonts.heading());
        ui.collapsing_header(text, TreeNodeFlags::DEFAULT_OPEN)
    }

    /// Crimson banner with brass trim at the top of the main window.
    fn banner(&self, ui: &Ui) {
        let h = self.s(46.0);
        let p0 = ui.cursor_screen_pos();
        let w = ui.content_region_avail()[0].max(1.0);
        let p1 = [p0[0] + w, p0[1] + h];
        let mid = p0[0] + w * 0.5;
        {
            // Only one window draw list may be live at a time: keep it scoped.
            let dl = ui.get_window_draw_list();
            dl.add_rect_filled_multicolor(p0, [mid, p1[1]], theme::blood_dark(), theme::crimson(), theme::crimson(), theme::blood_dark());
            dl.add_rect_filled_multicolor([mid, p0[1]], p1, theme::crimson(), theme::blood_dark(), theme::blood_dark(), theme::crimson());
            let t = self.s(1.5);
            dl.add_line(p0, [p1[0], p0[1]], theme::brass()).thickness(t).build();
            dl.add_line([p0[0], p1[1]], p1, theme::brass()).thickness(t).build();
            let i = self.s(4.0);
            let faint = theme::with_alpha(theme::brass(), 0.35);
            dl.add_line([p0[0], p0[1] + i], [p1[0], p0[1] + i], faint).build();
            dl.add_line([p0[0], p1[1] - i], [p1[0], p1[1] - i], faint).build();
            // Rivets at both ends.
            for x in [p0[0] + self.s(12.0), p1[0] - self.s(12.0)] {
                dl.add_circle([x, p0[1] + h * 0.5], self.s(3.5), theme::gold()).filled(true).build();
                dl.add_circle([x, p0[1] + h * 0.5], self.s(6.5), theme::brass()).thickness(self.s(1.0)).build();
            }
        }
        let title_w;
        {
            let _f = self.font(ui, self.fonts.banner());
            let title = theme::current().title;
            let ts = ui.calc_text_size(title);
            title_w = ts[0];
            ui.set_cursor_screen_pos([mid - ts[0] * 0.5, p0[1] + (h - ts[1]) * 0.5]);
            ui.text_colored(theme::gold(), title);
        }
        let side_room = (w - title_w) * 0.5 - self.s(40.0);
        if side_room > 0.0 {
            let _f = self.font(ui, self.fonts.heading());
            // Side captions only when they fit beside the title.
            let sub = theme::current().caption;
            let ss = ui.calc_text_size(sub);
            let sub2 = "MEMORY READER";
            let ss2 = ui.calc_text_size(sub2);
            if ss[0].max(ss2[0]) <= side_room {
                ui.set_cursor_screen_pos([p0[0] + self.s(26.0), p0[1] + (h - ss[1]) * 0.5]);
                ui.text_colored(theme::with_alpha(theme::parchment(), 0.80), sub);
                ui.set_cursor_screen_pos([p1[0] - ss2[0] - self.s(26.0), p0[1] + (h - ss2[1]) * 0.5]);
                ui.text_colored(theme::with_alpha(theme::parchment(), 0.80), sub2);
            }
        }
        ui.set_cursor_screen_pos([p0[0], p1[1] + self.s(6.0)]);
    }

    /// Gold corner brackets around the current window (gothic frame).
    fn corners(&self, ui: &Ui) {
        let pos = ui.window_pos();
        let size = ui.window_size();
        let (l, t) = (self.s(16.0), self.s(2.5));
        let o = self.s(1.0);
        let (x0, y0, x1, y1) = (pos[0] + o, pos[1] + o, pos[0] + size[0] - o, pos[1] + size[1] - o);
        let dl = ui.get_window_draw_list();
        dl.with_clip_rect(pos, [pos[0] + size[0], pos[1] + size[1]], || {
            for (cx, cy, dx, dy) in [(x0, y0, 1.0, 1.0), (x1, y0, -1.0, 1.0), (x0, y1, 1.0, -1.0), (x1, y1, -1.0, -1.0)] {
                dl.add_line([cx, cy], [cx + dx * l, cy], theme::gold()).thickness(t).build();
                dl.add_line([cx, cy], [cx, cy + dy * l], theme::gold()).thickness(t).build();
            }
        });
    }

    fn poll_hotkey(&mut self) {
        // Reading key state only; we never synthesise input.
        // GetAsyncKeyState is global, so only react while the game owns the foreground window
        // (otherwise e.g. Shift+Insert in a terminal would toggle the overlay).
        let game_focused = unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
            pid == GetCurrentProcessId()
        };
        let down = game_focused && unsafe { GetAsyncKeyState(VK_INSERT.0 as i32) } as u16 & 0x8000 != 0;
        if down && !self.insert_was_down {
            self.visible = !self.visible;
        }
        self.insert_was_down = down;
    }

    fn refilter(&mut self) {
        let Some(ix) = self.sh.index.get() else { return };
        if self.filter == self.last_filter && ix.classes.len() == self.last_class_count {
            return;
        }
        self.last_filter = self.filter.clone();
        self.last_class_count = ix.classes.len();
        let q = self.filter.to_lowercase();
        self.results = if q.len() < 2 {
            Vec::new()
        } else {
            ix.classes
                .iter()
                .enumerate()
                .filter(|(_, c)| c.full_name.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .take(5000)
                .collect()
        };
    }

    fn open_object(&mut self, addr: usize) {
        if addr != 0 {
            self.obj_stack.push(addr);
            self.obj_input = format!("{addr:X}");
        }
    }

    fn draw(&mut self, ui: &Ui) {
        self.refilter();
        let mut open_obj: Option<usize> = None;
        let mut eject = false;

        let title_font = self.font(ui, self.fonts.heading());
        let (size, cond) = match self.resize_main.take() {
            Some(r) if self.main_size[0] > 0.0 => ([self.main_size[0] * r, self.main_size[1] * r], Condition::Always),
            _ => ([self.s(940.0), self.s(660.0)], Condition::FirstUseEver),
        };
        ui.window("AUSPEX  \u{2014}  DOW IV READER###main")
            .size(size, cond)
            .position([self.s(40.0), self.s(40.0)], Condition::FirstUseEver)
            .build(|| {
                self.main_size = ui.window_size();
                let _body = self.font(ui, self.fonts.body);
                self.banner(ui);
                let status = self.sh.status.lock().map(|s| s.clone()).unwrap_or_default();
                ui.text_colored(DIM(), "STATUS");
                ui.same_line();
                ui.text_colored(if status.starts_with("ready") { GREEN() } else { theme::gold() }, &status);
                if let Some(ix) = self.sh.index.get() {
                    if ui.is_item_hovered() {
                        ui.tooltip_text(format!("GameAssembly 0x{:X} | {} images", ix.ga_base, ix.images.len()));
                    }
                }
                if ui.small_button("EJECT") {
                    eject = true;
                }
                ui.same_line();
                self.scale_controls(ui);
                ui.same_line();
                ui.text_colored(DIM(), "INSERT hides");
                ui.separator();

                self.side_nav(ui);
                ui.same_line();
                ui.child_window("page").build(|| match self.page {
                    Page::Player => self.draw_player(ui, &mut open_obj),
                    Page::Units => self.draw_units(ui, &mut open_obj),
                    Page::Buildings => self.draw_buildings_tabs(ui, &mut open_obj),
                    Page::Enemy => self.draw_enemy(ui, &mut open_obj),
                    Page::Wargear => self.draw_wargear_tabs(ui, &mut open_obj),
                    Page::Gamemaster => self.draw_gamemaster(ui),
                    Page::Map => self.draw_map(ui),
                    Page::Classes => self.draw_classes(ui, &mut open_obj),
                    Page::Memory => self.draw_memory(ui),
                    Page::Log => {
                        if let Ok(r) = self.sh.log_ring.lock() {
                            for l in r.iter() {
                                let c = if l.contains("PANIC") || l.contains("fail") { RED() } else { theme::parchment() };
                                ui.text_colored(c, l);
                            }
                        }
                    }
                });
                self.corners(ui);
            });
        drop(title_font);

        if !self.obj_stack.is_empty() {
            self.draw_inspector(ui, &mut open_obj);
        }
        if self.sh.dossier_unit.load(Ordering::Relaxed) != i64::MIN {
            self.draw_dossier(ui, &mut open_obj);
        }
        if let Some(a) = open_obj {
            self.open_object(a);
        }
        if eject {
            log!("eject requested from overlay");
            self.sh.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Vertical navigation rail. Width comes from the widest label in the heading font,
    /// so it follows the UI scale.
    fn side_nav(&mut self, ui: &Ui) {
        let _hf = self.font(ui, self.fonts.heading());
        let label_w = PAGES.iter().map(|(_, l)| ui.calc_text_size(l)[0]).fold(0.0, f32::max);
        let item_h = ui.text_line_height() + self.s(14.0);
        let nav_w = label_w + self.s(34.0);
        let mut clicked = None;
        ui.child_window("nav").size([nav_w, 0.0]).border(true).build(|| {
            let inner_w = ui.content_region_avail()[0];
            for (i, (page, label)) in PAGES.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                let selected = self.page == *page;
                let top = ui.cursor_screen_pos();
                let color = if selected { theme::gold() } else { theme::parchment() };
                let _c = ui.push_style_color(hudhook::imgui::StyleColor::Text, color);
                let _a = ui.push_style_var(hudhook::imgui::StyleVar::SelectableTextAlign([0.0, 0.5]));
                ui.set_cursor_screen_pos([top[0] + self.s(10.0), top[1]]);
                if ui.selectable_config(label).selected(selected).size([inner_w - self.s(10.0), item_h]).build() {
                    clicked = Some(*page);
                }
                // Gold marker bar for the active page.
                if selected {
                    let dl = ui.get_window_draw_list();
                    dl.add_rect([top[0], top[1]], [top[0] + self.s(4.0), top[1] + item_h], theme::gold())
                        .filled(true)
                        .build();
                }
                ui.dummy([0.0, self.s(2.0)]);
            }
        });
        if let Some(p) = clicked {
            self.page = p;
        }
    }

    fn draw_player(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let snap = self.sh.player.lock().ok().and_then(|p| p.clone());
        let Some(snap) = snap else {
            ui.text_colored(DIM(), "Waiting for data…");
            return;
        };
        {
            let _f = self.font(ui, self.fonts.banner());
            ui.text_colored(theme::gold(), if snap.name.is_empty() { "—" } else { &snap.name });
        }
        if !snap.error.is_empty() && snap.battle == 0 {
            ui.text_colored(DIM(), &snap.error);
            return;
        }

        let label_col = self.s(140.0);
        let row = |label: &str, value: &str, color: [f32; 4]| {
            ui.text_colored(DIM(), label);
            ui.same_line_with_pos(label_col);
            ui.text_colored(color, value);
        };
        if self.heading(ui, "WARBAND") {
            row("FACTION", &snap.faction, theme::parchment());
            // BattleSlot.<SubFactionId> is null until one is picked during the match.
            if snap.sub_faction.is_empty() {
                row("SUBFACTION", "none chosen", DIM());
            } else {
                row("SUBFACTION", &snap.sub_faction, theme::parchment());
            }
            row("SCHEME", &snap.scheme, theme::parchment());
            row("SLOT", &snap.slot.to_string(), theme::parchment());
            row("TEAM", &snap.team, theme::parchment());
            row("THEME", theme::current().key, theme::parchment());
            row("BATTLE TICK", &snap.tick.to_string(), GREEN());
        }

        if self.heading(ui, "RESOURCES") {
            if !snap.error.is_empty() {
                ui.text_colored(RED(), &snap.error);
            }
            let bar_w = (ui.content_region_avail()[0] - label_col).max(self.s(80.0));
            for (i, r) in snap.resources.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                ui.text_colored(if r.ignored { DIM() } else { theme::parchment() }, r.name.to_uppercase());
                ui.same_line_with_pos(label_col);
                let value = if r.balance.is_finite() { format!("{:.0}", r.balance.floor()) } else { "??".into() };
                if r.limit > 0.0 && r.balance.is_finite() && r.name.eq_ignore_ascii_case("Population") {
                    // Population Balance is FREE capacity (GAME_NOTES); show used / limit like the HUD.
                    let used = (r.limit - r.balance).max(0.0);
                    ProgressBar::new((used / r.limit).clamp(0.0, 1.0))
                        .size([bar_w, ui.text_line_height()])
                        .overlay_text(format!("{used:.0} / {:.0} used", r.limit))
                        .build(ui);
                } else if r.limit > 0.0 && r.balance.is_finite() {
                    // Other capped resources get a brass gauge.
                    let frac = (r.balance / r.limit).clamp(0.0, 1.0);
                    ProgressBar::new(frac)
                        .size([bar_w, ui.text_line_height()])
                        .overlay_text(format!("{value} / {:.0}", r.limit))
                        .build(ui);
                } else {
                    ui.text_colored(GREEN(), &value);
                }
            }
            if snap.resources.is_empty() && snap.error.is_empty() {
                ui.text_colored(DIM(), "no resources");
            }
        }

        if ui.collapsing_header("DETAILS", TreeNodeFlags::empty()) {
            ui.text_colored(DIM(), format!("slot check: {}", if snap.slot_check { "ok" } else { "not verified" }));
            for (label, addr) in [("battle", snap.battle), ("operator", snap.operator), ("battle slot", snap.slot_obj)] {
                ui.text_colored(DIM(), format!("{label:<12} 0x{addr:X}"));
                if addr != 0 {
                    ui.same_line();
                    let _id = ui.push_id(label);
                    if ui.small_button("inspect") {
                        *open_obj = Some(addr);
                    }
                }
            }
            ui.text_colored(DIM(), "Resource values are raw Balance / Limit from the battle simulation.");
        }
    }

    fn draw_units(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let mut auto_visible = false;
        let req = self.sh.units_tab_request.swap(0, Ordering::SeqCst);
        if let Some(_tb) = ui.tab_bar("units_tabs") {
            let hf = self.fonts.heading();
            let tab = |label: &str, select: bool| {
                let _f = hf.map(|id| ui.push_font(id));
                let flags = if select { hudhook::imgui::TabItemFlags::SET_SELECTED } else { hudhook::imgui::TabItemFlags::empty() };
                ui.tab_item_with_flags(label, None, flags)
            };
            if let Some(_t) = tab("LIST", req == 1) {
                self.draw_unit_list(ui, open_obj);
            }
            if let Some(_t) = tab("AUTO", req == 2) {
                auto_visible = true;
                static AUTO_DRAWN: std::sync::Once = std::sync::Once::new();
                AUTO_DRAWN.call_once(|| log!("AUTO tab drawn"));
                self.draw_auto(ui);
            }
        }
        self.sh.autocast_visible.store(auto_visible, Ordering::Relaxed);
    }

    fn draw_auto(&mut self, ui: &Ui) {
        let st = crate::autocast::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), "UNIT AUTOMATION");
        }
        ui.text_colored(DIM(), "Features that act on your units automatically.");
        ui.separator();

        // Feature 1: auto-cast all abilities.
        let mut on = self.sh.autocast_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-CAST ALL ABILITIES", &mut on) {
                self.sh.autocast_enabled.store(on, Ordering::Relaxed);
                log!("autocast all: {}", if on { "on (overlay)" } else { "off (overlay)" });
            }
        }
        ui.text_wrapped(
            "Turns auto-cast on for every ability that supports it on all your units, including units produced \
             later and abilities added by upgrades. Uses the game's own auto-cast action for one unit at a time \
             (not your selection); not recorded in replays. Turning this off stops it; \
             abilities already switched on stay on.",
        );
        let mut rf = self.sh.autocast_reinforce.load(Ordering::Relaxed);
        if ui.checkbox("include reinforcement (spends resources)", &mut rf) {
            self.sh.autocast_reinforce.store(rf, Ordering::Relaxed);
        }
        ui.text_colored(DIM(), format!("hook: {}  \u{2022}  commands sent: {}", if st.hook.is_empty() { "-" } else { &st.hook }, st.sent));
        if !st.last.is_empty() {
            ui.text_colored(theme::gold(), &st.last);
        }
        if st.refused > 0 {
            ui.text_colored(RED(), format!("{} abilities did not switch on after 3 tries", st.refused));
        }
        ui.separator();
        self.draw_auto_retreat(ui);
        ui.separator();

        let Some(scan) = st.scan else {
            ui.text_colored(DIM(), "Scanning abilities…");
            return;
        };
        if !scan.error.is_empty() {
            ui.text_colored(RED(), &scan.error);
            return;
        }
        let cap = scan.capable().count();
        let ons = scan.capable().filter(|r| r.on).count();
        ui.text_colored(DIM(), format!("{} units  \u{2022}  {cap} auto-capable abilities  \u{2022}  {ons} on", scan.units));
        let c_ab = self.s(270.0);
        let c_state = c_ab + self.s(300.0);
        ui.child_window("auto_rows").build(|| {
            let mut last_unit = i64::MIN;
            for (i, r) in scan.rows.iter().enumerate() {
                if r.auto_info.is_empty() {
                    continue;
                }
                let _id = ui.push_id_usize(i);
                if r.unit_eid != last_unit {
                    last_unit = r.unit_eid;
                    ui.text(&r.unit);
                } else {
                    ui.text("");
                }
                ui.same_line_with_pos(c_ab);
                ui.text_colored(theme::parchment(), &r.ability);
                ui.same_line_with_pos(c_state);
                ui.text_colored(if r.on { GREEN() } else { DIM() }, if r.on { "ON" } else { "off" });
            }
        });
    }

    fn draw_auto_retreat(&mut self, ui: &Ui) {
        // Feature 2: auto-retreat below a health percentage.
        let mut on = self.sh.autoretreat_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-RETREAT WHEN LOW HEALTH", &mut on) {
                self.sh.autoretreat_enabled.store(on, Ordering::Relaxed);
                log!("autoretreat: {}", if on { "on (overlay)" } else { "off (overlay)" });
            }
        }
        let current = self.sh.autoretreat_pct.load(Ordering::Relaxed) as i32;
        if self.retreat_edit < 0 {
            self.retreat_edit = current;
        }
        ui.text("Retreat a squad when its health drops below");
        ui.same_line();
        ui.set_next_item_width(self.s(110.0));
        let changed = ui.input_int("##retreat_pct", &mut self.retreat_edit).step(5).build();
        // Typing: applied when committed (Enter / focus loss). The +/- buttons change the value
        // without leaving the text field active, so apply those immediately. While not
        // editing, follow the stored value (it can also be changed by command).
        if ui.is_item_deactivated_after_edit() || (changed && !ui.is_item_active()) {
            let v = self.retreat_edit.clamp(5, 95);
            self.retreat_edit = v;
            self.sh.autoretreat_pct.store(v as u32, Ordering::Relaxed);
        } else if !ui.is_item_active() && self.retreat_edit != current {
            self.retreat_edit = current;
        }
        ui.same_line();
        ui.text("%");
        ui.text_wrapped(
            "Uses the squad's own retreat order (the game's retreat ability), one squad at a time. \
             Only fires when the squad was damaged in the last few seconds, so squads healing at base \
             are left alone; it waits for the squad to heal back before it can fire again. Attached \
             squads, squads in bunkers or in reserve are skipped.",
        );
        let st = crate::autoretreat::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
        if !st.gate.is_empty() {
            ui.text_colored(theme::gold(), &st.gate);
        }
        ui.text_colored(
            DIM(),
            format!("retreats ordered: {}", crate::autocast::RETREATS_SENT.load(Ordering::Relaxed)),
        );
        for e in st.events.iter().take(3) {
            ui.text_colored(theme::gold(), e);
        }
        if ui.collapsing_header("squads (lowest health first)", TreeNodeFlags::empty()) {
            let c_pct = self.s(270.0);
            let c_state = c_pct + self.s(70.0);
            for (i, r) in st.rows.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                ui.text(short_unit_name(&r.unit));
                ui.same_line_with_pos(c_pct);
                let pct = r.pct.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "-".into());
                let low = r.pct.is_some_and(|v| v < current as f32);
                ui.text_colored(if low { RED() } else { GREEN() }, pct);
                ui.same_line_with_pos(c_state);
                ui.text_colored(DIM(), &r.state);
            }
        }
    }

    fn draw_unit_list(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let snap = self.sh.units.lock().ok().and_then(|u| u.clone());
        let Some(snap) = snap else {
            ui.text_colored(DIM(), "Collecting units…");
            return;
        };
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), format!("UNITS  {}", snap.rows.len()));
        }
        ui.same_line();
        let in_field = snap.rows.iter().filter(|r| !r.in_reserve).count();
        let models: i64 = snap.rows.iter().filter(|r| r.members > 0).map(|r| r.members).sum();
        ui.text_colored(DIM(), format!("{in_field} in the field  \u{2022}  {models} models  \u{2022}  slot {}", snap.slot));
        if !snap.error.is_empty() {
            ui.text_colored(RED(), &snap.error);
            if snap.rows.is_empty() {
                return;
            }
        }
        ui.separator();

        // Column positions from the current scale.
        let c_models = self.s(260.0);
        let c_hp = c_models + self.s(70.0);
        let c_pos = c_hp + self.s(80.0);
        let c_state = c_pos + self.s(140.0);
        let c_btn = c_state + self.s(80.0);
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(DIM(), "UNIT");
            ui.same_line_with_pos(c_models);
            ui.text_colored(DIM(), "MODELS");
            ui.same_line_with_pos(c_hp);
            ui.text_colored(DIM(), "HEALTH");
            ui.same_line_with_pos(c_pos);
            ui.text_colored(DIM(), "POSITION");
            ui.same_line_with_pos(c_state);
            ui.text_colored(DIM(), "STATE");
        }
        ui.child_window("unitrows").build(|| {
            let clip = ListClipper::new(snap.rows.len() as i32).begin(ui);
            for i in clip.iter() {
                let r = &snap.rows[i as usize];
                let _id = ui.push_id_usize(i as usize);
                let open = self.sh.dossier_unit.load(Ordering::Relaxed) == r.unit_id;
                if ui.selectable_config(&r.identifier).selected(open).size([c_models - self.s(12.0), 0.0]).build() {
                    self.sh.dossier_unit.store(r.unit_id, Ordering::Relaxed);
                    if let Ok(mut d) = self.sh.dossier.lock() {
                        *d = None;
                    }
                }
                ui.same_line_with_pos(c_models);
                // Live model count (Unit._members). _baseMemberCount is not the squad maximum,
                // so no "x / max" is shown until the real cap is decoded.
                ui.text_colored(GREEN(), if r.members >= 0 { r.members.to_string() } else { "?".into() });
                ui.same_line_with_pos(c_hp);
                match r.health {
                    Some((c, m)) => {
                        let pct = c / m * 100.0;
                        let col = if pct < 35.0 { RED() } else if pct < 70.0 { theme::gold() } else { GREEN() };
                        ui.text_colored(col, format!("{pct:.0}%"));
                        if ui.is_item_hovered() {
                            ui.tooltip_text(format!("{c:.0} / {m:.0}"));
                        }
                    }
                    None => ui.text_colored(DIM(), "-"),
                }
                ui.same_line_with_pos(c_pos);
                if r.x.is_finite() && r.y.is_finite() {
                    ui.text_colored(DIM(), format!("{:.0}, {:.0}", r.x, r.y));
                } else {
                    ui.text_colored(DIM(), "-");
                }
                ui.same_line_with_pos(c_state);
                let (state, col) = if r.retreating {
                    ("retreating".to_string(), RED())
                } else if r.attached_to >= 0 {
                    (format!("attached \u{2192} {}", short_unit_name(&r.attached_to_name)), theme::gold())
                } else if r.in_structure {
                    ("bunker".to_string(), theme::gold())
                } else if r.in_reserve {
                    ("reserve".to_string(), DIM())
                } else {
                    ("field".to_string(), GREEN())
                };
                ui.text_colored(col, state);
                ui.same_line_with_pos(c_btn);
                if ui.small_button("inspect") {
                    *open_obj = Some(r.addr);
                }
            }
        });
    }

    /// BUILDINGS page with LIST / AUTO sub-tabs.
    fn draw_buildings_tabs(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let mut auto_visible = false;
        let req = self.sh.buildings_tab_request.swap(0, Ordering::SeqCst);
        if let Some(_tb) = ui.tab_bar("buildings_tabs") {
            let hf = self.fonts.heading();
            let tab = |label: &str, select: bool| {
                let _f = hf.map(|id| ui.push_font(id));
                let flags = if select { hudhook::imgui::TabItemFlags::SET_SELECTED } else { hudhook::imgui::TabItemFlags::empty() };
                ui.tab_item_with_flags(label, None, flags)
            };
            if let Some(_t) = tab("LIST", req == 1) {
                self.draw_buildings(ui, open_obj);
            }
            if let Some(_t) = tab("AUTO", req == 2) {
                auto_visible = true;
                static BLD_AUTO_DRAWN: std::sync::Once = std::sync::Once::new();
                BLD_AUTO_DRAWN.call_once(|| log!("BUILDINGS AUTO tab drawn"));
                self.draw_buildings_auto(ui);
            }
        }
        self.sh.autoresearch_visible.store(auto_visible, Ordering::Relaxed);
    }

    /// BUILDINGS > AUTO: auto-research on all buildings.
    fn draw_buildings_auto(&mut self, ui: &Ui) {
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), "BUILDING AUTOMATION");
        }
        ui.text_colored(DIM(), "Features that run your buildings automatically.");
        ui.separator();
        let mut on = self.sh.autoresearch_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-RESEARCH ON ALL BUILDINGS", &mut on) {
                self.sh.autoresearch_enabled.store(on, Ordering::Relaxed);
                log!("autoresearch: {}", if on { "on (overlay)" } else { "off (overlay)" });
            }
        }
        ui.text_wrapped(
            "Starts the next available research on every idle building, one at a time, in each \
             building's own order, using the game's own research order (the game still checks \
             requirements and cost). Never queues more than one research per building.",
        );
        ui.text("Keep at least");
        ui.same_line();
        let mut req = self.ar_req_edit;
        self.reserve_input(ui, "##ar_req", &mut req, &self.sh.autoresearch_reserve_req);
        self.ar_req_edit = req;
        ui.same_line();
        ui.text("requisition and");
        ui.same_line();
        let mut pow = self.ar_pow_edit;
        self.reserve_input(ui, "##ar_pow", &mut pow, &self.sh.autoresearch_reserve_power);
        self.ar_pow_edit = pow;
        ui.same_line();
        ui.text("power");

        let st = crate::autoresearch::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
        if !st.gate.is_empty() {
            ui.text_colored(theme::gold(), &st.gate);
        }
        ui.text_colored(
            DIM(),
            format!("research started: {}  \u{2022}  researched so far: {}", crate::autocast::RESEARCH_SENT.load(Ordering::Relaxed), st.researched),
        );
        for e in st.events.iter().take(3) {
            ui.text_colored(theme::gold(), e);
        }
        if ui.collapsing_header("research", TreeNodeFlags::DEFAULT_OPEN) {
            let c_opt = self.s(200.0);
            let c_state = c_opt + self.s(300.0);
            for (i, r) in st.rows.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                ui.text_colored(if r.pick { theme::gold() } else { theme::parchment() }, short_building_name(&r.building));
                ui.same_line_with_pos(c_opt);
                ui.text_colored(theme::parchment(), r.option.trim_start_matches("res_"));
                if !r.cost.is_empty() && ui.is_item_hovered() {
                    ui.tooltip_text(format!("{}\nbase cost: {}", r.option, r.cost));
                }
                ui.same_line_with_pos(c_state);
                let col = if r.state.starts_with("start") || r.state.starts_with("would start") { GREEN() } else { DIM() };
                ui.text_colored(col, &r.state);
            }
            if st.rows.is_empty() {
                ui.text_colored(DIM(), "Nothing left to research.");
            }
        }
        ui.separator();
        self.draw_autounits(ui);
    }

    /// BUILDINGS > AUTO: AUTO-SMART-UNIT-PURCHASE.
    fn draw_autounits(&mut self, ui: &Ui) {
        let mut on = self.sh.autounits_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-SMART-UNIT-PURCHASE", &mut on) {
                self.sh.autounits_enabled.store(on, Ordering::Relaxed);
                if !on {
                    crate::autounits::clear_claim();
                }
                log!("autounits: {}", if on { "on (overlay)" } else { "off (overlay)" });
            }
        }
        ui.text_wrapped(
            "Reads the enemy army and yours, and builds the unit that best counters it on every idle \
             production building, one at a time (the game's own production order; it still checks \
             cost and population). Order: listening posts first (auto-wargear builds and upgrades them, and everything else waits for them), then units: while it saves for a unit, other wargear leaves that money in the bank (at most 45 s), and power generators come last. Builders, commanders and limited units are yours.",
        );
        ui.text("Keep at least");
        ui.same_line();
        let mut req = self.au_req_edit;
        self.reserve_input(ui, "##au_req", &mut req, &self.sh.autounits_reserve_req);
        self.au_req_edit = req;
        ui.same_line();
        ui.text("requisition and");
        ui.same_line();
        let mut pow = self.au_pow_edit;
        self.reserve_input(ui, "##au_pow", &mut pow, &self.sh.autounits_reserve_power);
        self.au_pow_edit = pow;
        ui.same_line();
        ui.text("power");

        let st = crate::autounits::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
        if !st.gate.is_empty() {
            ui.text_colored(theme::gold(), &st.gate);
        }
        ui.text_colored(DIM(), format!("units started: {}", crate::autocast::PRODUCTION_SENT.load(Ordering::Relaxed)));
        for l in &st.summary {
            ui.text_colored(DIM(), l);
        }
        for e in st.events.iter().take(3) {
            ui.text_colored(theme::gold(), e);
        }
        if ui.collapsing_header("unit choices", TreeNodeFlags::DEFAULT_OPEN) {
            let c_unit = self.s(200.0);
            let c_score = c_unit + self.s(260.0);
            let c_state = c_score + self.s(70.0);
            let mut rows: Vec<&crate::autounits::Row> = st.rows.iter().collect();
            rows.sort_by(|a, b| b.pick.cmp(&a.pick).then(b.score.unwrap_or(-1.0).partial_cmp(&a.score.unwrap_or(-1.0)).unwrap_or(std::cmp::Ordering::Equal)));
            for (i, r) in rows.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                ui.text_colored(if r.pick { theme::gold() } else { theme::parchment() }, short_building_name(&r.building));
                ui.same_line_with_pos(c_unit);
                ui.text_colored(theme::parchment(), r.unit.trim_start_matches("unit_"));
                if ui.is_item_hovered() {
                    ui.tooltip_text(format!("{}\ncost: {}\n{}", r.unit, r.cost, r.detail));
                }
                ui.same_line_with_pos(c_score);
                ui.text_colored(DIM(), r.score.map(|v| format!("{v:.2}")).unwrap_or_else(|| "-".into()));
                ui.same_line_with_pos(c_state);
                let col = if r.state.starts_with("build") || r.state.starts_with("would build") { GREEN() } else if r.pick { theme::gold() } else { DIM() };
                ui.text_colored(col, &r.state);
            }
            if st.rows.is_empty() {
                ui.text_colored(DIM(), "No production building with unit options.");
            }
        }
    }

    /// BUILDINGS page: the local player's structures (worker snapshot, read-only).
    fn draw_buildings(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let snap = self.sh.buildings.lock().ok().and_then(|b| b.clone());
        let Some(snap) = snap else {
            ui.text_colored(DIM(), "Collecting buildings…");
            return;
        };
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), format!("BUILDINGS  {}", snap.rows.len()));
        }
        ui.same_line();
        let finished = snap.rows.iter().filter(|r| r.phase == 3).count();
        let busy = snap.rows.iter().filter(|r| r.producing || r.researching || r.upgrading).count();
        ui.text_colored(DIM(), format!("{finished} finished  \u{2022}  {busy} busy  \u{2022}  slot {}", snap.slot));
        if !snap.error.is_empty() {
            ui.text_colored(RED(), &snap.error);
            if snap.rows.is_empty() {
                return;
            }
        }
        ui.separator();

        let c_hp = self.s(300.0);
        let c_phase = c_hp + self.s(80.0);
        let c_pos = c_phase + self.s(170.0);
        let c_btn = c_pos + self.s(130.0);
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(DIM(), "BUILDING");
            ui.same_line_with_pos(c_hp);
            ui.text_colored(DIM(), "HEALTH");
            ui.same_line_with_pos(c_phase);
            ui.text_colored(DIM(), "STATE");
            ui.same_line_with_pos(c_pos);
            ui.text_colored(DIM(), "POSITION");
        }
        ui.child_window("buildingrows").build(|| {
            let clip = ListClipper::new(snap.rows.len() as i32).begin(ui);
            for i in clip.iter() {
                let r = &snap.rows[i as usize];
                let _id = ui.push_id_usize(i as usize);
                ui.text_colored(theme::parchment(), short_building_name(&r.identifier));
                if ui.is_item_hovered() {
                    ui.tooltip_text(format!("{}\nentity {}  structure {}", r.identifier, r.entity_id, r.structure_id));
                }
                ui.same_line_with_pos(c_hp);
                // Flag poles and power nodes have an Invulnerable damage model with 0/1 health.
                match r.health {
                    _ if r.invulnerable => ui.text_colored(DIM(), "invuln."),
                    Some((c, m)) => {
                        let pct = c / m * 100.0;
                        let col = if pct < 35.0 { RED() } else if pct < 70.0 { theme::gold() } else { GREEN() };
                        ui.text_colored(col, format!("{pct:.0}%"));
                        if ui.is_item_hovered() {
                            ui.tooltip_text(format!("{c:.0} / {m:.0}"));
                        }
                    }
                    None => ui.text_colored(DIM(), "-"),
                }
                ui.same_line_with_pos(c_phase);
                let (state, col) = match r.phase {
                    3 if r.producing => ("producing".to_string(), GREEN()),
                    3 if r.researching => ("researching".to_string(), GREEN()),
                    3 if r.upgrading => ("upgrading".to_string(), GREEN()),
                    3 => ("idle".to_string(), theme::parchment()),
                    0..=2 => (
                        match r.progress {
                            Some(p) => format!("building {p:.0}%"),
                            None => "building".to_string(),
                        },
                        theme::gold(),
                    ),
                    _ => (r.phase_name.to_lowercase(), DIM()),
                };
                ui.text_colored(col, state);
                ui.same_line_with_pos(c_pos);
                if r.x.is_finite() && r.y.is_finite() {
                    ui.text_colored(DIM(), format!("{:.0}, {:.0}", r.x, r.y));
                } else {
                    ui.text_colored(DIM(), "-");
                }
                ui.same_line_with_pos(c_btn);
                if ui.small_button("inspect") {
                    *open_obj = Some(r.addr);
                }
            }
        });
    }

    /// ENEMY page: every enemy slot (game's IsEnemy rule) with resources, units and
    /// buildings. Read-only worker snapshot.
    /// MAP page: the worker's map snapshot (positions, hits, fight zones), drawn only.
    fn draw_map(&mut self, ui: &Ui) {
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), "MAP");
        }
        let snap = self.sh.map.lock().ok().and_then(|m| m.clone());
        let Some(m) = snap else {
            ui.text_colored(DIM(), "Collecting positions…");
            return;
        };
        if !m.error.is_empty() {
            ui.text_colored(RED(), &m.error);
        }
        ui.same_line();
        ui.text_colored(
            DIM(),
            format!(
                "ours {} units  \u{2022}  enemy {} units  \u{2022}  {} fight(s)  \u{2022}  enemy squads at our base: {}",
                m.our_units.len(),
                m.enemy_units.len(),
                m.fights.len(),
                m.enemies_at_base
            ),
        );
        let [x0, y0, x1, y1] = m.bounds;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let avail = ui.content_region_avail();
        let side = avail[0].min(avail[1] - self.s(90.0)).max(self.s(200.0));
        let p0 = ui.cursor_screen_pos();
        let span = (x1 - x0).max(y1 - y0);
        // World -> screen (north up: larger y is higher on screen).
        let to = |x: f32, y: f32| [p0[0] + (x - x0) / span * side, p0[1] + side - (y - y0) / span * side];
        let dl = ui.get_window_draw_list();
        dl.add_rect(p0, [p0[0] + side, p0[1] + side], [0.05, 0.05, 0.05, 0.85]).filled(true).build();
        dl.add_rect(p0, [p0[0] + side, p0[1] + side], theme::brass()).thickness(self.s(1.0)).build();
        let ours = GREEN();
        let foe = RED();
        let hit = [1.0, 0.95, 0.4, 1.0];
        for (dots, col) in [(&m.our_buildings, ours), (&m.enemy_buildings, foe)] {
            for d in dots.iter() {
                let c = to(d.x, d.y);
                let r = self.s(4.5);
                dl.add_rect([c[0] - r, c[1] - r], [c[0] + r, c[1] + r], col).thickness(self.s(1.5)).build();
                if d.hit {
                    dl.add_rect([c[0] - r - 2.0, c[1] - r - 2.0], [c[0] + r + 2.0, c[1] + r + 2.0], hit).thickness(self.s(1.5)).build();
                }
            }
        }
        for (dots, col) in [(&m.our_units, ours), (&m.enemy_units, foe)] {
            for d in dots.iter() {
                let c = to(d.x, d.y);
                dl.add_circle(c, self.s(3.0), col).filled(true).build();
                if d.hit {
                    dl.add_circle(c, self.s(5.5), hit).thickness(self.s(1.2)).build();
                }
            }
        }
        for f in &m.fights {
            let c = to(f.x, f.y);
            dl.add_circle(c, (f.radius / span * side).max(self.s(10.0)), theme::gold()).thickness(self.s(2.0)).build();
        }
        // Hover: nearest dot's name.
        let mouse = ui.io().mouse_pos;
        if mouse[0] >= p0[0] && mouse[0] <= p0[0] + side && mouse[1] >= p0[1] && mouse[1] <= p0[1] + side {
            let near = m
                .our_units
                .iter()
                .map(|d| (d, "ours"))
                .chain(m.enemy_units.iter().map(|d| (d, "enemy")))
                .chain(m.our_buildings.iter().map(|d| (d, "our building")))
                .chain(m.enemy_buildings.iter().map(|d| (d, "enemy building")))
                .map(|(d, who)| {
                    let c = to(d.x, d.y);
                    ((c[0] - mouse[0]).powi(2) + (c[1] - mouse[1]).powi(2), d, who)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((d2, d, who)) = near {
                if d2 <= self.s(12.0).powi(2) {
                    ui.tooltip_text(format!(
                        "{} ({who}){}{}\n({:.0}, {:.0})",
                        d.label,
                        d.health.map(|h| format!("  {:.0}%", h * 100.0)).unwrap_or_default(),
                        if d.hit { "  under fire" } else { "" },
                        d.x,
                        d.y
                    ));
                }
            }
        }
        ui.dummy([side, side]);
        ui.text_colored(DIM(), "green: ours  \u{2022}  red: enemy  \u{2022}  squares: buildings  \u{2022}  yellow ring: hit in the last 5 s  \u{2022}  gold circle: fight");
        for f in m.fights.iter().take(4) {
            ui.text_colored(
                theme::gold(),
                format!("fight: {} ours vs {} enemy{}", f.ours, f.enemies, f.where_text()),
            );
        }
    }

    /// GAMEMASTER page (empty for now; features are added here as the user asks for them).
    fn draw_gamemaster(&mut self, ui: &Ui) {
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), "GAMEMASTER");
        }
        ui.text_colored(DIM(), "Coordinates every automation to win, and learns from every match.");
        ui.separator();
        let mut on = self.sh.gm_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("GAMEMASTER IN CONTROL OF SPENDING", &mut on) {
                self.sh.gm_enabled.store(on, Ordering::Relaxed);
                log!("gm: {} (overlay)", if on { "on" } else { "off" });
            }
        }
        if !crate::gamemaster::GM_ARMED {
            ui.text_colored(theme::gold(), "Watch-only for now: it shows what it would buy, the features still decide.");
        }
        let ev = crate::gamemaster::EVAL.lock().ok().and_then(|e| e.clone()).unwrap_or_default();
        if !ev.error.is_empty() {
            ui.text_colored(DIM(), &ev.error);
        } else {
            ui.text_colored(theme::parchment(), &ev.posture);
            if let Some(i) = ev.decision {
                let x = &ev.proposals[i];
                ui.text_colored(GREEN(), format!("NEXT: {} {}  ->  {}", x.kind.to_uppercase(), crate::gamemaster::short(&x.label), crate::gamemaster::short(&x.target)));
            }
            ui.text_wrapped(&ev.why);
            ui.text_colored(DIM(), format!("grant: {}   |   wargear backlog {:.0}", ev.granted, ev.backlog));
            if ui.collapsing_header("proposals", TreeNodeFlags::DEFAULT_OPEN) {
                let c1 = self.s(70.0);
                let c2 = c1 + self.s(240.0);
                let c3 = c2 + self.s(170.0);
                let c4 = c3 + self.s(70.0);
                for (i, x) in ev.proposals.iter().take(12).enumerate() {
                    let _id = ui.push_id_usize(i);
                    let col = if Some(i) == ev.decision { theme::gold() } else { theme::parchment() };
                    ui.text_colored(DIM(), format!("T{} {}", x.tier, x.kind));
                    ui.same_line_with_pos(c1);
                    ui.text_colored(col, crate::gamemaster::short(&x.label));
                    if ui.is_item_hovered() {
                        ui.tooltip_text(format!("{}\non {}\n{}", x.label, x.target, x.note));
                    }
                    ui.same_line_with_pos(c2);
                    ui.text_colored(DIM(), crate::gamemaster::short(&x.target));
                    ui.same_line_with_pos(c3);
                    ui.text_colored(DIM(), format!("{:.1}", x.score));
                    ui.same_line_with_pos(c4);
                    ui.text_colored(if x.affordable { GREEN() } else { DIM() }, if x.affordable { "affordable" } else { "short" });
                }
            }
        }
        ui.separator();
        let mut rec = self.sh.gm_record.load(Ordering::Relaxed);
        if ui.checkbox("RECORD MATCHES (read-only, feeds the learning)", &mut rec) {
            self.sh.gm_record.store(rec, Ordering::Relaxed);
            log!("gm: record {} (overlay)", if rec { "on" } else { "off" });
        }
        ui.text_colored(theme::parchment(), crate::gmrecord::status_line());
        let mut learn = self.sh.gm_learn.load(Ordering::Relaxed);
        if ui.checkbox("LEARN FROM MATCHES (skirmish and each mission on their own track)", &mut learn) {
            self.sh.gm_learn.store(learn, Ordering::Relaxed);
            log!("gm: learn {} (overlay)", if learn { "on" } else { "off" });
        }
        // Only this battle's context (render thread: cached data only).
        let battle = self.sh.player.lock().ok().and_then(|p| p.as_ref().map(|p| p.battle)).unwrap_or(0);
        match crate::gamemaster::context_cached().filter(|c| c.battle == battle) {
            Some(c) => ui.text_colored(
                DIM(),
                format!(
                    "{} vs {} | track: {} | strategy profile: {}",
                    c.faction,
                    c.enemy_key,
                    if c.mode.is_empty() { "unknown (not learned)" } else { &c.mode },
                    c.profile
                ),
            ),
            None if battle != 0 => ui.text_colored(
                DIM(),
                "No learning context for this battle yet. None is made when the enemy line-up is withheld (networked matches); then learning does not apply.",
            ),
            None => {}
        }
        ui.text_colored(DIM(), "After each recorded result the model refits itself (dow4-inject gm fit); details: dow4-inject gm model.");
    }

    fn draw_enemy(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let snap = self.sh.enemy.lock().ok().and_then(|e| e.clone());
        let Some(snap) = snap else {
            ui.text_colored(DIM(), "Collecting enemies…");
            return;
        };
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(RED(), format!("ENEMY  {}", snap.players.len()));
        }
        ui.same_line();
        let units: usize = snap.players.iter().map(|p| p.units.len()).sum();
        let blds: usize = snap.players.iter().map(|p| p.buildings.len()).sum();
        ui.text_colored(DIM(), format!("{units} units  \u{2022}  {blds} buildings  \u{2022}  tick {}", snap.tick));
        if !snap.error.is_empty() {
            ui.text_colored(RED(), &snap.error);
            return;
        }
        if snap.players.is_empty() {
            ui.text_colored(DIM(), "No enemy slots in this battle.");
            return;
        }
        ui.separator();

        let c_hp = self.s(300.0);
        let c_n = c_hp + self.s(80.0);
        let c_pos = c_n + self.s(150.0);
        let c_btn = c_pos + self.s(130.0);
        let health_cell = |ui: &Ui, h: Option<(f32, f32)>| match h {
            Some((c, m)) => {
                let pct = c / m * 100.0;
                let col = if pct < 35.0 { RED() } else if pct < 70.0 { theme::gold() } else { GREEN() };
                ui.text_colored(col, format!("{pct:.0}%"));
                if ui.is_item_hovered() {
                    ui.tooltip_text(format!("{c:.0} / {m:.0}"));
                }
            }
            None => ui.text_colored(DIM(), "-"),
        };
        let pos_cell = |ui: &Ui, x: f32, y: f32| {
            if x.is_finite() && y.is_finite() {
                ui.text_colored(DIM(), format!("{x:.0}, {y:.0}"));
            } else {
                ui.text_colored(DIM(), "-");
            }
        };

        for (pi, p) in snap.players.iter().enumerate() {
            let _pid = ui.push_id_usize(pi);
            let who = if !p.has_operator {
                "no operator".to_string()
            } else {
                format!("{}{}", if p.name.is_empty() { "?" } else { &p.name }, if p.ai { "  (AI)" } else { "" })
            };
            let label = format!("{}  \u{2014}  {}  \u{2022}  slot {}###enemy{}", who, p.faction.to_uppercase(), p.slot, p.slot);
            let open = {
                let _f = self.font(ui, self.fonts.heading());
                ui.collapsing_header(&label, TreeNodeFlags::DEFAULT_OPEN)
            };
            if !open {
                continue;
            }
            ui.indent();
            if !p.sub_faction.is_empty() {
                ui.text_colored(DIM(), format!("{}  \u{2022}  team {}", p.sub_faction, p.team));
            }
            for n in &p.notes {
                ui.text_colored(RED(), n);
            }
            // Resources on one line.
            for (ri, r) in p.resources.iter().filter(|r| !r.ignored).enumerate() {
                if ri > 0 {
                    ui.same_line();
                }
                ui.text_colored(DIM(), r.name.to_uppercase());
                ui.same_line();
                let v = if r.balance.is_finite() { format!("{:.0}", r.balance.floor()) } else { "??".into() };
                let v = if r.limit > 0.0 { format!("{v}/{:.0}", r.limit) } else { v };
                ui.text_colored(theme::parchment(), format!("{v}  "));
            }

            // Units.
            ui.text_colored(theme::gold(), format!("UNITS  {}", p.units.len()));
            for (ui_i, u) in p.units.iter().enumerate() {
                let _id = ui.push_id_usize(ui_i);
                ui.text_colored(theme::parchment(), short_unit_name(&u.identifier));
                if ui.is_item_hovered() {
                    ui.tooltip_text(format!("{}\nentity {}  unit {}", u.identifier, u.entity_id, u.unit_id));
                }
                ui.same_line_with_pos(c_hp);
                health_cell(ui, u.health);
                ui.same_line_with_pos(c_n);
                let (state, col) = if u.retreating {
                    ("retreating".to_string(), RED())
                } else if u.attached_to >= 0 {
                    ("attached".to_string(), theme::gold())
                } else if u.in_reserve {
                    ("reserve".to_string(), DIM())
                } else {
                    (format!("{} models", u.members.max(0)), GREEN())
                };
                ui.text_colored(col, state);
                ui.same_line_with_pos(c_pos);
                pos_cell(ui, u.x, u.y);
                ui.same_line_with_pos(c_btn);
                if ui.small_button("inspect") {
                    *open_obj = Some(u.addr);
                }
            }

            // Buildings.
            ui.text_colored(theme::gold(), format!("BUILDINGS  {}", p.buildings.len()));
            for (bi, b) in p.buildings.iter().enumerate() {
                let _id = ui.push_id_usize(10_000 + bi);
                ui.text_colored(theme::parchment(), short_building_name(&b.identifier));
                if ui.is_item_hovered() {
                    ui.tooltip_text(format!("{}\nentity {}  structure {}", b.identifier, b.entity_id, b.structure_id));
                }
                ui.same_line_with_pos(c_hp);
                if b.invulnerable {
                    ui.text_colored(DIM(), "invuln.");
                } else {
                    health_cell(ui, b.health);
                }
                ui.same_line_with_pos(c_n);
                let (state, col) = match b.phase {
                    3 if b.producing => ("producing".to_string(), GREEN()),
                    3 if b.researching => ("researching".to_string(), GREEN()),
                    3 if b.upgrading => ("upgrading".to_string(), GREEN()),
                    3 => ("idle".to_string(), theme::parchment()),
                    0..=2 => (b.progress.map(|v| format!("building {v:.0}%")).unwrap_or_else(|| "building".into()), theme::gold()),
                    _ => (b.phase_name.to_lowercase(), DIM()),
                };
                ui.text_colored(col, state);
                ui.same_line_with_pos(c_pos);
                pos_cell(ui, b.x, b.y);
                ui.same_line_with_pos(c_btn);
                if ui.small_button("inspect") {
                    *open_obj = Some(b.addr);
                }
            }
            ui.unindent();
            ui.spacing();
        }
    }

    /// WARGEAR page with LIST / AUTO sub-tabs.
    fn draw_wargear_tabs(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let mut auto_visible = false;
        let req = self.sh.wargear_tab_request.swap(0, Ordering::SeqCst);
        if let Some(_tb) = ui.tab_bar("wargear_tabs") {
            let hf = self.fonts.heading();
            let tab = |label: &str, select: bool| {
                let _f = hf.map(|id| ui.push_font(id));
                let flags = if select { hudhook::imgui::TabItemFlags::SET_SELECTED } else { hudhook::imgui::TabItemFlags::empty() };
                ui.tab_item_with_flags(label, None, flags)
            };
            if let Some(_t) = tab("LIST", req == 1) {
                self.draw_wargear(ui, open_obj);
            }
            if let Some(_t) = tab("AUTO", req == 2) {
                auto_visible = true;
                static WG_AUTO_DRAWN: std::sync::Once = std::sync::Once::new();
                WG_AUTO_DRAWN.call_once(|| log!("WARGEAR AUTO tab drawn"));
                self.draw_wargear_auto(ui);
            }
        }
        self.sh.autowargear_visible.store(auto_visible, Ordering::Relaxed);
    }

    /// One reserve input (typed value applied on commit, +/- applied immediately).
    fn reserve_input(&self, ui: &Ui, id: &str, edit: &mut i32, store: &std::sync::atomic::AtomicU32) {
        let current = store.load(Ordering::Relaxed) as i32;
        if *edit < 0 {
            *edit = current;
        }
        ui.set_next_item_width(self.s(130.0));
        let changed = ui.input_int(id, edit).step(50).build();
        if ui.is_item_deactivated_after_edit() || (changed && !ui.is_item_active()) {
            let v = (*edit).clamp(0, 100_000);
            *edit = v;
            store.store(v as u32, Ordering::Relaxed);
        } else if !ui.is_item_active() && *edit != current {
            *edit = current;
        }
    }

    /// WARGEAR > AUTO: auto-buy single-choice upgrades.
    fn draw_wargear_auto(&mut self, ui: &Ui) {
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), "WARGEAR AUTOMATION");
        }
        ui.text_colored(DIM(), "Buys upgrades for you automatically.");
        ui.separator();
        let mut on = self.sh.autowargear_enabled.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-BUY WARGEAR", &mut on) {
                self.sh.autowargear_enabled.store(on, Ordering::Relaxed);
                log!("autowargear: {}", if on { "on (overlay)" } else { "off (overlay)" });
            }
        }
        ui.text_wrapped(
            "Fills free upgrade slots that offer exactly one choice, one purchase at a time, using the \
             game's own upgrade order (the game still checks requirements and cost). Slots with several \
             choices, or a locked choice, are left to you. Units in reserve or using an ability wait.",
        );
        let mut smart = self.sh.autowargear_smart.load(Ordering::Relaxed);
        {
            let _f = self.font(ui, self.fonts.heading());
            if ui.checkbox("AUTO-BUY-SMART-WARGEAR", &mut smart) {
                self.sh.autowargear_smart.store(smart, Ordering::Relaxed);
                log!("autowargear: smart {}", if smart { "on (overlay)" } else { "off (overlay)" });
            }
        }
        ui.text_wrapped(
            "For slots with several weapon choices, scores every choice against the enemy units \
             you currently face (their armour, armour class, invulnerable saves and health, with \
             the game's own damage formula) and buys the best one. It waits until the same choice \
             has won three checks in a row and clearly beats the others, and leaves non-weapon \
             choices (traits, abilities) to you. Uses the slot kinds and reserve below.",
        );
        ui.text("Slot kinds:");
        for (label, flag) in [
            ("Wargear (weapon, equipment, trait)", &self.sh.autowargear_gear),
            ("More models", &self.sh.autowargear_models),
            ("Nob", &self.sh.autowargear_nob),
            ("Buildings", &self.sh.autowargear_buildings),
        ] {
            let mut v = flag.load(Ordering::Relaxed);
            if ui.checkbox(label, &mut v) {
                flag.store(v, Ordering::Relaxed);
                log!("autowargear: kind '{label}' {}", if v { "on" } else { "off" });
            }
        }
        ui.text("Keep at least");
        ui.same_line();
        let mut req = self.wg_req_edit;
        self.reserve_input(ui, "##wg_req", &mut req, &self.sh.autowargear_reserve_req);
        self.wg_req_edit = req;
        ui.same_line();
        ui.text("requisition and");
        ui.same_line();
        let mut pow = self.wg_pow_edit;
        self.reserve_input(ui, "##wg_pow", &mut pow, &self.sh.autowargear_reserve_power);
        self.wg_pow_edit = pow;
        ui.same_line();
        ui.text("power");
        ui.text_colored(DIM(), "Reserve is checked against the upgrade's base cost; modifiers can change the real price a little.");

        let st = crate::autowargear::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
        if !st.gate.is_empty() {
            ui.text_colored(theme::gold(), &st.gate);
        }
        ui.text_colored(DIM(), format!("upgrades started: {}", crate::autocast::UPGRADES_SENT.load(Ordering::Relaxed)));
        for e in st.events.iter().take(3) {
            ui.text_colored(theme::gold(), e);
        }
        if ui.collapsing_header("free slots", TreeNodeFlags::DEFAULT_OPEN) {
            let c_slot = self.s(210.0);
            let c_opt = c_slot + self.s(130.0);
            let c_state = c_opt + self.s(260.0);
            for (i, r) in st.rows.iter().enumerate() {
                let _id = ui.push_id_usize(i);
                ui.text_colored(if r.pick { theme::gold() } else { theme::parchment() }, short_unit_name(&r.entity));
                ui.same_line_with_pos(c_slot);
                ui.text_colored(DIM(), &r.tag);
                ui.same_line_with_pos(c_opt);
                ui.text_colored(theme::parchment(), if r.option.is_empty() { "-" } else { r.option.trim_start_matches("upg_") });
                if !r.cost.is_empty() && ui.is_item_hovered() {
                    ui.tooltip_text(format!("base cost: {}", r.cost));
                }
                ui.same_line_with_pos(c_state);
                let col = if r.state.starts_with("buy") || r.state.starts_with("would buy") { GREEN() } else { DIM() };
                ui.text_colored(col, &r.state);
            }
            if st.rows.is_empty() {
                ui.text_colored(DIM(), "No free slots.");
            }
        }
    }

    /// WARGEAR page: upgrade slots of the local player's units and buildings
    /// (worker snapshot, read-only).
    fn draw_wargear(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        use crate::wargear::{SLOT_INSTALLED, SLOT_UPGRADING};
        let snap = self.sh.wargear.lock().ok().and_then(|w| w.clone());
        let Some(snap) = snap else {
            ui.text_colored(DIM(), "Collecting wargear…");
            return;
        };
        let installed: usize = snap.entities.iter().map(|e| e.installed_count()).sum();
        let slots: usize = snap.entities.iter().map(|e| e.slots.len()).sum();
        let busy: usize = snap.entities.iter().flat_map(|e| e.slots.iter()).filter(|s| s.state == SLOT_UPGRADING).count();
        {
            let _f = self.font(ui, self.fonts.heading());
            ui.text_colored(theme::gold(), format!("WARGEAR  {installed} / {slots}"));
        }
        ui.same_line();
        ui.text_colored(DIM(), format!("slots filled  \u{2022}  {busy} upgrading  \u{2022}  {} units & buildings", snap.entities.len()));
        if !snap.error.is_empty() {
            ui.text_colored(RED(), &snap.error);
            if snap.entities.is_empty() {
                return;
            }
        }
        ui.separator();

        let c_state = self.s(220.0);
        let c_what = c_state + self.s(110.0);
        let c_btn = c_what + self.s(330.0);
        for (ei, e) in snap.entities.iter().enumerate() {
            if e.slots.is_empty() {
                continue;
            }
            let _eid = ui.push_id_usize(ei);
            let name = if e.name.is_empty() {
                format!("entity {}", e.entity_id)
            } else if e.is_building {
                short_building_name(&e.name)
            } else {
                short_unit_name(&e.name)
            };
            ui.text_colored(theme::gold(), &name);
            if ui.is_item_hovered() {
                ui.tooltip_text(format!("{}\nentity {}", if e.name.is_empty() { "?" } else { &e.name }, e.entity_id));
            }
            ui.same_line();
            ui.text_colored(DIM(), format!("{}/{}", e.installed_count(), e.slots.len()));
            ui.indent();
            for (si, s) in e.slots.iter().enumerate() {
                let _sid = ui.push_id_usize(si);
                ui.text_colored(theme::parchment(), if s.tag.is_empty() { "-" } else { &s.tag });
                ui.same_line_with_pos(c_state);
                match s.state {
                    SLOT_INSTALLED => ui.text_colored(GREEN(), "installed"),
                    SLOT_UPGRADING => ui.text_colored(theme::gold(), "upgrading"),
                    _ => ui.text_colored(DIM(), "free"),
                }
                ui.same_line_with_pos(c_what);
                match (&s.progress, &s.installed) {
                    (Some((id, p, t)), _) => {
                        let frac = if *t > 0.0 { (p / t).clamp(0.0, 1.0) } else { 0.0 };
                        ProgressBar::new(frac)
                            .size([self.s(300.0), ui.text_line_height()])
                            .overlay_text(format!("{} {:.0}%", id.trim_start_matches("upg_"), frac * 100.0))
                            .build(ui);
                    }
                    (None, Some(i)) => ui.text_colored(theme::parchment(), i.trim_start_matches("upg_")),
                    (None, None) => {
                        let shown = s.options.iter().filter(|o| o.status != 1).count();
                        ui.text_colored(DIM(), format!("{shown} options"));
                    }
                }
                if !s.options.is_empty() && ui.is_item_hovered() {
                    let lines: Vec<String> = s
                        .options
                        .iter()
                        .map(|o| match o.status {
                            0 => o.identifier.clone(),
                            1 => format!("{}  (hidden)", o.identifier),
                            2 => format!("{}  (locked)", o.identifier),
                            _ => o.identifier.clone(),
                        })
                        .collect();
                    ui.tooltip_text(lines.join("\n"));
                }
                ui.same_line_with_pos(c_btn);
                if ui.small_button("inspect") {
                    *open_obj = Some(s.addr);
                }
            }
            ui.unindent();
        }
    }

    fn draw_dossier(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let snap = self.sh.dossier.lock().ok().and_then(|d| d.clone());
        let mut close = false;
        let title_font = self.font(ui, self.fonts.heading());
        ui.window("UNIT DOSSIER###dossier")
            .size([self.s(760.0), self.s(720.0)], Condition::FirstUseEver)
            .position([self.s(1000.0), self.s(260.0)], Condition::FirstUseEver)
            .build(|| {
                let _body = self.font(ui, self.fonts.body);
                let Some(d) = snap.as_ref() else {
                    ui.text_colored(DIM(), "Reading unit…");
                    if ui.small_button("close") {
                        close = true;
                    }
                    return;
                };
                static DRAWN: std::sync::Once = std::sync::Once::new();
                DRAWN.call_once(|| log!("dossier window drawn ({} sections)", d.sections.len()));
                {
                    let _f = self.font(ui, self.fonts.banner());
                    ui.text_colored(theme::gold(), if d.identifier.is_empty() { "unit" } else { &d.identifier });
                }
                ui.text_colored(DIM(), format!("unit {}  \u{2022}  entity {}", d.unit_id, d.entity_id));
                ui.same_line();
                if ui.small_button("close") {
                    close = true;
                }
                if !d.error.is_empty() {
                    ui.text_colored(RED(), &d.error);
                }
                ui.separator();

                // Headline values.
                let col = self.s(150.0);
                let w = (ui.content_region_avail()[0] - col).max(self.s(80.0));
                let label = |t: &str| {
                    ui.text_colored(DIM(), t);
                    ui.same_line_with_pos(col);
                };
                if let Some((cur, max)) = d.health {
                    label("HEALTH");
                    let frac = if max > 0.0 { (cur / max).clamp(0.0, 1.0) } else { 0.0 };
                    ProgressBar::new(frac).size([w, ui.text_line_height()]).overlay_text(format!("{cur:.0} / {max:.0}")).build(ui);
                }
                if let Some(a) = d.armor {
                    label("ARMOR");
                    ui.text_colored(GREEN(), format!("{a:.1}"));
                }
                if let Some(g) = &d.garrison {
                    label("GARRISON");
                    let hp = g.health.map(|(c, m)| format!("  \u{2022}  bunker {c:.0} / {m:.0}")).unwrap_or_default();
                    ui.text_colored(theme::gold(), format!("inside a bunker (structure {}){hp}", g.structure_id));
                }
                if let Some((to, name)) = &d.attached_to {
                    label("ATTACHED TO");
                    ui.text_colored(theme::gold(), format!("{} (unit {to})", short_unit_name(name)));
                }
                if let Some((alive, n)) = d.models_alive {
                    label("MODELS");
                    if n == 0 && d.attached_to.is_some() {
                        // The game moves an attached squad's models into the hero's damage model.
                        let (a, t) = d.pool_models.unwrap_or((0, 0));
                        ui.text_colored(GREEN(), format!("{a} alive / {t}  (counted in the unit it is attached to)"));
                    } else if n == 0 && d.garrison.is_some() {
                        ui.text_colored(DIM(), "inside the bunker");
                    } else {
                        ui.text_colored(GREEN(), format!("{alive} alive / {n}"));
                    }
                }
                if let Some((lvl, xp)) = d.veterancy {
                    label("VETERANCY");
                    ui.text_colored(GREEN(), format!("level {lvl}  \u{2022}  {xp:.0} xp"));
                }
                label("UPGRADES");
                if d.upgrades_installed.is_empty() {
                    ui.text_colored(DIM(), "none installed");
                } else {
                    ui.text_colored(theme::parchment(), d.upgrades_installed.join(", "));
                }
                for (n, p) in &d.upgrades_in_progress {
                    label("  IN PROGRESS");
                    ProgressBar::new(p.clamp(0.0, 1.0)).size([w, ui.text_line_height()]).overlay_text(n.as_str()).build(ui);
                }
                label("WEAPONS");
                ui.text_colored(theme::parchment(), if d.weapons.is_empty() { "-".to_string() } else { d.weapons.join(", ") });
                label("ABILITIES");
                ui.text_colored(theme::parchment(), if d.abilities.is_empty() { "-".to_string() } else { d.abilities.join(", ") });
                ui.separator();

                // Every linked object, grouped, with all of its fields.
                ui.child_window("dossier_sections").build(|| {
                    for group in crate::dossier::GROUPS {
                        let secs: Vec<_> = d.sections.iter().enumerate().filter(|(_, s)| s.group == group).collect();
                        if secs.is_empty() {
                            continue;
                        }
                        let open = {
                            let _f = self.font(ui, self.fonts.heading());
                            ui.collapsing_header(format!("{group} ({})###g{group}", secs.len()), TreeNodeFlags::empty())
                        };
                        if !open {
                            continue;
                        }
                        for (si, sec) in secs {
                            let _id = ui.push_id_usize(si);
                            if let Some(_t) = ui.tree_node_config(&sec.title).push() {
                                ui.text_colored(DIM(), format!("{}  @0x{:X}", sec.class, sec.addr));
                                ui.same_line();
                                if ui.small_button("inspect") {
                                    *open_obj = Some(sec.addr);
                                }
                                if !sec.error.is_empty() {
                                    ui.text_colored(RED(), &sec.error);
                                }
                                let vcol = (ui.content_region_avail()[0] * 0.5).clamp(self.s(160.0), self.s(420.0));
                                for (ri, r) in sec.rows.iter().enumerate() {
                                    let _rid = ui.push_id_usize(ri);
                                    ui.text(&r.name);
                                    if ui.is_item_hovered() {
                                        ui.tooltip_text(&r.ty);
                                    }
                                    ui.same_line_with_pos(vcol);
                                    ui.text_colored(GREEN(), &r.value);
                                    if r.ref_addr != 0 {
                                        ui.same_line();
                                        if ui.small_button("inspect") {
                                            *open_obj = Some(r.ref_addr);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !d.notes.is_empty() && ui.collapsing_header("CHECKS", TreeNodeFlags::empty()) {
                        for n in &d.notes {
                            let bad = n.contains("MISMATCH") || n.contains("failed") || n.contains("not ");
                            ui.text_colored(if bad { RED() } else { DIM() }, n);
                        }
                    }
                });
                self.corners(ui);
            });
        drop(title_font);
        if close {
            self.sh.dossier_unit.store(i64::MIN, Ordering::Relaxed);
        }
    }

    fn draw_classes(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let Some(ix) = self.sh.index.get().cloned() else {
            ui.text("Index not ready yet…");
            return;
        };
        let list_w = (ui.content_region_avail()[0] * 0.42).clamp(self.s(150.0), self.s(460.0));
        ui.set_next_item_width(list_w);
        ui.input_text("##filter", &mut self.filter).hint("class name contains… (2+ chars)").build();
        ui.same_line();
        ui.text_colored(DIM(), format!("{} matches", self.results.len()));

        let mut new_sel = None;
        ui.child_window("classlist").size([list_w, 0.0]).border(true).build(|| {
            let clip = ListClipper::new(self.results.len() as i32).begin(ui);
            for row in clip.iter() {
                let ci = self.results[row as usize];
                let c = &ix.classes[ci];
                let _id = ui.push_id_usize(ci);
                if ui.selectable_config(&c.full_name).selected(self.selected == Some(ci)).build() {
                    new_sel = Some(ci);
                }
            }
        });
        if new_sel.is_some() {
            self.selected = new_sel;
        }
        ui.same_line();
        ui.child_window("classinfo").border(true).build(|| {
            let Some(ci) = self.selected else {
                ui.text_colored(DIM(), "Select a class.");
                return;
            };
            let c = ix.classes[ci].clone();
            {
                let _f = self.font(ui, self.fonts.heading());
                ui.text_colored(theme::gold(), &c.full_name);
            }
            ui.text_colored(DIM(), format!("{}  klass 0x{:X}  size 0x{:X}", c.image, c.ptr, c.instance_size));
            if !c.parent_name.is_empty() {
                ui.text_colored(DIM(), format!("parent: {}", c.parent_name));
            }

            let value_col = (ui.content_region_avail()[0] * 0.55).clamp(self.s(140.0), self.s(380.0));
            let statics: Vec<_> = c.fields.iter().filter(|f| f.is_static).collect();
            if !statics.is_empty() && self.heading(ui, "STATIC FIELDS") {
                let base = self.sh.api.get().map(|a| static_base(a, c.ptr)).unwrap_or(0);
                if base == 0 {
                    ui.text_colored(RED(), "class not initialised (no static storage yet)");
                }
                for (i, f) in statics.iter().enumerate() {
                    let _id = ui.push_id_usize(i);
                    let val = if f.is_const {
                        "const".into()
                    } else if f.is_thread_static {
                        "thread-static".into()
                    } else if base == 0 {
                        "-".into()
                    } else {
                        self.sh.fmt(f.kind, base.wrapping_add(f.offset))
                    };
                    ui.text(format!("{} {}", f.type_name, f.name));
                    ui.same_line_with_pos(value_col);
                    ui.text_colored(GREEN(), &val);
                    if base != 0 && !f.is_const && !f.is_thread_static && matches!(f.kind, Kind::Obj | Kind::Array | Kind::Unknown) {
                        if let Some(p) = mem::read_ptr(base.wrapping_add(f.offset)).filter(|&p| p != 0) {
                            ui.same_line();
                            if ui.small_button("inspect") {
                                *open_obj = Some(p);
                            }
                        }
                    }
                }
            }

            let inst: Vec<_> = c.fields.iter().filter(|f| !f.is_static).collect();
            if !inst.is_empty() && self.heading(ui, "INSTANCE FIELDS") {
                for f in inst {
                    ui.text_colored(DIM(), format!("+0x{:<5X}", f.offset));
                    ui.same_line();
                    ui.text(format!("{} {}", f.type_name, f.name));
                }
            }
            if !c.methods.is_empty() && {
                let _f = self.font(ui, self.fonts.heading());
                ui.collapsing_header("METHODS", TreeNodeFlags::empty())
            } {
                for m in &c.methods {
                    let rva = m.rva.map(|r| format!("RVA 0x{r:X}")).unwrap_or_else(|| "-".into());
                    ui.text_colored(DIM(), format!("{rva:<14}"));
                    ui.same_line();
                    ui.text(&m.signature);
                }
            }
        });
    }

    fn draw_inspector(&mut self, ui: &Ui, open_obj: &mut Option<usize>) {
        let mut close = false;
        let mut back = false;
        let mut go: Option<usize> = None;
        let title_font = self.font(ui, self.fonts.heading());
        let (size, cond) = match self.resize_insp.take() {
            Some(r) if self.insp_size[0] > 0.0 => ([self.insp_size[0] * r, self.insp_size[1] * r], Condition::Always),
            _ => ([self.s(720.0), self.s(500.0)], Condition::FirstUseEver),
        };
        ui.window("AUSPEX  \u{2014}  OBJECT INSPECTOR###inspector")
            .size(size, cond)
            .position([self.s(1000.0), self.s(40.0)], Condition::FirstUseEver)
            .build(|| {
                self.insp_size = ui.window_size();
                let _body = self.font(ui, self.fonts.body);
                ui.set_next_item_width(self.s(220.0));
                if ui.input_text("##objaddr", &mut self.obj_input).hint("hex address").enter_returns_true(true).build() {
                    go = parse_hex(&self.obj_input);
                }
                ui.same_line();
                if ui.button("Go") {
                    go = parse_hex(&self.obj_input);
                }
                ui.same_line();
                if ui.button("Back") {
                    back = true;
                }
                ui.same_line();
                if ui.button("Close") {
                    close = true;
                }
                ui.separator();
                let Some(&obj) = self.obj_stack.last() else { return };
                let Some(k) = mem::read_ptr(obj) else {
                    ui.text_colored(RED(), format!("0x{obj:X} unreadable"));
                    return;
                };
                let Some(cls) = self.sh.class(k) else {
                    ui.text_colored(RED(), format!("0x{obj:X}: klass 0x{k:X} unknown (resolving…)"));
                    return;
                };
                {
                    let _f = self.font(ui, self.fonts.heading());
                    ui.text_colored(theme::gold(), &cls.full_name);
                }
                ui.text_colored(DIM(), format!("0x{obj:X}  \u{2022}  {}", cls.image));
                if let (Some(ix), true) = (self.sh.index.get(), cls.name.ends_with("[]")) {
                    let len = mem::read::<usize>(obj + ix.layout.array_length_offset).unwrap_or(0);
                    ui.text_colored(DIM(), format!("array length {len}"));
                }
                let value_col = (ui.content_region_avail()[0] * 0.55).clamp(self.s(160.0), self.s(440.0));
                ui.child_window("objfields").build(|| {
                    for (i, (owner, f)) in self.sh.instance_fields(&cls).into_iter().enumerate() {
                        let _id = ui.push_id_usize(i);
                        ui.text_colored(DIM(), format!("+0x{:<5X}", f.offset));
                        ui.same_line();
                        ui.text(format!("{owner}.{} : {}", f.name, f.type_name));
                        ui.same_line_with_pos(value_col);
                        ui.text_colored(GREEN(), self.sh.fmt(f.kind, obj + f.offset));
                        if matches!(f.kind, Kind::Obj | Kind::Array | Kind::Unknown) {
                            if let Some(p) = mem::read_ptr(obj + f.offset).filter(|&p| p != 0) {
                                ui.same_line();
                                if ui.small_button("inspect") {
                                    *open_obj = Some(p);
                                }
                            }
                        }
                    }
                });
                self.corners(ui);
            });
        drop(title_font);
        if let Some(a) = go {
            self.obj_stack.push(a);
        }
        if back && self.obj_stack.len() > 1 {
            self.obj_stack.pop();
            if let Some(a) = self.obj_stack.last() {
                self.obj_input = format!("{a:X}");
            }
        }
        if close {
            self.obj_stack.clear();
        }
    }

    fn draw_memory(&mut self, ui: &Ui) {
        ui.set_next_item_width(self.s(220.0));
        ui.input_text("address##mem", &mut self.mem_input).hint("hex address").build();
        ui.same_line();
        ui.set_next_item_width(self.s(130.0));
        ui.input_int("bytes", &mut self.mem_len).build();
        self.mem_len = self.mem_len.clamp(16, 4096);
        ui.same_line();
        if ui.small_button("inspect as object") {
            if let Some(a) = parse_hex(&self.mem_input) {
                self.open_object(a);
            }
        }
        ui.separator();
        match parse_hex(&self.mem_input) {
            Some(a) => {
                ui.child_window("hex").build(|| {
                    for line in mem::hexdump(a, self.mem_len as usize) {
                        // address column in brass, bytes in auspex green
                        let (addr, rest) = line.split_at(16.min(line.len()));
                        ui.text_colored(theme::brass(), addr);
                        ui.same_line();
                        ui.text_colored(if rest.contains("??") { RED() } else { GREEN() }, rest);
                    }
                });
            }
            None => ui.text_colored(DIM(), "enter a hex address"),
        }
    }
}

/// "unit_ork_warbossuniq_default" -> "warbossuniq".
fn short_unit_name(id: &str) -> String {
    let s = id.trim_start_matches("unit_");
    let s = s.split_once('_').map(|(_, rest)| rest).unwrap_or(s);
    s.trim_end_matches("_default").to_string()
}

/// bdg_ork_hq_s1 -> hq_s1 (drops the bdg_ prefix and the faction segment, e.g. ork / com).
fn short_building_name(id: &str) -> String {
    let s = id.trim_start_matches("bdg_");
    s.split_once('_').map(|(_, rest)| rest).unwrap_or(s).to_string()
}

fn parse_hex(s: &str) -> Option<usize> {
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    usize::from_str_radix(t, 16).ok().filter(|&v| v != 0)
}

impl ImguiRenderLoop for Overlay {
    fn initialize<'a>(&'a mut self, ctx: &mut Context, _render_context: &'a mut dyn RenderContext) {
        // Runs inside hudhook's Present hook: a panic here would abort the game.
        let r = catch_unwind(AssertUnwindSafe(|| {
            let [w, h] = ctx.io().display_size;
            self.auto_scale = theme::scale_for(h);
            // Unscaled themed style is kept as the base; sizes are re-derived on every scale change.
            let ti = self.wanted_theme();
            theme::set_current(ti);
            theme::apply_style(ctx.style_mut(), theme::current(), 1.0);
            self.base_style = Some(*ctx.style());
            self.applied_theme = Some(ti);
            // Bake fonts at the saved UI scale so text is native-sharp at that size.
            let user = self.sh.ui_scale();
            self.font_bake_user = user;
            // May run again if the pipeline is re-created: always overwrite the font ids.
            self.fonts = theme::add_fonts(ctx, &self.font_files, self.auto_scale * user);
            ctx.io_mut().mouse_draw_cursor = false;
            self.apply_scale(ctx, user);
            log!(
                "theme: {}; display {w}x{h}, auto scale {:.2}, ui scale {:.0}%; fonts {}",
                theme::current().key,
                self.auto_scale,
                user * 100.0,
                self.font_files.describe()
            );
        }));
        if r.is_err() {
            self.fonts = Fonts::default();
            log!("theme init panicked; using imgui defaults");
        }
    }

    fn before_render<'a>(&'a mut self, ctx: &mut Context, _render_context: &'a mut dyn RenderContext) {
        let r = catch_unwind(AssertUnwindSafe(|| {
            let ti = self.wanted_theme();
            if self.applied_theme.is_some() && self.applied_theme != Some(ti) {
                theme::set_current(ti);
                theme::apply_style(ctx.style_mut(), theme::current(), 1.0);
                self.base_style = Some(*ctx.style());
                let u = self.user_scale;
                self.apply_scale(ctx, u);
                self.applied_theme = Some(ti);
                let why = if self.sh.theme_override.load(Ordering::Relaxed) == 0 { "auto from faction" } else { "override" };
                log!("theme -> {} ({why})", theme::current().key);
            }
            let want = self.sh.ui_scale();
            if (want - self.user_scale).abs() > 0.001 && self.base_style.is_some() {
                let ratio = want / self.user_scale;
                self.apply_scale(ctx, want);
                // Shrink/grow the windows along with their contents.
                // Compound: several changes may happen while a window isn't drawn.
                self.resize_main = Some(self.resize_main.unwrap_or(1.0) * ratio);
                self.resize_insp = Some(self.resize_insp.unwrap_or(1.0) * ratio);
                log!("ui scale -> {:.0}%", want * 100.0);
            }
        }));
        if r.is_err() {
            self.panicked = true;
            log!("before_render panicked; drawing disabled");
        }
    }

    fn render(&mut self, ui: &mut Ui) {
        let n = self.sh.frames.fetch_add(1, Ordering::Relaxed);
        if n == 0 {
            log!("first overlay frame rendered (Present hook live)");
        }
        if n == 300 {
            log!("overlay heartbeat: 300 frames drawn, visible={}, panicked={}", self.visible, self.panicked);
        }
        self.poll_hotkey();
        match self.sh.page_request.swap(0, Ordering::SeqCst) {
            0 => {}
            i => {
                if let Some((p, name)) = PAGES.get(i as usize - 1) {
                    self.page = *p;
                    log!("page -> {name}");
                }
            }
        }
        self.sh.overlay_visible.store(self.visible && !self.panicked, Ordering::Relaxed);
        // The worker only walks the unit pool while this page is on screen.
        self.sh
            .units_visible
            .store(self.visible && !self.panicked && self.page == Page::Units, Ordering::Relaxed);
        self.sh
            .buildings_visible
            .store(self.visible && !self.panicked && self.page == Page::Buildings, Ordering::Relaxed);
        self.sh
            .enemy_visible
            .store(self.visible && !self.panicked && self.page == Page::Enemy, Ordering::Relaxed);
        self.sh
            .wargear_visible
            .store(self.visible && !self.panicked && self.page == Page::Wargear, Ordering::Relaxed);
        self.sh.gm_visible.store(self.visible && !self.panicked && self.page == Page::Gamemaster, Ordering::Relaxed);
        self.sh.map_visible.store(self.visible && !self.panicked && self.page == Page::Map, Ordering::Relaxed);
        if !self.visible || self.panicked {
            return;
        }
        // Draw only inside a battle that has been live for 2 s. With nothing drawn the
        // (patched) hudhook renderer makes no D3D11 calls, so loading screens and battle
        // teardown never see it.
        let since = self.sh.battle_live_since_ms.load(Ordering::Relaxed);
        let live = since != 0 && crate::shared::now_ms().saturating_sub(since) >= 2000;
        static DRAWING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DRAWING.swap(live, Ordering::Relaxed) != live {
            log!("overlay drawing {}", if live { "resumed (battle live)" } else { "paused (no live battle)" });
        }
        if !live {
            return;
        }
        if catch_unwind(AssertUnwindSafe(|| self.draw(ui))).is_err() {
            // Keep the game alive: stop drawing instead of unwinding into the renderer.
            self.panicked = true;
            log!("overlay panicked; drawing disabled (see panic message above)");
        }
    }

    fn message_filter(&self, io: &Io) -> MessageFilter {
        // Only swallow input while the cursor/keyboard is actually on our windows.
        if self.visible && (io.want_capture_mouse || io.want_capture_keyboard) {
            MessageFilter::InputAll
        } else {
            MessageFilter::empty()
        }
    }
}
