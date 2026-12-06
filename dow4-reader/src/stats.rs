//! Game statistics and match outcome (worker thread, read-only). Signals for GAMEMASTER.
//!   Battle._statisticSystem (KingArt.BattleLib.Statistic.StatisticSystem)
//!     ._stringStatisticData  ReadWriteDictionary -> Writable Dictionary<(StatisticType, BattleSlotId,
//!                            string identifier), float>   (EntityProduced / EntityLost per unit type)
//!     ._statisticData        … Dictionary<(StatisticType, BattleSlotId, int), float> (per-slot totals;
//!                            the int is an EntityType or ResourceType)
//!     ._unitsKilledByType    … Dictionary<string base identifier, int>
//!     ._armyRatingChangeGraphValue … Dictionary<int slot, List<(int tick, float rating)>>
//!   Battle._outcomeSystem (OutcomeSystem): _systemState (1 Evaluating, 2 EvaluationDisabled,
//!     3 GameFinished), _finishedResult (0 MatchVictory, 1 TeamLost, 2 Draw; only meaningful once
//!     GameFinished), _finishedTypeOnWin (2 PlayerQuit, 4 PlayerSurrendered…), _winningTeams /
//!     _losingTeams List<TeamId>.
//! Known answers: EntityProduced per identifier == units we saw started (Meganobz 23 on 2026-12-05).

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::dossier::{Ctx, battle_root};
use crate::index::Kind;
use crate::player::{class_full, dict_entries};
use crate::shared::Shared;
use crate::mem;

pub const STAT_NAMES: [&str; 8] = ["Produced", "Lost", "Killed", "ResEarn", "ResSpent", "DamageDealt", "Research", "StructDestroyed"];

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// OutcomeSystemState: 1 Evaluating, 2 EvaluationDisabled, 3 GameFinished.
    pub state: i64,
    pub result: i64,
    pub finished_type: i64,
    pub winning_teams: Vec<i64>,
    pub losing_teams: Vec<i64>,
}

impl Outcome {
    pub fn finished(&self) -> bool {
        self.state == 3
    }
    /// "win" / "loss" / "draw" / "quit" for our team, None while the match runs.
    pub fn verdict(&self, our_team: i64) -> Option<&'static str> {
        if !self.finished() {
            return None;
        }
        Some(if matches!(self.finished_type, 2 | 3 | 4) {
            "quit"
        } else if self.winning_teams.contains(&our_team) {
            "win"
        } else if self.losing_teams.contains(&our_team) {
            "loss"
        } else if self.result == 2 {
            "draw"
        } else {
            "unknown"
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct StatsSnapshot {
    pub error: String,
    pub tick: i64,
    /// (stat type, slot, identifier) -> value
    pub per_ident: Vec<(i64, i64, String, f32)>,
    /// (stat type, slot, int key) -> value
    pub per_int: Vec<(i64, i64, i64, f32)>,
    pub killed_by_type: Vec<(String, i64)>,
    /// slot -> (tick, rating) of the last graph point, and the number of points
    pub army_rating: HashMap<i64, (i64, f32, usize)>,
    pub outcome: Outcome,
    /// Battle kind (command handler, human operators); see matchkind.rs.
    pub kind: crate::matchkind::MatchKind,
}

impl StatsSnapshot {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "match: {} handler, {} human operator(s)",
            self.kind.short_handler(),
            self.kind.humans
        );
        let o = &self.outcome;
        let _ = writeln!(
            s,
            "tick {} | outcome state {} result {} type {} winning {:?} losing {:?} | {} per-identifier, {} per-slot entries",
            self.tick,
            o.state,
            o.result,
            o.finished_type,
            o.winning_teams,
            o.losing_teams,
            self.per_ident.len(),
            self.per_int.len()
        );
        let mut slots: Vec<_> = self.army_rating.iter().collect();
        slots.sort_by_key(|x| *x.0);
        for (slot, (t, r, n)) in slots {
            let _ = writeln!(s, "army rating slot {slot}: {r:.0} at tick {t} ({n} points)");
        }
        let mut pi = self.per_int.clone();
        pi.sort_by(|a, b| (a.1, a.0, a.2).cmp(&(b.1, b.0, b.2)));
        for (t, slot, k, v) in pi {
            let _ = writeln!(s, "slot {slot:<3} {:<15} key {k:<4} {v}", stat_name(t));
        }
        let mut pid = self.per_ident.clone();
        pid.sort_by(|a, b| (a.1, a.0, a.2.clone()).cmp(&(b.1, b.0, b.2.clone())));
        for (t, slot, id, v) in pid {
            let _ = writeln!(s, "slot {slot:<3} {:<15} {id:<48} {v}", stat_name(t));
        }
        for (id, n) in &self.killed_by_type {
            let _ = writeln!(s, "killed (by type) {id:<44} {n}");
        }
        s
    }
}

pub fn stat_name(t: i64) -> &'static str {
    usize::try_from(t).ok().and_then(|i| STAT_NAMES.get(i).copied()).unwrap_or("?")
}

