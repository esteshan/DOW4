//! State shared between the worker thread and the render hook, plus logging.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::il2cpp::Api;
use crate::index::{Class, Field, Index, Kind, format_value, read_int};
use crate::player::PlayerSnapshot;
use crate::units::UnitsSnapshot;
use crate::buildings::BuildingsSnapshot;
use crate::enemy::EnemySnapshot;
use crate::wargear::WargearSnapshot;
use crate::dossier::Dossier;
use crate::mem;

pub struct Shared {
    pub runtime_dir: PathBuf,
    pub api: OnceLock<Api>,
    pub index: OnceLock<Arc<Index>>,
    /// Classes discovered at runtime that aren't type definitions (e.g. inflated generics).
    pub extra: Mutex<HashMap<usize, Arc<Class>>>,
    /// Class pointers the render thread wants the worker to describe.
    pub requests: Mutex<HashSet<usize>>,
    pub status: Mutex<String>,
    pub log_ring: Mutex<VecDeque<String>>,
    pub frames: AtomicU64,
    pub stop: AtomicBool,
    /// User UI scale multiplier (f32 bits), on top of the automatic resolution scale.
    pub ui_scale: AtomicU32,
    /// Enum class -> (value, name) pairs, filled lazily by the worker.
    pub enum_names: Mutex<HashMap<usize, Arc<Vec<(i64, String)>>>>,
    /// Enum classes the render thread wants decoded.
    pub enum_requests: Mutex<HashSet<usize>>,
    /// Latest PLAYER page data, rebuilt by the worker (render thread only clones the Arc).
    pub player: Mutex<Option<Arc<PlayerSnapshot>>>,
    /// Page switch requested by command (0 = none, 1.. = page index + 1).
    pub page_request: std::sync::atomic::AtomicU8,
    /// Theme override (0 = auto from faction, n = THEMES[n-1]).
    pub theme_override: std::sync::atomic::AtomicU8,
    /// Latest UNITS page data; only rebuilt while that page is showing.
    pub units: Mutex<Option<Arc<UnitsSnapshot>>>,
    pub units_visible: AtomicBool,
    /// Latest BUILDINGS page data; only rebuilt while that page is showing.
    pub buildings: Mutex<Option<Arc<BuildingsSnapshot>>>,
    pub buildings_visible: AtomicBool,
    /// Latest ENEMY page data; only rebuilt while that page is showing.
    pub enemy: Mutex<Option<Arc<EnemySnapshot>>>,
    pub enemy_visible: AtomicBool,
    /// MAP page snapshot (worker-built; the page only draws it) and visibility.
    pub map: Mutex<Option<Arc<crate::map::MapSnapshot>>>,
    pub map_visible: AtomicBool,
    /// Latest WARGEAR page data; only rebuilt while that page is showing.
    pub wargear: Mutex<Option<Arc<WargearSnapshot>>>,
    pub wargear_visible: AtomicBool,
    /// Unit id whose dossier window is open (i64::MIN = none).
    pub dossier_unit: std::sync::atomic::AtomicI64,
    pub dossier: Mutex<Option<Arc<Dossier>>>,
    /// Overlay shown (INSERT); background refreshes pause while hidden.
    pub overlay_visible: AtomicBool,
    /// UNITS > AUTO: auto-cast all abilities (persisted, default off).
    pub autocast_enabled: AtomicBool,
    /// Include reinforcement (spends resources) in auto-cast all (persisted, default on).
    pub autocast_reinforce: AtomicBool,
    /// UNITS > AUTO tab on screen (scan refresh only needed then or while enabled).
    pub autocast_visible: AtomicBool,
    /// Unix ms since the current Battle.Instance has been seen (0 = no battle). The overlay
    /// only draws once a battle has been live for a moment, never during scene transitions.
    pub battle_live_since_ms: AtomicU64,
    /// UNITS > AUTO: retreat units below a health percentage (persisted, default off).
    pub autoretreat_enabled: AtomicBool,
    /// Threshold in percent (persisted, default 50, clamped 5..=95).
    pub autoretreat_pct: AtomicU32,
    /// UNITS sub-tab requested by command (0 none, 1 LIST, 2 AUTO).
    pub units_tab_request: std::sync::atomic::AtomicU8,
    /// WARGEAR sub-tab requested by command (0 none, 1 LIST, 2 AUTO).
    pub wargear_tab_request: std::sync::atomic::AtomicU8,
    /// WARGEAR > AUTO tab on screen (status pass needed then or while enabled).
    pub autowargear_visible: AtomicBool,
    /// WARGEAR > AUTO: auto-buy single-choice upgrades (persisted, default off).
    pub autowargear_enabled: AtomicBool,
    /// Slot kinds auto-buy may fill (persisted, default on): wargear (weapon, equipment,
    /// trait, other unit slots), more models, nob, buildings.
    pub autowargear_gear: AtomicBool,
    /// WARGEAR > AUTO: smart buy on multi-choice slots, scored against the enemy mix (persisted, default off).
    pub autowargear_smart: AtomicBool,
    pub autowargear_models: AtomicBool,
    pub autowargear_nob: AtomicBool,
    pub autowargear_buildings: AtomicBool,
    /// Requisition / power that must remain after a purchase (persisted, default 300 / 100).
    pub autowargear_reserve_req: AtomicU32,
    pub autowargear_reserve_power: AtomicU32,
    /// BUILDINGS sub-tab requested by command (0 none, 1 LIST, 2 AUTO).
    pub buildings_tab_request: std::sync::atomic::AtomicU8,
    /// BUILDINGS > AUTO tab on screen.
    pub autoresearch_visible: AtomicBool,
    /// BUILDINGS > AUTO: auto-research on all buildings (persisted, default off).
    pub autoresearch_enabled: AtomicBool,
    /// Requisition / power that must remain after starting a research (persisted, default 300 / 100).
    pub autoresearch_reserve_req: AtomicU32,
    pub autoresearch_reserve_power: AtomicU32,
    /// BUILDINGS > AUTO: AUTO-SMART-UNIT-PURCHASE (persisted, default off).
    pub autounits_enabled: AtomicBool,
    /// Requisition / power that must remain after starting a unit (persisted, default 0 / 0:
    /// competitive practice is to spend continuously).
    pub autounits_reserve_req: AtomicU32,
    pub autounits_reserve_power: AtomicU32,
    /// GAMEMASTER match recorder (read-only; persisted, default on: learning needs every match).
    pub gm_record: AtomicBool,
    /// GAMEMASTER coordinates spending (per-faction profile key `gm`, default off).
    pub gm_enabled: AtomicBool,
    /// GAMEMASTER learning applies to skirmish matches (per-faction key `gm_learn`, default on).
    pub gm_learn: AtomicBool,
    /// GAMEMASTER page on screen (its pass runs while shown).
    pub gm_visible: AtomicBool,
    /// Faction whose automation profile is active (settings.ini `profile=`). Switching factions
    /// saves this one to runtime/profiles/<faction>.ini and loads the new faction's (user's rule,
    /// 2026-12-06: what was set up for one faction stays on its side).
    pub profile_faction: std::sync::Mutex<String>,
}

