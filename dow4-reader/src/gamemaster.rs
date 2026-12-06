//! GAMEMASTER coordinator (design: docs/superpowers/specs/2026-12-05-gamemaster-design.md).
//!
//! One budget for every spending automation. Each pass it collects the purchases the features
//! could make (AUTO-SMART-UNIT-PURCHASE rows, auto-wargear rows: posts, wargear, buildings,
//! power generators) and picks one:
//!   tier 0  listening posts (the user's rule: always first)
//!   tier 1  units and wargear on existing units, ranked on ONE scale: the fighting strength they
//!           add against the current enemy mix, sqrt(offense x toughness) (autounits::strength),
//!           per effective cost (req + bank-relative power price x power, + 5 min of upkeep for
//!           new squads). Extra models and weapons carry no upkeep, so they beat the Nth bare squad.
//!           Backlog guard: no new squad while worthwhile wargear on existing squads costs more
//!           than that squad. Building upgrades without a damage value come after scored items.
//!   tier 2  power generators (the user's rule: last)
//! If the pick can't be paid yet (requisition/power short) the GM saves for it: nothing else is
//! granted, for at most SAVE_MAX_MS; then for SAVE_COOLOFF_MS the best affordable item scoring at
//! least FALLBACK_SHARE of the pick is granted instead.
//! While the GM coordinates (switch on and GM_ARMED), features send only the granted purchase
//! (`permits`); their own claims and holds step aside. GM off = every feature as before.
//! Learned multipliers (phase 4/5) scale unit scores; 1.0 until a model exists.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::autounits::{Situation, strength};
use crate::dossier::Ctx;
use crate::shared::Shared;
use crate::wargear::resource_short;
use crate::weapondata::{Rating, Registry, UiRegistry, member_rating, option_rating};

/// Grants are sent (features obey them) only when true. False = watch-only.
pub const GM_ARMED: bool = true;
const GRANT_FRESH_MS: u64 = 6_000;
const SAVE_MAX_MS: u64 = 45_000;
const SAVE_COOLOFF_MS: u64 = 30_000;
const FALLBACK_SHARE: f32 = 0.75;

#[derive(Clone, Debug, Default)]
pub struct Proposal {
    pub tier: u8,
    /// "post", "unit", "wargear", "building", "power"
    pub kind: &'static str,
    /// The feature that would send it ("unit" or "wargear") and its key.
    pub feature: &'static str,
    pub key: (i64, i64),
    pub label: String,
    pub target: String,
    pub price: Vec<(i64, f32)>,
    /// Strength added (None = no damage value known).
    pub gain: Option<f32>,
    pub eff_cost: f32,
    pub score: f32,
    pub affordable: bool,
    /// Short only on requisition/power that has income (saving can finish).
    pub saveable: bool,
    pub note: String,
}

#[derive(Clone, Debug, Default)]
pub struct GmEval {
    pub error: String,
    pub posture: String,
    pub proposals: Vec<Proposal>,
    pub decision: Option<usize>,
    pub why: String,
    pub backlog: f32,
    pub granted: String,
}

