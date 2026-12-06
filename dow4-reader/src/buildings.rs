//! BUILDINGS page data (worker thread). Walks, by name, from the Battle.Instance static,
//! the same way the game's StructureSystem.GetBattleSlotStructuresEntityIds does
//! (RVA 0x7C7A70):
//!   Battle._structureSystem                 Assets.Code.Gameplay.Structures.StructureSystem
//!     ._entityIdToStructureId  Dictionary<int entityId, StructureId>
//!     ._structureStates        SaveableDeferredReleaseIndexedPool<StructureId, StructureSimState>
//!       ._entries[StructureId]  (the raw StructureId is the list index; no generation bits)
//!   StructureSimState.SharedState (inline StructureSharedState): EntityId, Identifier,
//!     Position, BattleSlotId, DamageModelId, CurrentPhase, phase points, IsProducing…
//! Self-check: every dictionary entry resolves to a state whose own SharedState.EntityId
//! equals the dictionary key.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::il2cpp::Api;
use crate::index::{Field, Index, Kind, read_int};
use crate::player::{class_full, dict_entries, ensure_enum, int_field, obj_field};
use crate::shared::Shared;
use crate::units::{Layout, damage_model_map, dm_health, list_items};
use crate::mem;

#[derive(Clone, Debug, Default)]
pub struct BuildingRow {
    pub identifier: String,
    pub entity_id: i64,
    pub structure_id: i64,
    pub x: f32,
    pub y: f32,
    /// StructurePhase value and its literal name (0 GhostPreview … 3 FinishedStructure, 4 Conversion).
    pub phase: i64,
    pub phase_name: String,
    /// Progress towards the next phase in percent, from NecessaryPointsForNextPhase and
    /// RemainingPointsUntilNextPhase; None when the structure has no next-phase target.
    pub progress: Option<f32>,
    /// DamageModel <SyncCurrentHealth>/<SyncMaxHealth> via SharedState.DamageModelId.
    pub health: Option<(f32, f32)>,
    /// DamageModel.Invulnerable (flag poles and power nodes can't be damaged).
    pub invulnerable: bool,
    /// The structure's DamageModel (0 = none found).
    pub damage_model: usize,
    pub producing: bool,
    pub researching: bool,
    pub upgrading: bool,
    /// The pool's _isActiveEntries flag for this StructureId.
    pub active: bool,
    pub addr: usize,
}

#[derive(Clone, Debug, Default)]
pub struct BuildingsSnapshot {
    pub error: String,
    pub tick: i64,
    pub slot: i64,
    /// Live entries of _entityIdToStructureId (every structure on the map, all slots).
    pub map_total: usize,
    /// Of those, how many resolved to a state whose own EntityId equals the key.
    pub matched: usize,
    /// Pool entries flagged active in _isActiveEntries.
    pub pool_active: usize,
    pub check_ok: bool,
    pub rows: Vec<BuildingRow>,
}

impl BuildingsSnapshot {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "slot {}  buildings {}  | self-check {} (entity id matches {} of {} map structures; pool active {})",
            self.slot,
            self.rows.len(),
            if self.check_ok { "ok" } else { "FAILED" },
            self.matched,
            self.map_total,
            self.pool_active
        );
        for r in &self.rows {
            let _ = writeln!(
                s,
                "  {:<40} hp {:>6} ({:>11}) {:<18} {:>5} pos ({:>7.1},{:>7.1}) {}{}{}{}{} entity {} structure {} dm 0x{:X} @0x{:X}",
                r.identifier,
                r.health.map(|(c, m)| format!("{:.0}%", c / m * 100.0)).unwrap_or_else(|| "-".into()),
                r.health.map(|(c, m)| format!("{c:.0}/{m:.0}")).unwrap_or_else(|| "-".into()),
                r.phase_name,
                r.progress.map(|p| format!("{p:.0}%")).unwrap_or_default(),
                r.x,
                r.y,
                if r.producing { "PRODUCING " } else { "" },
                if r.researching { "RESEARCHING " } else { "" },
                if r.upgrading { "UPGRADING " } else { "" },
                if r.active { "" } else { "INACTIVE " },
                if r.invulnerable { "INVULNERABLE " } else { "" },
                r.entity_id,
                r.structure_id,
                r.damage_model,
                r.addr
            );
        }
        s
    }
}

