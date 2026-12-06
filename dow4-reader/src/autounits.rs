//! BUILDINGS > AUTO: "AUTO-SMART-UNIT-PURCHASE". Keeps reading the enemy army and ours and
//! builds the unit that best counters the enemy, through the game's own StartProductionAction.
//!
//! Priority (the user asked for competitive practice; sources in docs/STATUS.md): keep
//! production running and buy units first; wargear gets what is left; research is free and
//! untouched. While this switch is on and the best unit cannot be paid yet, a "saving" claim
//! (its requisition/power plus our reserve) is published and auto-wargear leaves that much in
//! the bank (`active_claim`). A claim lasts at most CLAIM_MAX_TICKS per pick, then that unit
//! cools off, so a power-starved pick can't stall wargear forever.
//!
//! Scoring, per Visible option of an idle finished producer (our own slot):
//!   - the game's HUD damage ratings of the unit (UIBalancingData of every model/vehicle x
//!     BaseAmount, `weapondata::unit_rating`) per class: light inf / heavy inf / vehicle;
//!   - enemy HP share per class S (live enemy units), and our current damage share per class
//!     (live units x health fraction, plus units in production); classes where our share is
//!     below the enemy's get a boost m = clamp(S / ours, 0.5, 3) -> the army fills its gaps;
//!   - offense = sum R_i * S_i * m_i; toughness = unit max HP (models/vehicles _maxHealth x
//!     amount) x defense, where defense = clamp(mean enemy rating / enemy rating vs this unit's
//!     class, 0.5, 2) (the unit's class from its CombatSimulationData.Tag);
//!   - score = sqrt(offense x toughness) / weighted cost, cost = req + P x power +
//!     UPKEEP_MINUTES x (req upkeep + P x power upkeep), where P is the bank-relative power price
//!     (floating power is cheap, scarce power dear). Upkeep is per squad, so cheap spam pays for
//!     itself in lost income.
//! Skipped: commanders (IsHeroUnit, the user's), limited units, units without a combat role
//! (no `Tag+Role_*` in UnitSimulationData._typedTags: Gretchin builders, support units; every Ork
//! infantry squad has ConstructorSimulationData, so that is no builder marker), options that
//! spawn a building, units without damage ratings, hidden or locked options, a population overflow.
//! Fewer than MIN_ENEMY_HP enemy HP seen: a balanced 1/3 mix is assumed.
//!
//! One producer start per pass, only on a producer with no production entry and no un-landed
//! send of ours (never queues; the HUD's queue rules never apply). StartProductionAction pays
//! before StartProduction, but StartProduction's only refusals (option inactive / not Visible)
//! are checked by Execute first in the same call, so a refused start pays nothing.
//! Default off. Not recorded in replays.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::dossier::Ctx;
use crate::log;
use crate::shared::Shared;
use crate::wargear::resource_short;
use crate::weapondata::{Rating, Registry, UiRegistry, rating_class, unit_rating};

const RETRY_TICKS: i64 = 60;
const BACKOFF_TICKS: i64 = 570;
const BACKOFF_MAX_TICKS: i64 = 2280;
const MIN_SEND_GAP_TICKS: i64 = 30;
/// Automatic purchases can be sent (the switch still defaults off). `test` works either way.
pub const ARMED: bool = true;
/// Power is priced against requisition by what is in the bank ("spend what you float"):
/// power_price = (req + REQ_CUSHION) / (power + POWER_CUSHION), clamped. The cushions are the
/// first income tax brackets (300 req/min, 90 power/min); our assumption.
const REQ_CUSHION: f32 = 300.0;
const POWER_CUSHION: f32 = 90.0;
const POWER_PRICE_MIN: f32 = 0.25;
const POWER_PRICE_MAX: f32 = 6.0;
/// Upkeep counted as this many minutes of a unit's cost. Our assumption.
const UPKEEP_MINUTES: f32 = 5.0;
const MIN_ENEMY_HP: f32 = 2000.0;
/// Income brake (upkeep is per squad): no new unit if its requisition upkeep would push the
/// game's net requisition income (ResourceSystem._lastIncomePerSecond[slot, Requisition].Net,
/// after tax and upkeep) below this many per second (3/s = 180/min). Our assumption.
const MIN_NET_REQ_PER_SEC: f32 = 3.0;
/// While saving timed out (or the best is blocked by something other than req/power), a cheaper
/// unit is built only if it scores at least this share of the best.
const FALLBACK_MIN_SHARE: f32 = 0.75;
/// Saving (for any unit, without building) holds wargear at most ~45 s; then no claim for ~30 s,
/// during which the best affordable unit is built instead.
const CLAIM_MAX_TICKS: i64 = 855;
const CLAIM_COOLOFF_TICKS: i64 = 570;
/// Auto-wargear ignores a claim older than ~6 s (passes run every ~2 s).
const CLAIM_STALE_TICKS: i64 = 114;

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub building: String,
    pub entity_id: i64,
    pub option_id: i64,
    pub unit: String,
    pub cost: String,
    pub score: Option<f32>,
    pub detail: String,
    pub state: String,
    pub pick: bool,
    /// Fighting strength sqrt(offense x toughness) and the weighted cost it was divided by
    /// (GAMEMASTER compares these with wargear on the same scale).
    pub strength: f32,
    pub eff_cost: f32,
    pub price: Vec<(i64, f32)>,
    /// Could be built now apart from money / the pass's single send.
    pub candidate: bool,
}

