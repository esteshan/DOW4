//! UNIT DOSSIER: everything the battle simulation links to one unit, built on
//! the worker thread by field name from the Battle.Instance root. Every
//! linked object is shown with all of its fields; headline values on top.
//!
//! Links (all taken from the game's own classes, see runtime/dump.cs):
//!   Unit                         Battle._unitSystem._units (TypedIndexedPool)
//!   Health / armour              Battle._combatSystem._damageModels[Unit.<DamageModelId>]
//!                                DamageModel.<SyncCurrentHealth>/<SyncMaxHealth>
//!   Models                       DamageModel.FirstMemberId -> DamageModelMember.NextMemberId chain
//!                                (Battle._combatSystem._damageModelMembers) + Unit._members
//!   Veterancy                    Battle._veterancySystem._entityIdToVeterancyId[EntityId] -> _models
//!   Upgrades                     Battle._upgradeSystem._entityIdToUpgrades[EntityId] -> _entityUpgrades
//!                                -> EntityUpgrades.UpgradeSlots[]; in progress via
//!                                _entityIdToUpgradeProgressIds[EntityId] -> _upgradeProgress
//!   Weapons                      Battle._combatSystem._weaponModels where _sourceUnitEntityId == EntityId
//!                                or _damageModelId == DamageModelId
//!   Abilities                    Battle._abilitySystem._subSystems (ConcurrentDictionary) -> each
//!                                subsystem's _entityIdToAbilityIds[EntityId] -> _abilities
//! Every link is self-checked against the linked object's own key where it has one.

use std::fmt::Write as _;

use crate::index::{Index, Kind, read_int};
use crate::il2cpp::Api;
use crate::index::Field;
use crate::player::{class_full, dict_entries};
use crate::shared::Shared;
use crate::units::list_items;
use crate::{mem, worker::plausible_class};

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub name: String,
    pub ty: String,
    pub value: String,
    /// Non-zero when the value is a managed object that can be opened in the inspector.
    pub ref_addr: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    pub group: &'static str,
    pub title: String,
    pub class: String,
    pub addr: usize,
    pub rows: Vec<Row>,
    pub error: String,
}

#[derive(Clone, Debug, Default)]
pub struct Dossier {
    pub unit_id: i64,
    pub entity_id: i64,
    pub identifier: String,
    pub error: String,
    /// (current, max) from DamageModel Sync fields.
    pub health: Option<(f32, f32)>,
    pub armor: Option<f32>,
    pub models_alive: Option<(usize, usize)>,
    /// (level, accumulated experience)
    pub veterancy: Option<(i64, f32)>,
    pub upgrades_installed: Vec<String>,
    pub upgrades_in_progress: Vec<(String, f32)>,
    pub weapons: Vec<String>,
    pub abilities: Vec<String>,
    /// Inside a bunker: (structure entity id, structure health current/max, manned cover points, total cover points).
    pub garrison: Option<Garrison>,
    /// Unit.<AttachedToUnitId> >= 0: (unit id, identifier) of the unit this squad is attached to.
    pub attached_to: Option<(i64, String)>,
    /// Models in UnitSystem._models with this unit as OriginalUnitEntityId: (alive, total).
    /// Alive = Model.<DeathTime> == -1. Used when the squad's own damage model is empty (attached).
    pub pool_models: Option<(usize, usize)>,
    pub sections: Vec<Section>,
    /// Self-check results and other diagnostics.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Garrison {
    pub structure_id: i64,
    pub structure_entity: i64,
    pub health: Option<(f32, f32)>,
    pub armor: Option<i64>,
}

pub const GROUPS: [&str; 9] = ["UNIT", "GARRISON", "HEALTH", "MODELS", "VETERANCY", "UPGRADES", "WEAPONS", "ABILITIES", "LINKED"];

pub(crate) struct Ctx<'a> {
    sh: &'a Shared,
    api: &'a Api,
    ix: &'a Index,
    /// klass -> (full name, instance fields incl. parents); built once per dossier.
    cache: std::cell::RefCell<std::collections::HashMap<usize, Option<std::rc::Rc<(String, Vec<Field>)>>>>,
    /// (pool, own-id field) -> own id -> object; built once per dossier when the fast path misses.
    pool_index: std::cell::RefCell<std::collections::HashMap<(usize, String), std::rc::Rc<std::collections::HashMap<i64, usize>>>>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(sh: &'a Shared, api: &'a Api, ix: &'a Index) -> Self {
        Ctx { sh, api, ix, cache: Default::default(), pool_index: Default::default() }
    }
    pub(crate) fn shared(&self) -> &'a Shared {
        self.sh
    }
}