/// Integer at `addr` read with the field's kind.
fn kind_int(kind: Kind, addr: usize) -> Option<i64> {
    match kind {
        Kind::Enum(sz, signed, _) => read_int(addr, sz, signed),
        Kind::I4 => mem::read::<i32>(addr).map(i64::from),
        Kind::U4 => mem::read::<u32>(addr).map(i64::from),
        Kind::I8 => mem::read::<i64>(addr),
        Kind::Bool | Kind::U1 => mem::read::<u8>(addr).map(i64::from),
        _ => None,
    }
}

/// Fields of the inline StructureSharedState, with offsets relative to the owning object.
struct Shared2 {
    fields: HashMap<String, Field>,
}

impl Shared2 {
    fn get(&self, n: &str) -> Option<&Field> {
        self.fields.get(n)
    }
    fn int(&self, obj: usize, n: &str) -> Option<i64> {
        let f = self.get(n)?;
        kind_int(f.kind, obj.wrapping_add(f.offset))
    }
    fn f32(&self, obj: usize, n: &str) -> Option<f32> {
        mem::read::<f32>(obj.wrapping_add(self.get(n)?.offset)).filter(|v| v.is_finite())
    }
    fn flag(&self, obj: usize, n: &str) -> bool {
        self.int(obj, n).unwrap_or(0) != 0
    }
}

pub fn build_snapshot(sh: &Shared, slot: i64) -> BuildingsSnapshot {
    let mut snap = BuildingsSnapshot { slot, ..Default::default() };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        snap.error = "index not ready".into();
        return snap;
    };
    if let Err(e) = walk(sh, api, ix, &mut snap) {
        snap.error = e;
    }
    snap
}