pub static EVAL: Mutex<Option<GmEval>> = Mutex::new(None);
/// (feature, key, wall ms) of the purchase the GM allows.
/// (feature, key, wall ms first granted); refreshed every pass while it stands.
static GRANT: Mutex<Option<(&'static str, (i64, i64), u64)>> = Mutex::new(None);
static GRANT_SEEN_MS: AtomicU64 = AtomicU64::new(0);
/// (feature, key) -> wall ms until which it is not proposed (granted but never sent).
static BLOCKED: Mutex<Option<HashMap<(&'static str, (i64, i64)), u64>>> = Mutex::new(None);
const GRANT_STUCK_MS: u64 = 10_000;
const BLOCK_MS: u64 = 60_000;
/// Feature rows older than this many battle ticks (~6 s) are not used.
const ROW_FRESH_TICKS: i64 = 114;
static SAVING_SINCE: AtomicU64 = AtomicU64::new(0);
/// Last posture name (recorded with every sample).
pub static LAST_POSTURE: Mutex<String> = Mutex::new(String::new());
static COOLOFF_UNTIL: AtomicU64 = AtomicU64::new(0);

/// The GM is coordinating spending (its switch on and armed).
pub fn controlling() -> bool {
    GM_ARMED && crate::shared::get().is_some_and(|sh| sh.gm_enabled.load(Ordering::Relaxed))
}

/// May `feature` send the purchase `key` now? Always while the GM is not coordinating.
pub fn permits(feature: &str, key: (i64, i64)) -> bool {
    if !controlling() {
        return true;
    }
    let now = crate::shared::now_ms();
    now.saturating_sub(GRANT_SEEN_MS.load(Ordering::Relaxed)) <= GRANT_FRESH_MS && GRANT.lock().ok().and_then(|g| *g).is_some_and(|(f, k, _)| f == feature && k == key)
}

/// The key granted to `feature`, if any (fresh).
pub fn granted_key(feature: &str) -> Option<(i64, i64)> {
    if !controlling() || crate::shared::now_ms().saturating_sub(GRANT_SEEN_MS.load(Ordering::Relaxed)) > GRANT_FRESH_MS {
        return None;
    }
    GRANT.lock().ok().and_then(|g| *g).filter(|g| g.0 == feature).map(|g| g.1)
}

pub fn reset_for_new_battle() {
    if let Ok(mut c) = CTX.lock() {
        *c = None;
    }
    SAVING_SINCE.store(0, Ordering::Relaxed);
    COOLOFF_UNTIL.store(0, Ordering::Relaxed);
    if let Ok(mut g) = GRANT.lock() {
        *g = None;
    }
}

fn add(a: Rating, b: Rating, k: f32) -> Rating {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k, a[3] + b[3] * k]
}

/// Strength a wargear option adds to its squad: (gain, how), or why it has no damage value.
fn wargear_gain(c: &Ctx, reg: &Registry, ui: &UiRegistry, unit: usize, model: usize, sit: &Situation) -> Result<(f32, String), String> {
    let data = c.obj(unit, "_data")?;
    let info = crate::autounits::unit_info(c, reg, ui, data);
    let (base, _, _) = strength(info.rating, info.hp, info.tag, sit);
    let fx = c.obj(c.obj(model, "_data")?, "UpgradeEffects")?;
    let (mut d_r, mut d_hp, mut how) = ([0.0f32; 4], 0.0f32, Vec::new());
    for e in c.array_refs(fx) {
        let cls = crate::weapondata::class_name(c, e);
        let short = cls.rsplit('.').next().unwrap_or("");
        let model_id = match short {
            "AddModelToUnitActionConfigSimulationData" => c.string(e, "ModelIdentifier"),
            "AddDefaultModelToUnitActionConfigSimulationData" => c
                .obj(data, "Models")
                .ok()
                .and_then(|a| c.array_refs(a).first().copied())
                .and_then(|m| c.string(m, "ModelDataIdentifier")),
            _ => continue,
        };
        let Some(id) = model_id else { continue };
        let n = c.int(e, "Amount").unwrap_or(1).max(1) as f32;
        let r = member_rating(c, ui, &id).ok_or_else(|| format!("no rating for model {id}"))?;
        let hp = reg.models.get(&id).and_then(|&m| c.int(m, "_maxHealth")).unwrap_or(0).max(0) as f32;
        d_r = add(d_r, r, n);
        d_hp += hp * n;
        how.push(format!("+{n:.0} {id}"));
    }
    if how.is_empty() {
        let (delta, h) = option_rating(c, reg, ui, model, info.rating)?;
        d_r = delta;
        how.push(h);
    }
    let (after, _, _) = strength(add(info.rating, d_r, 1.0), info.hp + d_hp, info.tag, sit);
    Ok((after - base, how.join(", ")))
}

/// Affordable after the owning feature's reserve (`reserve` = (req, power)): the feature
/// applies the same check, so a grant it would refuse is never made.
fn affordable(price: &[(i64, f32)], bal: &HashMap<i64, f32>, reserve: (f32, f32)) -> bool {
    price.iter().all(|&(t, a)| {
        let r = match t {
            0 => reserve.0,
            1 => reserve.1,
            _ => 0.0,
        };
        a <= 0.0 || t == 2 || bal.get(&t).is_some_and(|b| *b - a >= r)
    })
}

/// Short only on requisition/power that actually has income (saving can finish).
fn saveable(price: &[(i64, f32)], bal: &HashMap<i64, f32>, reserve: (f32, f32), income: (f32, f32)) -> bool {
    price.iter().filter(|&&(t, a)| {
        let r = match t {
            0 => reserve.0,
            1 => reserve.1,
            _ => 0.0,
        };
        a > 0.0 && t != 2 && !bal.get(&t).is_some_and(|b| *b - a >= r)
    })
    .all(|&(t, _)| (t == 0 && income.0 > 0.0) || (t == 1 && income.1 > 0.0))
}

/// One GM pass: refresh proposals, decide, and (when coordinating) grant.
pub fn tick(sh: &Shared) {
    let ev = evaluate(sh);
    if let Ok(mut g) = EVAL.lock() {
        *g = Some(ev);
    }
}

fn evaluate(sh: &Shared) -> GmEval {
    let mut ev = GmEval::default();
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0) else {
        ev.error = "no battle".into();
        return ev;
    };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        ev.error = "index not ready".into();
        return ev;
    };
    // Units: a read-only pass when the feature is off, so its rows and the situation are fresh.
    if !sh.autounits_enabled.load(Ordering::Relaxed) {
        crate::autounits::tick(sh, false, None, true);
    }
    let Some(sit) = crate::autounits::SITUATION.lock().ok().and_then(|s| s.clone()) else {
        ev.error = "no situation yet (unit purchase pass pending)".into();
        return ev;
    };
    let mut bal: HashMap<i64, f32> = HashMap::new();
    for (t, n) in [(0, "Requisition"), (1, "Power"), (3, "Waaagh"), (4, "ResearchPoints"), (5, "Dominion"), (6, "CommandPoints")] {
        if let Some(b) = p.resources.iter().find(|r| r.name.eq_ignore_ascii_case(n)).map(|r| r.balance) {
            bal.insert(t, b);
        }
    }
    let c0 = Ctx::new(sh, api, ix);
    let income = (
        crate::autounits::slot_income(&c0, p.slot, 0).map(|x| x.0).unwrap_or(0.0),
        crate::autounits::slot_income(&c0, p.slot, 1).map(|x| x.0).unwrap_or(0.0),
    );
    let res_units = (sh.autounits_reserve_req.load(Ordering::Relaxed) as f32, sh.autounits_reserve_power.load(Ordering::Relaxed) as f32);
    let res_wg = (sh.autowargear_reserve_req.load(Ordering::Relaxed) as f32, sh.autowargear_reserve_power.load(Ordering::Relaxed) as f32);
    let eff = |price: &[(i64, f32)]| -> f32 {
        let amt = |t: i64| price.iter().filter(|(rt, _)| *rt == t).map(|x| x.1.max(0.0)).sum::<f32>();
        amt(0) + sit.power_price * amt(1)
    };

    // Posture (display): army rating ratio and income.
    let stats = crate::stats::build_snapshot(sh);
    let ours = stats.army_rating.get(&p.slot).map(|x| x.1).unwrap_or(0.0);
    let enemy = crate::enemy::build_snapshot(sh, p.slot);
    let foe = enemy.players.iter().filter_map(|e| stats.army_rating.get(&e.slot).map(|x| x.1)).fold(0.0f32, f32::max);
    // Live combat signals: buildings and squads hit recently.
    let tick = stats.tick;
    let recent = |t: i64, w: i64| t >= 0 && tick >= t && tick - t <= w;
    let mut live = Live { ours, foe, ..Default::default() };
    let c_live = Ctx::new(sh, api, ix);
    for b in crate::buildings::build_snapshot(sh, p.slot).rows.iter().filter(|b| !b.invulnerable && b.damage_model != 0) {
        if recent(c_live.int(b.damage_model, "_latestDamageTakenTick").unwrap_or(-1), BASE_HIT_TICKS) {
            if b.identifier.contains("_hq_") {
                live.hq_hit = true;
            } else {
                live.buildings_hit += 1;
            }
        }
    }
    let our_units = crate::units::build_snapshot(sh, p.slot).rows;
    live.squads = our_units.iter().filter(|u| u.members > 0).count();
    live.fighting = our_units.iter().filter(|u| u.members > 0 && recent(u.latest_damage_tick, FIGHT_TICKS)).count();
    // Positions: enemies at our base and fight zones (the MAP snapshot, refreshed every ~1 s).
    if let Some(m) = sh.map.lock().ok().and_then(|m| m.clone()).filter(|m| m.error.is_empty() && m.tick >= 0 && tick - m.tick <= 60) {
        live.enemies_at_base = m.enemies_at_base;
        live.fights = m.fights.len();
    }
    let pos = posture(&live);
    ev.posture = format!("{}: {}", pos.name, pos.reason);
    if let Ok(mut g) = LAST_POSTURE.lock() {
        *g = pos.name.to_string();
    }

    // Units: only from an enabled unit purchase, and only rows of its latest pass (a grant must be
    // something the feature will send).
    let now_tick = stats.tick;
    let fresh = |t: i64| t >= 0 && now_tick >= t && now_tick - t <= ROW_FRESH_TICKS;
    let units_st = crate::autounits::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
    let units_on = sh.autounits_enabled.load(Ordering::Relaxed) && fresh(units_st.tick);
    if !sh.autounits_enabled.load(Ordering::Relaxed) {
        ev.why.push_str("unit purchase is off: no unit proposals. ");
    }
    let unit_rows: Vec<&crate::autounits::Row> = units_st.rows.iter().filter(|r| units_on && r.candidate).collect();
    // Learned values only reorder units among themselves (normalised to mean 1), so exploration
    // never tilts units against wargear.
    let mults: Vec<f32> = unit_rows.iter().map(|r| learned_multiplier(sh, &r.unit)).collect();
    let mean_mult = if mults.is_empty() { 1.0 } else { mults.iter().sum::<f32>() / mults.len() as f32 };
    // The strategy profile then shifts all units against wargear (the bandit's arm).
    let bias = profile_bias(sh);
    for (r, raw_mult) in unit_rows.into_iter().zip(mults) {
        let mult = if mean_mult > 0.0 { raw_mult / mean_mult } else { 1.0 };
        let score = if r.eff_cost > 0.0 { r.strength * mult * bias / r.eff_cost * 100.0 } else { 0.0 };
        ev.proposals.push(Proposal {
            tier: 1,
            kind: "unit",
            feature: "unit",
            key: (r.entity_id, r.option_id),
            label: r.unit.clone(),
            target: r.building.clone(),
            price: r.price.clone(),
            gain: Some(r.strength),
            eff_cost: r.eff_cost,
            score,
            affordable: affordable(&r.price, &bal, res_units),
            saveable: saveable(&r.price, &bal, res_units, income),
            note: if (mult - 1.0).abs() > 0.005 { format!("learned x{mult:.2}; {}", r.detail) } else { r.detail.clone() },
        });
    }

    // Wargear (its rows come from auto-wargear's own pass).
    let wg_on = sh.autowargear_enabled.load(Ordering::Relaxed);
    let wg_st = crate::autowargear::STATUS.lock().map(|s| s.clone()).unwrap_or_default();
    let wg_ok = wg_on && fresh(wg_st.tick);
    let c = Ctx::new(sh, api, ix);
    let regs = Registry::load(sh).and_then(|r| UiRegistry::load(sh).map(|u| (r, u)));
    let models = crate::weapondata::option_models(&c, p.slot);
    let unit_rows = crate::units::build_snapshot(sh, p.slot).rows;
    for r in wg_st.rows.iter().filter(|r| wg_ok && r.candidate && r.option_id >= 0) {
        let (tier, kind) = match (r.prio, r.building) {
            (0, _) => (0, "post"),
            (2, _) => (2, "power"),
            (_, true) => (1, "building"),
            _ => (1, "wargear"),
        };
        let cost = eff(&r.price);
        let mut gain = None;
        let mut note = String::new();
        if kind == "wargear" {
            match (&regs, unit_rows.iter().find(|u| u.entity_id == r.entity_id), models.get(&r.option_id)) {
                (Ok((reg, ui)), Some(u), Some(&m)) => match wargear_gain(&c, reg, ui, u.addr, m, &sit) {
                    Ok((g, how)) => {
                        gain = Some(g);
                        note = how;
                    }
                    Err(e) => note = format!("no damage value: {e}"),
                },
                (Err(e), _, _) => note = format!("registry: {e}"),
                _ => note = "unit or option not found".into(),
            }
        }
        ev.proposals.push(Proposal {
            tier,
            kind,
            feature: "wargear",
            key: (r.entity_id, r.slot_id),
            label: r.option.clone(),
            target: r.entity.clone(),
            price: r.price.clone(),
            gain,
            eff_cost: cost,
            score: match gain {
                Some(g) if cost > 0.0 => g / cost * 100.0,
                Some(g) => g * 100.0,
                None => 0.0,
            },
            affordable: affordable(&r.price, &bal, res_wg),
            saveable: saveable(&r.price, &bal, res_wg, income),
            note,
        });
    }
    if !wg_on {
        ev.why.push_str("auto-wargear is off: no wargear/post/generator proposals. ");
    }

    // Posture weights the tier-1 categories (tiers 0 and 2 are fixed).
    for x in ev.proposals.iter_mut().filter(|x| x.tier == 1) {
        let w = match x.kind {
            "unit" => pos.unit_w,
            "wargear" => pos.wargear_w,
            _ => pos.building_w,
        };
        x.score *= w;
        // Unscored building upgrades get a small score so posture can rank them among themselves.
        if x.gain.is_none() && x.kind == "building" {
            x.score = 1.0 * w;
        }
    }
    // Order: tier, then score (scored before unscored).
    ev.proposals.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then(b.gain.is_some().cmp(&a.gain.is_some()))
            .then(b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
    });
    // Items granted but never sent (the feature refused) step aside for a while.
    let now = crate::shared::now_ms();
    if let Ok(mut b) = BLOCKED.lock() {
        let b = b.get_or_insert_with(HashMap::new);
        b.retain(|_, until| *until > now);
        let before = ev.proposals.len();
        ev.proposals.retain(|x| !b.contains_key(&(x.feature, x.key)));
        if ev.proposals.len() < before {
            ev.why.push_str(&format!("{} granted item(s) were not sent and step aside for {}s. ", before - ev.proposals.len(), BLOCK_MS / 1000));
        }
    }
    ev.backlog = ev.proposals.iter().filter(|x| x.kind == "wargear" && x.gain.is_some_and(|g| g > 0.0)).map(|x| x.eff_cost).sum();
    let mut save = SaveState { saving_since: SAVING_SINCE.load(Ordering::Relaxed), cooloff_until: COOLOFF_UNTIL.load(Ordering::Relaxed) };
    let (pick, grant, why) = decide(&ev.proposals, now, &mut save, &pos);
    SAVING_SINCE.store(save.saving_since, Ordering::Relaxed);
    COOLOFF_UNTIL.store(save.cooloff_until, Ordering::Relaxed);
    ev.why.push_str(&why);
    ev.decision = grant.or(pick);
    // Grant (only when coordinating).
    if let Ok(mut g) = GRANT.lock() {
        *g = match (controlling(), grant) {
            (true, Some(i)) => {
                let x = &ev.proposals[i];
                ev.granted = format!("{} {} -> {}", x.feature, short(&x.label), short(&x.target));
                // The same grant still pending after GRANT_STUCK_MS: the feature is not sending it.
                let first = match *g {
                    Some((f, k, t)) if f == x.feature && k == x.key => t,
                    _ => now,
                };
                if now.saturating_sub(first) > GRANT_STUCK_MS {
                    if let Ok(mut b) = BLOCKED.lock() {
                        b.get_or_insert_with(HashMap::new).insert((x.feature, x.key), now + BLOCK_MS);
                    }
                    crate::log!("gm: grant {} not sent after {}s; it steps aside for {}s", ev.granted, GRANT_STUCK_MS / 1000, BLOCK_MS / 1000);
                    None
                } else {
                    Some((x.feature, x.key, first))
                }
            }
            _ => None,
        };
    }
    GRANT_SEEN_MS.store(now, Ordering::Relaxed);
    if !controlling() {
        ev.granted = if GM_ARMED { "GM off: features decide on their own".into() } else { "watch-only (not armed)".into() };
    }
    ev
}