/// The situation the last pass scored against (GAMEMASTER reuses it for wargear).
#[derive(Clone, Debug, Default)]
pub struct Situation {
    #[allow(dead_code)] // read by the GAMEMASTER coordinator (phase 2, in progress)
    pub tick: i64,
    pub shares: [f32; 3],
    pub ours: [f32; 3],
    pub enemy_dmg: [f32; 3],
    pub power_price: f32,
    #[allow(dead_code)] // read by the GAMEMASTER coordinator (phase 2, in progress)
    pub balanced: bool,
}

pub static SITUATION: Mutex<Option<Situation>> = Mutex::new(None);

/// Fighting strength of a squad with `rating` (HUD classes), `hp` and armour `tag` against the
/// situation: sqrt(offense x hp x defence), offense = sum R_i x S_i x gap boost.
pub fn strength(rating: Rating, hp: f32, tag: Option<i64>, sit: &Situation) -> (f32, f32, f32) {
    let our_total: f32 = sit.ours.iter().sum();
    let mut offense = 0.0;
    for i in 0..3 {
        let m = if our_total <= 0.0 { 1.0 } else { (sit.shares[i] / (sit.ours[i] / our_total).max(0.05)).clamp(0.5, 3.0) };
        offense += rating[i] * sit.shares[i] * m;
    }
    let enemy_mean = sit.enemy_dmg.iter().sum::<f32>() / 3.0;
    let defense = match tag.map(rating_class) {
        Some(k) if k < 3 && enemy_mean > 0.0 => (enemy_mean / sit.enemy_dmg[k].max(1.0)).clamp(0.5, 2.0),
        _ => 1.0,
    };
    ((offense.max(0.0) * hp.max(1.0) * defense).sqrt(), offense, defense)
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub rows: Vec<Row>,
    pub gate: String,
    pub summary: Vec<String>,
    pub events: VecDeque<String>,
    /// Battle tick of the pass that produced `rows` (-1 = none).
    pub tick: i64,
}

/// Requisition and power auto-wargear must leave in the bank (our reserve included).
#[derive(Clone, Debug)]
pub struct Claim {
    pub req: f32,
    pub power: f32,
    pub tick: i64,
    pub label: String,
}

pub static STATUS: Mutex<Status> = Mutex::new(Status { rows: Vec::new(), gate: String::new(), summary: Vec::new(), events: VecDeque::new(), tick: -1 });
/// (producer entity id, option id) -> (tick sent, failed tries)
static SENT: Mutex<Option<HashMap<(i64, i64), (i64, u32)>>> = Mutex::new(None);
static LAST_SEND_TICK: AtomicI64 = AtomicI64::new(i64::MIN);
static CLAIM: Mutex<Option<Claim>> = Mutex::new(None);
/// Battle tick since which passes have kept saving (any unit), i64::MIN when not saving.
static SAVING_SINCE: AtomicI64 = AtomicI64::new(i64::MIN);
/// No claim until this battle tick (after saving too long), i64::MIN when none.
static NO_CLAIM_UNTIL: AtomicI64 = AtomicI64::new(i64::MIN);

pub fn reset_for_new_battle() {
    LAST_SEND_TICK.store(i64::MIN, Ordering::Relaxed);
    for m in [&SENT] {
        if let Ok(mut s) = m.lock() {
            *s = None;
        }
    }
    NO_CLAIM_UNTIL.store(i64::MIN, Ordering::Relaxed);
    clear_claim();
    if let Ok(mut s) = STATUS.lock() {
        s.rows.clear();
        s.gate.clear();
        s.summary.clear();
    }
}

pub fn clear_claim() {
    if let Ok(mut c) = CLAIM.lock() {
        *c = None;
    }
    SAVING_SINCE.store(i64::MIN, Ordering::Relaxed);
}

/// The claim auto-wargear must respect at battle tick `tick`, if it is fresh.
pub fn active_claim(tick: i64) -> Option<Claim> {
    let c = CLAIM.lock().ok()?.clone()?;
    (tick >= c.tick && tick - c.tick <= CLAIM_STALE_TICKS).then_some(c)
}

