//! WARGEAR > AUTO: auto-buy single-choice upgrades ("wargear") for the local player.
//!
//! A slot is a candidate when, in the WARGEAR snapshot:
//!   - its entity is one of our named units (not in reserve) or buildings,
//!   - the slot is Free and of SlotType Single or Loadout (Double and Managed are not
//!     understood yet; EntityUpgrades.StartUpgrade refuses Immutable and AttachBuff itself),
//!   - exactly one option is not Hidden, and that one is Visible (a Locked option counts
//!     as a choice, so such a slot is left to the player),
//!   - its kind is enabled (wargear / more models / nob / buildings),
//!   - no MultiStep or TriggerWeapon ability of the unit is running (the HUD hides upgrades
//!     while an uncancellable ability of those types executes),
//!   - after paying the option's base cost, requisition and power stay at or above the
//!     reserve, and any other non-population resource in the cost is covered.
//! At most one purchase per pass. The game's own StartUpgradeAction (see autocast.rs)
//! re-checks status, conditions, slot state and cost, and pays only if the upgrade starts.
//! A slot that is still Free RETRY_TICKS after sending is backed off (longer each try);
//! it is never given up for good, because conditions can become valid later.
//! Uses the same battle checks as auto-cast. Default off. Not recorded in replays.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use crate::log;
use crate::shared::Shared;
use crate::wargear::{SLOT_FREE, resource_short};

/// ~3 s of simulation (about 19 ticks per second).
const RETRY_TICKS: i64 = 60;
/// Back-off after a send that did not start: 30 s per failed try, at most 2 minutes.
const BACKOFF_TICKS: i64 = 570;
const BACKOFF_MAX_TICKS: i64 = 2280;
/// Slot types bought: 0 Single and 2 Loadout (EntityUpgrades.StartUpgrade has no Loadout-specific
/// branch; it refuses 3 Immutable and 4 AttachBuff). 1 Double and 5 Managed are not understood yet.
const BUYABLE_TYPES: [i64; 2] = [0, 2];

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub entity: String,
    pub entity_id: i64,
    pub slot_id: i64,
    pub tag: String,
    pub option: String,
    pub cost: String,
    pub state: String,
    /// Would be (or was) bought this pass.
    pub pick: bool,
    pub option_id: i64,
    /// Purchase priority (0 listening posts, 1 other, 2 power generators).
    pub prio: u8,
    pub price: Vec<(i64, f32)>,
    pub building: bool,
    /// Could be bought now apart from money / the pass's single send (GAMEMASTER proposal).
    pub candidate: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub rows: Vec<Row>,
    pub gate: String,
    pub events: VecDeque<String>,
    /// Battle tick of the pass that produced `rows` (-1 = none).
    pub tick: i64,
}

pub static STATUS: Mutex<Status> = Mutex::new(Status { rows: Vec::new(), gate: String::new(), events: VecDeque::new(), tick: -1 });
/// (entity id, slot id) -> (tick sent, failed tries)
static SENT: Mutex<Option<HashMap<(i64, i64), (i64, u32)>>> = Mutex::new(None);
/// Battle tick of the last send. Passes run on wall-clock time, so while the simulation is
/// paused (tick not advancing) nothing new is sent: queued actions would otherwise all run on
/// resume against the same balance and ignore the reserve.
static LAST_SEND_TICK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
/// About 1.5 s of simulation between sends.
const MIN_SEND_GAP_TICKS: i64 = 30;
/// Smart wargear: (entity, slot) -> (winning option id, consecutive passes it won). A pick is
/// only bought after it won SMART_STREAK passes in a row, against at least SMART_MIN_ENEMY_HP
/// of enemy units, beating the current loadout and the runner-up by SMART_MARGIN.
static STREAKS: Mutex<Option<HashMap<(i64, i64), (i64, u32, i64)>>> = Mutex::new(None);
/// The streak must also span this much battle time (~6 s), so it cannot confirm while paused.
const SMART_STREAK_TICKS: i64 = 114;
const SMART_STREAK: u32 = 3;
const SMART_MIN_ENEMY_HP: f32 = 2000.0;
const SMART_MARGIN: f32 = 1.05;
/// Smart picks can be sent. Scoring uses the game's HUD damage ratings (UIBalancingData), see
/// weapondata.rs. Set to false to make smart display-only again.
const SMART_ARMED: bool = true;

