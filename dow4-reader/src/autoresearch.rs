//! BUILDINGS > AUTO: "auto-research on all buildings". The game has no auto-research toggle
//! of its own; this one starts research through the game's own StartResearchAction.
//!
//! A (building, option) is a candidate when:
//!   - the building is ours, finished (phase 3), and researching nothing (no progress entry).
//!     The HUD queues up to RESEARCH_QUEUE_LIMIT, which only the HUD enforces, so we never
//!     queue: one research per idle building;
//!   - the option is Visible, not researched, not being researched by any of our buildings,
//!     and its DependsOnResearch (if any) is researched;
//!   - after paying its base cost (zero entries and population skipped), requisition and
//!     power stay at or above the reserve, and other resources in the cost are covered.
//! Options are taken in the building's own list order. At most one start per pass, and none
//! until the battle tick has advanced MIN_SEND_GAP_TICKS since the last (nothing piles up
//! while the game is paused). StartResearchAction.Execute re-checks CanPayResources and
//! ResearchSystem.CanBeResearched (status, dependency, researched/researching, conditions)
//! before it pays and starts; a refused start pays nothing. A start that does not show up
//! is backed off (30 s per try, at most 2 min), never given up for good.
//! Default off. Not recorded in replays.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::log;
use crate::shared::Shared;
use crate::wargear::resource_short;

const RETRY_TICKS: i64 = 60;
const BACKOFF_TICKS: i64 = 570;
const BACKOFF_MAX_TICKS: i64 = 2280;
const MIN_SEND_GAP_TICKS: i64 = 30;

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub building: String,
    pub entity_id: i64,
    pub option_id: i64,
    pub option: String,
    pub cost: String,
    pub state: String,
    pub pick: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub rows: Vec<Row>,
    pub gate: String,
    pub events: VecDeque<String>,
    pub researched: usize,
}

pub static STATUS: Mutex<Status> = Mutex::new(Status { rows: Vec::new(), gate: String::new(), events: VecDeque::new(), researched: 0 });
/// (entity id, option id) -> (tick sent, failed tries)
static SENT: Mutex<Option<HashMap<(i64, i64), (i64, u32)>>> = Mutex::new(None);
static LAST_SEND_TICK: AtomicI64 = AtomicI64::new(i64::MIN);

pub fn reset_for_new_battle() {
    LAST_SEND_TICK.store(i64::MIN, Ordering::Relaxed);
    if let Ok(mut s) = SENT.lock() {
        *s = None;
    }
    if let Ok(mut s) = STATUS.lock() {
        s.rows.clear();
        s.gate.clear();
    }
}

fn push_event(st: &mut Status, msg: String) {
    log!("autoresearch: {msg}");
    st.events.push_front(msg);
    st.events.truncate(8);
}

fn selected_entities(sh: &Shared, operator: usize) -> Vec<i64> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Vec::new() };
    let Ok(list) = crate::player::obj_field(sh, api, ix, operator, "_selection").and_then(|s| crate::player::obj_field(sh, api, ix, s, "_selectedEntityIds"))
    else {
        return Vec::new();
    };
    crate::units::list_items(sh, api, ix, list)
        .map(|(_, slots)| slots.into_iter().filter_map(|a| crate::mem::read::<i32>(a).map(i64::from)).collect())
        .unwrap_or_default()
}

