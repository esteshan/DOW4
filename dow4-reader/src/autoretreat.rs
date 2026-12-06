//! UNITS > AUTO: retreat a unit when its health drops below a percentage.
//!
//! Health % = DamageModel <SyncCurrentHealth> / <SyncMaxHealth> (the game's own
//! DamageModel.DetermineHealthRatio reads the same ECS health those mirror).
//! A unit is ordered to retreat with the game's own UseAbilityAction for its
//! retreat ability (AbilityType 6 = Retreat; UseAbilityAction.Execute branches to
//! StartRetreatAbility for it), queued for that unit only; see autocast.rs.
//!
//! Firing rule (per unit):
//!   - only while armed, not already retreating (the game's AbilityStateExtension.IsRunning
//!     on the unit's RetreatAbilityState.State; RetreatSystem._retreatingEntities did not
//!     contain a unit that was verifiably retreating),
//!     below the threshold, and damaged recently (DamageModel._latestDamageTakenTick
//!     within RECENT_TICKS), so a squad that is healing at base is left alone;
//!   - after firing the unit is disarmed until it is back above threshold + REARM_MARGIN;
//!   - attached squads, squads in a bunker or in reserve, a disabled retreat ability
//!     and a slot with <IsRetreatDisabled> are skipped.
//! Uses the same battle checks as auto-cast. Not recorded in replays.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use crate::shared::Shared;
use crate::log;

/// About 5 s of simulation (the battle tick advanced ~19 per second when measured).
const RECENT_TICKS: i64 = 100;
const REARM_MARGIN: f32 = 10.0;
const RETREAT_TYPE: i64 = 6;

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub unit: String,
    pub unit_id: i64,
    pub pct: Option<f32>,
    pub state: String,
    /// Battle ticks since the squad last took damage (-1 = never).
    pub since_damage: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub rows: Vec<Row>,
    pub gate: String,
    pub events: VecDeque<String>,
}

pub static STATUS: Mutex<Status> = Mutex::new(Status { rows: Vec::new(), gate: String::new(), events: VecDeque::new() });
/// unit id -> armed
static ARMED: Mutex<Option<HashMap<i64, bool>>> = Mutex::new(None);
/// unit id -> (tick a retreat was sent, tries). A sent retreat that is not running
/// ~2 s later re-arms the unit (at most MAX_TRIES).
static SENT_AT: Mutex<Option<HashMap<i64, (i64, u32)>>> = Mutex::new(None);
const RETRY_TICKS: i64 = 40;
const MAX_TRIES: u32 = 3;

pub fn reset_for_new_battle() {
    if let Ok(mut a) = ARMED.lock() {
        *a = None;
    }
    if let Ok(mut a) = SENT_AT.lock() {
        *a = None;
    }
    if let Ok(mut s) = STATUS.lock() {
        s.rows.clear();
        s.gate.clear();
    }
}

fn push_event(st: &mut Status, msg: String) {
    log!("autoretreat: {msg}");
    st.events.push_front(msg);
    st.events.truncate(8);
}