impl Ctx<'_> {
    pub(crate) fn layout(&self, obj: usize) -> Option<std::rc::Rc<(String, Vec<Field>)>> {
        let k = mem::read_ptr(obj)?;
        if let Some(v) = self.cache.borrow().get(&k) {
            return v.clone();
        }
        let v = class_full(self.sh, self.api, self.ix, k).map(|cls| {
            std::rc::Rc::new((cls.full_name.clone(), self.sh.instance_fields(&cls).into_iter().map(|(_, f)| f).collect()))
        });
        self.cache.borrow_mut().insert(k, v.clone());
        v
    }
    fn fld(&self, o: usize, n: &str) -> Result<(usize, Field), String> {
        let l = self.layout(o).ok_or_else(|| format!("class of 0x{o:X} unresolved ({n})"))?;
        l.1.iter()
            .find(|f| f.name == n)
            .map(|f| (o.wrapping_add(f.offset), f.clone()))
            .ok_or_else(|| format!("field {n} missing on {}", l.0))
    }
    pub(crate) fn obj(&self, o: usize, n: &str) -> Result<usize, String> {
        let (a, _) = self.fld(o, n)?;
        match mem::read_ptr(a) {
            Some(0) => Err(format!("{n} is null")),
            Some(p) => Ok(p),
            None => Err(format!("{n} unreadable")),
        }
    }
    pub(crate) fn int(&self, o: usize, n: &str) -> Option<i64> {
        let (a, f) = self.fld(o, n).ok()?;
        match f.kind {
            Kind::Enum(sz, signed, _) => read_int(a, sz, signed),
            Kind::I4 => mem::read::<i32>(a).map(i64::from),
            Kind::U4 => mem::read::<u32>(a).map(i64::from),
            Kind::I8 => mem::read::<i64>(a),
            Kind::Bool | Kind::U1 => mem::read::<u8>(a).map(i64::from),
            Kind::I2 => mem::read::<i16>(a).map(i64::from),
            Kind::U2 | Kind::Char => mem::read::<u16>(a).map(i64::from),
            _ => None,
        }
    }
    pub(crate) fn f32(&self, o: usize, n: &str) -> Option<f32> {
        let (a, _) = self.fld(o, n).ok()?;
        mem::read::<f32>(a).filter(|v| v.is_finite())
    }
    pub(crate) fn string(&self, o: usize, n: &str) -> Option<String> {
        let p = self.obj(o, n).ok()?;
        mem::read_il2cpp_string(p, self.ix.layout.object_header, 128)
    }

    fn is_object(&self, p: usize) -> bool {
        p != 0 && mem::read_ptr(p).is_some_and(|k| plausible_class(self.ix, k))
    }

    /// All instance fields of `obj` (class + parents) as display rows.
    fn rows(&self, obj: usize) -> Result<(String, Vec<Row>), String> {
        let l = self.layout(obj).ok_or("class unresolved")?;
        let mut rows = Vec::new();
        for f in l.1.iter() {
            let a = obj.wrapping_add(f.offset);
            let ref_addr = match f.kind {
                Kind::Obj | Kind::Array | Kind::Unknown => mem::read_ptr(a).filter(|&p| self.is_object(p)).unwrap_or(0),
                _ => 0,
            };
            rows.push(Row { name: f.name.clone(), ty: f.type_name.clone(), value: self.sh.fmt(f.kind, a), ref_addr });
        }
        Ok((l.0.clone(), rows))
    }

    /// Fields of an inline struct stored at `addr` (class `k`) as display rows.
    fn struct_rows(&self, addr: usize, k: usize) -> Vec<Row> {
        let hdr = self.ix.layout.object_header;
        let Some(cls) = class_full(self.sh, self.api, self.ix, k) else { return Vec::new() };
        cls.fields
            .iter()
            .filter(|f| !f.is_static && f.offset >= hdr)
            .map(|f| Row { name: f.name.clone(), ty: f.type_name.clone(), value: self.sh.fmt(f.kind, addr + f.offset - hdr), ref_addr: 0 })
            .collect()
    }

    fn section(&self, group: &'static str, title: impl Into<String>, obj: usize) -> Section {
        let mut s = Section { group, title: title.into(), addr: obj, ..Default::default() };
        match self.rows(obj) {
            Ok((c, r)) => {
                s.class = c;
                s.rows = r;
            }
            Err(e) => s.error = e,
        }
        s
    }

    /// Reference elements of a managed array.
    pub(crate) fn array_refs(&self, arr: usize) -> Vec<usize> {
        let len = mem::read::<usize>(arr + self.ix.layout.array_length_offset).unwrap_or(0).min(4096);
        (0..len).filter_map(|i| mem::read_ptr(arr + self.ix.layout.array_header + i * 8)).filter(|&p| p != 0).collect()
    }

    /// Object pointers stored in a List<T> of references.
    pub(crate) fn list_refs(&self, list: usize) -> Result<Vec<usize>, String> {
        let (_, slots) = list_items(self.sh, self.api, self.ix, list)?;
        Ok(slots.into_iter().filter_map(mem::read_ptr).filter(|&p| p != 0).collect())
    }

    /// Integer values stored in a List<TId>.
    pub(crate) fn list_ints(&self, list: usize) -> Result<Vec<i64>, String> {
        let (_, slots) = list_items(self.sh, self.api, self.ix, list)?;
        Ok(slots.into_iter().filter_map(|a| mem::read::<i32>(a).map(i64::from)).collect())
    }

    /// Look an id up in a (Typed|DeferredRelease)IndexedPool.
    /// With `own`: scan entries for the object whose own id field equals `id` (most robust).
    /// Without: decode index = low 23 bits, generation = id >> 23 (calibrated on the unit
    /// pool), then verify against _generations / _isActiveEntries when the pool has them.
    pub(crate) fn pool_get(&self, pool: usize, id: i64, own: Option<&str>) -> Result<usize, String> {
        let entries = self.obj(pool, "_entries")?;
        let slots: Vec<usize> = list_items(self.sh, self.api, self.ix, entries)?.1;
        if let Some(name) = own {
            // Fast path: decoded slot, confirmed by the object's own id; scan only on mismatch.
            let idx = (id.max(0) & 0x7F_FFFF) as usize;
            if let Some(o) = slots.get(idx).and_then(|&s| mem::read_ptr(s)).filter(|&p| p != 0) {
                if self.int(o, name) == Some(id) {
                    return Ok(o);
                }
            }
            let key = (pool, name.to_string());
            let cached = self.pool_index.borrow().get(&key).cloned();
            let map = match cached {
                Some(m) => m,
                None => {
                    let m: std::collections::HashMap<i64, usize> = slots
                        .iter()
                        .filter_map(|&s| mem::read_ptr(s).filter(|&p| p != 0))
                        .filter_map(|o| self.int(o, name).map(|i| (i, o)))
                        .collect();
                    let m = std::rc::Rc::new(m);
                    self.pool_index.borrow_mut().insert(key, m.clone());
                    m
                }
            };
            return map.get(&id).copied().ok_or_else(|| format!("id {id} not in pool"));
        }
        if id < 0 {
            return Err(format!("invalid id {id}"));
        }
        let idx = (id & 0x7F_FFFF) as usize;
        let generation = id >> 23;
        let o = slots.get(idx).and_then(|&s| mem::read_ptr(s)).filter(|&p| p != 0).ok_or_else(|| format!("pool slot {idx} empty"))?;
        if let Ok(gl) = self.obj(pool, "_generations") {
            let (_, gs) = list_items(self.sh, self.api, self.ix, gl)?;
            let g = gs.get(idx).and_then(|&a| mem::read::<u8>(a)).map(i64::from);
            if g != Some(generation) {
                return Err(format!("generation mismatch at slot {idx}: pool {g:?}, id {generation}"));
            }
        }
        if let Ok(al) = self.obj(pool, "_isActiveEntries") {
            let (_, act) = list_items(self.sh, self.api, self.ix, al)?;
            if act.get(idx).and_then(|&a| mem::read::<u8>(a)) != Some(1) {
                return Err(format!("pool slot {idx} inactive"));
            }
        }
        Ok(o)
    }

    /// Active objects of a pool (by _isActiveEntries or _activeList).
    fn pool_active(&self, pool: usize) -> Result<Vec<usize>, String> {
        let entries = self.obj(pool, "_entries")?;
        let slots: Vec<usize> = list_items(self.sh, self.api, self.ix, entries)?.1;
        if let Ok(al) = self.obj(pool, "_isActiveEntries") {
            let (_, act) = list_items(self.sh, self.api, self.ix, al)?;
            return Ok(slots
                .iter()
                .zip(act.iter())
                .filter(|(_, a)| mem::read::<u8>(**a) == Some(1))
                .filter_map(|(s, _)| mem::read_ptr(*s).filter(|&p| p != 0))
                .collect());
        }
        Ok(slots.iter().filter_map(|&s| mem::read_ptr(s).filter(|&p| p != 0)).collect())
    }

    /// Value address for `key` in a Dictionary<int-like, V>.
    fn dict_get(&self, dict: usize, key: i64) -> Result<(usize, Kind), String> {
        for (ka, kf, va, vf) in dict_entries(self.sh, self.api, self.ix, dict)? {
            let k = match kf.kind {
                Kind::Enum(sz, s, _) => read_int(ka, sz, s),
                Kind::I4 => mem::read::<i32>(ka).map(i64::from),
                Kind::I8 => mem::read::<i64>(ka),
                _ => None,
            };
            if k == Some(key) {
                return Ok((va, vf.kind));
            }
        }
        Err(format!("key {key} not present"))
    }

    fn dict_get_int(&self, dict: usize, key: i64) -> Result<i64, String> {
        let (va, kind) = self.dict_get(dict, key)?;
        match kind {
            Kind::Enum(sz, s, _) => read_int(va, sz, s),
            _ => mem::read::<i32>(va).map(i64::from),
        }
        .ok_or_else(|| "value unreadable".into())
    }

    /// Values of KingArt.Utils.MultiDictionary<int-like, TValue> for one key (ints).
    fn multidict_ints(&self, md: usize, key: i64) -> Result<Vec<i64>, String> {
        let d = self.obj(md, "_dictionary")?;
        let list_id = self.dict_get_int(d, key)?;
        let bucket_pool = self.obj(md, "_listBucket")?;
        let rw = self.pool_get(bucket_pool, list_id, None)?;
        let list = self.obj(rw, "Writable")?;
        self.list_ints(list)
    }

    /// Values of a System.Collections.Concurrent.ConcurrentDictionary (reference values).
    fn cdict_values(&self, cd: usize) -> Result<Vec<usize>, String> {
        let tables = self.obj(cd, "_tables")?;
        let buckets = self.obj(tables, "_buckets")?;
        let mut out = Vec::new();
        for mut node in self.array_refs(buckets) {
            for _ in 0..64 {
                if let Ok(v) = self.obj(node, "_value") {
                    out.push(v);
                }
                match self.obj(node, "_next") {
                    Ok(n) => node = n,
                    Err(_) => break,
                }
            }
        }
        Ok(out)
    }
}