/// Default for every per-faction key (a faction never played starts with automation off).
const PROFILE_BOOLS: [(&str, bool); 14] = [
    ("autocast", false),
    ("autocast_reinforce", true),
    ("autoretreat", false),
    ("autowargear", false),
    ("autowargear_smart", false),
    ("autowargear_gear", true),
    ("autowargear_models", true),
    ("autowargear_nob", true),
    ("autowargear_buildings", true),
    ("autoresearch", false),
    ("autounits", false),
    ("gm_record", true),
    ("gm", false),
    ("gm_learn", true),
];
const PROFILE_INTS: [(&str, u32, u32, u32); 7] = [
    ("autoretreat_pct", 50, 5, 95),
    ("autowargear_reserve_req", 300, 0, 100_000),
    ("autowargear_reserve_power", 100, 0, 100_000),
    ("autoresearch_reserve_req", 300, 0, 100_000),
    ("autoresearch_reserve_power", 100, 0, 100_000),
    ("autounits_reserve_req", 0, 0, 100_000),
    ("autounits_reserve_power", 0, 0, 100_000),
];

impl Shared {
    fn profile_bool(&self, key: &str) -> Option<&AtomicBool> {
        Some(match key {
            "autocast" => &self.autocast_enabled,
            "autocast_reinforce" => &self.autocast_reinforce,
            "autoretreat" => &self.autoretreat_enabled,
            "autowargear" => &self.autowargear_enabled,
            "autowargear_smart" => &self.autowargear_smart,
            "autowargear_gear" => &self.autowargear_gear,
            "autowargear_models" => &self.autowargear_models,
            "autowargear_nob" => &self.autowargear_nob,
            "autowargear_buildings" => &self.autowargear_buildings,
            "autoresearch" => &self.autoresearch_enabled,
            "autounits" => &self.autounits_enabled,
            "gm_record" => &self.gm_record,
            "gm" => &self.gm_enabled,
            "gm_learn" => &self.gm_learn,
            _ => return None,
        })
    }
    fn profile_int(&self, key: &str) -> Option<&AtomicU32> {
        Some(match key {
            "autoretreat_pct" => &self.autoretreat_pct,
            "autowargear_reserve_req" => &self.autowargear_reserve_req,
            "autowargear_reserve_power" => &self.autowargear_reserve_power,
            "autoresearch_reserve_req" => &self.autoresearch_reserve_req,
            "autoresearch_reserve_power" => &self.autoresearch_reserve_power,
            "autounits_reserve_req" => &self.autounits_reserve_req,
            "autounits_reserve_power" => &self.autounits_reserve_power,
            _ => return None,
        })
    }