/// Listening-post priority hold (req, power, battle tick, label): money a waiting listening-post
/// purchase needs. Every other purchase (other wargear, power generators, AUTO-SMART-UNIT-PURCHASE)
/// leaves it in the bank. Published each pass while auto-buy and its buildings kind are on.
static LP_HOLD: Mutex<Option<(f32, f32, i64, String)>> = Mutex::new(None);
/// A hold older than ~6 s (3 passes) is ignored.
const LP_HOLD_STALE_TICKS: i64 = 114;

pub fn lp_hold(tick: i64) -> Option<(f32, f32, String)> {
    let h = LP_HOLD.lock().ok()?.clone()?;
    (tick >= h.2 && tick - h.2 <= LP_HOLD_STALE_TICKS).then(|| (h.0, h.1, h.3))
}

/// Purchase priority (the user's order, 2026-12-05): 0 listening posts (building one on a
/// requisition point and its upgrades) first, 1 everything else, 2 power generators last.
pub fn priority(entity: &str, tag: &str, building: bool) -> u8 {
    if building && (tag == "listeningpost" || entity.contains("listeningpost") || entity.starts_with("bdg_com_requisition")) {
        0
    } else if building && (tag.starts_with("upg_powergenerator") || entity.contains("powernode")) {
        2
    } else {
        1
    }
}

pub fn reset_for_new_battle() {
    LAST_SEND_TICK.store(i64::MIN, Ordering::Relaxed);
    if let Ok(mut h) = LP_HOLD.lock() {
        *h = None;
    }
    if let Ok(mut s) = STREAKS.lock() {
        *s = None;
    }
    if let Ok(mut s) = SENT.lock() {
        *s = None;
    }
    if let Ok(mut s) = STATUS.lock() {
        s.rows.clear();
        s.gate.clear();
    }
}

fn push_event(st: &mut Status, msg: String) {
    log!("autowargear: {msg}");
    st.events.push_front(msg);
    st.events.truncate(8);
}

/// Slot kind for the per-kind switches.
pub fn kind_of(tag: &str, building: bool) -> &'static str {
    if building {
        "buildings"
    } else if tag.starts_with("moremodels") {
        "models"
    } else if tag == "nob" {
        "nob"
    } else {
        "wargear"
    }
}

fn kind_enabled(sh: &Shared, kind: &str) -> bool {
    match kind {
        "buildings" => sh.autowargear_buildings.load(Ordering::Relaxed),
        "models" => sh.autowargear_models.load(Ordering::Relaxed),
        "nob" => sh.autowargear_nob.load(Ordering::Relaxed),
        _ => sh.autowargear_gear.load(Ordering::Relaxed),
    }
}

/// Entity ids in the local operator's UI selection (Operator._selection._selectedEntityIds).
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