/// Live situation read every pass (posture inputs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Live {
    /// Army ratings (the game's army graph): ours and the strongest enemy's.
    pub ours: f32,
    pub foe: f32,
    /// Our HQ / other buildings damaged in the last BASE_HIT_TICKS.
    pub hq_hit: bool,
    pub buildings_hit: usize,
    /// Our squads damaged in the last FIGHT_TICKS, out of all squads.
    pub fighting: usize,
    pub squads: usize,
    /// Enemy squads within map::NEAR_BASE of our HQ / production buildings (early warning).
    pub enemies_at_base: usize,
    /// Fight zones on the map right now.
    pub fights: usize,
}

/// Posture: weights on tier-1 categories and how the decision behaves. Tier 0 (posts first) and
/// tier 2 (power last) are the user's hard rules and never move.
#[derive(Clone, Debug, PartialEq)]
pub struct Posture {
    pub name: &'static str,
    pub unit_w: f32,
    pub wargear_w: f32,
    pub building_w: f32,
    /// Save up for an unaffordable pick (off in an emergency: buy what helps now).
    pub saving: bool,
    /// "Wargear on existing squads before a new squad" (off in an emergency).
    pub backlog_guard: bool,
    pub reason: String,
}

pub const BASE_HIT_TICKS: i64 = 190;
/// Enemy squads at our base that count as an emergency (unless we are far ahead).
pub const ENEMY_AT_BASE: usize = 3;
pub const FIGHT_TICKS: i64 = 95;