pub(crate) fn battle_root(sh: &Shared, api: &Api) -> Result<usize, String> {
    let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
    let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
    let sb = crate::index::static_base(api, battle_cls.ptr);
    let battle = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0) };
    if battle == 0 { Err("no battle in progress".into()) } else { Ok(battle) }
}

pub fn build(sh: &Shared, unit_id: i64, local_slot: i64) -> Dossier {
    let mut d = Dossier { unit_id, ..Default::default() };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        d.error = "index not ready".into();
        return d;
    };
    let c = Ctx { sh, api, ix, cache: Default::default(), pool_index: Default::default() };
    if let Err(e) = build_inner(&c, &mut d, local_slot) {
        d.error = e;
    }
    d
}

fn build_inner(c: &Ctx, d: &mut Dossier, local_slot: i64) -> Result<(), String> {
    let battle = battle_root(c.sh, c.api)?;

    // ---- UNIT: find the live unit by its own <UnitId> in the active set.
    let us = c.obj(battle, "_unitSystem")?;
    let upool = c.obj(us, "_units")?;
    let active: std::collections::HashSet<i64> = c.list_ints(c.obj(upool, "_activeList")?)?.into_iter().collect();
    if !active.contains(&d.unit_id) {
        // The `units` list prints entity ids first; accept one and say which unit it is.
        let given = d.unit_id;
        let by_entity = active.iter().copied().find(|&id| {
            c.pool_get(upool, id, Some("<UnitId>k__BackingField"))
                .ok()
                .and_then(|u| c.int(u, "<EntityId>k__BackingField"))
                == Some(given)
        });
        match by_entity {
            Some(id) => {
                d.unit_id = id;
                d.notes.push(format!("{given} is not a live unit id; it is the entity id of unit {id}"));
            }
            None => return Err(format!("no live unit has unit id or entity id {given}")),
        }
    }
    let unit = c.pool_get(upool, d.unit_id, Some("<UnitId>k__BackingField"))?;
    // Calibrate id decoding (index = low 23 bits, generation above) on this pool.
    match c.pool_get(upool, d.unit_id, None) {
        Ok(u) if u == unit => d.notes.push("pool id decoding verified on the unit pool".into()),
        Ok(u) => d.notes.push(format!("pool id decoding MISMATCH (0x{u:X} vs 0x{unit:X})")),
        Err(e) => d.notes.push(format!("pool id decoding check failed: {e}")),
    }
    if c.int(unit, "<BattleSlotId>k__BackingField") != Some(local_slot) {
        return Err("unit does not belong to the local player".into());
    }
    d.entity_id = c.int(unit, "<EntityId>k__BackingField").unwrap_or(-1);
    d.identifier = c.string(unit, "<Identifier>k__BackingField").unwrap_or_default();
    d.sections.push(c.section("UNIT", d.identifier.clone(), unit));
    let eid = d.entity_id;
    // Attached to another unit (hero attach): its models live in that unit's damage model.
    if let Some(to) = c.int(unit, "<AttachedToUnitId>k__BackingField").filter(|&v| v >= 0) {
        let name = c
            .pool_get(upool, to, Some("<UnitId>k__BackingField"))
            .ok()
            .and_then(|u| c.string(u, "<Identifier>k__BackingField"))
            .unwrap_or_else(|| format!("unit {to}"));
        d.notes.push(format!("attached to unit {to} ({name}); its models are counted in that unit's damage model"));
        d.attached_to = Some((to, name));
    }

    let combat = c.obj(battle, "_combatSystem")?;

    // ---- GARRISON: same lookup as ManableStructureSystem.IsInManableStructure(unitEntityId, out ...):
    // _occupiedStructures[unitEntityId] -> ManableStructureId -> _structureStates.
    if let Ok(ms) = c.obj(battle, "_manableStructureSystem") {
        let occ = c.obj(ms, "_occupiedStructures").and_then(|o| c.dict_get_int(o, eid));
        if let Ok(sid) = occ {
            let mut g = Garrison { structure_id: sid, structure_entity: -1, ..Default::default() };
            // Structure entity id: reverse of _structureEntityIdToStructureId.
            if let Ok(map) = c.obj(ms, "_structureEntityIdToStructureId") {
                for (ka, _, va, vf) in dict_entries(c.sh, c.api, c.ix, map).unwrap_or_default() {
                    let v = match vf.kind {
                        Kind::Enum(sz, s, _) => read_int(va, sz, s),
                        _ => mem::read::<i32>(va).map(i64::from),
                    };
                    if v == Some(sid) {
                        g.structure_entity = mem::read::<i32>(ka).map(i64::from).unwrap_or(-1);
                        break;
                    }
                }
            }
            if let Ok(st) = c.obj(ms, "_structureStates").and_then(|p| c.pool_get(p, sid, None)) {
                g.armor = c.int(st, "Armor");
                d.sections.push(c.section("GARRISON", format!("bunker state (structure {sid})"), st));
            }
            // The bunker's own damage model (CombatSystem._entityIdToDamageModelId[structure entity]).
            if g.structure_entity >= 0 {
                let sdm = c
                    .obj(combat, "_entityIdToDamageModelId")
                    .and_then(|m| c.dict_get_int(m, g.structure_entity))
                    .and_then(|id| c.obj(combat, "_damageModels").and_then(|p| c.pool_get(p, id, Some("DamageModelId"))));
                if let Ok(sdm) = sdm {
                    if let (Some(cur), Some(max)) = (c.f32(sdm, "<SyncCurrentHealth>k__BackingField"), c.f32(sdm, "<SyncMaxHealth>k__BackingField")) {
                        g.health = Some((cur, max));
                    }
                    d.sections.push(c.section("GARRISON", format!("bunker damage model (entity {})", g.structure_entity), sdm));
                }
            }
            d.notes.push(format!("inside bunker: structure {sid}, entity {}", g.structure_entity));
            d.garrison = Some(g);
        }
    }

    // ---- HEALTH: damage model.
    let dmid = c.int(unit, "<DamageModelId>k__BackingField").unwrap_or(-1);
    let dm = c.obj(combat, "_damageModels").and_then(|p| c.pool_get(p, dmid, Some("DamageModelId")));
    match dm {
        Ok(dm) => {
            if let (Some(cur), Some(max)) = (c.f32(dm, "<SyncCurrentHealth>k__BackingField"), c.f32(dm, "<SyncMaxHealth>k__BackingField")) {
                d.health = Some((cur, max));
            }
            d.armor = c.f32(dm, "<Armor>k__BackingField");
            d.sections.push(c.section("HEALTH", format!("damage model {dmid}"), dm));

            // ---- MODELS: member chain.
            let members_pool = c.obj(combat, "_damageModelMembers")?;
            let count = c.int(dm, "_memberCount").unwrap_or(0).clamp(0, 256) as usize;
            let mut id = c.int(dm, "FirstMemberId").unwrap_or(-1);
            let (mut alive, mut n) = (0usize, 0usize);
            for _ in 0..count + 4 {
                if id < 0 {
                    break;
                }
                let Ok(m) = c.pool_get(members_pool, id, Some("Id")) else {
                    d.notes.push(format!("member {id} not found"));
                    break;
                };
                if c.int(m, "DamageModelId") != Some(dmid) {
                    d.notes.push(format!("member {id} belongs to another damage model"));
                    break;
                }
                n += 1;
                let is_alive = c.int(m, "IsAlive").unwrap_or(0) != 0;
                alive += is_alive as usize;
                let full = c.f32(m, "<FullHealth>k__BackingField").unwrap_or(f32::NAN);
                d.sections.push(c.section(
                    "MODELS",
                    format!("member {} \u{2022} {} \u{2022} full health {:.0}", n, if is_alive { "alive" } else { "dead" }, full),
                    m,
                ));
                let next = c.int(m, "NextMemberId").unwrap_or(-1);
                if next == id {
                    break;
                }
                id = next;
            }
            d.models_alive = Some((alive, n));
            d.notes.push(format!(
                "member chain: {n} members (DamageModel._memberCount {count}) {}",
                if n == count { "ok" } else { "MISMATCH" }
            ));
        }
        Err(e) => d.notes.push(format!("damage model {dmid}: {e}")),
    }
    // Models the game still attributes to this unit (UnitSystem._models where
    // Model.<OriginalUnitEntityId> == unit entity id), independent of the damage model.
    if let Ok(mp) = c.obj(us, "_models").and_then(|p| c.pool_active(p)) {
        let owned: Vec<usize> = mp.into_iter().filter(|&m| c.int(m, "<OriginalUnitEntityId>k__BackingField") == Some(eid)).collect();
        let alive = owned.iter().filter(|&&m| c.int(m, "<DeathTime>k__BackingField") == Some(-1)).count();
        d.pool_models = Some((alive, owned.len()));
        d.notes.push(format!("UnitSystem._models with OriginalUnitEntityId {eid}: {} ({alive} alive)", owned.len()));
        for (i, m) in owned.into_iter().enumerate() {
            let name = c.string(m, "<Identifier>k__BackingField").unwrap_or_else(|| "model".into());
            d.sections.push(c.section("MODELS", format!("pool model {} \u{2022} {name}", i + 1), m));
        }
    }
    if let Ok(list) = c.obj(unit, "_members") {
        for (i, m) in c.list_refs(list).unwrap_or_default().into_iter().enumerate() {
            let name = c.string(m, "<Identifier>k__BackingField").unwrap_or_else(|| "model".into());
            d.sections.push(c.section("MODELS", format!("model {} \u{2022} {name}", i + 1), m));
        }
    }

    // ---- VETERANCY.
    let vet = c.obj(battle, "_veterancySystem").and_then(|vs| {
        let id = c.dict_get_int(c.obj(vs, "_entityIdToVeterancyId")?, eid)?;
        let m = c.pool_get(c.obj(vs, "_models")?, id, None)?;
        if c.int(m, "EntityId") != Some(eid) {
            return Err("veterancy model belongs to another entity".into());
        }
        Ok(m)
    });
    match vet {
        Ok(m) => {
            d.veterancy = Some((c.int(m, "CurrentLevel").unwrap_or(-1), c.f32(m, "AccumulatedExperience").unwrap_or(f32::NAN)));
            d.sections.push(c.section("VETERANCY", "veterancy", m));
        }
        Err(e) => d.notes.push(format!("veterancy: {e}")),
    }

    // ---- UPGRADES: slots + in-progress.
    match c.obj(battle, "_upgradeSystem") {
        Ok(ups) => {
            let eu = (|| -> Result<usize, String> {
                let id = c.dict_get_int(c.obj(ups, "_entityIdToUpgrades")?, eid)?;
                let m = c.pool_get(c.obj(ups, "_entityUpgrades")?, id, None)?;
                if c.int(m, "<EntityId>k__BackingField") != Some(eid) {
                    return Err("upgrade record belongs to another entity".into());
                }
                Ok(m)
            })();
            match eu {
                Ok(m) => {
                    d.sections.push(c.section("UPGRADES", "upgrade record", m));
                    if let Ok(slots) = c.obj(m, "UpgradeSlots") {
                        for (i, s) in c.array_refs(slots).into_iter().enumerate() {
                            let tag = c.string(s, "<SlotTag>k__BackingField").unwrap_or_default();
                            let installed = c.string(s, "_installedUpgradeIdentifier").filter(|x| !x.is_empty());
                            if let Some(u) = &installed {
                                d.upgrades_installed.push(u.clone());
                            }
                            d.sections.push(c.section(
                                "UPGRADES",
                                format!("slot {} \u{2022} {} \u{2022} {}", i + 1, if tag.is_empty() { "-" } else { &tag }, installed.as_deref().unwrap_or("empty")),
                                s,
                            ));
                        }
                    }
                }
                Err(e) => d.notes.push(format!("upgrades: {e}")),
            }
            let progress = (|| -> Result<Vec<usize>, String> {
                let (va, _) = c.dict_get(c.obj(ups, "_entityIdToUpgradeProgressIds")?, eid)?;
                let list = mem::read_ptr(va).filter(|&p| p != 0).ok_or("no progress list")?;
                let pool = c.obj(ups, "_upgradeProgress")?;
                Ok(c.list_ints(list)?
                    .into_iter()
                    .filter_map(|id| c.pool_get(pool, id, Some("<UpgradeProgressModelId>k__BackingField")).ok())
                    .collect())
            })();
            for p in progress.unwrap_or_default() {
                let name = c.string(p, "<UpgradeIdentifier>k__BackingField").unwrap_or_default();
                let prog = c.f32(p, "<Progress>k__BackingField").unwrap_or(f32::NAN);
                d.upgrades_in_progress.push((name.clone(), prog));
                d.sections.push(c.section("UPGRADES", format!("in progress \u{2022} {name}"), p));
            }
        }
        Err(e) => d.notes.push(format!("upgrade system: {e}")),
    }

    // Same upgrade in several slots -> "name ×n".
    {
        let mut counted: Vec<(String, usize)> = Vec::new();
        for u in d.upgrades_installed.drain(..) {
            match counted.iter_mut().find(|(n, _)| *n == u) {
                Some((_, c)) => *c += 1,
                None => counted.push((u, 1)),
            }
        }
        d.upgrades_installed = counted.into_iter().map(|(n, c)| if c > 1 { format!("{n} \u{d7}{c}") } else { n }).collect();
    }

    // ---- WEAPONS.
    match c.obj(combat, "_weaponModels").and_then(|p| c.pool_active(p)) {
        Ok(ws) => {
            for w in ws {
                let src = c.int(w, "_sourceUnitEntityId");
                let wdm = c.int(w, "_damageModelId");
                if src != Some(eid) && wdm != Some(dmid) {
                    continue;
                }
                let name = c.string(w, "_identifier").unwrap_or_else(|| "weapon".into());
                let main = c.int(w, "IsMainWeapon").unwrap_or(0) != 0;
                d.weapons.push(name.clone());
                d.sections.push(c.section("WEAPONS", format!("{name}{}", if main { " \u{2022} main" } else { "" }), w));
            }
        }
        Err(e) => d.notes.push(format!("weapons: {e}")),
    }
    d.weapons.sort();
    d.weapons.dedup();

    // ---- ABILITIES.
    let subsystems = c.obj(battle, "_abilitySystem").and_then(|a| c.obj(a, "_subSystems")).and_then(|cd| c.cdict_values(cd));
    match subsystems {
        Ok(subs) => {
            for sub in subs {
                let sub_name = mem::read_ptr(sub)
                    .and_then(|k| class_full(c.sh, c.api, c.ix, k))
                    .map(|cl| cl.name.clone())
                    .unwrap_or_default();
                let Ok(md) = c.obj(sub, "_entityIdToAbilityIds") else { continue };
                let Ok(ids) = c.multidict_ints(md, eid) else { continue };
                let Ok(pool) = c.obj(sub, "_abilities") else { continue };
                for id in ids {
                    match c.pool_get(pool, id, None) {
                        Ok(st) => {
                            let name = c.string(st, "Identifier").unwrap_or_else(|| "ability".into());
                            d.abilities.push(name.clone());
                            d.sections.push(c.section("ABILITIES", format!("{name} \u{2022} {}", sub_name.trim_end_matches("SubSystem")), st));
                        }
                        Err(e) => d.notes.push(format!("ability {id} in {sub_name}: {e}")),
                    }
                }
            }
        }
        Err(e) => d.notes.push(format!("abilities: {e}")),
    }

    linked(c, d, battle, eid);
    Ok(())
}