/// One pass. `test_unit`: force a retreat for that unit id (ignores threshold/arming).
pub fn tick(sh: &Shared, enabled: bool, test_unit: Option<i64>) {
    let t0 = std::time::Instant::now();
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0 && p.operator != 0) else { return };
    let threshold = sh.autoretreat_pct.load(Ordering::Relaxed).clamp(5, 95) as f32;
    let units = crate::units::build_snapshot(sh, p.slot);
    let scan = crate::dossier::autocast_scan(sh, p.slot, p.slot_obj);
    let retreat_disabled = sh
        .api
        .get()
        .zip(sh.index.get())
        .and_then(|(api, ix)| crate::player::int_field(sh, api, ix, p.slot_obj, "<IsRetreatDisabled>k__BackingField"))
        .unwrap_or(0)
        != 0;

    let Ok(mut st) = STATUS.lock() else { return };
    let gate = if !units.error.is_empty() {
        units.error.clone()
    } else if retreat_disabled {
        "paused: retreat is disabled for your slot in this battle".into()
    } else {
        String::new()
    };
    st.gate = gate.clone();
    // The hook is needed when anything may be sent; each unit then checks its own permission
    // (a test retreat only ever sends for the named unit).
    let gate_open = gate.is_empty();
    if gate_open && (enabled || test_unit.is_some()) {
        if let Err(e) = crate::autocast::install(sh) {
            st.gate = format!("hook failed: {e}");
            return;
        }
    }

    let Ok(mut armed_lock) = ARMED.lock() else { return };
    let armed = armed_lock.get_or_insert_with(HashMap::new);
    let Ok(mut sent_lock) = SENT_AT.lock() else { return };
    let sent_at = sent_lock.get_or_insert_with(HashMap::new);
    let mut rows = Vec::new();
    for u in &units.rows {
        let pct = u.health.map(|(c, m)| c / m * 100.0);
        let retreat = scan.rows.iter().find(|r| r.unit_eid == u.entity_id && r.ability_type == RETREAT_TYPE);
        let is_armed = armed.entry(u.unit_id).or_insert(true);
        if !*is_armed && !u.retreating && pct.is_some_and(|v| v >= threshold + REARM_MARGIN) {
            *is_armed = true;
            sent_at.remove(&u.unit_id);
        }
        // Sent but not running ~2 s later (order lost or refused): allow another try.
        if u.retreating {
            sent_at.remove(&u.unit_id);
        } else if let Some(&(t, tries)) = sent_at.get(&u.unit_id) {
            if !*is_armed && units.tick - t > RETRY_TICKS && tries < MAX_TRIES {
                *is_armed = true;
            }
        }
        let recent = u.latest_damage_tick >= 0 && units.tick - u.latest_damage_tick <= RECENT_TICKS;
        let forced = test_unit == Some(u.unit_id);
        let state: String = if u.retreating {
            *is_armed = false;
            "retreating".into()
        } else if u.attached_to >= 0 {
            "attached (skipped)".into()
        } else if u.in_structure {
            "in bunker (skipped)".into()
        } else if u.in_reserve {
            "reserve (skipped)".into()
        } else if retreat.is_none() {
            "no retreat ability".into()
        } else if retreat.is_some_and(|r| !r.enabled) {
            "retreat ability disabled".into()
        } else if retreat.is_some_and(|r| r.state == 3) {
            "retreat on cooldown".into()
        } else if let Some(v) = pct {
            if forced || (*is_armed && v < threshold && recent) {
                if gate_open && (enabled || forced) {
                    let r = retreat.unwrap();
                    crate::autocast::queue_retreat(u.entity_id, r.ability_type, &r.ability);
                    *is_armed = false;
                    let tries = sent_at.get(&u.unit_id).map(|x| x.1).unwrap_or(0) + 1;
                    sent_at.insert(u.unit_id, (units.tick, tries));
                    push_event(&mut st, format!("{} at {v:.0}% -> retreat (tick {})", short(&u.identifier), units.tick));
                    "retreat sent".into()
                } else if enabled || forced {
                    "would retreat (blocked)".into()
                } else {
                    "would retreat".into()
                }
            } else if v < threshold && !*is_armed {
                "below, already ordered".into()
            } else if v < threshold {
                "below, no recent damage".into()
            } else {
                "ok".into()
            }
        } else {
            "no health".into()
        };
        let since_damage = if u.latest_damage_tick >= 0 { units.tick - u.latest_damage_tick } else { -1 };
        rows.push(Row { unit: u.identifier.clone(), unit_id: u.unit_id, pct, state, since_damage });
    }
    static TIMED: std::sync::Once = std::sync::Once::new();
    TIMED.call_once(|| log!("autoretreat: one pass took {} ms ({} squads)", t0.elapsed().as_millis(), units.rows.len()));
    rows.sort_by(|a, b| a.pct.unwrap_or(999.0).partial_cmp(&b.pct.unwrap_or(999.0)).unwrap_or(std::cmp::Ordering::Equal));
    st.rows = rows;
}

fn short(id: &str) -> String {
    let s = id.trim_start_matches("unit_");
    let s = s.split_once('_').map(|(_, r)| r).unwrap_or(s);
    s.trim_end_matches("_default").to_string()
}

pub fn status_text(sh: &Shared) -> String {
    let st = STATUS.lock().map(|s| s.clone()).unwrap_or_default();
    let mut s = String::new();
    let _ = writeln!(
        s,
        "enabled {} | retreat below {}% | sent {} | {}",
        sh.autoretreat_enabled.load(Ordering::Relaxed),
        sh.autoretreat_pct.load(Ordering::Relaxed),
        crate::autocast::RETREATS_SENT.load(Ordering::Relaxed),
        if st.gate.is_empty() { "ready" } else { &st.gate }
    );
    for r in &st.rows {
        let _ = writeln!(
            s,
            "  {:<8} {:<38} {:>6}  {:<28} last damage {} ticks ago",
            r.unit_id,
            r.unit,
            r.pct.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "-".into()),
            r.state,
            if r.since_damage < 0 { "never".to_string() } else { r.since_damage.to_string() }
        );
    }
    for e in &st.events {
        let _ = writeln!(s, "  event: {e}");
    }
    s
}