/// Pure and unit-tested. Thresholds are our calls (logged with every sample).
pub fn posture(l: &Live) -> Posture {
    let ratio = if l.foe > 0.0 { l.ours / l.foe } else { f32::INFINITY };
    let ratio_s = if l.foe > 0.0 { format!("army {:.0} vs {:.0} ({:.0}%)", l.ours, l.foe, ratio * 100.0) } else { format!("army {:.0}, no enemy army rating yet", l.ours) };
    let fight_s = format!("{}/{} squads fighting, {} fight zone(s)", l.fighting, l.squads, l.fights);
    let p = |name, u, w, b, saving, guard, why: String| Posture { name, unit_w: u, wargear_w: w, building_w: b, saving, backlog_guard: guard, reason: why };
    if l.enemies_at_base >= ENEMY_AT_BASE && ratio < 1.25 && !l.hq_hit && l.buildings_hit == 0 {
        return p(
            "EMERGENCY",
            1.5,
            1.0,
            0.5,
            false,
            false,
            format!("{} enemy squads at our base (no damage yet); {ratio_s}: buy what fights now", l.enemies_at_base),
        );
    }
    if l.hq_hit || (l.buildings_hit >= 2 && ratio < 1.0) {
        return p(
            "EMERGENCY",
            1.5,
            1.0,
            0.5,
            false,
            false,
            format!("{} under attack; {ratio_s}; {fight_s}: buy what fights now", if l.hq_hit { "HQ".to_string() } else { format!("{} buildings", l.buildings_hit) }),
        );
    }
    let many_fighting = l.squads > 0 && l.fighting * 2 >= l.squads;
    if ratio < 0.8 || (many_fighting && ratio < 1.0) {
        return p("BEHIND", 1.25, 1.1, 0.7, true, true, format!("{ratio_s}; {fight_s}: army first"));
    }
    if ratio >= 1.25 && l.buildings_hit == 0 {
        return p("AHEAD", 0.85, 1.0, 1.3, true, true, format!("{ratio_s}; base safe: economy and upgrades"));
    }
    p("EVEN", 1.0, 1.0, 1.0, true, true, format!("{ratio_s}; {fight_s}"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SaveState {
    pub saving_since: u64,
    pub cooloff_until: u64,
}

/// The decision (pure, unit-tested). `props` are sorted: tier, scored before unscored, score.
/// Returns (pick, grant, why): the pick is what the GM wants; the grant is what may be bought now.
pub fn decide(props: &[Proposal], now: u64, st: &mut SaveState, pol: &Posture) -> (Option<usize>, Option<usize>, String) {
    let mut why = String::new();
    let backlog: f32 = props.iter().filter(|x| x.kind == "wargear" && x.gain.is_some_and(|g| g > 0.0)).map(|x| x.eff_cost).sum();
    let mut pick = props.iter().position(|x| x.tier < 2 && (x.tier == 0 || x.gain.is_some_and(|g| g > 0.0)));
    if let Some(i) = pick {
        let x = &props[i];
        if x.kind == "unit" && pol.backlog_guard {
            let unit_req = x.price.iter().filter(|(t, _)| *t == 0).map(|x| x.1).sum::<f32>();
            if backlog > unit_req {
                if let Some(j) = props.iter().position(|y| y.kind == "wargear" && y.gain.is_some_and(|g| g > 0.0)) {
                    why.push_str(&format!("backlog guard: {backlog:.0} of worthwhile wargear waiting > a {} ({unit_req:.0} req). ", short(&x.label)));
                    pick = Some(j);
                }
            }
        }
    }
    if pick.is_none() {
        pick = props.iter().position(|x| x.tier == 1).or_else(|| props.iter().position(|x| x.tier == 2));
    }
    let Some(i) = pick else {
        st.saving_since = 0;
        why.push_str("nothing to buy.");
        return (None, None, why);
    };
    let x = &props[i];
    if x.affordable {
        st.saving_since = 0;
        why.push_str(&format!("buy {} ({}).", short(&x.label), x.kind));
        return (Some(i), Some(i), why);
    }
    if x.saveable && pol.saving && now >= st.cooloff_until {
        if st.saving_since == 0 {
            st.saving_since = now;
        }
        if now.saturating_sub(st.saving_since) <= SAVE_MAX_MS {
            why.push_str(&format!("saving for {} ({}s).", short(&x.label), now.saturating_sub(st.saving_since) / 1000));
            return (Some(i), None, why);
        }
        st.cooloff_until = now + SAVE_COOLOFF_MS;
        st.saving_since = 0;
        why.push_str(&format!("saved {}s for {}: cooling off, cheaper buys for {}s; ", SAVE_MAX_MS / 1000, short(&x.label), SAVE_COOLOFF_MS / 1000));
    } else {
        st.saving_since = 0;
        why.push_str(&format!(
            "{} can't be paid{}; ",
            short(&x.label),
            if !pol.saving {
                " (emergency: no saving)"
            } else if now < st.cooloff_until {
                " (cool-off)"
            } else {
                " (short on something without income)"
            }
        ));
    }
    // Fallback: the same tier close to the pick, else the next tiers in order.
    let floor = x.score * FALLBACK_SHARE;
    let grant = props
        .iter()
        .position(|y| y.affordable && y.tier == x.tier && y.score >= floor && (y.gain.is_some() || x.gain.is_none()))
        .or_else(|| props.iter().position(|y| y.affordable && y.tier > x.tier));
    why.push_str(&grant.map(|j| format!("buy {} instead.", short(&props[j].label))).unwrap_or_else(|| "nothing affordable to buy instead.".into()));
    (Some(i), grant, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop(tier: u8, kind: &'static str, label: &str, req: f32, gain: Option<f32>, eff: f32, affordable: bool, saveable: bool) -> Proposal {
        Proposal {
            tier,
            kind,
            feature: if kind == "unit" { "unit" } else { "wargear" },
            label: label.into(),
            price: vec![(0, req)],
            gain,
            eff_cost: eff,
            score: gain.map(|g| g / eff * 100.0).unwrap_or(0.0),
            affordable,
            saveable,
            ..Default::default()
        }
    }

    fn even() -> Posture {
        posture(&Live { ours: 100.0, foe: 100.0, ..Default::default() })
    }

    #[test]
    fn posture_from_live_signals() {
        let l = |ours, foe, hq, b, f, sq| Live { ours, foe, hq_hit: hq, buildings_hit: b, fighting: f, squads: sq, ..Default::default() };
        let at_base = |ours, foe, n| Live { ours, foe, enemies_at_base: n, squads: 5, ..Default::default() };
        assert_eq!(posture(&at_base(100.0, 100.0, 3)).name, "EMERGENCY", "enemy army at the base before any damage");
        assert_eq!(posture(&at_base(200.0, 100.0, 3)).name, "AHEAD", "far ahead: no emergency");
        assert_eq!(posture(&at_base(100.0, 100.0, 2)).name, "EVEN", "two stray squads are not an army");
        assert_eq!(posture(&l(100.0, 100.0, true, 0, 0, 5)).name, "EMERGENCY");
        assert_eq!(posture(&l(80.0, 100.0, false, 2, 0, 5)).name, "EMERGENCY");
        assert_eq!(posture(&l(150.0, 100.0, false, 2, 0, 5)).name, "EVEN", "buildings hit while far ahead: not an emergency, not AHEAD either");
        assert_eq!(posture(&l(70.0, 100.0, false, 0, 0, 5)).name, "BEHIND");
        assert_eq!(posture(&l(95.0, 100.0, false, 0, 3, 5)).name, "BEHIND", "most squads fighting while not ahead");
        assert_eq!(posture(&l(130.0, 100.0, false, 0, 4, 5)).name, "AHEAD");
        assert_eq!(posture(&l(100.0, 100.0, false, 0, 1, 5)).name, "EVEN");
        assert_eq!(posture(&l(50.0, 0.0, false, 0, 0, 5)).name, "AHEAD", "no enemy army yet");
    }

    #[test]
    fn emergency_buys_now_instead_of_saving() {
        let v = sorted(vec![prop(1, "unit", "unit_big", 500.0, Some(1000.0), 500.0, false, true), prop(1, "unit", "unit_small", 100.0, Some(150.0), 100.0, true, true)]);
        let em = posture(&Live { ours: 50.0, foe: 100.0, hq_hit: true, ..Default::default() });
        let (_, grant, why) = decide(&v, 1_000, &mut SaveState::default(), &em);
        assert_eq!(v[grant.unwrap()].label, "unit_small", "{why}");
        // A normal posture saves for the big one instead.
        assert_eq!(decide(&v, 1_000, &mut SaveState::default(), &even()).1, None);
    }

    fn sorted(mut v: Vec<Proposal>) -> Vec<Proposal> {
        v.sort_by(|a, b| a.tier.cmp(&b.tier).then(b.gain.is_some().cmp(&a.gain.is_some())).then(b.score.partial_cmp(&a.score).unwrap()));
        v
    }

    #[test]
    fn bare_meganobz_get_wargear_before_a_new_squad() {
        // Recorded Ork prices: a Meganobz squad 350 req (+46 req/min upkeep -> eff 350+230),
        // its Kombi-Rokkit 60 req, extra models 100 / 200 req; seven bare squads waiting.
        let mut v = vec![prop(1, "unit", "unit_ork_meganob_kustomshoota_default", 350.0, Some(900.0), 580.0, true, true)];
        for _ in 0..7 {
            v.push(prop(1, "wargear", "upg_ork_meganob_kombirokkit", 60.0, Some(60.0), 69.0, true, true));
            v.push(prop(1, "wargear", "upg_ork_meganob_moremodels", 100.0, Some(150.0), 130.0, true, true));
        }
        let v = sorted(v);
        let (_, grant, why) = decide(&v, 1_000, &mut SaveState::default(), &even());
        assert_eq!(v[grant.unwrap()].kind, "wargear", "{why}");
    }

    #[test]
    fn posts_first_and_saved_for() {
        let v = sorted(vec![prop(0, "post", "upg_ork_listeningpost", 100.0, None, 130.0, false, true), prop(1, "unit", "unit_x", 50.0, Some(100.0), 60.0, true, true)]);
        let mut st = SaveState::default();
        let (pick, grant, _) = decide(&v, 1_000, &mut st, &even());
        assert_eq!(v[pick.unwrap()].kind, "post");
        assert_eq!(grant, None, "saving for the post: nothing else is bought");
        assert_eq!(st.saving_since, 1_000);
    }

    #[test]
    fn unsaveable_post_falls_through_to_the_next_tier() {
        // No income: saving for the post can never finish.
        let v = sorted(vec![prop(0, "post", "upg_x_post", 100.0, None, 130.0, false, false), prop(1, "unit", "unit_x", 50.0, Some(100.0), 60.0, true, true)]);
        let (_, grant, why) = decide(&v, 1_000, &mut SaveState::default(), &even());
        assert_eq!(v[grant.unwrap()].kind, "unit", "{why}");
    }

    #[test]
    fn saving_times_out_into_cooloff_with_a_close_fallback() {
        let v = sorted(vec![
            prop(1, "unit", "unit_big", 500.0, Some(1000.0), 500.0, false, true),
            prop(1, "unit", "unit_close", 100.0, Some(160.0), 100.0, true, true),
            prop(1, "unit", "unit_bad", 100.0, Some(50.0), 100.0, true, true),
        ]);
        let mut st = SaveState::default();
        assert_eq!(decide(&v, 1_000, &mut st, &even()).1, None);
        let (_, grant, _) = decide(&v, 1_000 + SAVE_MAX_MS + 1, &mut st, &even());
        assert_eq!(v[grant.unwrap()].label, "unit_close", "fallback must score >= 75% of the pick");
        assert!(st.cooloff_until > 1_000 + SAVE_MAX_MS);
    }

    #[test]
    fn power_generators_come_last() {
        let v = sorted(vec![prop(2, "power", "upg_gen", 150.0, None, 150.0, true, true), prop(1, "wargear", "upg_w", 50.0, Some(10.0), 50.0, true, true)]);
        let (_, grant, _) = decide(&v, 1, &mut SaveState::default(), &even());
        assert_eq!(v[grant.unwrap()].kind, "wargear");
        let only_power = sorted(vec![prop(2, "power", "upg_gen", 150.0, None, 150.0, true, true)]);
        assert_eq!(decide(&only_power, 1, &mut SaveState::default(), &even()).1, Some(0));
    }
}

// ---------------------------------------------------------------------------------------------
// Learning (model written by `dow4-inject gm fit` from the recordings; see dow4-inject/src/gmfit.rs).

/// Exploration bonus scale: a unit type with n squads of evidence gets + EXPLORE_C/sqrt(n+1), so
/// untried units get tried and the bonus fades as evidence grows (UCB-style).
const EXPLORE_C: f32 = 0.25;
/// Strategy profiles (Thompson sampling per our faction and enemy line-up): unit score bias.
pub const PROFILES: [(&str, f32); 3] = [("balanced", 1.0), ("quality", 0.8), ("swarm", 1.25)];

#[derive(Default)]
struct Model {
    mtime: Option<std::time::SystemTime>,
    checked_ms: u64,
    /// (mode, faction, enemy key or "*", unit) -> (n, mult)
    units: HashMap<(String, String, String, String), (f32, f32)>,
    /// (mode, faction, enemy key, minute) -> shares (light, heavy, vehicle)
    priors: HashMap<(String, String, String, i64), [f32; 3]>,
    /// (mode, faction, enemy key, profile) -> (wins, losses)
    profiles: HashMap<(String, String, String, String), (u32, u32)>,
}

static MODEL: Mutex<Option<Model>> = Mutex::new(None);

/// This battle's context: (battle, our faction, enemy key, skirmish, profile).
#[derive(Clone, Debug, Default)]
pub struct MatchCtx {
    pub battle: usize,
    /// Learning track: "skirmish", "mission:<scenario>" or "networked" (never mixed); empty = unknown.
    pub mode: String,
    pub faction: String,
    pub enemy_key: String,
    pub profile: String,
    pub bias: f32,
}

static CTX: Mutex<Option<MatchCtx>> = Mutex::new(None);

fn load_model(sh: &Shared) {
    let path = sh.runtime_dir.join("gm").join("model.txt");
    let now = crate::shared::now_ms();
    let Ok(mut g) = MODEL.lock() else { return };
    let m = g.get_or_insert_with(Model::default);
    if now.saturating_sub(m.checked_ms) < 30_000 && m.checked_ms != 0 {
        return;
    }
    m.checked_ms = now;
    let mtime = std::fs::metadata(&path).and_then(|md| md.modified()).ok();
    if mtime == m.mtime {
        return;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut nm = Model { mtime, checked_ms: now, ..Default::default() };
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
        match f.first().copied() {
            Some("unit") if f.len() >= 8 => {
                if let (Some(n), Some(mult)) = (num(5), num(7)) {
                    nm.units.insert((f[1].into(), f[2].into(), f[3].into(), f[4].into()), (n, mult));
                }
            }
            Some("prior") if f.len() >= 9 => {
                if let (Some(min), Some(a), Some(b), Some(c)) = (f[4].parse::<i64>().ok(), num(5), num(6), num(7)) {
                    nm.priors.insert((f[1].into(), f[2].into(), f[3].into(), min), [a, b, c]);
                }
            }
            Some("profile") if f.len() >= 7 => {
                if let (Ok(w), Ok(lo)) = (f[5].parse::<u32>(), f[6].parse::<u32>()) {
                    nm.profiles.insert((f[1].into(), f[2].into(), f[3].into(), f[4].into()), (w, lo));
                }
            }
            _ => {}
        }
    }
    crate::log!("gm: model loaded ({} unit values, {} priors, {} profile records)", nm.units.len(), nm.priors.len(), nm.profiles.len());
    *m = nm;
}

/// xorshift64* (only for Thompson sampling).
fn rng_next(state: &mut u64) -> f64 {
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    ((state.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
}

/// Beta(a, b) for integer a, b >= 1 via Gamma(k) = -sum ln U.
fn beta_sample(a: u32, b: u32, st: &mut u64) -> f64 {
    let g = |k: u32, st: &mut u64| (0..k).map(|_| -rng_next(st).ln()).sum::<f64>();
    let x = g(a, st);
    let y = g(b, st);
    x / (x + y)
}

/// The battle's learning context (computed once per battle; picks the strategy profile).
pub fn context(sh: &Shared) -> Option<MatchCtx> {
    let p = sh.player.lock().ok()?.clone().filter(|p| p.battle != 0)?;
    if let Some(c) = CTX.lock().ok()?.clone().filter(|c| c.battle == p.battle) {
        return Some(c);
    }
    load_model(sh);
    let (api, ix) = (sh.api.get()?, sh.index.get()?);
    let c = Ctx::new(sh, api, ix);
    let sc = crate::dossier::battle_root(sh, api).ok().and_then(|b| c.obj(b, "_scenarioConfig").ok());
    let modes = sc.and_then(|sc| c.int(sc, "<ScenarioType>k__BackingField")).unwrap_or(-1);
    let scenario = sc.and_then(|sc| c.string(sc, "<Identifier>k__BackingField")).unwrap_or_default();
    // Same track rule as the recorder (matchkind.rs); networked matches are their own track.
    let networked = crate::matchkind::read(sh).map(|k| k.is_networked()).unwrap_or(false);
    let mode = crate::matchkind::track(networked, modes, &scenario);
    let enemy = crate::enemy::build_snapshot(sh, p.slot);
    if !enemy.error.is_empty() {
        // No context for this battle: drop a previous battle's, so the page doesn't show it.
        if let Ok(mut g) = CTX.lock() {
            if g.as_ref().is_some_and(|c| c.battle != p.battle) {
                *g = None;
            }
        }
        return None;
    }
    let mut foes: Vec<String> = enemy.players.iter().map(|e| e.faction.clone()).collect();
    foes.sort();
    let key = foes.join("+");
    // The profile drawn for this battle survives a re-inject (runtime/gm/ctx.txt: battle, profile).
    let ctx_file = sh.runtime_dir.join("gm").join("ctx.txt");
    // Keyed by battle address, mode, faction and line-up (an address alone could be reused).
    let ctx_key = format!("{}|{}|{}|{}", p.battle, mode, p.faction, key);
    let kept = std::fs::read_to_string(&ctx_file).ok().and_then(|t| {
        let (k, name) = t.trim().split_once(' ')?;
        (k == ctx_key).then(|| PROFILES.iter().copied().find(|pf| pf.0 == name)).flatten()
    });
    let best = match kept {
        Some(pf) => pf,
        None => {
            // Thompson sampling over the profiles' recorded wins/losses for this mode and line-up.
            let mut st = crate::shared::now_ms() ^ (p.battle as u64).rotate_left(17) | 1;
            let (mut best, mut best_v) = (PROFILES[0], -1.0);
            if let Ok(g) = MODEL.lock() {
                for pf in PROFILES {
                    let (w, l) = g.as_ref().and_then(|m| m.profiles.get(&(mode.clone(), p.faction.clone(), key.clone(), pf.0.to_string())).copied()).unwrap_or((0, 0));
                    let v = beta_sample(w + 1, l + 1, &mut st);
                    if v > best_v {
                        best_v = v;
                        best = pf;
                    }
                }
            }
            let _ = std::fs::create_dir_all(sh.runtime_dir.join("gm"));
            let _ = std::fs::write(&ctx_file, format!("{ctx_key} {}\n", best.0));
            best
        }
    };
    let ctx = MatchCtx { battle: p.battle, mode, faction: p.faction.clone(), enemy_key: key, profile: best.0.to_string(), bias: best.1 };
    crate::log!("gm: match context [{}] {} vs {} profile={}", ctx.mode, ctx.faction, ctx.enemy_key, ctx.profile);
    if let Ok(mut g) = CTX.lock() {
        *g = Some(ctx.clone());
    }
    Some(ctx)
}

/// Learning applies: its switch is on and the mode is known. Skirmish and each mission learn on
/// their own track (the model is keyed by mode), never mixed.
pub fn learning_active(sh: &Shared, ctx: &MatchCtx) -> bool {
    sh.gm_learn.load(Ordering::Relaxed) && !ctx.mode.is_empty()
}

/// Learned value multiplier for one of our unit types (with the exploration bonus), and the
/// evidence n it rests on. (1.0, 0) when learning does not apply.
pub fn learned_value(sh: &Shared, unit: &str) -> (f32, f32) {
    let Some(ctx) = context(sh).filter(|c| learning_active(sh, c)) else { return (1.0, 0.0) };
    load_model(sh);
    let g = MODEL.lock().ok();
    let m = g.as_ref().and_then(|g| g.as_ref());
    let get = |key: &str| m.and_then(|m| m.units.get(&(ctx.mode.clone(), ctx.faction.clone(), key.to_string(), unit.to_string())).copied());
    let (n, mult) = match get(&ctx.enemy_key) {
        Some((n, mult)) if n >= 3.0 => (n, mult),
        _ => get("*").unwrap_or((0.0, 1.0)),
    };
    (mult + EXPLORE_C / (n + 1.0).sqrt(), n)
}

/// Learned enemy HP shares expected at `minute` (light, heavy, vehicle), if learning applies.
pub fn learned_prior(sh: &Shared, minute: i64) -> Option<[f32; 3]> {
    let ctx = context(sh).filter(|c| learning_active(sh, c))?;
    load_model(sh);
    let g = MODEL.lock().ok()?;
    let m = g.as_ref()?;
    m.priors.get(&(ctx.mode.clone(), ctx.faction.clone(), ctx.enemy_key.clone(), minute)).copied()
}

/// Learned value (with exploration) of one of our unit types; reorders units among themselves.
pub fn learned_multiplier(sh: &Shared, unit: &str) -> f32 {
    learned_value(sh, unit).0
}

/// Strategy profile bias on unit scores against wargear (1.0 when learning does not apply).
pub fn profile_bias(sh: &Shared) -> f32 {
    context(sh).filter(|c| learning_active(sh, c)).map(|c| c.bias).unwrap_or(1.0)
}

/// The cached context only (no game reads, no file I/O): safe for the render thread.
pub fn context_cached() -> Option<MatchCtx> {
    CTX.lock().ok().and_then(|c| c.clone())
}

/// After a recorded outcome: run the fitter out of process (dow4-inject gm fit) so the next
/// battle learns from this one. No console window; the model reloads when model.txt changes.
pub fn refit_in_background(sh: &Shared) {
    let Some(ws) = sh.runtime_dir.parent() else { return };
    let exe = ws.join("target").join("release").join("dow4-inject.exe");
    if !exe.exists() {
        crate::log!("gm: fitter not found at {}", exe.display());
        return;
    }
    use std::os::windows::process::CommandExt;
    match std::process::Command::new(&exe).args(["gm", "fit"]).creation_flags(0x0800_0000).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        Ok(_) => crate::log!("gm: refitting the model ({} gm fit)", exe.display()),
        Err(e) => crate::log!("gm: fitter failed to start: {e}"),
    }
    if let Ok(mut g) = MODEL.lock() {
        if let Some(m) = g.as_mut() {
            m.checked_ms = 0;
        }
    }
}

pub fn model_text(sh: &Shared) -> String {
    load_model(sh);
    let mut s = String::new();
    let ctx = context(sh);
    // context() is None both without a battle and when the enemy snapshot is refused
    // (networked match): say which.
    let in_battle = sh.player.lock().ok().and_then(|p| p.clone()).is_some_and(|p| p.battle != 0);
    let none_text = if in_battle {
        let slot = sh.player.lock().ok().and_then(|p| p.clone()).map(|p| p.slot).unwrap_or(-1);
        let e = crate::enemy::build_snapshot(sh, slot).error;
        format!("unavailable in this battle (enemy line-up withheld: {})", if e.is_empty() { "unknown" } else { &e })
    } else {
        "no battle".to_string()
    };
    let _ = writeln!(
        s,
        "learning {} | context: {}",
        if sh.gm_learn.load(Ordering::Relaxed) { "on" } else { "off" },
        ctx.as_ref()
            .map(|c| format!("[{}] {} vs {} profile={} (bias x{:.2}){}", if c.mode.is_empty() { "mode unknown" } else { &c.mode }, c.faction, c.enemy_key, c.profile, c.bias, if c.mode.is_empty() { " - learning does not apply" } else { "" }))
            .unwrap_or(none_text)
    );
    if let Ok(g) = MODEL.lock() {
        if let Some(m) = g.as_ref() {
            let _ = writeln!(s, "model: {} unit values, {} priors, {} profile records", m.units.len(), m.priors.len(), m.profiles.len());
            let mut u: Vec<_> = m.units.iter().filter(|((md, f, _, _), _)| ctx.as_ref().is_none_or(|c| &c.faction == f && &c.mode == md)).collect();
            u.sort_by(|a, b| a.0.cmp(b.0));
            for ((md, f, k, id), (n, mult)) in u {
                let _ = writeln!(s, "  unit [{md}] {f} vs {k:<30} {id:<46} n {n:>4.0} value x{mult:.2} (+explore {:.2})", EXPLORE_C / (n + 1.0).sqrt());
            }
            let mut pf: Vec<_> = m.profiles.iter().collect();
            pf.sort_by(|a, b| a.0.cmp(b.0));
            for ((md, f, k, p), (w, l)) in pf {
                let _ = writeln!(s, "  profile [{md}] {f} vs {k} {p}: {w} wins, {l} losses");
            }
        }
    }
    s
}

pub fn short(id: &str) -> String {
    let s = id.trim_start_matches("unit_").trim_start_matches("upg_").trim_start_matches("bdg_");
    let s = s.split_once('_').map(|(_, r)| r).unwrap_or(s);
    s.trim_end_matches("_default").to_string()
}

pub fn report_text(sh: &Shared) -> String {
    let ev = EVAL.lock().ok().and_then(|e| e.clone()).unwrap_or_default();
    let mut s = String::new();
    let _ = writeln!(
        s,
        "GAMEMASTER {} | armed {GM_ARMED} | {}",
        if sh.gm_enabled.load(Ordering::Relaxed) { "ON" } else { "off" },
        if ev.error.is_empty() { &ev.posture } else { &ev.error }
    );
    let _ = writeln!(s, "decision: {}", ev.decision.map(|i| format!("{} {} -> {}", ev.proposals[i].kind, ev.proposals[i].label, ev.proposals[i].target)).unwrap_or_else(|| "-".into()));
    let _ = writeln!(s, "why: {}", ev.why);
    let _ = writeln!(s, "grant: {}", ev.granted);
    let _ = writeln!(s, "worthwhile wargear backlog: {:.0} (effective cost)", ev.backlog);
    for (i, x) in ev.proposals.iter().enumerate() {
        let price: Vec<String> = x.price.iter().filter(|(_, a)| *a > 0.0).map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect();
        let _ = writeln!(
            s,
            "  {} t{} {:<8} {:<40} -> {:<26} [{:<26}] gain {:>7} cost {:>6.0} score {:>7.2} {} {}",
            if Some(i) == ev.decision { "*" } else { " " },
            x.tier,
            x.kind,
            x.label,
            short(&x.target),
            price.join(" "),
            x.gain.map(|g| format!("{g:.1}")).unwrap_or_else(|| "-".into()),
            x.eff_cost,
            x.score,
            if x.affordable { "affordable" } else { "short" },
            x.note
        );
    }
    s
}