/// Field offsets (relative to the struct's data) of an inline struct: from its Kind, or for a
/// generic struct such as ValueTuple<…> (Kind Unknown) from the field's own Il2CppType.
fn struct_fields(sh: &Shared, f: &crate::index::Field) -> Option<Vec<(String, usize, Kind)>> {
    let (api, ix) = (sh.api.get()?, sh.index.get()?);
    let k = match f.kind {
        Kind::Value(_, k) => k,
        _ => unsafe {
            let t = (api.field_get_type)(f.ptr as crate::il2cpp::P);
            if t.is_null() {
                return None;
            }
            (api.class_from_type)(t) as usize
        },
    };
    if k == 0 {
        return None;
    }
    let cls = class_full(sh, api, ix, k)?;
    let hdr = ix.layout.object_header;
    Some(cls.fields.iter().filter(|f| !f.is_static && f.offset >= hdr).map(|f| (f.name.clone(), f.offset - hdr, f.kind)).collect())
}

fn int_at(a: usize, kind: Kind) -> Option<i64> {
    match kind {
        Kind::Enum(sz, sg, _) => crate::index::read_int(a, sz, sg),
        Kind::I4 => mem::read::<i32>(a).map(i64::from),
        Kind::I8 => mem::read::<i64>(a),
        // Generic tuple items (T1/T2 = enums with an int32 underlying type) may come back
        // unresolved: read them as int32.
        Kind::Unknown => mem::read::<i32>(a).map(i64::from),
        _ => None,
    }
}

/// The Writable dictionary inside a ReadWriteDictionary field.
fn rw_dict(c: &Ctx, owner: usize, field: &str) -> Result<usize, String> {
    c.obj(c.obj(owner, field)?, "Writable")
}

pub fn build_snapshot(sh: &Shared) -> StatsSnapshot {
    let mut snap = StatsSnapshot::default();
    if let Err(e) = walk(sh, &mut snap) {
        snap.error = e;
    }
    snap.kind = crate::matchkind::read(sh).unwrap_or_default();
    snap
}