/// One pass. `test`: start exactly this (building entity id, research option id) if it is a
/// valid candidate (ignores the on/off switch; every other rule applies) and the building is
/// not selected.
pub fn tick(sh: &Shared, enabled: bool, test: Option<(i64, i64)>) {
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0 && p.operator != 0) else { return };
    let rs = crate::research::build_snapshot(sh, p.slot);
    let scan = crate::dossier::autocast_scan(sh, p.slot, p.slot_obj);
    let reserve_req = sh.autoresearch_reserve_req.load(Ordering::Relaxed) as f32;
    let reserve_pow = sh.autoresearch_reserve_power.load(Ordering::Relaxed) as f32;
    let mut bal: HashMap<i64, f32> = HashMap::new();
    for (t, n) in [(0, "Requisition"), (1, "Power"), (3, "Waaagh"), (4, "ResearchPoints"), (5, "Dominion"), (6, "CommandPoints")] {
        if let Some(b) = p.resources.iter().find(|r| r.name.eq_ignore_ascii_case(n)).map(|r| r.balance) {
            bal.insert(t, b);
        }
    }

    let Ok(mut st) = STATUS.lock() else { return };
    st.researched = rs.finished.len();
    let gate = if !rs.error.is_empty() {
        format!("research data: {}", rs.error)
    } else if !scan.error.is_empty() {
        format!("ability scan: {}", scan.error)
    } else if !p.error.is_empty() {
        format!("resources: {}", p.error)
    } else {
        String::new()
    };
    st.gate = gate.clone();
    let mut gate_open = gate.is_empty();
    if gate_open && (enabled || test.is_some()) {
        if let Err(e) = crate::autocast::install_research(sh) {
            st.gate = format!("hook failed: {e}");
            gate_open = false;
        }
    }
    let selected = if test.is_some() { selected_entities(sh, p.operator) } else { Vec::new() };
    let finished: std::collections::HashSet<&String> = rs.finished.iter().collect();

    let Ok(mut sent_lock) = SENT.lock() else { return };
    let sent = sent_lock.get_or_insert_with(HashMap::new);
    let tick = rs.tick;
    let last = LAST_SEND_TICK.load(Ordering::Relaxed);
    let mut started = last != i64::MIN && tick >= last && tick - last < MIN_SEND_GAP_TICKS;
    let mut rows = Vec::new();
    for b in &rs.buildings {
        let busy = !b.in_progress.is_empty();
        if busy {
            // Our earlier start (or the player's) is running: forget pending attempts here.
            sent.retain(|k, _| k.0 != b.entity_id);
        }
        // Only the first eligible option of an idle building is considered for sending.
        let mut building_used = false;
        for o in &b.options {
            if o.researched || o.status == 1 {
                continue; // done, or hidden by the game
            }
            let key = (b.entity_id, o.id);
            let forced = test == Some(key);
            let cost_text = o.cost.iter().filter(|(_, a)| *a > 0.0).map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect::<Vec<_>>().join(" ");
            let afford = (|| {
                for &(t, a) in &o.cost {
                    if a <= 0.0 || t == 2 {
                        continue;
                    }
                    let reserve = match t {
                        0 => reserve_req,
                        1 => reserve_pow,
                        _ => 0.0,
                    };
                    match bal.get(&t) {
                        Some(v) if v - a >= reserve => {}
                        Some(v) => return Err(format!("{} {v:.0} - {a:.0} < reserve {reserve:.0}", resource_short(t))),
                        None => return Err(format!("{} balance unknown", resource_short(t))),
                    }
                }
                Ok(())
            })();
            let backoff = sent.get(&key).map(|&(t, tries)| {
                let wait = if tries == 0 { RETRY_TICKS } else { (BACKOFF_TICKS * tries as i64).min(BACKOFF_MAX_TICKS) };
                (t, tries, wait)
            });
            let mut pick = false;
            let state: String = if o.status == 2 {
                "locked".into()
            } else if o.researching {
                "researching".into()
            } else if !o.depends_on.is_empty() && !finished.contains(&o.depends_on) {
                format!("needs {}", o.depends_on)
            } else if !b.finished {
                "building not finished".into()
            } else if busy {
                "building busy (wait)".into()
            } else if building_used && !forced {
                "after current pick".into()
            } else if let Err(why) = &afford {
                why.clone()
            } else if let Some((t, tries, wait)) = backoff.filter(|&(t, _, wait)| tick - t < wait) {
                if tries == 0 { "sent, waiting".into() } else { format!("not started {tries}x, retry in {}s", (wait - (tick - t)) / 19) }
            } else if forced && selected.contains(&b.entity_id) {
                "selected (test refused)".into()
            } else if started || (test.is_some() && !forced) {
                building_used = true;
                "would start (next pass)".into()
            } else if gate_open && (enabled || forced) {
                let tries = match backoff {
                    Some((_, tries, _)) => tries + 1,
                    None => 0,
                };
                crate::autocast::queue_research(crate::autocast::ResearchReq {
                    battle_slot: p.slot as i32,
                    option_id: o.id as i32,
                    eid: b.entity_id as i32,
                    label: o.identifier.clone(),
                });
                sent.insert(key, (tick, tries));
                LAST_SEND_TICK.store(tick, Ordering::Relaxed);
                started = true;
                building_used = true;
                pick = true;
                push_event(&mut st, format!("{} -> {} [{}] (tick {tick})", short(&b.name), o.identifier, cost_text));
                "start sent".into()
            } else {
                pick = !started;
                started = true;
                building_used = true;
                if enabled || forced { "would start (blocked)".into() } else { "would start".into() }
            };
            rows.push(Row { building: b.name.clone(), entity_id: b.entity_id, option_id: o.id, option: o.identifier.clone(), cost: cost_text, state, pick });
        }
    }
    st.rows = rows;
}

fn short(id: &str) -> String {
    let s = id.trim_start_matches("bdg_");
    s.split_once('_').map(|(_, r)| r).unwrap_or(s).to_string()
}

pub fn status_text(sh: &Shared) -> String {
    let st = STATUS.lock().map(|s| s.clone()).unwrap_or_default();
    let mut s = String::new();
    let _ = writeln!(
        s,
        "enabled {} | reserve req {} power {} | started {} | researched {} | {}",
        sh.autoresearch_enabled.load(Ordering::Relaxed),
        sh.autoresearch_reserve_req.load(Ordering::Relaxed),
        sh.autoresearch_reserve_power.load(Ordering::Relaxed),
        crate::autocast::RESEARCH_SENT.load(Ordering::Relaxed),
        st.researched,
        if st.gate.is_empty() { "ready" } else { &st.gate }
    );
    for r in &st.rows {
        let _ = writeln!(
            s,
            "  {} {:<6} {:<28} #{:<4} {:<46} [{:<18}] {}",
            if r.pick { "*" } else { " " },
            r.entity_id,
            short(&r.building),
            r.option_id,
            r.option,
            r.cost,
            r.state
        );
    }
    for e in &st.events {
        let _ = writeln!(s, "  event: {e}");
    }
    s
}