    /// The active faction's automation settings as `key=value` lines.
    pub fn profile_text(&self) -> String {
        let mut s = String::new();
        for (k, _) in PROFILE_BOOLS {
            if let Some(a) = self.profile_bool(k) {
                s.push_str(&format!("{k}={}\n", a.load(Ordering::Relaxed) as u8));
            }
        }
        for (k, ..) in PROFILE_INTS {
            if let Some(a) = self.profile_int(k) {
                s.push_str(&format!("{k}={}\n", a.load(Ordering::Relaxed)));
            }
        }
        s
    }

    /// Load a faction's settings (`None` = never played: defaults, automation off).
    pub fn apply_profile(&self, text: Option<&str>) {
        let get = |k: &str| text.and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix(&format!("{k}=")).map(|v| v.trim().to_string())));
        for (k, d) in PROFILE_BOOLS {
            if let Some(a) = self.profile_bool(k) {
                a.store(get(k).map(|v| v == "1").unwrap_or(d), Ordering::SeqCst);
            }
        }
        for (k, d, lo, hi) in PROFILE_INTS {
            if let Some(a) = self.profile_int(k) {
                a.store(get(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(d).clamp(lo, hi), Ordering::SeqCst);
            }
        }
    }

    /// Called when a battle starts with `faction`: if it differs from the active profile, save
    /// the active one to runtime/profiles/<old>.ini and load runtime/profiles/<new>.ini.
    pub fn switch_profile(&self, faction: &str) -> Option<String> {
        if faction.is_empty() {
            return None;
        }
        let mut cur = self.profile_faction.lock().ok()?;
        if *cur == faction {
            return None;
        }
        let dir = self.runtime_dir.join("profiles");
        let _ = std::fs::create_dir_all(&dir);
        let old = cur.clone();
        if !old.is_empty() {
            let _ = std::fs::write(dir.join(format!("{old}.ini")), self.profile_text());
        }
        let text = std::fs::read_to_string(dir.join(format!("{faction}.ini"))).ok();
        let fresh = text.is_none();
        self.apply_profile(text.as_deref());
        *cur = faction.to_string();
        Some(format!("profile {old} -> {faction}{}", if fresh { " (new faction: defaults, automation off)" } else { " (saved profile loaded)" }))
    }
}