fn push_event(st: &mut Status, msg: String) {
    // Local status: newest first; `tick` merges these into STATUS.
    log!("autounits: {msg}");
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

/// What we know about a unit type from its UnitSimulationData.
#[derive(Clone, Debug, Default)]
pub(crate) struct UnitInfo {
    pub(crate) rating: Rating,
    pub(crate) rated: usize,
    pub(crate) members: usize,
    pub(crate) hp: f32,
    pub(crate) tag: Option<i64>,
    pub(crate) hero: bool,
    /// Designer role tags (Role_AntiInfantry / Role_AntiVehicle / Role_AllRounder), short names.
    pub(crate) roles: Vec<String>,
    pub(crate) upkeep_req: f32,
    pub(crate) upkeep_pow: f32,
}

pub(crate) fn unit_info(c: &Ctx, reg: &Registry, ui: &UiRegistry, data: usize) -> UnitInfo {
    let (rating, rated, members) = unit_rating(c, ui, data);
    let mut hp = 0.0;
    for (field, id_field, map) in [("Models", "ModelDataIdentifier", &reg.models), ("Vehicles", "VehicleDataIdentifier", &reg.vehicles)] {
        let Ok(arr) = c.obj(data, field) else { continue };
        for e in c.array_refs(arr) {
            let n = c.int(e, "BaseAmount").unwrap_or(1).max(1) as f32;
            if let Some(d) = c.string(e, id_field).and_then(|id| map.get(&id).copied()) {
                hp += c.int(d, "_maxHealth").unwrap_or(0).max(0) as f32 * n;
            }
        }
    }
    let sys: Vec<(usize, String)> = c
        .obj(data, "SystemData")
        .ok()
        .and_then(|l| c.list_refs(l).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|o| (o, crate::weapondata::class_name(c, o)))
        .collect();
    let tag = sys.iter().find(|(_, n)| n.ends_with(".CombatSimulationData")).and_then(|&(o, _)| c.int(o, "Tag"));
    let hdr = c.shared().index.get().map(|ix| ix.layout.object_header).unwrap_or(0x10);
    let roles: Vec<String> = c
        .obj(data, "_typedTags")
        .ok()
        .and_then(|l| c.list_refs(l).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| c.obj(t, "classRef").ok().and_then(|p| crate::mem::read_il2cpp_string(p, hdr, 200)))
        .filter_map(|r| r.split(',').next().and_then(|n| n.rsplit(['+', '/']).next()).map(str::to_string))
        .filter(|n| n.starts_with("Role_"))
        .collect();
    UnitInfo {
        rating,
        rated,
        members,
        hp,
        tag,
        hero: c.int(data, "IsHeroUnit").unwrap_or(0) != 0,
        roles,
        upkeep_req: c.f32(data, "_requisitionUpkeep").unwrap_or(0.0).max(0.0),
        upkeep_pow: c.f32(data, "_powerUpkeep").unwrap_or(0.0).max(0.0),
    }
}

/// Net requisition income per second of `slot` from ResourceSystem._lastIncomePerSecond
/// (Dictionary<BattleSlotResourceId{BattleSlotId, ResourceType}, LastIncomeData{UnmodifiedGross,
/// Gross, Net}>): (gross, net).
pub(crate) fn req_income(c: &Ctx, slot: i64) -> Option<(f32, f32)> {
    slot_income(c, slot, 0)
}

/// (gross, net) income per second of `slot` for resource type `rtype`.
pub(crate) fn slot_income(c: &Ctx, slot: i64, rtype: i32) -> Option<(f32, f32)> {
    let sh = c.shared();
    let (api, ix) = (sh.api.get()?, sh.index.get()?);
    let battle = crate::dossier::battle_root(sh, api).ok()?;
    let dict = c.obj(c.obj(battle, "_resourceSystem").ok()?, "_lastIncomePerSecond").ok()?;
    let hdr = ix.layout.object_header;
    let struct_off = |kind: crate::index::Kind, name: &str| -> Option<usize> {
        let crate::index::Kind::Value(_, k) = kind else { return None };
        let cls = crate::player::class_full(sh, api, ix, k)?;
        cls.fields.iter().find(|f| !f.is_static && f.name == name).map(|f| f.offset - hdr)
    };
    for (ka, kf, va, vf) in crate::player::dict_entries(sh, api, ix, dict).ok()? {
        let (s_off, t_off) = (struct_off(kf.kind, "BattleSlotId")?, struct_off(kf.kind, "ResourceType")?);
        if crate::mem::read::<i32>(ka + s_off).map(i64::from) != Some(slot) || crate::mem::read::<i32>(ka + t_off) != Some(rtype) {
            continue;
        }
        let gross = crate::mem::read::<f32>(va + struct_off(vf.kind, "Gross")?)?;
        let net = crate::mem::read::<f32>(va + struct_off(vf.kind, "Net")?)?;
        return Some((gross, net)).filter(|(g, n)| g.is_finite() && n.is_finite());
    }
    None
}

fn health_frac(h: Option<(f32, f32)>) -> f32 {
    match h {
        Some((cur, max)) if max > 0.0 => (cur / max).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

fn add3(acc: &mut [f32; 3], r: Rating, k: f32) {
    for i in 0..3 {
        acc[i] += r[i] * k;
    }
}

fn pct3(v: [f32; 3]) -> String {
    let t: f32 = v.iter().sum();
    if t <= 0.0 {
        return "0/0/0".into();
    }
    format!("{:.0}/{:.0}/{:.0}%", v[0] / t * 100.0, v[1] / t * 100.0, v[2] / t * 100.0)
}

/// Score of one unit type against the current situation; Err = why it is not a candidate.
fn score(info: &UnitInfo, cost: &[(i64, f32)], sit: &Situation) -> Result<(f32, String, f32, f32), String> {
    let power_price = sit.power_price;
    if info.rated == 0 {
        return Err(format!("no damage ratings ({}/{} members)", info.rated, info.members));
    }
    let (strength_v, offense, defense) = strength(info.rating, info.hp, info.tag, sit);
    if offense <= 0.0 {
        return Err("no damage vs the enemy mix".into());
    }
    let base = |t: i64| cost.iter().filter(|(rt, _)| *rt == t).map(|x| x.1.max(0.0)).sum::<f32>();
    let weighted = base(0) + power_price * base(1) + UPKEEP_MINUTES * (info.upkeep_req + power_price * info.upkeep_pow);
    if weighted <= 0.0 {
        return Err("cost unknown".into());
    }
    let v = strength_v / weighted * 100.0;
    let detail = format!(
        "{} dmg {:.0}/{:.0}/{:.0} hp {:.0} def x{defense:.2} upkeep {:.0}r/{:.0}p",
        info.roles.iter().map(|r| r.trim_start_matches("Role_")).collect::<Vec<_>>().join("+"),
        info.rating[0],
        info.rating[1],
        info.rating[2],
        info.hp,
        info.upkeep_req,
        info.upkeep_pow
    );
    Ok((v, detail, strength_v, weighted))
}

/// One pass. `test`: build exactly this (producer entity id, option id) if it is a valid
/// candidate (ignores the switch and the scoring, every other rule applies) and the building is
/// not selected. `dry`: read-only report (never sends, never touches the claim).
pub fn tick(sh: &Shared, enabled: bool, test: Option<(i64, i64)>, dry: bool) {
    // Built locally and published at the end: the overlay reads STATUS every frame, so it is
    // never held across the walks.
    let mut st = Status::default();
    if !pass(sh, enabled, test, dry, &mut st) {
        return;
    }
    if let Ok(mut g) = STATUS.lock() {
        g.rows = st.rows;
        g.tick = st.tick;
        g.gate = st.gate;
        g.summary = st.summary;
        for e in st.events.into_iter().rev() {
            g.events.push_front(e);
        }
        g.events.truncate(8);
    }
}

fn pass(sh: &Shared, enabled: bool, test: Option<(i64, i64)>, dry: bool, st: &mut Status) -> bool {
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0 && p.operator != 0) else { return false };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return false };
    let prod = crate::production::build_snapshot(sh, p.slot);
    let scan = crate::dossier::autocast_scan(sh, p.slot, p.slot_obj);
    let reserve_req = sh.autounits_reserve_req.load(Ordering::Relaxed) as f32;
    let reserve_pow = sh.autounits_reserve_power.load(Ordering::Relaxed) as f32;
    let mut bal: HashMap<i64, f32> = HashMap::new();
    for (t, n) in [(0, "Requisition"), (1, "Power"), (3, "Waaagh"), (4, "ResearchPoints"), (5, "Dominion"), (6, "CommandPoints")] {
        if let Some(b) = p.resources.iter().find(|r| r.name.eq_ignore_ascii_case(n)).map(|r| r.balance) {
            bal.insert(t, b);
        }
    }
    let pop = p.resources.iter().find(|r| r.name.eq_ignore_ascii_case("Population")).map(|r| (r.balance, r.limit));
    let power_price = ((bal.get(&0).copied().unwrap_or(0.0).max(0.0) + REQ_CUSHION) / (bal.get(&1).copied().unwrap_or(0.0).max(0.0) + POWER_CUSHION))
        .clamp(POWER_PRICE_MIN, POWER_PRICE_MAX);
    let c = Ctx::new(sh, api, ix);
    let regs = Registry::load(sh).and_then(|r| UiRegistry::load(sh).map(|u| (r, u)));

    let gate = if !prod.error.is_empty() {
        format!("production data: {}", prod.error)
    } else if let Err(e) = &regs {
        format!("registry: {e}")
    } else if !scan.error.is_empty() {
        format!("ability scan: {}", scan.error)
    } else if !p.error.is_empty() {
        format!("resources: {}", p.error)
    } else if c.int(p.slot_obj, "<IsProductionDisabled>k__BackingField") == Some(1) {
        // Missions can switch production off for our slot (BattleSlot.<IsProductionDisabled>; the
        // HUD's _productionDisabledByScenarioConfig).
        "paused: production disabled by the scenario".into()
    } else if pop.is_none() {
        "population unknown".into()
    } else {
        String::new()
    };
    st.gate = gate.clone();
    let mut gate_open = gate.is_empty();
    if gate_open && !dry && (enabled || test.is_some()) {
        if let Err(e) = crate::autocast::install_production(sh) {
            st.gate = format!("hook failed: {e}");
            gate_open = false;
        }
    }
    let Ok((reg, ui)) = regs else {
        if !dry && test.is_none() {
            clear_claim();
        }
        return true;
    };
    let tick = prod.tick;

    // --- The situation: enemy HP share, enemy damage per class, our damage per class. ---
    let mut info_cache: HashMap<String, Option<UnitInfo>> = HashMap::new();
    let mut info_of = |ident: &str| -> Option<UnitInfo> {
        info_cache.entry(ident.to_string()).or_insert_with(|| reg.units.get(ident).map(|&d| unit_info(&c, &reg, &ui, d))).clone()
    };
    let enemy_snap = crate::enemy::build_snapshot(sh, p.slot);
    let mut s_hp = [0.0f32; 3];
    let mut enemy_dmg = [0.0f32; 3];
    let mut enemy_units = 0;
    if enemy_snap.error.is_empty() {
        for u in enemy_snap.players.iter().flat_map(|e| e.units.iter()) {
            let Some((cur, _)) = u.health.filter(|h| h.0 > 0.0) else { continue };
            enemy_units += 1;
            let k = rating_class(u.tag);
            if k < 3 {
                s_hp[k] += cur;
            }
            if let Some(i) = info_of(&u.identifier) {
                add3(&mut enemy_dmg, i.rating, health_frac(u.health));
            }
        }
    }
    let enemy_hp: f32 = s_hp.iter().sum();
    let balanced = enemy_hp < MIN_ENEMY_HP;
    let mut shares: [f32; 3] = if balanced { [1.0 / 3.0; 3] } else { [s_hp[0] / enemy_hp, s_hp[1] / enemy_hp, s_hp[2] / enemy_hp] };
    // GAMEMASTER learning: the enemy mix this line-up showed at this point in earlier skirmishes.
    // Too few enemies seen -> the learned mix of now; otherwise blend 30% of the mix expected two
    // minutes ahead, so counters are under way before their army arrives.
    let minute = prod.tick.max(0) / 19 / 60;
    let mut prior_note = String::new();
    if balanced {
        if let Some(pr) = crate::gamemaster::learned_prior(sh, minute) {
            shares = pr;
            prior_note = " (learned mix for this minute)".into();
        }
    } else if let Some(pr) = crate::gamemaster::learned_prior(sh, minute + 2) {
        for i in 0..3 {
            shares[i] = 0.7 * shares[i] + 0.3 * pr[i];
        }
        prior_note = " (+30% learned mix 2 min ahead)".into();
    }
    let units = crate::units::build_snapshot(sh, p.slot);
    let mut ours = [0.0f32; 3];
    let (mut tag_checked, mut tag_matched) = (0, 0);
    for u in &units.rows {
        let Ok(d) = c.obj(u.addr, "_data") else { continue };
        let i = unit_info(&c, &reg, &ui, d);
        add3(&mut ours, i.rating, health_frac(u.health));
        if let (Some(t), true) = (i.tag, u.tag > 0) {
            tag_checked += 1;
            if t == u.tag {
                tag_matched += 1;
            }
        }
    }
    let mut in_production = 0;
    for b in &prod.buildings {
        for pr in &b.in_progress {
            in_production += 1;
            if let Some(i) = info_of(&pr.unit) {
                add3(&mut ours, i.rating, 1.0);
            }
        }
    }
    let claim_now = active_claim(tick);
    let sit = Situation { tick, shares, ours, enemy_dmg, power_price, balanced };
    if let Ok(mut g) = SITUATION.lock() {
        *g = Some(sit.clone());
    }
    // Listening posts come first (auto-wargear's priority hold): leave their price in the bank.
    let lp = crate::autowargear::lp_hold(tick);
    let (lp_req, lp_pow) = lp.as_ref().map(|h| (h.0, h.1)).unwrap_or((0.0, 0.0));
    let income = req_income(&c, p.slot);
    st.summary = vec![
        format!(
            "enemy: {enemy_units} units, {enemy_hp:.0} HP, share light/heavy/vehicle {}{}; enemy damage {}",
            pct3(s_hp),
            if balanced && prior_note.is_empty() { " (too few seen: balanced 1/3 assumed)".to_string() } else { prior_note.clone() },
            pct3(enemy_dmg)
        ),
        format!("ours: {} units + {in_production} in production, damage {}; 1 power priced at {power_price:.2} req (bank-relative)", units.rows.len(), pct3(ours)),
        format!("unit armour class self-check: data tag == live DamageModel.Tag for {tag_matched}/{tag_checked} of our units"),
        match income {
            Some((g, n)) => format!("requisition income {:.0}/min gross, {:.0}/min net (brake below {:.0}/min net)", g * 60.0, n * 60.0, MIN_NET_REQ_PER_SEC * 60.0),
            None => "requisition income unknown (no income brake)".into(),
        },
        match &claim_now {
            Some(cl) => format!("saving for {}: wargear keeps req {:.0} power {:.0}", cl.label, cl.req, cl.power),
            None => "no saving claim (wargear unrestricted)".into(),
        },
        match &lp {
            Some((r, pw, label)) => format!("listening posts first: keeping req {r:.0} power {pw:.0} for {}", label.trim_start_matches("upg_")),
            None => "no listening post waiting".into(),
        },
    ];

    // --- Candidates. ---
    let selected = if test.is_some() { selected_entities(sh, p.operator) } else { Vec::new() };
    let Ok(mut sent_lock) = SENT.lock() else { return true };
    let sent = sent_lock.get_or_insert_with(HashMap::new);
    // Population: Balance is the FREE capacity (Limit - used); paying population lowers it
    // (two starts each lowered it by the unit's PopulationCost; 200 - live units' costs == Balance).
    let pop_free = pop.map(|x| x.0).unwrap_or(f32::INFINITY);
    let mut rows: Vec<Row> = Vec::new();
    // (row index, score, cost) of rows that could be built now.
    let mut cands: Vec<(usize, f32, Vec<(i64, f32)>)> = Vec::new();
    for b in &prod.buildings {
        if !b.in_progress.is_empty() {
            // Our earlier start (or the player's) is running: forget pending attempts here.
            sent.retain(|k, _| k.0 != b.entity_id);
        }
        let pending = sent.iter().any(|(k, &(t, tries))| k.0 == b.entity_id && tries == 0 && tick >= t && tick - t < RETRY_TICKS);
        for o in b.options.iter().filter(|o| o.status != 1) {
            let key = (b.entity_id, o.id);
            let forced = test == Some(key);
            // Price: the cheapest price the game recorded for this unit type (discounts show
            // there), else the base BuildCosts. The game re-checks the real price before paying.
            // A recorded price of 0 requisition and 0 power (seen for Boyz) is not trusted as the
            // live price: the base cost is used.
            let recorded_free = !o.paid_min.is_empty() && o.paid_min.iter().filter(|(t, _)| *t == 0 || *t == 1).all(|(_, a)| *a <= 0.0);
            let price: Vec<(i64, f32)> = if o.paid_min.is_empty() || recorded_free { o.cost.clone() } else { o.paid_min.clone() };
            let fmt = |v: &[(i64, f32)]| v.iter().filter(|(t, a)| *a > 0.0 && *t != 2).map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect::<Vec<_>>().join(" ");
            let cost_text = if o.paid_min.is_empty() || recorded_free { fmt(&price) } else { format!("{} (base {})", fmt(&price), fmt(&o.cost)) };
            let info = info_of(&o.identifier);
            let scored = info.as_ref().map(|i| score(i, &price, &sit));
            let backoff = sent.get(&key).map(|&(t, tries)| {
                let wait = if tries == 0 { RETRY_TICKS } else { (BACKOFF_TICKS * tries as i64).min(BACKOFF_MAX_TICKS) };
                (t, tries, wait)
            });
            let mut row = Row {
                building: b.name.clone(),
                entity_id: b.entity_id,
                option_id: o.id,
                unit: o.identifier.clone(),
                cost: format!("{cost_text}{}", if o.pop > 0 { format!(" pop:{}", o.pop) } else { String::new() }),
                ..Default::default()
            };
            row.price = price.clone();
            if let Some(Ok((v, d, sv, w))) = &scored {
                // Learned value of this unit type (with exploration), when learning applies.
                let lm = crate::gamemaster::learned_multiplier(sh, &o.identifier);
                row.score = Some(*v * lm);
                row.detail = d.clone();
                row.strength = *sv;
                row.eff_cost = *w;
            }
            let brake = match (income, info.as_ref()) {
                // No gross income at all (seen in a Mechanicus match: requisition flat at 591,
                // gross/net 0): there is no economy for upkeep to eat, so no brake.
                (Some((gross, net)), Some(i)) if gross > 0.0 && net - i.upkeep_req / 60.0 < MIN_NET_REQ_PER_SEC => {
                    Some(format!("income brake: net {:.0}/min - upkeep {:.0} < {:.0}/min", net * 60.0, i.upkeep_req, MIN_NET_REQ_PER_SEC * 60.0))
                }
                _ => None,
            };
            let state: Option<String> = if o.status == 2 {
                Some("locked".into())
            } else if o.spawns_building {
                Some("spawns a building (skipped)".into())
            } else if o.limited {
                Some("limited unit (yours)".into())
            } else if info.is_none() {
                Some("no unit data".into())
            } else if info.as_ref().is_some_and(|i| i.hero) {
                Some("commander (yours)".into())
            } else if info.as_ref().is_some_and(|i| i.roles.is_empty()) {
                Some("no combat role (builder/support, yours)".into())
            } else if let Some(Err(why)) = &scored {
                Some(format!("{why} (skipped)"))
            } else if !b.finished {
                Some("building not finished".into())
            } else if !b.in_progress.is_empty() {
                Some(format!("building busy ({})", b.in_progress.iter().map(|x| short(&x.unit)).collect::<Vec<_>>().join(", ")))
            } else if pending {
                Some("sent, waiting".into())
            } else if let Some(b) = brake {
                Some(b)
            } else if o.pop as f32 > pop_free {
                Some(format!("population: needs {}, {pop_free:.0} free", o.pop))
            } else if let Some((t, tries, wait)) = backoff.filter(|&(t, _, wait)| tick >= t && tick - t < wait) {
                Some(if tries == 0 { "sent, waiting".into() } else { format!("not started {tries}x, retry in {}s", (wait - (tick - t)) / 19) })
            } else if test.is_some() && !forced {
                Some("not the test target".into())
            } else {
                None
            };
            match state {
                Some(s) => row.state = s,
                None => {
                    row.candidate = enabled && ARMED || test == Some(key);
                    cands.push((rows.len(), row.score.unwrap_or(0.0), price.clone()))
                }
            }
            rows.push(row);
        }
    }
    cands.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for &(i, _, _) in cands.iter().skip(1) {
        rows[i].state = "candidate".into();
    }

    // --- The pick: build the best; if requisition/power is what is missing, save for it (hold
    // wargear) unless saving has gone on too long; otherwise build the best affordable one. ---
    // Err((why, money)): money = every shortfall is requisition or power (worth saving for).
    let afford = |cost: &[(i64, f32)]| -> Result<(), (String, bool)> {
        let mut short: Vec<(String, bool)> = Vec::new();
        for &(t, a) in cost {
            if a <= 0.0 || t == 2 {
                continue; // population checked above against the limit
            }
            let reserve = match t {
                0 => reserve_req + lp_req,
                1 => reserve_pow + lp_pow,
                _ => 0.0,
            };
            match bal.get(&t) {
                Some(v) if v - a >= reserve => {}
                Some(v) => short.push((format!("{} {v:.0} - {a:.0} < reserve {reserve:.0}", resource_short(t)), t == 0 || t == 1)),
                None => short.push((format!("{} balance unknown", resource_short(t)), false)),
            }
        }
        if short.is_empty() {
            Ok(())
        } else {
            let money = short.iter().all(|x| x.1);
            Err((short.into_iter().map(|x| x.0).collect::<Vec<_>>().join(", "), money))
        }
    };
    let no_claim_until = NO_CLAIM_UNTIL.load(Ordering::Relaxed);
    let cooling = no_claim_until != i64::MIN && tick < no_claim_until && no_claim_until - tick <= CLAIM_COOLOFF_TICKS;
    // While GAMEMASTER coordinates, it owns saving and holds: no claim from here.
    let may_save = enabled && ARMED && gate_open && !dry && test.is_none() && !crate::gamemaster::controlling();
    let mut claimed = false;
    let mut build: Option<usize> = None;
    // GAMEMASTER in control: build exactly the unit it granted (if it is a candidate and payable).
    let gm_grant = crate::gamemaster::granted_key("unit");
    if let Some(gk) = gm_grant {
        if let Some((gi, _, gc)) = cands.iter().find(|(i, _, _)| (rows[*i].entity_id, rows[*i].option_id) == gk).cloned() {
            if afford(&gc).is_ok() {
                build = Some(gi);
            }
        }
    }
    if let (None, Some((best, best_score, best_cost))) = (gm_grant, cands.first().cloned()) {
        match afford(&best_cost) {
            Ok(()) => build = Some(best),
            Err((why, money)) if money && !cooling && test.is_none() => {
                rows[best].pick = true;
                if !may_save {
                    rows[best].state = format!("best, {why} (would save for it)");
                } else {
                    let since = match SAVING_SINCE.load(Ordering::Relaxed) {
                        i64::MIN => {
                            SAVING_SINCE.store(tick, Ordering::Relaxed);
                            tick
                        }
                        t if t > tick => {
                            SAVING_SINCE.store(tick, Ordering::Relaxed);
                            tick
                        }
                        t => t,
                    };
                    if tick - since > CLAIM_MAX_TICKS {
                        NO_CLAIM_UNTIL.store(tick + CLAIM_COOLOFF_TICKS, Ordering::Relaxed);
                        push_event(st, format!("saved {}s without building; wargear released, cheaper units for {}s", CLAIM_MAX_TICKS / 19, CLAIM_COOLOFF_TICKS / 19));
                        rows[best].state = format!("best, {why}; saved too long, cool-off");
                    } else {
                        let amt = |t: i64| best_cost.iter().filter(|(rt, _)| *rt == t).map(|x| x.1.max(0.0)).sum::<f32>();
                        let label = rows[best].unit.clone();
                        if let Ok(mut cl) = CLAIM.lock() {
                            *cl = Some(Claim { req: reserve_req + amt(0), power: reserve_pow + amt(1), tick, label });
                        }
                        claimed = true;
                        rows[best].state = format!("saving: {why} (wargear held {}s)", (tick - since) / 19);
                    }
                }
            }
            Err((why, _)) => {
                rows[best].state = format!("best, {why}{}", if cooling { " (cool-off: cheaper units)" } else { "" });
                if test.is_none() {
                    build = cands.iter().skip(1).filter(|(_, v, _)| *v >= best_score * FALLBACK_MIN_SHARE).find(|(_, _, c)| afford(c).is_ok()).map(|x| x.0);
                }
            }
        }
    }
    if let Some(i) = build {
        rows[i].pick = true;
        let key = (rows[i].entity_id, rows[i].option_id);
        let forced = test == Some(key);
        let label = rows[i].unit.clone();
        let allowed = forced || (enabled && ARMED && crate::gamemaster::permits("unit", key));
        let last = LAST_SEND_TICK.load(Ordering::Relaxed);
        let in_gap = last != i64::MIN && tick >= last && tick - last < MIN_SEND_GAP_TICKS;
        rows[i].state = if dry || !allowed {
            if !ARMED && enabled { "would build (not armed)".into() } else { "would build".into() }
        } else if forced && selected.contains(&key.0) {
            "selected (test refused)".into()
        } else if in_gap {
            "would build (next pass)".into()
        } else if gate_open {
            let tries = sent.get(&key).map(|&(_, n)| n + 1).unwrap_or(0);
            crate::autocast::queue_production(crate::autocast::ProductionReq { battle_slot: p.slot as i32, option_id: key.1 as i32, eid: key.0 as i32, label: label.clone() });
            sent.insert(key, (tick, tries));
            LAST_SEND_TICK.store(tick, Ordering::Relaxed);
            let line = format!("{} -> {} [{}] score {:.1} (tick {tick})", short(&rows[i].building), label, rows[i].cost, rows[i].score.unwrap_or(0.0));
            push_event(st, line);
            "build sent".into()
        } else {
            "would build (blocked)".into()
        };
    }
    // The claim lives only while this pass keeps saving; a test or a report never touches it.
    if !dry && test.is_none() && !claimed {
        clear_claim();
    }
    st.rows = rows;
    st.tick = tick;
    true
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
        "enabled {} | armed {ARMED} | reserve req {} power {} | started {} | {}",
        sh.autounits_enabled.load(Ordering::Relaxed),
        sh.autounits_reserve_req.load(Ordering::Relaxed),
        sh.autounits_reserve_power.load(Ordering::Relaxed),
        crate::autocast::PRODUCTION_SENT.load(Ordering::Relaxed),
        if st.gate.is_empty() { "ready" } else { &st.gate }
    );
    for l in &st.summary {
        let _ = writeln!(s, "  {l}");
    }
    for r in &st.rows {
        let _ = writeln!(
            s,
            "  {} {:<6} {:<22} #{:<9} {:<40} [{:<22}] {:>7} {:<52} {}",
            if r.pick { "*" } else { " " },
            r.entity_id,
            short(&r.building),
            r.option_id,
            r.unit,
            r.cost,
            r.score.map(|v| format!("{v:.2}")).unwrap_or_else(|| "-".into()),
            r.detail,
            r.state
        );
    }
    for e in &st.events {
        let _ = writeln!(s, "  event: {e}");
    }
    s
}
