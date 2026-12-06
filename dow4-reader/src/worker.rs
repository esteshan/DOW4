//! Worker thread: the only thread that calls into the IL2CPP runtime.
//! It attaches to the domain, builds the index, writes dump.cs, then serves
//! requests from the overlay and command files dropped by `dow4-inject`.
//!
//! Command files (in the runtime dir, next to the DLL):
//!   cmd_dump               -> rewrite dump.cs
//!   cmd_find    <text>     -> find.txt     (classes whose name contains text)
//!   cmd_statics <names>    -> statics.txt  (one full class name per line)
//!   cmd_inspect <addrs>    -> inspect.txt  (one hex object address per line)
//!   cmd_scale   <value>    -> scale.txt    (overlay size, e.g. 0.6 or 60%)
//!   cmd_player             -> player.txt   (the PLAYER page snapshot)
//!   cmd_page    <name>     -> page.txt     (switch overlay page: player|units|buildings|enemy|wargear|classes|memory|log, or auto|list|wargear-list|wargear-auto|buildings-list|buildings-auto)
//!   cmd_theme   <key|auto> -> theme.txt    (faction theme override)
//!   cmd_units              -> units.txt    (the UNITS page snapshot)
//!   cmd_buildings          -> buildings.txt (the BUILDINGS page snapshot)
//!   cmd_enemy              -> enemy.txt    (the ENEMY page snapshot)
//!   cmd_wargear            -> wargear.txt  (the WARGEAR page snapshot: upgrade slots)
//!   cmd_research           -> research.txt (research options of the local player's buildings)
//!   cmd_autoresearch <args> -> autoresearch.txt (BUILDINGS > AUTO: status|on|off|reserve req|power N|test EID OPTIONID)
//!   cmd_stats               -> stats.txt        (game statistics per slot/unit type and match outcome)
//!   cmd_gm <args>           -> gm.txt           (GAMEMASTER: history | record on|off)
//!   cmd_production          -> production.txt   (our producers, their unit options and production entries)
//!   cmd_autounits <args>    -> autounits.txt    (BUILDINGS > AUTO smart unit purchase: report|status|on|off|reserve req|power N|test EID OPTIONID)
//!   cmd_autowargear <args> -> autowargear.txt (WARGEAR > AUTO: status|on|off|kind K on|off|reserve req|power N|test EID SLOT)
//!   cmd_unit    <id|name> [open] -> unit.txt (full dossier of one of the local player's units;
//!                             `open` also shows it in the overlay's UNIT DOSSIER window)
//!   cmd_enum    <names>    -> enum.txt     (value/name pairs of enum classes)
//!   cmd_dict    <addrs>    -> dict.txt     (Dictionary layout + entries)
//!   cmd_hex     <addr> [bytes] -> hex.txt  (guarded hex dump, the MEMORY page's view; 16..4096 bytes, default 256)
//!   cmd_eject              -> detach and unload the DLL

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::il2cpp::{Api, P};
use crate::index::{self, describe_class};
use crate::shared::{Shared, set_status};
use crate::{log, mem};