/// One pass. `test`: buy for exactly this (entity id, slot id) if it is a valid candidate,
/// ignoring the on/off switch and kind switches (reserve and all other rules still apply),
/// and only if that entity is not selected.
pub fn tick(sh: &Shared, enabled: bool, test: Option<(i64, i64)>) {
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0 && p.operator != 0) else { return };
    let ws = crate::wargear::build_snapshot(sh, p.slot);
    let scan = crate::dossier::autocast_scan(sh, p.slot, p.slot_obj);
    let reserve_req = sh.autowargear_reserve_req.load(Ordering::Relaxed) as f32;
    let reserve_pow = sh.autowargear_reserve_power.load(Ordering::Relaxed) as f32;
    let balance = |name: &str| p.resources.iter().find(|r| r.name.eq_ignore_ascii_case(name)).map(|r| r.balance);
    let mut bal: HashMap<i64, f32> = HashMap::new();
    for (t, n) in [(0, "Requisition"), (1, "Power"), (3, "Waaagh"), (4, "ResearchPoints"), (5, "Dominion"), (6, "CommandPoints")] {
        if let Some(b) = balance(n) {
            bal.insert(t, b);
        }
    }

    let Ok(mut st) = STATUS.lock() else { return };
    let gate = if !ws.error.is_empty() {
        format!("wargear data: {}", ws.error)
    } else if !ws.check_ok() {
        "paused: wargear self-check failed".into()
    } else if !scan.error.is_empty() {
        format!("ability scan: {}", scan.error)
    } else if !p.error.is_empty() {
        format!("resources: {}", p.error)
    } else {
        String::new()
    };
    st.gate = gate.clone();
    let mut gate_open = gate.is_empty();
    if gate_open && (enabled || sh.autowargear_smart.load(Ordering::Relaxed) || test.is_some()) {
        if let Err(e) = crate::autocast::install_upgrade(sh) {
            st.gate = format!("hook failed: {e}");
            gate_open = false;
        }
    }
    let selected = if test.is_some() { selected_entities(sh, p.operator) } else { Vec::new() };

    // Smart wargear: score multi-choice slots against the enemy mix (only when it can matter).
    let smart_on = sh.autowargear_smart.load(Ordering::Relaxed);
    let want_smart = smart_on || sh.autowargear_visible.load(Ordering::Relaxed) || test.is_some();
    let smart = if want_smart {
        let mut wanted = Vec::new();
        for e in ws.entities.iter().filter(|e| !e.is_hero && !e.name.is_empty()) {
            for s in &e.slots {
                let shown: Vec<_> = s.options.iter().filter(|o| o.status != 1).collect();
                if s.state == SLOT_FREE && shown.len() >= 2 && BUYABLE_TYPES.contains(&s.slot_type) {
                    wanted.extend(shown.iter().map(|o| (e.entity_id, o.id)));
                }
            }
        }
        wanted.sort();
        wanted.dedup();
        (!wanted.is_empty()).then(|| crate::weapondata::smart_eval(sh, p.slot, &wanted))
    } else {
        None
    };
    let Ok(mut streak_lock) = STREAKS.lock() else { return };
    let streaks = streak_lock.get_or_insert_with(HashMap::new);

    let Ok(mut sent_lock) = SENT.lock() else { return };
    let sent = sent_lock.get_or_insert_with(HashMap::new);
    let tick = ws.tick;
    // Units first: while AUTO-SMART-UNIT-PURCHASE saves for a unit, leave its price (plus its
    // reserve) in the bank. No claim exists while that switch is off.
    let claim = if sh.autounits_enabled.load(Ordering::Relaxed) { crate::autounits::active_claim(tick) } else { None };
    // Listening posts at requisition points offer one post per faction: pick the best from the
    // game data (resourcepoints::best_post), only for free slots that need it.
    let mut post_choice: HashMap<(i64, i64), Result<(i64, String), String>> = HashMap::new();
    {
        let wanted: Vec<(i64, i64, Vec<(i64, Vec<(i64, f32)>)>)> = ws
            .entities
            .iter()
            .flat_map(|e| e.slots.iter().map(move |s| (e, s)))
            .filter(|(e, s)| s.state == SLOT_FREE && priority(&e.name, &s.tag, e.is_building) == 0)
            .filter_map(|(e, s)| {
                let shown: Vec<(i64, Vec<(i64, f32)>)> = s.options.iter().filter(|o| o.status != 1).map(|o| (o.id, o.cost.clone())).collect();
                (shown.len() >= 2).then_some((e.entity_id, s.id, shown))
            })
            .collect();
        if !wanted.is_empty() {
            if let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) {
                let c = crate::dossier::Ctx::new(sh, api, ix);
                match crate::resourcepoints::Regs::load(&c, p.slot) {
                    Ok(regs) => {
                        // Every requisition point offers the same set: decide once per set.
                        let mut by_set: HashMap<Vec<i64>, Result<(i64, String), String>> = HashMap::new();
                        for (eid, sid, opts) in wanted {
                            let mut ids: Vec<i64> = opts.iter().map(|o| o.0).collect();
                            ids.sort();
                            let r = by_set.entry(ids).or_insert_with(|| crate::resourcepoints::best_post(&c, &regs, &opts)).clone();
                            post_choice.insert((eid, sid), r);
                        }
                    }
                    Err(e) => {
                        for (eid, sid, _) in wanted {
                            post_choice.insert((eid, sid), Err(format!("registry: {e}")));
                        }
                    }
                }
            }
        }
    }
    // Purchase order: listening posts, then the rest, then power generators. A purchase that
    // waits for money makes every lower-priority row keep its price (holds[priority]).
    let mut order: Vec<(usize, usize, u8)> = Vec::new();
    for (ei, e) in ws.entities.iter().enumerate() {
        if e.name.is_empty() {
            continue;
        }
        for (si, s) in e.slots.iter().enumerate() {
            order.push((ei, si, priority(&e.name, &s.tag, e.is_building)));
        }
    }
    order.sort_by_key(|x| x.2);
    let mut holds: [Option<(f32, f32, String)>; 2] = [None, None];
    let mut rows = Vec::new();
    // Wait for the game to process the last order (tick advanced since the last send).
    let last = LAST_SEND_TICK.load(Ordering::Relaxed);
    let mut bought = last != i64::MIN && tick >= last && tick - last < MIN_SEND_GAP_TICKS;
    for &(ei, si, prio) in &order {
        let e = &ws.entities[ei];
        // The HUD hides upgrades while AbilitySystemActor.IsUncancellableAbilityExecuting(eid, type)
        // is true for type 2 (MultiStep) or 3 (TriggerWeapon) (UpgradeModuleViewModel.Update,
        // RVA 0xB3CD50). We skip while any ability of those two types is running, which is a
        // little stricter (it also counts cancellable ones). Reinforce/heal (Aid) never block.
        let busy = scan
            .rows
            .iter()
            .any(|r| r.unit_eid == e.entity_id && matches!(r.ability_type, 2 | 3) && crate::dossier::ability_is_running(r.state));
        {
            let s = &e.slots[si];
            let key = (e.entity_id, s.id);
            if s.state != SLOT_FREE {
                // Started (or installed by the player): forget any pending attempt.
                sent.remove(&key);
                continue;
            }
            let shown: Vec<&crate::wargear::OptionRow> = s.options.iter().filter(|o| o.status != 1).collect();
            let kind = kind_of(&s.tag, e.is_building);
            let forced = test == Some(key);
            let mut smart_note: Option<String> = None;
            let mut smart_pick = false;
            let opt = if shown.len() == 1 && shown[0].status == 0 {
                Some(shown[0])
            } else if shown.len() >= 2 && prio == 0 {
                // Listening post at a requisition point: the best post by the game's data.
                match post_choice.get(&key) {
                    Some(Ok((id, _))) => match shown.iter().find(|o| o.id == *id) {
                        Some(o) if o.status == 0 => Some(*o),
                        Some(o) => {
                            smart_note = Some(format!("best post {} is locked (waiting)", o.identifier));
                            None
                        }
                        None => None,
                    },
                    Some(Err(why)) => {
                        smart_note = Some(format!("post choice: {why} (yours)"));
                        None
                    }
                    None => None,
                }
            } else if shown.len() >= 2 && e.is_hero {
                // The user picks commander wargear themselves.
                smart_note = Some("commander (yours)".into());
                None
            } else if shown.len() >= 2 {
                match &smart {
                    None => None,
                    Some(ev) => match pick_smart(ev, e.entity_id, &shown, streaks, key, forced, tick) {
                        Ok(o) => {
                            smart_pick = true;
                            Some(o)
                        }
                        Err(n) => {
                            smart_note = Some(n);
                            None
                        }
                    },
                }
            } else {
                None
            };
            // Single-choice buys follow the auto-buy switch, smart picks the smart switch.
            let allowed = if smart_pick { SMART_ARMED && (smart_on || forced) } else { forced || enabled };
            // What this feature's own switches allow (a GAMEMASTER proposal must be sendable).
            let allowed_pre = allowed;
            // While GAMEMASTER coordinates, only the purchase it granted may be sent.
            let gm_ok = forced || crate::gamemaster::permits("wargear", key);
            let allowed = allowed && gm_ok;
            let cost_text = opt
                .map(|o| o.cost.iter().map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            // Higher-priority purchases waiting for money (listening posts for everything else;
            // listening posts and other wargear for power generators).
            let (hold_req, hold_pow, hold_label) = holds[..(prio as usize).min(2)].iter().flatten().fold((0.0f32, 0.0f32, String::new()), |acc, h| {
                (acc.0 + h.0, acc.1 + h.1, if acc.2.is_empty() { h.2.clone() } else { acc.2 })
            });
            // Listening posts come before units too: the unit-purchase claim never holds them.
            let claim = if prio >= 1 { claim.clone() } else { None };
            // Holding is only worth it when requisition/power is all that is missing.
            let other_costs_covered = opt.is_some_and(|o| o.cost.iter().all(|&(t, a)| a <= 0.0 || t == 0 || t == 1 || t == 2 || bal.get(&t).is_some_and(|b| *b >= a)));
            let price_of = |o: &crate::wargear::OptionRow| {
                let amt = |t: i64| o.cost.iter().filter(|(rt, _)| *rt == t).map(|x| x.1.max(0.0)).sum::<f32>();
                (amt(0), amt(1), o.identifier.clone())
            };
            // Listening posts add up (all of them come first); other wargear holds only its first.
            let add_hold = |holds: &mut [Option<(f32, f32, String)>; 2], prio: u8, h: (f32, f32, String)| match (&mut holds[prio as usize], prio) {
                (Some(cur), 0) => {
                    cur.0 += h.0;
                    cur.1 += h.1;
                }
                (slot @ None, _) => *slot = Some(h),
                _ => {}
            };
            // Affordability against the base cost, with the reserve for requisition and power.
            // Err((why, money)): money = short on requisition/power (worth holding for).
            let afford = opt.map(|o| {
                if o.cost.is_empty() {
                    return Err(("cost unknown".to_string(), false));
                }
                for &(t, a) in &o.cost {
                    // Zero entries (e.g. "power:0") cost nothing; population is used/limit,
                    // which the game's CanPayResources handles.
                    if a <= 0.0 || t == 2 {
                        continue;
                    }
                    let own = match t {
                        0 => reserve_req,
                        1 => reserve_pow,
                        _ => 0.0,
                    };
                    let held = match (t, &claim) {
                        (0, Some(c)) => c.req,
                        (1, Some(c)) => c.power,
                        _ => 0.0,
                    };
                    let hold = match t {
                        0 => hold_req,
                        1 => hold_pow,
                        _ => 0.0,
                    };
                    let reserve = own.max(held) + hold;
                    let money = t == 0 || t == 1;
                    match bal.get(&t) {
                        Some(b) if b - a >= reserve => {}
                        Some(b) if hold > 0.0 && b - a >= own.max(held) => {
                            return Err((
                                format!(
                                    "held for {} ({}: {} {b:.0} - {a:.0} < {reserve:.0})",
                                    hold_label.trim_start_matches("upg_"),
                                    if prio == 2 { "power last" } else { "listening posts first" },
                                    resource_short(t)
                                ),
                                money,
                            ));
                        }
                        Some(b) if held > own => {
                            return Err((
                                format!(
                                    "held for {} (units first: {} {b:.0} - {a:.0} < {held:.0})",
                                    claim.as_ref().map(|c| c.label.trim_start_matches("unit_")).unwrap_or("?"),
                                    resource_short(t)
                                ),
                                money,
                            ));
                        }
                        Some(b) => return Err((format!("{} {b:.0} - {a:.0} < reserve {reserve:.0}", resource_short(t)), money)),
                        None => return Err((format!("{} balance unknown", resource_short(t)), false)),
                    }
                }
                Ok(())
            });
            let backoff = sent.get(&key).map(|&(t, tries)| {
                let wait = if tries == 0 { RETRY_TICKS } else { (BACKOFF_TICKS * tries as i64).min(BACKOFF_MAX_TICKS) };
                (t, tries, wait)
            });
            let mut pick = false;
            let candidate = opt.is_some()
                && allowed_pre
                && !opt.is_some_and(|o| o.conditions_ok == Some(false))
                && BUYABLE_TYPES.contains(&s.slot_type)
                && (forced || kind_enabled(sh, kind))
                && !e.in_reserve
                && !busy
                && !backoff.is_some_and(|(t, _, wait)| tick >= t && tick - t < wait)
                && match &afford {
                    Some(Ok(())) => true,
                    Some(Err((_, money))) => *money,
                    None => false,
                };
            let state: String = if !BUYABLE_TYPES.contains(&s.slot_type) {
                format!("{} slot (skipped)", crate::wargear::slot_type_name(s.slot_type))
            } else if opt.is_none() {
                if let Some(n) = smart_note {
                    n
                } else if shown.is_empty() {
                    "no options".into()
                } else {
                    format!("{} choices (yours)", shown.len())
                }
            } else if !forced && !kind_enabled(sh, kind) {
                format!("{kind} off")
            } else if opt.is_some_and(|o| o.conditions_ok == Some(false)) {
                // The game's own condition for this option on this unit is not met (StartUpgrade
                // would refuse; nothing is paid, but sending it only wastes the pass).
                "game conditions not met (waiting)".into()
            } else if e.in_reserve {
                "in reserve (skipped)".into()
            } else if busy {
                "ability running (wait)".into()
            } else if let Some(Err((why, money))) = &afford {
                // A purchase this pass would make but can't pay yet: lower priorities keep its price.
                if *money && other_costs_covered && allowed && prio < 2 {
                    if let Some(o) = opt {
                        add_hold(&mut holds, prio, price_of(o));
                    }
                }
                why.clone()
            } else if let Some((t, tries, wait)) = backoff.filter(|&(t, _, wait)| tick - t < wait) {
                let _ = t;
                if tries == 0 { "sent, waiting".into() } else { format!("not started {tries}x, retry in {}s", (wait - (tick - t)) / 19) }
            } else if forced && selected.contains(&e.entity_id) {
                "selected (test refused)".into()
            } else if bought || (test.is_some() && !forced) {
                // A listening post waiting only for the pass's single send still comes first.
                if prio == 0 && allowed && test.is_none() {
                    if let Some(o) = opt {
                        add_hold(&mut holds, 0, price_of(o));
                    }
                }
                "would buy (next pass)".into()
            } else if gate_open && allowed {
                // A previous send that did not start counts as one failed try.
                let tries = match backoff {
                    Some((_, tries, _)) => tries + 1,
                    None => 0,
                };
                let o = opt.unwrap();
                crate::autocast::queue_upgrade(crate::autocast::UpgradeReq {
                    eid: e.entity_id as i32,
                    battle_slot: p.slot as i32,
                    option_id: o.id as i32,
                    slot_id: s.id as i32,
                    label: o.identifier.clone(),
                });
                sent.insert(key, (tick, tries));
                LAST_SEND_TICK.store(tick, Ordering::Relaxed);
                bought = true;
                pick = true;
                push_event(
                    &mut st,
                    format!("{}{} slot {} ({}) -> {} [{}] (tick {tick})", if smart_pick { "smart: " } else { "" }, short(&e.name), s.id, s.tag, o.identifier, cost_text),
                );
                "buy sent".into()
            } else {
                let was_bought = bought;
                pick = !bought;
                bought = true;
                let what = if smart_pick { "smart: would buy" } else { "would buy" };
                if !allowed {
                    // A row that may not send (its switch is off, or smart is not armed) must not
                    // take the pass's single purchase slot from the other feature.
                    bought = was_bought;
                }
                if smart_pick && !SMART_ARMED {
                    pick = false;
                    format!("{what} (not armed)")
                } else if allowed {
                    format!("{what} (blocked)")
                } else {
                    what.to_string()
                }
            };
            let state = if !gm_ok && candidate && matches!(afford, Some(Ok(()))) { format!("{state} (waiting for GAMEMASTER)") } else { state };
            rows.push(Row {
                entity: e.name.clone(),
                entity_id: e.entity_id,
                slot_id: s.id,
                tag: s.tag.clone(),
                option: opt.map(|o| o.identifier.clone()).unwrap_or_default(),
                cost: cost_text,
                state,
                pick,
                option_id: opt.map(|o| o.id).unwrap_or(-1),
                prio,
                price: opt.map(|o| o.cost.clone()).unwrap_or_default(),
                building: e.is_building,
                candidate,
            });
        }
    }
    st.rows = rows;
    st.tick = tick;
    // A test pass leaves the hold as it was.
    if let (Ok(mut h), None) = (LP_HOLD.lock(), test) {
        *h = match &holds[0] {
            Some((r, pw, label)) if gate_open && enabled && kind_enabled(sh, "buildings") => Some((*r, *pw, tick, label.clone())),
            _ => None,
        };
    }
}