fn walk(sh: &Shared, snap: &mut StatsSnapshot) -> Result<(), String> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Err("index not ready".into()) };
    let c = Ctx::new(sh, api, ix);
    let battle = battle_root(sh, api)?;
    snap.tick = c.int(battle, "_currentTick").unwrap_or(-1);
    let hdr = ix.layout.object_header;

    // Outcome first: it matters most at the end of a match.
    if let Ok(os) = c.obj(battle, "_outcomeSystem") {
        let o = &mut snap.outcome;
        o.state = c.int(os, "_systemState").unwrap_or(-1);
        o.result = c.int(os, "_finishedResult").unwrap_or(-1);
        o.finished_type = c.int(os, "_finishedTypeOnWin").unwrap_or(-1);
        o.winning_teams = c.obj(os, "_winningTeams").ok().and_then(|l| c.list_ints(l).ok()).unwrap_or_default();
        o.losing_teams = c.obj(os, "_losingTeams").ok().and_then(|l| c.list_ints(l).ok()).unwrap_or_default();
    }

    let ss = c.obj(battle, "_statisticSystem")?;
    // (type, slot, string) -> float
    // A dictionary nothing was added to yet has no _entries array: that is "no data", not an error.
    for (ka, kf, va, _) in dict_entries(sh, api, ix, rw_dict(&c, ss, "_stringStatisticData")?).unwrap_or_default() {
        let f = struct_fields(sh, &kf).ok_or("string stat key layout")?;
        let get = |n: &str| f.iter().find(|x| x.0 == n).cloned();
        let (Some(i1), Some(i2), Some(i3)) = (get("Item1"), get("Item2"), get("Item3")) else { return Err("string stat key fields".into()) };
        let (Some(t), Some(slot)) = (int_at(ka + i1.1, i1.2), int_at(ka + i2.1, i2.2)) else { continue };
        let Some(id) = mem::read_ptr(ka + i3.1).filter(|&p| p != 0).and_then(|p| mem::read_il2cpp_string(p, hdr, 160)) else { continue };
        let Some(v) = mem::read::<f32>(va).filter(|v| v.is_finite()) else { continue };
        snap.per_ident.push((t, slot, id, v));
    }
    // (type, slot, int) -> float
    for (ka, kf, va, _) in dict_entries(sh, api, ix, rw_dict(&c, ss, "_statisticData")?).unwrap_or_default() {
        let f = struct_fields(sh, &kf).ok_or("stat key layout")?;
        let get = |n: &str| f.iter().find(|x| x.0 == n).cloned();
        let (Some(i1), Some(i2), Some(i3)) = (get("Item1"), get("Item2"), get("Item3")) else { return Err("stat key fields".into()) };
        let (Some(t), Some(slot), Some(k)) = (int_at(ka + i1.1, i1.2), int_at(ka + i2.1, i2.2), int_at(ka + i3.1, i3.2)) else { continue };
        let Some(v) = mem::read::<f32>(va).filter(|v| v.is_finite()) else { continue };
        snap.per_int.push((t, slot, k, v));
    }
    if let Ok(d) = rw_dict(&c, ss, "_unitsKilledByType") {
        for (ka, _, va, _) in dict_entries(sh, api, ix, d).unwrap_or_default() {
            if let (Some(id), Some(n)) = (mem::read_ptr(ka).filter(|&p| p != 0).and_then(|p| mem::read_il2cpp_string(p, hdr, 160)), mem::read::<i32>(va)) {
                snap.killed_by_type.push((id, n as i64));
            }
        }
        snap.killed_by_type.sort();
    }
    // slot -> List<(int tick, float rating)>: last point.
    if let Ok(d) = rw_dict(&c, ss, "_armyRatingChangeGraphValue") {
        for (ka, kf, va, _) in dict_entries(sh, api, ix, d).unwrap_or_default() {
            let (Some(slot), Some(list)) = (int_at(ka, kf.kind), mem::read_ptr(va).filter(|&p| p != 0)) else { continue };
            let Ok((ecls, items)) = crate::units::list_items(sh, api, ix, list) else { continue };
            let off = |n: &str| ecls.fields.iter().find(|f| !f.is_static && f.name == n).map(|f| f.offset - hdr);
            let (Some(o1), Some(o2)) = (off("Item1"), off("Item2")) else { continue };
            if let Some(&last) = items.last() {
                if let (Some(t), Some(r)) = (mem::read::<i32>(last + o1), mem::read::<f32>(last + o2)) {
                    snap.army_rating.insert(slot, (t as i64, r, items.len()));
                }
            }
        }
    }
    Ok(())
}