fn write_atomic(path: &Path, text: &str) {
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

fn take_cmd(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    if !p.exists() {
        return None;
    }
    let body = fs::read_to_string(&p).unwrap_or_default();
    let _ = fs::remove_file(&p);
    Some(body)
}

fn wait_for_runtime(sh: &Shared) -> Option<Api> {
    let t0 = Instant::now();
    loop {
        if sh.stop.load(Ordering::SeqCst) {
            return None;
        }
        match Api::resolve() {
            Ok(api) => {
                if !unsafe { (api.domain_get)() }.is_null() {
                    return Some(api);
                }
            }
            Err(e) if t0.elapsed() > Duration::from_secs(120) => {
                log!("giving up waiting for IL2CPP: {e}");
                set_status(format!("IL2CPP unavailable: {e}"));
                return None;
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// A pointer is accepted as an Il2CppClass* only if its first member (image)
/// is one of the images we enumerated. Prevents calling il2cpp on garbage.
pub fn plausible_class(ix: &index::Index, k: usize) -> bool {
    mem::read_ptr(k).is_some_and(|img| ix.image_ptrs.contains(&img))
}

pub fn run(sh: Arc<Shared>) {
    let dir = sh.runtime_dir.clone();
    let mut thread: P = std::ptr::null_mut();

    if let Some(api) = wait_for_runtime(&sh) {
        log!("IL2CPP API resolved, GameAssembly base 0x{:X}", api.base);
        let domain = unsafe { (api.domain_get)() };
        thread = unsafe { (api.thread_attach)(domain) };
        log!("attached worker thread to domain 0x{:X} (thread 0x{:X})", domain as usize, thread as usize);
        let _ = sh.api.set(api);
        let api = sh.api.get().unwrap();

        set_status("indexing classes…");
        match index::build(api, &|i, n| set_status(format!("indexing classes {i}/{n}"))) {
            Ok(ix) => {
                let fcount: usize = ix.classes.iter().map(|c| c.fields.len()).sum();
                let mcount: usize = ix.classes.iter().map(|c| c.methods.len()).sum();
                log!(
                    "index built: {} images, {} classes, {} fields, {} methods in {} ms",
                    ix.images.len(),
                    ix.classes.len(),
                    fcount,
                    mcount,
                    ix.build_ms
                );
                log!(
                    "layout: object header 0x{:X}, array header 0x{:X}, array length @0x{:X}; GameAssembly size 0x{:X}",
                    ix.layout.object_header,
                    ix.layout.array_header,
                    ix.layout.array_length_offset,
                    ix.ga_size
                );
                let ix = Arc::new(ix);
                let _ = sh.index.set(ix.clone());
                write_atomic(&dir.join("dump.cs"), &index::write_dump(&ix));
                log!("wrote {}", dir.join("dump.cs").display());
                set_status(format!("ready — {} classes", ix.classes.len()));
            }
            Err(e) => {
                log!("index build failed: {e}");
                set_status(format!("index failed: {e}"));
            }
        }
    }

    while !sh.stop.load(Ordering::SeqCst) {
        // A panic in a handler must not kill the only thread that can detach and eject.
        let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| serve_once(&sh, &dir)));
        match tick {
            Ok(true) => break,
            Ok(false) => {}
            Err(_) => log!("worker handler panicked; continuing"),
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    // Remove our game hook before the DLL can be unloaded.
    crate::autocast::uninstall();
    if let Some(api) = sh.api.get() {
        if !thread.is_null() {
            unsafe { (api.thread_detach)(thread) };
            log!("detached worker thread from IL2CPP");
        }
    }
    set_status("ejecting");
    log!("requesting eject");
    // Last thing this thread does: hudhook unhooks on the next Present and frees the DLL.
    hudhook::eject();
}

/// Handle pending class requests and command files once. Returns true to eject.
fn build_dossier(sh: &Shared, unit_id: i64) -> crate::dossier::Dossier {
    let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
    match slot {
        Some(s) => crate::dossier::build(sh, unit_id, s),
        None => crate::dossier::Dossier { unit_id, error: "no battle / local slot unknown yet".into(), ..Default::default() },
    }
}

fn build_units(sh: &Shared) -> crate::units::UnitsSnapshot {
    let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
    match slot {
        Some(s) => crate::units::build_snapshot(sh, s),
        None => crate::units::UnitsSnapshot { error: "no battle / local slot unknown yet".into(), ..Default::default() },
    }
}

fn build_buildings(sh: &Shared) -> crate::buildings::BuildingsSnapshot {
    let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
    match slot {
        Some(s) => crate::buildings::build_snapshot(sh, s),
        None => crate::buildings::BuildingsSnapshot { error: "no battle / local slot unknown yet".into(), ..Default::default() },
    }
}

fn build_enemy(sh: &Shared) -> crate::enemy::EnemySnapshot {
    let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
    match slot {
        Some(s) => crate::enemy::build_snapshot(sh, s),
        None => crate::enemy::EnemySnapshot { error: "no battle / local slot unknown yet".into(), ..Default::default() },
    }
}

fn build_wargear(sh: &Shared) -> crate::wargear::WargearSnapshot {
    let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
    match slot {
        Some(s) => crate::wargear::build_snapshot(sh, s),
        None => crate::wargear::WargearSnapshot { error: "no battle / local slot unknown yet".into(), ..Default::default() },
    }
}

static LOGGED_LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn serve_once(sh: &Arc<Shared>, dir: &Path) -> bool {
    {
        // 1. Describe classes the overlay asked about (e.g. inflated generics).
        if let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) {
            let pending: Vec<usize> = sh.requests.lock().map(|mut r| r.drain().collect()).unwrap_or_default();
            for k in pending {
                if sh.extra.lock().map(|e| e.contains_key(&k)).unwrap_or(true) || !plausible_class(ix, k) {
                    continue;
                }
                let c = describe_class(api, k as P, ix.ga_base, ix.ga_size);
                if let Ok(mut e) = sh.extra.lock() {
                    e.insert(k, Arc::new(c));
                }
            }
        }

        // 1b. Enum classes the overlay wants names for.
        if let Some(api) = sh.api.get() {
            let pending: Vec<usize> =
                sh.enum_requests.lock().map(|mut r| r.drain().collect()).unwrap_or_default();
            for k in pending {
                crate::player::ensure_enum(sh, api, k);
            }
        }

        // 1c. PLAYER snapshot (every ~500 ms; addresses are re-walked from the static root each time).
        {
            static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST.lock().map(|mut l| {
                let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                if due {
                    *l = Some(Instant::now());
                }
                due
            });
            if due.unwrap_or(false) && sh.index.get().is_some() {
                let snap = crate::player::build_snapshot(sh);
                // Per-faction automation profile: playing another faction saves the current
                // faction's settings and loads that faction's own (before any automation runs).
                if snap.battle != 0 && snap.error.is_empty() {
                    if let Some(msg) = sh.switch_profile(&snap.faction) {
                        log!("settings: {msg}");
                        crate::autounits::clear_claim();
                    }
                }
                // Track the battle: a new Battle.Instance (or none) resets per-battle state.
                {
                    static LAST_BATTLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                    let prev = LAST_BATTLE.swap(snap.battle, Ordering::Relaxed);
                    if prev != snap.battle {
                        sh.battle_live_since_ms.store(if snap.battle != 0 { crate::shared::now_ms() } else { 0 }, Ordering::Relaxed);
                        crate::autocast::reset_for_new_battle();
                        crate::autoretreat::reset_for_new_battle();
                        crate::autowargear::reset_for_new_battle();
                        crate::autoresearch::reset_for_new_battle();
                        crate::autounits::reset_for_new_battle();
                        crate::gamemaster::reset_for_new_battle();
                        sh.dossier_unit.store(i64::MIN, Ordering::Relaxed);
                        if let Ok(mut d) = sh.dossier.lock() {
                            *d = None;
                        }
                        if let Ok(mut u) = sh.units.lock() {
                            *u = None;
                        }
                        if let Ok(mut b) = sh.buildings.lock() {
                            *b = None;
                        }
                        if let Ok(mut e) = sh.enemy.lock() {
                            *e = None;
                        }
                        if let Ok(mut w) = sh.wargear.lock() {
                            *w = None;
                        }
                        log!("battle changed: 0x{prev:X} -> 0x{:X} (per-battle state cleared)", snap.battle);
                    }
                }
                static LAST_TICK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(i32::MIN);
                let prev = LAST_TICK.swap(snap.tick, Ordering::Relaxed);
                if prev != i32::MIN && prev != snap.tick && !LOGGED_LIVE.swap(true, Ordering::Relaxed) {
                    log!("player snapshot live: tick {prev} -> {}", snap.tick);
                }
                if let Ok(mut p) = sh.player.lock() {
                    *p = Some(Arc::new(snap));
                }
            }
        }

        // 1d. UNITS snapshot, only while that page is showing.
        if sh.units_visible.load(Ordering::Relaxed) {
            static LAST_U: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST_U
                .lock()
                .map(|mut l| {
                    let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                    if due {
                        *l = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(false);
            if due {
                let snap = build_units(sh);
                if let Ok(mut u) = sh.units.lock() {
                    *u = Some(Arc::new(snap));
                }
            }
        }

        // 1d2. BUILDINGS snapshot, only while that page is showing.
        if sh.buildings_visible.load(Ordering::Relaxed) {
            static LAST_B: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST_B
                .lock()
                .map(|mut l| {
                    let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                    if due {
                        *l = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(false);
            if due {
                let snap = build_buildings(sh);
                if let Ok(mut b) = sh.buildings.lock() {
                    *b = Some(Arc::new(snap));
                }
            }
        }

        // 1d3. ENEMY snapshot, only while that page is showing (every 1 s: it walks the
        // unit pool once per enemy slot).
        if sh.enemy_visible.load(Ordering::Relaxed) {
            static LAST_E: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST_E
                .lock()
                .map(|mut l| {
                    let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(1000));
                    if due {
                        *l = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(false);
            if due {
                let snap = build_enemy(sh);
                static LOGGED_E: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if snap.error.is_empty() && !LOGGED_E.swap(true, Ordering::Relaxed) {
                    log!("enemy: one pass took {} ms ({} enemy slots)", snap.took_ms, snap.players.len());
                }
                if let Ok(mut e) = sh.enemy.lock() {
                    *e = Some(Arc::new(snap));
                }
            }
        }

        // 1d4. WARGEAR snapshot, only while that page is showing (every 1 s).
        if sh.wargear_visible.load(Ordering::Relaxed) {
            static LAST_W: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST_W
                .lock()
                .map(|mut l| {
                    let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(1000));
                    if due {
                        *l = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(false);
            if due {
                let snap = build_wargear(sh);
                static LOGGED_W: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if snap.error.is_empty() && !LOGGED_W.swap(true, Ordering::Relaxed) {
                    log!("wargear: one pass took {} ms ({} entities)", snap.took_ms, snap.entities.len());
                }
                if let Ok(mut w) = sh.wargear.lock() {
                    *w = Some(Arc::new(snap));
                }
            }
        }

        // 1e. UNIT DOSSIER for the unit whose window is open.
        let dossier_id = sh.dossier_unit.load(Ordering::Relaxed);
        if dossier_id != i64::MIN && sh.overlay_visible.load(Ordering::Relaxed) {
            static LAST_D: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST_D
                .lock()
                .map(|mut l| {
                    let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                    if due {
                        *l = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(false);
            if due {
                let d = build_dossier(sh, dossier_id);
                if let Ok(mut slot) = sh.dossier.lock() {
                    *slot = Some(Arc::new(d));
                }
            }
        }

        // 1f. UNITS > AUTO: auto-cast all (runs whenever enabled; scans for the tab when shown).
        {
            static LAST_A: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let enabled = sh.autocast_enabled.load(Ordering::Relaxed);
            let wanted = enabled || (sh.autocast_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_A
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(1000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::autocast::tick(sh, enabled, None);
            }
        }

        // 1g. UNITS > AUTO: auto-retreat (every ~500 ms while enabled, or while the AUTO tab is shown).
        {
            static LAST_R: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let enabled = sh.autoretreat_enabled.load(Ordering::Relaxed);
            let wanted = enabled || (sh.autocast_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_R
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::autoretreat::tick(sh, enabled, None);
            }
        }

        // 1h. WARGEAR > AUTO: auto-buy (every ~2 s while enabled, or while its tab is shown).
        {
            static LAST_W: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let enabled = sh.autowargear_enabled.load(Ordering::Relaxed);
            let wanted = enabled
                || sh.autowargear_smart.load(Ordering::Relaxed)
                || (sh.autowargear_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_W
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::autowargear::tick(sh, enabled, None);
            }
        }

        // 1i. BUILDINGS > AUTO: auto-research (every ~2 s while enabled, or while its tab is shown).
        {
            static LAST_A: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let enabled = sh.autoresearch_enabled.load(Ordering::Relaxed);
            let wanted = enabled || (sh.autoresearch_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_A
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::autoresearch::tick(sh, enabled, None);
            }
        }

        // 1m. MAP snapshot (every ~1 s while the page is shown or GAMEMASTER is on; the GM's
        // posture reads enemies at our base from it).
        {
            static LAST_MAP: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let wanted = (sh.map_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed)) || sh.gm_enabled.load(Ordering::Relaxed);
            let due = wanted
                && LAST_MAP
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(1000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                let m = crate::map::build_snapshot(sh);
                if let Ok(mut g) = sh.map.lock() {
                    *g = Some(Arc::new(m));
                }
            }
        }

        // 1k. GAMEMASTER recorder (read-only; every ~2 s for the outcome, a sample every 10 s).
        {
            static LAST_G: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = sh.gm_record.load(Ordering::Relaxed)
                && LAST_G
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::gmrecord::tick(sh);
            }
        }

        // 1l. GAMEMASTER coordinator (every ~2 s while on or while its page is shown).
        {
            static LAST_M: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let wanted = sh.gm_enabled.load(Ordering::Relaxed) || (sh.gm_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_M
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::gamemaster::tick(sh);
            }
        }

        // 1j. BUILDINGS > AUTO: smart unit purchase (every ~2 s while enabled, or while its tab is
        // shown; a pass with the switch off never sends and clears any saving claim).
        {
            static LAST_U: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            static WAS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            let enabled = sh.autounits_enabled.load(Ordering::Relaxed);
            if WAS_ON.swap(enabled, Ordering::Relaxed) && !enabled {
                crate::autounits::clear_claim();
            }
            let wanted = enabled || (sh.autoresearch_visible.load(Ordering::Relaxed) && sh.overlay_visible.load(Ordering::Relaxed));
            let due = wanted
                && LAST_U
                    .lock()
                    .map(|mut l| {
                        let due = l.is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
                        if due {
                            *l = Some(Instant::now());
                        }
                        due
                    })
                    .unwrap_or(false);
            if due {
                crate::autounits::tick(sh, enabled, None, false);
            }
        }

        // 2. Command files.
        if let Some(q) = take_cmd(dir, "cmd_scale") {
            let t = q.trim().trim_end_matches('%');
            let msg = match t.parse::<f32>() {
                Ok(v) => {
                    sh.set_ui_scale(if q.contains('%') || v > 3.0 { v / 100.0 } else { v });
                    format!("ui scale = {:.0}%\n", sh.ui_scale() * 100.0)
                }
                Err(_) => format!("bad scale '{}', current {:.0}%\n", q.trim(), sh.ui_scale() * 100.0),
            };
            write_atomic(&dir.join("scale.txt"), &msg);
        }
        // Persist the overlay scale whenever it changes (UI buttons or cmd_scale).
        {
            let text = format!(
                "ui_scale={:.2}\nautocast={}\nautocast_reinforce={}\nautoretreat={}\nautoretreat_pct={}\nautowargear={}\nautowargear_smart={}\nautowargear_gear={}\nautowargear_models={}\nautowargear_nob={}\nautowargear_buildings={}\nautowargear_reserve_req={}\nautowargear_reserve_power={}\nautoresearch={}\nautoresearch_reserve_req={}\nautoresearch_reserve_power={}\nautounits={}\nautounits_reserve_req={}\nautounits_reserve_power={}\ngm_record={}\ngm={}\ngm_learn={}\nprofile={}\n",
                sh.ui_scale(),
                sh.autocast_enabled.load(Ordering::Relaxed) as u8,
                sh.autocast_reinforce.load(Ordering::Relaxed) as u8,
                sh.autoretreat_enabled.load(Ordering::Relaxed) as u8,
                sh.autoretreat_pct.load(Ordering::Relaxed),
                sh.autowargear_enabled.load(Ordering::Relaxed) as u8,
                sh.autowargear_smart.load(Ordering::Relaxed) as u8,
                sh.autowargear_gear.load(Ordering::Relaxed) as u8,
                sh.autowargear_models.load(Ordering::Relaxed) as u8,
                sh.autowargear_nob.load(Ordering::Relaxed) as u8,
                sh.autowargear_buildings.load(Ordering::Relaxed) as u8,
                sh.autowargear_reserve_req.load(Ordering::Relaxed),
                sh.autowargear_reserve_power.load(Ordering::Relaxed),
                sh.autoresearch_enabled.load(Ordering::Relaxed) as u8,
                sh.autoresearch_reserve_req.load(Ordering::Relaxed),
                sh.autoresearch_reserve_power.load(Ordering::Relaxed),
                sh.autounits_enabled.load(Ordering::Relaxed) as u8,
                sh.autounits_reserve_req.load(Ordering::Relaxed),
                sh.autounits_reserve_power.load(Ordering::Relaxed),
                sh.gm_record.load(Ordering::Relaxed) as u8,
                sh.gm_enabled.load(Ordering::Relaxed) as u8,
                sh.gm_learn.load(Ordering::Relaxed) as u8,
                sh.profile_faction.lock().map(|f| f.clone()).unwrap_or_default()
            );
            static SAVED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            if let Ok(mut saved) = SAVED.lock() {
                if *saved != text {
                    write_atomic(&dir.join("settings.ini"), &text);
                    *saved = text;
                }
            }
        }
        if let Some(q) = take_cmd(dir, "cmd_dict") {
            let mut out = String::new();
            for a in q.split_whitespace() {
                if let Ok(addr) = usize::from_str_radix(a.trim_start_matches("0x"), 16) {
                    out.push_str(&format!("dict 0x{addr:X}
{}
", crate::player::dict_debug(sh, addr)));
                }
            }
            write_atomic(&dir.join("dict.txt"), &out);
        }
        if let Some(q) = take_cmd(dir, "cmd_hex") {
            let mut it = q.split_whitespace();
            let addr = it.next().and_then(|a| usize::from_str_radix(a.trim_start_matches("0x").trim_start_matches("0X"), 16).ok());
            let len = it.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(256).clamp(16, 4096);
            let out = match addr {
                Some(a) => crate::mem::hexdump(a, len).join("\n") + "\n",
                None => "usage: hex ADDR [BYTES]  (ADDR in hex)\n".to_string(),
            };
            write_atomic(&dir.join("hex.txt"), &out);
        }
        if let Some(q) = take_cmd(dir, "cmd_theme") {
            let q = q.trim().to_ascii_lowercase();
            let msg = if q.is_empty() || q == "auto" {
                sh.theme_override.store(0, Ordering::SeqCst);
                "theme: auto (follows the local player's faction)".to_string()
            } else if let Some(i) = crate::theme::by_key(&q) {
                sh.theme_override.store(i as u8 + 1, Ordering::SeqCst);
                format!("theme: {} (override)", crate::theme::THEMES[i].key)
            } else {
                let keys: Vec<&str> = crate::theme::THEMES.iter().map(|t| t.key).collect();
                format!("unknown theme '{q}'; use auto|{}", keys.join("|"))
            };
            write_atomic(&dir.join("theme.txt"), &(msg + "\n"));
        }
        if let Some(q) = take_cmd(dir, "cmd_page") {
            let name = q.trim().to_ascii_lowercase();
            // "auto" = UNITS page, AUTO sub-tab; "list" = UNITS page, LIST sub-tab.
            let (page, sub) = match name.as_str() {
                "auto" => ("units", 2u8),
                "list" => ("units", 1u8),
                "wargear-list" => ("wargear", 11u8),
                "wargear-auto" => ("wargear", 12u8),
                "buildings-list" => ("buildings", 21u8),
                "buildings-auto" => ("buildings", 22u8),
                n => (n, 0u8),
            };
            // 1/2 = UNITS LIST/AUTO, 11/12 = WARGEAR LIST/AUTO, 21/22 = BUILDINGS LIST/AUTO.
            if sub >= 20 {
                sh.buildings_tab_request.store(sub - 20, Ordering::SeqCst);
            } else if sub >= 10 {
                sh.wargear_tab_request.store(sub - 10, Ordering::SeqCst);
            } else {
                sh.units_tab_request.store(sub, Ordering::SeqCst);
            }
            let idx = crate::ui::page_index(page).map(|i| i as u8 + 1).unwrap_or(0);
            sh.page_request.store(idx, Ordering::SeqCst);
            let msg = if idx == 0 { format!("unknown page; use {}", crate::ui::page_names().join("|")) } else { "ok".into() };
            write_atomic(&dir.join("page.txt"), &format!("{msg}\n"));
            log!("cmd_page: {}", q.trim());
        }
        if let Some(q) = take_cmd(dir, "cmd_unit") {
            let mut q = q.trim().to_string();
            // "unit <id|name> open" also opens the dossier window in the overlay.
            let open = q.ends_with(" open");
            if open {
                q.truncate(q.len() - 5);
                q = q.trim().to_string();
            }
            let id = q.parse::<i64>().ok().or_else(|| {
                let lq = q.to_lowercase();
                build_units(sh).rows.into_iter().find(|r| r.identifier.to_lowercase().contains(&lq)).map(|r| r.unit_id)
            });
            if let (true, Some(id)) = (open, id) {
                sh.dossier_unit.store(id, Ordering::Relaxed);
            }
            let text = match id {
                Some(id) => {
                    let t0 = Instant::now();
                    let d = build_dossier(sh, id);
                    log!("dossier for unit {id} built in {} ms ({} sections)", t0.elapsed().as_millis(), d.sections.len());
                    d.to_text()
                }
                None => format!("no unit matching '{q}'\n"),
            };
            write_atomic(&dir.join("unit.txt"), &text);
            log!("cmd_unit {q}: wrote unit.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_autocast") {
            let arg = q.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            let text = match arg.as_str() {
                "" | "scan" => {
                    let p = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0);
                    match p {
                        Some(p) => crate::dossier::autocast_scan(sh, p.slot, p.slot_obj).to_text(),
                        None => "no battle / local slot unknown yet\n".into(),
                    }
                }
                "on" | "off" => {
                    sh.autocast_enabled.store(arg == "on", Ordering::SeqCst);
                    log!("autocast all: {}", arg);
                    format!("auto-cast all: {arg}\n")
                }
                "reinforce on" | "reinforce off" => {
                    sh.autocast_reinforce.store(arg.ends_with("on"), Ordering::SeqCst);
                    format!("include reinforcement: {}\n", arg.ends_with("on"))
                }
                "hook" => match crate::autocast::install(sh) {
                    Ok(()) => format!("hook installed; {} Update calls so far\n", crate::autocast::hook_calls()),
                    Err(e) => format!("hook failed: {e}\n"),
                },
                "status" => {
                    let st = crate::autocast::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
                    format!(
                        "enabled {} | include reinforce {} | hook: {} | sent {} | refused {} | {}\n",
                        sh.autocast_enabled.load(Ordering::Relaxed),
                        sh.autocast_reinforce.load(Ordering::Relaxed),
                        st.hook,
                        st.sent,
                        st.refused,
                        st.last
                    )
                }
                a if a.starts_with("one ") => {
                    // "one <entityId> <abilityIdentifier>": switch a single ability on (test path).
                    let mut it = a[4..].split_whitespace();
                    match (it.next().and_then(|e| e.parse::<i64>().ok()), it.next()) {
                        (Some(eid), Some(ab)) => {
                            crate::autocast::tick(sh, false, Some((eid, ab.to_string())));
                            format!("queued one: entity {eid} {ab}\n")
                        }
                        _ => "usage: autocast one <entityId> <abilityIdentifier>\n".into(),
                    }
                }
                _ => format!("unknown autocast arg '{arg}' (scan|on|off|status|hook|reinforce on|reinforce off|one EID ABILITY)\n"),
            };
            write_atomic(&dir.join("autocast.txt"), &text);
        }
        if let Some(q) = take_cmd(dir, "cmd_autoretreat") {
            let arg = q.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            let text = match arg.as_str() {
                "" | "status" => {
                    // Read-only pass (sends nothing unless the feature is enabled).
                    crate::autoretreat::tick(sh, sh.autoretreat_enabled.load(Ordering::Relaxed), None);
                    crate::autoretreat::status_text(sh)
                }
                "on" | "off" => {
                    sh.autoretreat_enabled.store(arg == "on", Ordering::SeqCst);
                    log!("autoretreat: {arg}");
                    format!("auto-retreat: {arg}\n")
                }
                a if a.starts_with("pct ") => match a[4..].trim().trim_end_matches('%').parse::<u32>() {
                    Ok(v) => {
                        sh.autoretreat_pct.store(v.clamp(5, 95), Ordering::SeqCst);
                        format!("retreat below {}%\n", sh.autoretreat_pct.load(Ordering::SeqCst))
                    }
                    Err(_) => "usage: autoretreat pct N\n".into(),
                },
                a if a.starts_with("test ") => match a[5..].trim().parse::<i64>() {
                    Ok(uid) => {
                        crate::autoretreat::tick(sh, false, Some(uid));
                        format!("test retreat queued for unit {uid} (if found and allowed)\n{}", crate::autoretreat::status_text(sh))
                    }
                    Err(_) => "usage: autoretreat test UNITID\n".into(),
                },
                _ => "usage: autoretreat status|on|off|pct N|test UNITID\n".into(),
            };
            write_atomic(&dir.join("autoretreat.txt"), &text);
        }
        if take_cmd(dir, "cmd_overlay").is_some() {
            let since = sh.battle_live_since_ms.load(Ordering::Relaxed);
            let text = format!(
                "visible {} | frames {} | battle live for {} ms | dossier unit {} | page request pending {}
",
                sh.overlay_visible.load(Ordering::Relaxed),
                sh.frames.load(Ordering::Relaxed),
                if since == 0 { 0 } else { crate::shared::now_ms().saturating_sub(since) },
                match sh.dossier_unit.load(Ordering::Relaxed) { i64::MIN => "none".to_string(), v => v.to_string() },
                sh.page_request.load(Ordering::Relaxed)
            );
            write_atomic(&dir.join("overlay.txt"), &text);
        }
        if take_cmd(dir, "cmd_units").is_some() {
            write_atomic(&dir.join("units.txt"), &build_units(sh).to_text());
            log!("cmd_units: wrote units.txt");
        }
        if take_cmd(dir, "cmd_buildings").is_some() {
            write_atomic(&dir.join("buildings.txt"), &build_buildings(sh).to_text());
            log!("cmd_buildings: wrote buildings.txt");
        }
        if take_cmd(dir, "cmd_enemy").is_some() {
            write_atomic(&dir.join("enemy.txt"), &build_enemy(sh).to_text());
            log!("cmd_enemy: wrote enemy.txt");
        }
        if take_cmd(dir, "cmd_research").is_some() {
            let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
            let text = match slot {
                Some(s) => crate::research::build_snapshot(sh, s).to_text(),
                None => "no battle / local slot unknown yet\n".into(),
            };
            write_atomic(&dir.join("research.txt"), &text);
            log!("cmd_research: wrote research.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_autoresearch") {
            let args: Vec<String> = q.split_whitespace().map(|s| s.to_ascii_lowercase()).collect();
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let text = match a.as_slice() {
                [] | ["status"] => {
                    crate::autoresearch::tick(sh, sh.autoresearch_enabled.load(Ordering::Relaxed), None);
                    crate::autoresearch::status_text(sh)
                }
                ["on"] | ["off"] => {
                    sh.autoresearch_enabled.store(a[0] == "on", Ordering::SeqCst);
                    log!("autoresearch: {} (command)", a[0]);
                    format!("auto-research {}\n", a[0])
                }
                ["reserve", r @ ("req" | "power"), n] => match n.parse::<u32>() {
                    Ok(v) => {
                        let v = v.min(100_000);
                        if *r == "req" { &sh.autoresearch_reserve_req } else { &sh.autoresearch_reserve_power }.store(v, Ordering::SeqCst);
                        format!("reserve {r} = {v}\n")
                    }
                    Err(_) => "usage: autoresearch reserve req|power N\n".into(),
                },
                ["test", e, o] => match (e.parse::<i64>(), o.parse::<i64>()) {
                    (Ok(eid), Ok(opt)) => {
                        crate::autoresearch::tick(sh, false, Some((eid, opt)));
                        format!("test for building {eid} option {opt} (sent only if it is a valid, unselected candidate)\n{}", crate::autoresearch::status_text(sh))
                    }
                    _ => "usage: autoresearch test BUILDINGENTITYID OPTIONID\n".into(),
                },
                _ => "usage: autoresearch status|on|off|reserve req|power N|test BUILDINGENTITYID OPTIONID\n".into(),
            };
            write_atomic(&dir.join("autoresearch.txt"), &text);
            log!("cmd_autoresearch: {}", q.trim());
        }
        if take_cmd(dir, "cmd_map").is_some() {
            let m = crate::map::build_snapshot(sh);
            write_atomic(&dir.join("map.txt"), &m.to_text());
            if let Ok(mut g) = sh.map.lock() {
                *g = Some(Arc::new(m));
            }
            log!("cmd_map: wrote map.txt");
        }
        if take_cmd(dir, "cmd_stats").is_some() {
            write_atomic(&dir.join("stats.txt"), &crate::stats::build_snapshot(sh).to_text());
            log!("cmd_stats: wrote stats.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_gm") {
            let args: Vec<String> = q.split_whitespace().map(|s| s.to_ascii_lowercase()).collect();
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let text = match a.as_slice() {
                [] | ["history"] => crate::gmrecord::history(sh),
                ["report"] => {
                    crate::gamemaster::tick(sh);
                    crate::gamemaster::report_text(sh)
                }
                ["model"] => crate::gamemaster::model_text(sh),
                ["learn", v @ ("on" | "off")] => {
                    sh.gm_learn.store(*v == "on", Ordering::SeqCst);
                    log!("gm: learn {v} (command)");
                    format!("GAMEMASTER learning {v}\n")
                }
                [v @ ("on" | "off")] => {
                    sh.gm_enabled.store(*v == "on", Ordering::SeqCst);
                    log!("gm: {v} (command)");
                    format!("GAMEMASTER {v} (armed: {})\n", crate::gamemaster::GM_ARMED)
                }
                ["record", v @ ("on" | "off")] => {
                    sh.gm_record.store(*v == "on", Ordering::SeqCst);
                    log!("gm: record {v} (command)");
                    format!("gm record {v}\n")
                }
                _ => "usage: gm history | report | model | on|off | learn on|off | record on|off   (gm fit runs outside the game)\n".into(),
            };
            write_atomic(&dir.join("gm.txt"), &text);
            log!("cmd_gm: {}", q.trim());
        }
        if take_cmd(dir, "cmd_production").is_some() {
            let slot = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot);
            let text = match slot {
                Some(s) => crate::production::build_snapshot(sh, s).to_text(),
                None => "no battle / local slot unknown yet\n".into(),
            };
            write_atomic(&dir.join("production.txt"), &text);
            log!("cmd_production: wrote production.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_autounits") {
            let args: Vec<String> = q.split_whitespace().map(|s| s.to_ascii_lowercase()).collect();
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let text = match a.as_slice() {
                [] | ["report"] => {
                    crate::autounits::tick(sh, sh.autounits_enabled.load(Ordering::Relaxed), None, true);
                    format!("read-only report (nothing sent, claim untouched)\n{}", crate::autounits::status_text(sh))
                }
                ["status"] => {
                    crate::autounits::tick(sh, sh.autounits_enabled.load(Ordering::Relaxed), None, false);
                    crate::autounits::status_text(sh)
                }
                ["on"] | ["off"] => {
                    sh.autounits_enabled.store(a[0] == "on", Ordering::SeqCst);
                    if a[0] == "off" {
                        crate::autounits::clear_claim();
                    }
                    log!("autounits: {} (command)", a[0]);
                    format!("auto smart unit purchase {}\n", a[0])
                }
                ["reserve", r @ ("req" | "power"), n] => match n.parse::<u32>() {
                    Ok(v) => {
                        let v = v.min(100_000);
                        if *r == "req" { &sh.autounits_reserve_req } else { &sh.autounits_reserve_power }.store(v, Ordering::SeqCst);
                        format!("reserve {r} = {v}\n")
                    }
                    Err(_) => "usage: autounits reserve req|power N\n".into(),
                },
                ["test", e, o] => match (e.parse::<i64>(), o.parse::<i64>()) {
                    (Ok(eid), Ok(opt)) => {
                        crate::autounits::tick(sh, false, Some((eid, opt)), false);
                        format!("test for building {eid} option {opt} (sent only if it is a valid, unselected candidate)\n{}", crate::autounits::status_text(sh))
                    }
                    _ => "usage: autounits test BUILDINGENTITYID OPTIONID\n".into(),
                },
                _ => "usage: autounits report|status|on|off|reserve req|power N|test BUILDINGENTITYID OPTIONID\n".into(),
            };
            write_atomic(&dir.join("autounits.txt"), &text);
            log!("cmd_autounits: {}", q.trim());
        }
        if let Some(q) = take_cmd(dir, "cmd_autowargear") {
            let args: Vec<String> = q.split_whitespace().map(|s| s.to_ascii_lowercase()).collect();
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let text = match a.as_slice() {
                [] | ["status"] => {
                    crate::autowargear::tick(sh, sh.autowargear_enabled.load(Ordering::Relaxed), None);
                    crate::autowargear::status_text(sh)
                }
                // Read-only: enemy mix, data self-check and every multi-choice option's score.
                ["smart"] => crate::weapondata::report(sh),
                ["posts"] => crate::resourcepoints::report(sh),
                ["smart", v @ ("on" | "off")] => {
                    sh.autowargear_smart.store(*v == "on", Ordering::SeqCst);
                    log!("autowargear: smart {v} (command)");
                    format!("smart wargear {v}\n")
                }
                ["on"] | ["off"] => {
                    sh.autowargear_enabled.store(a[0] == "on", Ordering::SeqCst);
                    log!("autowargear: {} (command)", a[0]);
                    format!("auto-buy wargear {}\n", a[0])
                }
                ["kind", k, v @ ("on" | "off")] => {
                    let on = *v == "on";
                    let flag = match *k {
                        "wargear" | "gear" => Some(&sh.autowargear_gear),
                        "models" => Some(&sh.autowargear_models),
                        "nob" => Some(&sh.autowargear_nob),
                        "buildings" => Some(&sh.autowargear_buildings),
                        _ => None,
                    };
                    match flag {
                        Some(f) => {
                            f.store(on, Ordering::SeqCst);
                            format!("kind {k} {v}\n")
                        }
                        None => "usage: autowargear kind wargear|models|nob|buildings on|off\n".into(),
                    }
                }
                ["reserve", r @ ("req" | "power"), n] => match n.parse::<u32>() {
                    Ok(v) => {
                        let v = v.min(100_000);
                        if *r == "req" { &sh.autowargear_reserve_req } else { &sh.autowargear_reserve_power }.store(v, Ordering::SeqCst);
                        format!("reserve {r} = {v}\n")
                    }
                    Err(_) => "usage: autowargear reserve req|power N\n".into(),
                },
                ["test", e, s] => match (e.parse::<i64>(), s.parse::<i64>()) {
                    (Ok(eid), Ok(slot)) => {
                        crate::autowargear::tick(sh, false, Some((eid, slot)));
                        format!("test for entity {eid} slot {slot} (sent only if it is a valid, unselected candidate)\n{}", crate::autowargear::status_text(sh))
                    }
                    _ => "usage: autowargear test ENTITYID SLOTID\n".into(),
                },
                _ => "usage: autowargear status|on|off|smart [on|off]|kind wargear|models|nob|buildings on|off|reserve req|power N|test ENTITYID SLOTID\n".into(),
            };
            write_atomic(&dir.join("autowargear.txt"), &text);
            log!("cmd_autowargear: {}", q.trim());
        }
        if take_cmd(dir, "cmd_wargear").is_some() {
            write_atomic(&dir.join("wargear.txt"), &build_wargear(sh).to_text());
            log!("cmd_wargear: wrote wargear.txt");
        }
        if take_cmd(dir, "cmd_player").is_some() {
            let snap = crate::player::build_snapshot(sh);
            write_atomic(&dir.join("player.txt"), &snap.to_text());
            log!("cmd_player: wrote player.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_enum") {
            let mut out = String::new();
            if let Some(api) = sh.api.get() {
                for name in q.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    match sh.find_class(name) {
                        Some(c) if c.is_enum => {
                            let v = crate::player::ensure_enum(sh, api, c.ptr);
                            out.push_str(&format!("{name}:\n"));
                            for (val, n) in v.iter() {
                                out.push_str(&format!("  {val:>6} {n}\n"));
                            }
                        }
                        Some(_) => out.push_str(&format!("{name}: not an enum\n")),
                        None => out.push_str(&format!("{name}: not found\n")),
                    }
                }
            }
            write_atomic(&dir.join("enum.txt"), &out);
        }
        if take_cmd(dir, "cmd_eject").is_some() {
            log!("cmd_eject received");
            sh.stop.store(true, Ordering::SeqCst);
            return true;
        }
        if take_cmd(dir, "cmd_dump").is_some() {
            if let Some(ix) = sh.index.get() {
                write_atomic(&dir.join("dump.cs"), &index::write_dump(ix));
                log!("cmd_dump: wrote dump.cs");
            }
        }
        if let Some(q) = take_cmd(dir, "cmd_find") {
            let q = q.trim().to_lowercase();
            let mut out = String::new();
            if let Some(ix) = sh.index.get() {
                for c in ix.classes.iter().filter(|c| c.full_name.to_lowercase().contains(&q)) {
                    let ns = c.fields.iter().filter(|f| f.is_static && !f.is_const).count();
                    out.push_str(&format!(
                        "{}  [{}]  klass=0x{:X}  fields={} statics={} methods={}\n",
                        c.full_name,
                        c.image,
                        c.ptr,
                        c.fields.len(),
                        ns,
                        c.methods.len()
                    ));
                }
            }
            write_atomic(&dir.join("find.txt"), &out);
            log!("cmd_find '{q}': {} matches", out.lines().count());
        }
        if let Some(q) = take_cmd(dir, "cmd_statics") {
            let mut out = String::new();
            for name in q.lines().map(str::trim).filter(|l| !l.is_empty()) {
                match sh.find_class(name) {
                    Some(c) => out.push_str(&(sh.describe_statics(&c).join("\n") + "\n\n")),
                    None => out.push_str(&format!("{name}: not found\n\n")),
                }
            }
            write_atomic(&dir.join("statics.txt"), &out);
            log!("cmd_statics: wrote statics.txt");
        }
        if let Some(q) = take_cmd(dir, "cmd_inspect") {
            let mut out = String::new();
            for a in q.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let Ok(addr) = usize::from_str_radix(a.trim_start_matches("0x"), 16) else {
                    out.push_str(&format!("{a}: bad address\n\n"));
                    continue;
                };
                // Resolve unknown classes inline: this thread may call il2cpp.
                if let (Some(api), Some(ix), Some(k)) = (sh.api.get(), sh.index.get(), mem::read_ptr(addr)) {
                    // Resolves the class and all its parents, so inherited fields show first time.
                    let _ = crate::player::class_full(sh, api, ix, k);
                }
                out.push_str(&(sh.describe_object(addr).join("\n") + "\n\n"));
            }
            write_atomic(&dir.join("inspect.txt"), &out);
            log!("cmd_inspect: wrote inspect.txt");
        }
    }
    false
}