/// Value type of `Dictionary<System.Int32,V>` / `MultiDictionary<System.Int32,V>` from a type name.
fn map_value_type(type_name: &str) -> Option<&str> {
    let rest = type_name.split_once("<System.Int32,")?.1;
    rest.strip_suffix('>')
}

/// Every map in every battle system whose field name says it is keyed by entity id
/// (…EntityIdTo…, …ByEntityId…, …ForEntity…), looked up with this unit's entity id.
/// Ids are resolved through a pool in the same system whose id type matches.
fn linked(c: &Ctx, d: &mut Dossier, battle: usize, eid: i64) {
    let Some(bl) = c.layout(battle) else { return };
    let mut maps = 0usize;
    for bf in bl.1.iter().filter(|f| matches!(f.kind, Kind::Obj)) {
        let Some(sys) = mem::read_ptr(battle.wrapping_add(bf.offset)).filter(|&p| c.is_object(p)) else { continue };
        let Some(sl) = c.layout(sys) else { continue };
        let sys_name = sl.0.rsplit('.').next().unwrap_or(&sl.0).to_string();
        for f in sl.1.iter() {
            let lname = f.name.to_ascii_lowercase();
            if !(lname.contains("entityidto") || lname.contains("byentityid") || lname.contains("forentity")) {
                continue;
            }
            let is_dict = f.type_name.starts_with("System.Collections.Generic.Dictionary<System.Int32,");
            let is_multi = f.type_name.starts_with("KingArt.Utils.MultiDictionary<System.Int32,");
            if !(is_dict || is_multi) {
                continue;
            }
            let Some(map) = mem::read_ptr(sys.wrapping_add(f.offset)).filter(|&p| p != 0) else { continue };
            maps += 1;
            let vt = map_value_type(&f.type_name).unwrap_or("").to_string();
            let title = format!("{sys_name}.{}", f.name);
            // A pool in the same system keyed by this value type, if any.
            let pool = sl
                .1
                .iter()
                .find(|pf| pf.type_name.contains("IndexedPool<") && pf.type_name.contains(&format!("<{vt},")))
                .and_then(|pf| mem::read_ptr(sys.wrapping_add(pf.offset)).filter(|&p| p != 0));
            let resolve = |id: i64| -> Option<usize> { pool.and_then(|p| c.pool_get(p, id, None).ok()) };

            if is_multi {
                let Ok(ids) = c.multidict_ints(map, eid) else { continue };
                if ids.is_empty() {
                    continue;
                }
                let mut sec = Section { group: "LINKED", title: format!("{title} \u{2022} {} ids", ids.len()), class: vt.clone(), addr: map, ..Default::default() };
                for id in ids {
                    let obj = resolve(id);
                    sec.rows.push(Row { name: format!("id {id}"), ty: vt.clone(), value: obj.map(|o| format!("0x{o:X}")).unwrap_or_default(), ref_addr: obj.unwrap_or(0) });
                }
                d.sections.push(sec);
                continue;
            }
            let Ok((va, kind)) = c.dict_get(map, eid) else { continue };
            match kind {
                Kind::Obj | Kind::Array | Kind::Unknown => {
                    if let Some(o) = mem::read_ptr(va).filter(|&p| c.is_object(p)) {
                        d.sections.push(c.section("LINKED", title, o));
                    }
                }
                Kind::Value(_, k) => {
                    let rows = c.struct_rows(va, k);
                    d.sections.push(Section { group: "LINKED", title, class: vt.clone(), addr: va, rows, ..Default::default() });
                }
                other => {
                    let value = c.sh.fmt(other, va);
                    let id = match other {
                        Kind::Enum(sz, s, _) => read_int(va, sz, s),
                        Kind::I4 => mem::read::<i32>(va).map(i64::from),
                        _ => None,
                    };
                    match id.and_then(resolve) {
                        Some(o) => {
                            let mut sec = c.section("LINKED", format!("{title} = {value}"), o);
                            sec.rows.insert(0, Row { name: "(id)".into(), ty: vt.clone(), value, ref_addr: 0 });
                            d.sections.push(sec);
                        }
                        None => d.sections.push(Section {
                            group: "LINKED",
                            title: format!("{title} = {value}"),
                            class: vt.clone(),
                            addr: va,
                            rows: vec![Row { name: f.name.clone(), ty: vt.clone(), value, ref_addr: 0 }],
                            ..Default::default()
                        }),
                    }
                }
            }
        }
    }
    d.notes.push(format!("linked scan: {maps} entity-keyed maps checked across battle systems"));
}