/// Reads an integer `key=N` from runtime/settings.ini.
pub fn load_int(dir: &std::path::Path, key: &str, default: u32) -> u32 {
    std::fs::read_to_string(dir.join("settings.ini"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}=")).and_then(|v| v.trim().parse().ok())))
        .unwrap_or(default)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Reads a `key=1/0` flag from runtime/settings.ini.
pub fn load_flag(dir: &std::path::Path, key: &str, default: bool) -> bool {
    std::fs::read_to_string(dir.join("settings.ini"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}=")).map(|v| v.trim() == "1")))
        .unwrap_or(default)
}

pub const UI_SCALE_MIN: f32 = 0.4;
pub const UI_SCALE_MAX: f32 = 1.5;
pub const UI_SCALE_DEFAULT: f32 = 0.6;

/// Reads `ui_scale=` from runtime/settings.ini.
pub fn load_ui_scale(dir: &std::path::Path) -> f32 {
    std::fs::read_to_string(dir.join("settings.ini"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.trim().strip_prefix("ui_scale=").and_then(|v| v.trim().parse::<f32>().ok()))
        })
        .filter(|v| v.is_finite())
        .unwrap_or(UI_SCALE_DEFAULT)
        .clamp(UI_SCALE_MIN, UI_SCALE_MAX)
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub fn init(runtime_dir: PathBuf) -> Arc<Shared> {
    SHARED
        .get_or_init(|| {
            let ui_scale = load_ui_scale(&runtime_dir);
            let autocast_on = load_flag(&runtime_dir, "autocast", false);
            let autocast_rf = load_flag(&runtime_dir, "autocast_reinforce", true);
            let retreat_on = load_flag(&runtime_dir, "autoretreat", false);
            let retreat_pct = load_int(&runtime_dir, "autoretreat_pct", 50).clamp(5, 95);
            let wg_on = load_flag(&runtime_dir, "autowargear", false);
            let wg_gear = load_flag(&runtime_dir, "autowargear_gear", true);
            let wg_smart = load_flag(&runtime_dir, "autowargear_smart", false);
            let wg_models = load_flag(&runtime_dir, "autowargear_models", true);
            let wg_nob = load_flag(&runtime_dir, "autowargear_nob", true);
            let wg_bld = load_flag(&runtime_dir, "autowargear_buildings", true);
            let wg_req = load_int(&runtime_dir, "autowargear_reserve_req", 300).min(100_000);
            let wg_pow = load_int(&runtime_dir, "autowargear_reserve_power", 100).min(100_000);
            let ar_on = load_flag(&runtime_dir, "autoresearch", false);
            let ar_req = load_int(&runtime_dir, "autoresearch_reserve_req", 300).min(100_000);
            let ar_pow = load_int(&runtime_dir, "autoresearch_reserve_power", 100).min(100_000);
            let au_on = load_flag(&runtime_dir, "autounits", false);
            let au_req = load_int(&runtime_dir, "autounits_reserve_req", 0).min(100_000);
            let au_pow = load_int(&runtime_dir, "autounits_reserve_power", 0).min(100_000);
            let gm_rec = load_flag(&runtime_dir, "gm_record", true);
            let gm_on = load_flag(&runtime_dir, "gm", false);
            let gm_learn = load_flag(&runtime_dir, "gm_learn", true);
            // settings.ini written before profiles existed belongs to the Ork games played so far.
            let profile = std::fs::read_to_string(runtime_dir.join("settings.ini"))
                .ok()
                .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("profile=").map(|v| v.trim().to_string())))
                .unwrap_or_else(|| "Ork".to_string());
            Arc::new(Shared {
                runtime_dir,
                api: OnceLock::new(),
                index: OnceLock::new(),
                extra: Mutex::new(HashMap::new()),
                requests: Mutex::new(HashSet::new()),
                status: Mutex::new("starting".into()),
                log_ring: Mutex::new(VecDeque::new()),
                frames: AtomicU64::new(0),
                stop: AtomicBool::new(false),
                ui_scale: AtomicU32::new(ui_scale.to_bits()),
                enum_names: Mutex::new(HashMap::new()),
                enum_requests: Mutex::new(HashSet::new()),
                player: Mutex::new(None),
                page_request: std::sync::atomic::AtomicU8::new(0),
                theme_override: std::sync::atomic::AtomicU8::new(0),
                units: Mutex::new(None),
                units_visible: AtomicBool::new(false),
                buildings: Mutex::new(None),
                buildings_visible: AtomicBool::new(false),
                enemy: Mutex::new(None),
                enemy_visible: AtomicBool::new(false),
                map: Mutex::new(None),
                map_visible: AtomicBool::new(false),
                wargear: Mutex::new(None),
                wargear_visible: AtomicBool::new(false),
                dossier_unit: std::sync::atomic::AtomicI64::new(i64::MIN),
                dossier: Mutex::new(None),
                overlay_visible: AtomicBool::new(true),
                autocast_enabled: AtomicBool::new(autocast_on),
                autocast_reinforce: AtomicBool::new(autocast_rf),
                autocast_visible: AtomicBool::new(false),
                battle_live_since_ms: AtomicU64::new(0),
                autoretreat_enabled: AtomicBool::new(retreat_on),
                autoretreat_pct: AtomicU32::new(retreat_pct),
                units_tab_request: std::sync::atomic::AtomicU8::new(0),
                wargear_tab_request: std::sync::atomic::AtomicU8::new(0),
                autowargear_visible: AtomicBool::new(false),
                autowargear_enabled: AtomicBool::new(wg_on),
                autowargear_gear: AtomicBool::new(wg_gear),
                autowargear_smart: AtomicBool::new(wg_smart),
                autowargear_models: AtomicBool::new(wg_models),
                autowargear_nob: AtomicBool::new(wg_nob),
                autowargear_buildings: AtomicBool::new(wg_bld),
                autowargear_reserve_req: AtomicU32::new(wg_req),
                autowargear_reserve_power: AtomicU32::new(wg_pow),
                buildings_tab_request: std::sync::atomic::AtomicU8::new(0),
                autoresearch_visible: AtomicBool::new(false),
                autoresearch_enabled: AtomicBool::new(ar_on),
                autoresearch_reserve_req: AtomicU32::new(ar_req),
                autoresearch_reserve_power: AtomicU32::new(ar_pow),
                autounits_enabled: AtomicBool::new(au_on),
                autounits_reserve_req: AtomicU32::new(au_req),
                autounits_reserve_power: AtomicU32::new(au_pow),
                gm_record: AtomicBool::new(gm_rec),
                gm_enabled: AtomicBool::new(gm_on),
                gm_learn: AtomicBool::new(gm_learn),
                gm_visible: AtomicBool::new(false),
                profile_faction: std::sync::Mutex::new(profile),
            })
        })
        .clone()
}

pub fn get() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

fn timestamp() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}.{:03}Z", (s / 3600) % 24, (s / 60) % 60, s % 60, d.subsec_millis())
}