/// Smart choice for one multi-choice slot, or why there is none (shown as the row state).
fn pick_smart<'a>(
    ev: &crate::weapondata::SmartEval,
    eid: i64,
    shown: &[&'a crate::wargear::OptionRow],
    streaks: &mut HashMap<(i64, i64), (i64, u32, i64)>,
    key: (i64, i64),
    forced: bool,
    tick: i64,
) -> Result<&'a crate::wargear::OptionRow, String> {
    if !ev.error.is_empty() {
        return Err(format!("smart: {}", ev.error));
    }
    if ev.total_hp < SMART_MIN_ENEMY_HP {
        return Err(format!("smart: too few enemies seen ({:.0} HP)", ev.total_hp));
    }
    let mut scored: Vec<(&crate::wargear::OptionRow, f32)> = Vec::new();
    for o in shown {
        match ev.scores.get(&(eid, o.id)) {
            Some(Ok(v)) => scored.push((o, *v)),
            Some(Err(why)) => return Err(format!("smart: {} {why} (yours)", o.identifier.trim_start_matches("upg_"))),
            None => return Err("smart: not scored".into()),
        }
    }
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let (best, best_v) = scored[0];
    let second_v = scored.get(1).map(|x| x.1).unwrap_or(0.0);
    // Scores are the change the option makes to this unit (HUD ratings), so current = 0.
    let baseline = 0.0f32;
    let name = best.identifier.trim_start_matches("upg_");
    if best.status == 2 {
        streaks.remove(&key);
        return Err(format!("smart: best is {name} (locked, waiting)"));
    }
    if best_v <= 0.0 || best_v <= baseline * SMART_MARGIN {
        streaks.remove(&key);
        return Err(format!("smart: nothing beats current ({best_v:.1} vs {baseline:.1})"));
    }
    if second_v > 0.0 && best_v < second_v * SMART_MARGIN {
        streaks.remove(&key);
        return Err(format!("smart: too close ({name} {best_v:.1} vs {second_v:.1}) (yours)"));
    }
    let entry = streaks.entry(key).or_insert((best.id, 0, tick));
    if entry.0 != best.id {
        *entry = (best.id, 0, tick);
    }
    entry.1 += 1;
    if (entry.1 < SMART_STREAK || tick - entry.2 < SMART_STREAK_TICKS) && !forced {
        return Err(format!("smart: {name} {best_v:.1} vs {second_v:.1} (confirming {}/{SMART_STREAK})", entry.1.min(SMART_STREAK)));
    }
    Ok(best)
}