impl Dossier {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(s, "unit {}  entity {}  {}", self.unit_id, self.entity_id, self.identifier);
        if let Some((c, m)) = self.health {
            let _ = writeln!(s, "health {c:.1} / {m:.1}");
        }
        if let Some(a) = self.armor {
            let _ = writeln!(s, "armor {a:.1}");
        }
        if let Some((a, n)) = self.models_alive {
            let _ = writeln!(s, "models alive {a} / {n}");
        }
        if let Some((to, name)) = &self.attached_to {
            let _ = writeln!(s, "attached to unit {to} ({name})");
        }
        if let Some((a, n)) = self.pool_models {
            let _ = writeln!(s, "own models (UnitSystem._models): {a} alive / {n}");
        }
        if let Some(g) = &self.garrison {
            let _ = writeln!(
                s,
                "garrison: inside bunker (structure {}, entity {}) bunker health {} armor {}",
                g.structure_id,
                g.structure_entity,
                g.health.map(|(c, m)| format!("{c:.0}/{m:.0}")).unwrap_or_else(|| "?".into()),
                g.armor.map(|a| a.to_string()).unwrap_or_else(|| "?".into())
            );
        }
        if let Some((l, x)) = self.veterancy {
            let _ = writeln!(s, "veterancy level {l}  xp {x:.1}");
        }
        let _ = writeln!(s, "upgrades installed: {:?}", self.upgrades_installed);
        let _ = writeln!(s, "upgrades in progress: {:?}", self.upgrades_in_progress);
        let _ = writeln!(s, "weapons: {:?}", self.weapons);
        let _ = writeln!(s, "abilities: {:?}", self.abilities);
        for n in &self.notes {
            let _ = writeln!(s, "note: {n}");
        }
        for sec in &self.sections {
            let _ = writeln!(s, "\n[{}] {}  ({} @0x{:X}){}", sec.group, sec.title, sec.class, sec.addr, if sec.error.is_empty() { String::new() } else { format!(" error: {}", sec.error) });
            for r in &sec.rows {
                let _ = writeln!(s, "    {:<44} {:<40} = {}", r.name, r.ty, r.value);
            }
        }
        s
    }
}