pub fn log(msg: impl AsRef<str>) {
    let line = format!("{} {}", timestamp(), msg.as_ref());
    if let Some(sh) = get() {
        if let Ok(mut f) =
            OpenOptions::new().create(true).append(true).open(sh.runtime_dir.join("dow4_reader.log"))
        {
            let _ = writeln!(f, "{line}");
        }
        if let Ok(mut r) = sh.log_ring.lock() {
            r.push_back(line);
            while r.len() > 300 {
                r.pop_front();
            }
        }
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::shared::log(format!($($t)*)) };
}

pub fn set_status(s: impl Into<String>) {
    if let Some(sh) = get() {
        if let Ok(mut st) = sh.status.lock() {
            *st = s.into();
        }
    }
}

impl Shared {
    pub fn ui_scale(&self) -> f32 {
        f32::from_bits(self.ui_scale.load(Ordering::Relaxed))
    }

    pub fn set_ui_scale(&self, v: f32) {
        if v.is_finite() {
            let v = (v * 100.0).round() / 100.0;
            self.ui_scale.store(v.clamp(UI_SCALE_MIN, UI_SCALE_MAX).to_bits(), Ordering::Relaxed);
        }
    }

    /// Look up a class by Il2CppClass*. Unknown pointers are queued for the
    /// worker to describe (it's the only thread allowed to make il2cpp calls).
    pub fn class(&self, ptr: usize) -> Option<Arc<Class>> {
        if ptr == 0 {
            return None;
        }
        if let Some(ix) = self.index.get() {
            if let Some(&i) = ix.by_ptr.get(&ptr) {
                return Some(ix.classes[i].clone());
            }
        }
        if let Some(c) = self.extra.lock().ok()?.get(&ptr) {
            return Some(c.clone());
        }
        if let Ok(mut r) = self.requests.lock() {
            if r.len() < 256 {
                r.insert(ptr);
            }
        }
        None
    }

    pub fn class_name(&self, ptr: usize) -> Option<String> {
        self.class(ptr).map(|c| c.full_name.clone())
    }

    pub fn find_class(&self, full_name: &str) -> Option<Arc<Class>> {
        let ix = self.index.get()?;
        ix.classes.iter().find(|c| c.full_name == full_name).cloned()
    }