fn walk(sh: &Shared, api: &Api, ix: &Index, snap: &mut BuildingsSnapshot) -> Result<(), String> {
    let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
    let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
    let sb = crate::index::static_base(api, battle_cls.ptr);
    let battle = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0) };
    if battle == 0 {
        return Err("no battle in progress".into());
    }
    snap.tick = int_field(sh, api, ix, battle, "_currentTick").unwrap_or(-1);

    let ss = obj_field(sh, api, ix, battle, "_structureSystem")?;
    let pool = obj_field(sh, api, ix, ss, "_structureStates")?;
    let entries = obj_field(sh, api, ix, pool, "_entries")?;
    let (_, state_slots) = list_items(sh, api, ix, entries)?;
    let active: Vec<bool> = obj_field(sh, api, ix, pool, "_isActiveEntries")
        .and_then(|l| list_items(sh, api, ix, l))
        .map(|(_, a)| a.into_iter().map(|x| mem::read::<u8>(x) == Some(1)).collect())
        .unwrap_or_default();
    snap.pool_active = active.iter().filter(|&&a| a).count();

    let map = obj_field(sh, api, ix, ss, "_entityIdToStructureId")?;
    let pairs: Vec<(i64, i64)> = dict_entries(sh, api, ix, map)?
        .into_iter()
        .filter_map(|(ka, kf, va, vf)| Some((kind_int(kf.kind, ka)?, kind_int(vf.kind, va)?)))
        .collect();
    snap.map_total = pairs.len();

    let damage_models = damage_model_map(sh, api, ix, battle);
    // Buildings with a research in progress (ResearchSystem.EntityIdToResearchProgressIds, non-empty
    // list). StructureSharedState.IsResearching stayed false for a research started through
    // StartResearchAction, so the research system's own entries are used as well.
    let researching_eids: std::collections::HashSet<i64> = obj_field(sh, api, ix, battle, "_researchSystem")
        .and_then(|r| obj_field(sh, api, ix, r, "EntityIdToResearchProgressIds"))
        .and_then(|d| dict_entries(sh, api, ix, d))
        .map(|v| {
            v.into_iter()
                .filter(|(_, _, va, _)| {
                    mem::read_ptr(*va).filter(|&l| l != 0).is_some_and(|l| int_field(sh, api, ix, l, "_size").unwrap_or(0) > 0)
                })
                .filter_map(|(ka, kf, _, _)| kind_int(kf.kind, ka))
                .collect()
        })
        .unwrap_or_default();
    let mut dm_layout: Option<(usize, Layout)> = None;
    // StructureSimState layout and its inline SharedState, resolved once per klass.
    let mut layout: Option<(usize, Shared2)> = None;
    let hdr = ix.layout.object_header;

    for (eid, sid) in pairs {
        let Some(&slot_addr) = usize::try_from(sid).ok().and_then(|i| state_slots.get(i)) else { continue };
        let Some(st) = mem::read_ptr(slot_addr).filter(|&p| p != 0) else { continue };
        let Some(k) = mem::read_ptr(st) else { continue };
        if layout.as_ref().is_none_or(|(lk, _)| *lk != k) {
            let cls = class_full(sh, api, ix, k).ok_or("structure state class unresolved")?;
            let outer = Layout::of(sh, &cls);
            let sf = outer.get("SharedState").ok_or("StructureSimState.SharedState missing")?;
            let Kind::Value(_, sk) = sf.kind else {
                return Err(format!("SharedState is not an inline struct ({})", sf.type_name));
            };
            let scls = class_full(sh, api, ix, sk).ok_or("StructureSharedState class unresolved")?;
            let base = sf.offset;
            let fields = scls
                .fields
                .iter()
                .filter(|f| !f.is_static && f.offset >= hdr)
                .map(|f| {
                    let mut g = f.clone();
                    g.offset = base + f.offset - hdr;
                    (g.name.clone(), g)
                })
                .collect();
            layout = Some((k, Shared2 { fields }));
        }
        let (_, lay) = layout.as_ref().unwrap();
        if lay.int(st, "EntityId") != Some(eid) {
            continue;
        }
        snap.matched += 1;
        if lay.int(st, "BattleSlotId") != Some(snap.slot) {
            continue;
        }
        let identifier = lay
            .get("Identifier")
            .and_then(|f| mem::read_ptr(st + f.offset))
            .filter(|&p| p != 0)
            .and_then(|p| mem::read_il2cpp_string(p, hdr, 96))
            .unwrap_or_else(|| "?".into());
        let (x, y) = lay
            .get("Position")
            .map(|f| (mem::read::<f32>(st + f.offset).unwrap_or(f32::NAN), mem::read::<f32>(st + f.offset + 4).unwrap_or(f32::NAN)))
            .unwrap_or((f32::NAN, f32::NAN));
        let phase = lay.int(st, "CurrentPhase").unwrap_or(-1);
        let phase_name = match lay.get("CurrentPhase").map(|f| f.kind) {
            Some(Kind::Enum(_, _, ek)) => ensure_enum(sh, api, ek).iter().find(|(v, _)| *v == phase).map(|(_, n)| n.clone()),
            _ => None,
        }
        .unwrap_or_else(|| phase.to_string());
        let progress = match (lay.f32(st, "NecessaryPointsForNextPhase"), lay.f32(st, "RemainingPointsUntilNextPhase")) {
            (Some(n), Some(r)) if n > 0.0 => Some(((n - r) / n * 100.0).clamp(0.0, 100.0)),
            _ => None,
        };
        let damage_model = lay.int(st, "DamageModelId").and_then(|id| damage_models.get(&id).copied()).unwrap_or(0);
        let health = if damage_model != 0 { dm_health(sh, api, ix, damage_model, &mut dm_layout).0 } else { None };
        let invulnerable = damage_model != 0
            && dm_layout.as_ref().and_then(|(_, l)| l.int(damage_model, "Invulnerable")).unwrap_or(0) != 0;
        snap.rows.push(BuildingRow {
            identifier,
            entity_id: eid,
            structure_id: sid,
            x,
            y,
            phase,
            phase_name,
            progress,
            health,
            invulnerable,
            damage_model,
            producing: lay.flag(st, "IsProducing"),
            researching: lay.flag(st, "IsResearching") || researching_eids.contains(&eid),
            upgrading: lay.flag(st, "IsUpgrading"),
            active: active.get(sid as usize).copied().unwrap_or(false),
            addr: st,
        });
    }
    snap.check_ok = snap.map_total > 0 && snap.matched == snap.map_total;
    snap.rows.sort_by(|a, b| a.identifier.cmp(&b.identifier).then(a.entity_id.cmp(&b.entity_id)));
    if !snap.check_ok {
        return Err(format!("self-check failed: {} of {} map entries matched their own EntityId", snap.matched, snap.map_total));
    }
    Ok(())
}