fn short(id: &str) -> String {
    let s = id.trim_start_matches("unit_").trim_start_matches("bdg_");
    let s = s.split_once('_').map(|(_, r)| r).unwrap_or(s);
    s.trim_end_matches("_default").to_string()
}

pub fn status_text(sh: &Shared) -> String {
    let st = STATUS.lock().map(|s| s.clone()).unwrap_or_default();
    let mut s = String::new();
    let _ = writeln!(
        s,
        "enabled {} | smart {} | kinds: wargear {} models {} nob {} buildings {} | reserve req {} power {} | sent {} | {}",
        sh.autowargear_enabled.load(Ordering::Relaxed),
        sh.autowargear_smart.load(Ordering::Relaxed),
        sh.autowargear_gear.load(Ordering::Relaxed),
        sh.autowargear_models.load(Ordering::Relaxed),
        sh.autowargear_nob.load(Ordering::Relaxed),
        sh.autowargear_buildings.load(Ordering::Relaxed),
        sh.autowargear_reserve_req.load(Ordering::Relaxed),
        sh.autowargear_reserve_power.load(Ordering::Relaxed),
        crate::autocast::UPGRADES_SENT.load(Ordering::Relaxed),
        if st.gate.is_empty() { "ready" } else { &st.gate }
    );
    for r in &st.rows {
        let _ = writeln!(
            s,
            "  {} {:<6} slot {} {:<14} {:<44} [{:<16}] {}",
            if r.pick { "*" } else { " " },
            r.entity_id,
            r.slot_id,
            r.tag,
            if r.option.is_empty() { "-" } else { &r.option },
            r.cost,
            r.state
        );
    }
    for e in &st.events {
        let _ = writeln!(s, "  event: {e}");
    }
    s
}