    /// Instance fields of `cls` and all its parents (base first).
    pub fn instance_fields(&self, cls: &Arc<Class>) -> Vec<(String, Field)> {
        let mut chain = vec![cls.clone()];
        let mut p = cls.parent;
        while p != 0 && chain.len() < 32 {
            match self.class(p) {
                Some(c) => {
                    p = c.parent;
                    chain.push(c);
                }
                None => break,
            }
        }
        let mut out = Vec::new();
        for c in chain.iter().rev() {
            for f in c.fields.iter().filter(|f| !f.is_static) {
                out.push((c.name.clone(), f.clone()));
            }
        }
        out
    }

    /// Name of an enum value, if the worker has decoded that enum (queues it otherwise).
    pub fn enum_name(&self, klass: usize, v: i64) -> Option<String> {
        let names = self.enum_names.lock().ok()?.get(&klass).cloned();
        match names {
            Some(n) => n.iter().find(|(x, _)| *x == v).map(|(_, s)| s.clone()),
            None => {
                if let Ok(mut r) = self.enum_requests.lock() {
                    if r.len() < 256 {
                        r.insert(klass);
                    }
                }
                None
            }
        }
    }

    pub fn fmt(&self, kind: Kind, addr: usize) -> String {
        self.fmt_depth(kind, addr, 0)
    }

    /// Like `fmt`, but decodes inline structs field by field ({X=1, Y=2}) up to a small depth.
    fn fmt_depth(&self, kind: Kind, addr: usize, depth: u32) -> String {
        if let Kind::Value(_, k) = kind {
            if depth < 2 {
                if let (Some(cls), Some(ix)) = (self.class(k), self.index.get()) {
                    let hdr = ix.layout.object_header;
                    let fields: Vec<_> = cls.fields.iter().filter(|f| !f.is_static && f.offset >= hdr).collect();
                    if !fields.is_empty() && fields.len() <= 12 {
                        let parts: Vec<String> = fields
                            .iter()
                            .map(|f| format!("{}={}", f.name.trim_start_matches('<').split('>').next().unwrap_or(&f.name), self.fmt_depth(f.kind, addr + f.offset - hdr, depth + 1)))
                            .collect();
                        return format!("{{{}}}", parts.join(", "));
                    }
                }
            }
        }
        if let Kind::Enum(sz, signed, k) = kind {
            return match read_int(addr, sz, signed) {
                Some(v) => match self.enum_name(k, v) {
                    Some(n) => format!("{n} ({v})"),
                    None => v.to_string(),
                },
                None => "??".into(),
            };
        }
        match self.index.get() {
            Some(ix) => format_value(ix, kind, addr, &|k| self.class_name(k)),
            None => "(index not ready)".into(),
        }
    }

    /// Text description of a live object: class + every instance field value.
    pub fn describe_object(&self, obj: usize) -> Vec<String> {
        let mut out = Vec::new();
        let Some(k) = mem::read_ptr(obj) else {
            out.push(format!("0x{obj:X}: unreadable"));
            return out;
        };
        let Some(cls) = self.class(k) else {
            out.push(format!("0x{obj:X}: klass 0x{k:X} not known (yet)"));
            return out;
        };
        out.push(format!("0x{obj:X} : {} (klass 0x{k:X}, {})", cls.full_name, cls.image));
        for (owner, f) in self.instance_fields(&cls) {
            out.push(format!(
                "  +0x{:<5X} {:<28} {:<40} = {}",
                f.offset,
                format!("{owner}.{}", f.name),
                f.type_name,
                self.fmt(f.kind, obj.wrapping_add(f.offset))
            ));
        }
        out
    }

    pub fn describe_statics(&self, cls: &Arc<Class>) -> Vec<String> {
        let mut out = Vec::new();
        let base = match self.api.get() {
            Some(api) => crate::index::static_base(api, cls.ptr),
            None => 0,
        };
        out.push(format!("{} (klass 0x{:X}) statics @ 0x{base:X}", cls.full_name, cls.ptr));
        for f in cls.fields.iter().filter(|f| f.is_static) {
            let v = if f.is_const {
                "const".to_string()
            } else if f.is_thread_static {
                "thread-static".to_string()
            } else if base == 0 {
                "(class not initialised)".to_string()
            } else {
                self.fmt(f.kind, base.wrapping_add(f.offset))
            };
            out.push(format!("  {:<40} {:<36} = {v}", f.name, f.type_name));
        }
        out
    }
}