// ======================================================================
// Auto-cast scan (used by UNITS > AUTO). Read-only.
// ======================================================================

#[derive(Clone, Debug, Default)]
pub struct AutoRow {
    pub unit: String,
    pub unit_eid: i64,
    pub ability: String,
    /// AbilityType (the ability subsystem's key in AbilitySystem._subSystems).
    #[allow(dead_code)]
    pub ability_type: i64,
    pub type_name: String,
    pub tag: String,
    /// AbstractAbilitySimulationData.AutoAbilityInfoIdentifier (non-empty = auto-capable).
    pub auto_info: String,
    pub enabled: bool,
    /// AbstractAbilityState.IsAutoExecuting
    pub on: bool,
    /// AbstractAbilityState.State (AbilityState: 0 ReadyToExecute, 1 Pending, 2 Executing,
    /// 3 Cooldown, 4 Paused). The game's AbilityStateExtension.IsRunning = 1, 2 or 4.
    pub state: i64,
}

/// The game's AbilityStateExtension.IsRunning (RVA 0x33A4100): Pending, Executing or Paused.
pub fn ability_is_running(state: i64) -> bool {
    matches!(state, 1 | 2 | 4)
}

/// AbilityState of each unit's retreat ability (AbilityType 6), by unit entity id.
pub fn retreat_states(sh: &Shared, eids: &[i64]) -> std::collections::HashMap<i64, i64> {
    let mut out = std::collections::HashMap::new();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return out };
    let c = Ctx { sh, api, ix, cache: Default::default(), pool_index: Default::default() };
    let Ok(battle) = battle_root(sh, api) else { return out };
    let Ok(subs) = c.obj(battle, "_abilitySystem").and_then(|a| c.obj(a, "_subSystems")).and_then(|cd| c.cdict_entries(cd)) else {
        return out;
    };
    let Some((_, sub)) = subs.into_iter().find(|(k, _)| *k == 6) else { return out };
    let (Ok(md), Ok(pool)) = (c.obj(sub, "_entityIdToAbilityIds"), c.obj(sub, "_abilities")) else { return out };
    for &eid in eids {
        if let Some(st) = c.multidict_ints(md, eid).ok().and_then(|ids| ids.into_iter().next()).and_then(|id| c.pool_get(pool, id, None).ok()) {
            if let Some(v) = c.int(st, "State") {
                out.insert(eid, v);
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct AutoScan {
    pub error: String,
    pub units: usize,
    pub rows: Vec<AutoRow>,
    /// BattleSlot._allowedAutoAbilities of the local slot (AbilityTag names).
    pub allowed_tags: Vec<String>,
    /// Class name of Battle._commandHandler (diagnostic only).
    pub command_handler: String,
    /// Operators in BattleParticipantSystem.<Operators> that are not AIOperator.
    pub human_operators: usize,
}

impl AutoScan {
    pub fn capable(&self) -> impl Iterator<Item = &AutoRow> {
        self.rows.iter().filter(|r| !r.auto_info.is_empty())
    }
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let cap = self.capable().count();
        let on = self.capable().filter(|r| r.on).count();
        let _ = writeln!(
            s,
            "units {}  abilities {}  auto-capable {}  auto-cast on {}  | command handler {}  human operators {}",
            self.units,
            self.rows.len(),
            cap,
            on,
            self.command_handler,
            self.human_operators
        );
        let _ = writeln!(s, "slot allowed auto-ability tags: {:?}", self.allowed_tags);
        for r in &self.rows {
            let _ = writeln!(
                s,
                "  {:<6} {:<38} {:<44} {:<14} tag {:<22} auto {:<30} {}{}",
                r.unit_eid,
                r.unit,
                r.ability,
                r.type_name,
                r.tag,
                if r.auto_info.is_empty() { "-" } else { &r.auto_info },
                if r.auto_info.is_empty() { "n/a" } else if r.on { "ON" } else { "off" },
                if r.enabled { "" } else { " (disabled)" }
            );
        }
        s
    }
}

impl Ctx<'_> {
    /// (key, value) pairs of a ConcurrentDictionary with an integer-like key.
    fn cdict_entries(&self, cd: usize) -> Result<Vec<(i64, usize)>, String> {
        let tables = self.obj(cd, "_tables")?;
        let buckets = self.obj(tables, "_buckets")?;
        let mut out = Vec::new();
        for mut node in self.array_refs(buckets) {
            for _ in 0..64 {
                if let (Some(k), Ok(v)) = (self.int(node, "_key"), self.obj(node, "_value")) {
                    out.push((k, v));
                }
                match self.obj(node, "_next") {
                    Ok(n) => node = n,
                    Err(_) => break,
                }
            }
        }
        Ok(out)
    }
}

pub fn autocast_scan(sh: &Shared, slot: i64, slot_obj: usize) -> AutoScan {
    let mut scan = AutoScan::default();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        scan.error = "index not ready".into();
        return scan;
    };
    let c = Ctx { sh, api, ix, cache: Default::default(), pool_index: Default::default() };
    let r = (|| -> Result<(), String> {
        let battle = battle_root(sh, api)?;
        scan.command_handler = c.obj(battle, "_commandHandler").ok().and_then(|h| c.layout(h)).map(|l| l.0.clone()).unwrap_or_default();
        if let Ok(ops) = c.obj(battle, "_battleParticipantSystem").and_then(|b| c.obj(b, "<Operators>k__BackingField")) {
            scan.human_operators = dict_entries(sh, api, ix, ops)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(_, _, va, _)| mem::read_ptr(va).filter(|&p| p != 0))
                .filter(|&o| c.layout(o).is_some_and(|l| !l.0.contains("AIOperator")))
                .count();
        }
        if slot_obj != 0 {
            if let Ok(list) = c.obj(slot_obj, "_allowedAutoAbilities") {
                if let Ok((cls, slots)) = list_items(sh, api, ix, list) {
                    let kind = cls.fields.iter().find(|f| !f.is_static).map(|f| f.kind);
                    for a in slots {
                        let k = Kind::Enum(4, true, cls.ptr);
                        let _ = kind;
                        scan.allowed_tags.push(sh.fmt(k, a));
                    }
                }
            }
        }
        let units = crate::units::build_snapshot(sh, slot);
        if !units.error.is_empty() {
            return Err(units.error);
        }
        scan.units = units.rows.len();
        let subs = c.obj(battle, "_abilitySystem").and_then(|a| c.obj(a, "_subSystems")).and_then(|cd| c.cdict_entries(cd))?;
        let type_cls = sh.find_class("KingArt.BattleLib.Abilities.AbilityType").map(|c| c.ptr).unwrap_or(0);
        for (ty, sub) in subs {
            let Ok(md) = c.obj(sub, "_entityIdToAbilityIds") else { continue };
            let Ok(pool) = c.obj(sub, "_abilities") else { continue };
            let type_name = if type_cls != 0 { sh.enum_name(type_cls, ty).unwrap_or_else(|| ty.to_string()) } else { ty.to_string() };
            for u in &units.rows {
                let Ok(ids) = c.multidict_ints(md, u.entity_id) else { continue };
                for id in ids {
                    let Ok(st) = c.pool_get(pool, id, None) else { continue };
                    let sim = c.obj(st, "_simulationData").ok();
                    let auto_info = sim.and_then(|s| c.string(s, "AutoAbilityInfoIdentifier")).unwrap_or_default();
                    let tag = sim
                        .and_then(|s| c.fld(s, "AbilityTag").ok())
                        .map(|(a, f)| sh.fmt(f.kind, a))
                        .unwrap_or_default();
                    scan.rows.push(AutoRow {
                        unit: u.identifier.clone(),
                        unit_eid: u.entity_id,
                        ability: c.string(st, "Identifier").unwrap_or_default(),
                        ability_type: ty,
                        type_name: type_name.clone(),
                        tag,
                        auto_info,
                        enabled: c.int(st, "Enabled").unwrap_or(0) != 0,
                        on: c.int(st, "IsAutoExecuting").unwrap_or(0) != 0,
                        state: c.int(st, "State").unwrap_or(-1),
                    });
                }
            }
        }
        scan.rows.sort_by(|a, b| a.unit.cmp(&b.unit).then(a.unit_eid.cmp(&b.unit_eid)).then(a.ability.cmp(&b.ability)));
        Ok(())
    })();
    if let Err(e) = r {
        scan.error = e;
    }
    scan
}
