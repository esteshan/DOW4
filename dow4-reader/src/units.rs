//! UNITS page data (worker thread). Walks, by name, from the Battle.Instance
//! static:
//!   Battle._unitSystem._units            SaveableTypedIndexedPool<UnitId, Unit>
//!     ._entries     List<Unit>           (iterated; entries carry their own <UnitId>)
//!     ._activeList  List<UnitId>         (only units whose id is listed are live)
//! and keeps the local player's slot. Unit ids are never used as indices
//! (the pool keeps generations). Self-check: live entries found == _activeList size.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use crate::il2cpp::{Api, P};
use crate::index::{Class, Field, Index, Kind, read_int};
use crate::player::{class_full, int_field, obj_field};
use crate::shared::Shared;
use crate::mem;

#[derive(Clone, Debug, Default)]
pub struct UnitRow {
    pub identifier: String,
    pub entity_id: i64,
    pub unit_id: i64,
    pub x: f32,
    pub y: f32,
    pub members: i64,
    pub base_members: i64,
    pub in_reserve: bool,
    /// Inside a bunker: unit entity id is a key of ManableStructureSystem._occupiedStructures
    /// (same check as the game's ManableStructureSystem.IsInManableStructure).
    pub in_structure: bool,
    /// Unit.<AttachedToUnitId>: this squad is attached to another unit (e.g. a hero);
    /// the game then moves its models into that unit's damage model.
    pub attached_to: i64,
    pub attached_to_name: String,
    /// DamageModel <SyncCurrentHealth>/<SyncMaxHealth> (the game's DetermineHealthRatio uses
    /// the same ECS health these mirror).
    pub health: Option<(f32, f32)>,
    /// DamageModel._latestDamageTakenTick
    pub latest_damage_tick: i64,
    /// Live DamageModel.<Armor>, .Tag (DamageModelTag: 1 LightInfantry … 9 Structure) and
    /// <SyncInvulnerabilitySave> (0..1); used by smart wargear to read the enemy mix.
    pub armor: f32,
    pub tag: i64,
    pub invuln: f32,
    /// Commander: a member is a Vehicle with <IsHero> = true (the game also lists these units'
    /// identifiers in HeroSystem._heroUnits).
    pub is_hero: bool,
    /// The unit's retreat ability is running (AbilityStateExtension.IsRunning on its
    /// RetreatAbilityState.State). RetreatSystem._retreatingEntities did not contain a
    /// unit that was verifiably retreating, so it is not used.
    pub retreating: bool,
    pub addr: usize,
}

#[derive(Clone, Debug, Default)]
pub struct UnitsSnapshot {
    pub error: String,
    /// Battle._currentTick when the snapshot was taken.
    pub tick: i64,
    pub slot: i64,
    pub active: usize,
    pub live_found: usize,
    pub check_ok: bool,
    pub rows: Vec<UnitRow>,
}

impl UnitsSnapshot {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "slot {}  units {}  | self-check {} (live entries {} vs _activeList {})",
            self.slot,
            self.rows.len(),
            if self.check_ok { "ok" } else { "FAILED" },
            self.live_found,
            self.active
        );
        for r in &self.rows {
            let _ = writeln!(
                s,
                "  {:<36} hp {:>6} models {:>2} (raw _baseMemberCount {:<2}) pos ({:>7.1},{:>7.1}) {}{} entity {} unit {} @0x{:X}",
                r.identifier,
                r.health.map(|(c, m)| format!("{:.0}%", c / m * 100.0)).unwrap_or_else(|| "-".into()),
                r.members,
                r.base_members,
                r.x,
                r.y,
                if r.retreating {
                    "RETREATING".into()
                } else if r.attached_to >= 0 {
                    format!("ATTACHED to {}", r.attached_to_name)
                } else if r.in_structure {
                    "BUNKER ".into()
                } else if r.in_reserve {
                    "RESERVE".into()
                } else {
                    "field  ".into()
                },
                if r.is_hero { " COMMANDER" } else { "" },
                r.entity_id,
                r.unit_id,
                r.addr
            );
        }
        s
    }
}

/// Element addresses of a System.Collections.Generic.List<T>, bounded by _size.
/// Returns (element class, addresses of each slot).
pub fn list_items(sh: &Shared, api: &Api, ix: &Index, list: usize) -> Result<(Arc<Class>, Vec<usize>), String> {
    let items = obj_field(sh, api, ix, list, "_items")?;
    let size = int_field(sh, api, ix, list, "_size").ok_or("list _size unreadable")?;
    let arr_k = mem::read_ptr(items).ok_or("list items unreadable")?;
    if !crate::worker::plausible_class(ix, arr_k) {
        return Err("list array class implausible".into());
    }
    let (ek, stride) = unsafe {
        let ek = (api.class_get_element_class)(arr_k as P);
        (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
    };
    if stride <= 0 || stride > 256 {
        return Err(format!("list element size {stride} implausible"));
    }
    let elem = class_full(sh, api, ix, ek).ok_or("list element class unresolved")?;
    let len = mem::read::<usize>(items + ix.layout.array_length_offset).ok_or("list array length unreadable")?;
    let n = (size.max(0) as usize).min(len).min(20_000);
    let data = items + ix.layout.array_header;
    Ok((elem, (0..n).map(|i| data + i * stride as usize).collect()))
}

/// Integer values of a System.Collections.Generic.HashSet<int>. Handles both layouts:
/// Mono/referencesource (_slots, _lastIndex, Slot{hashCode,next,value}; free slot = hashCode < 0)
/// and .NET Core (_entries, _count, Entry{HashCode,Next,Value}; free slot = Next < -1).
#[allow(dead_code)]
pub fn hashset_ints(sh: &Shared, api: &Api, ix: &Index, hs: usize) -> Result<HashSet<i64>, String> {
    let mut out = HashSet::new();
    let (arr_name, len_name, hash_names, next_names, value_names, mono) = if field_exists(sh, api, ix, hs, "_slots") {
        ("_slots", "_lastIndex", ["hashCode", "_hashCode"], ["next", "_next"], ["value", "_value"], true)
    } else {
        ("_entries", "_count", ["HashCode", "_hashCode"], ["Next", "_next"], ["Value", "_value"], false)
    };
    let Ok(arr) = obj_field(sh, api, ix, hs, arr_name) else {
        return Ok(out); // null array = empty set
    };
    let n = int_field(sh, api, ix, hs, len_name).unwrap_or(0).clamp(0, 100_000) as usize;
    let arr_k = mem::read_ptr(arr).ok_or("set array unreadable")?;
    let (ek, stride) = unsafe {
        let ek = (api.class_get_element_class)(arr_k as P);
        (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
    };
    if stride <= 0 || stride > 64 {
        return Err(format!("set slot size {stride} implausible"));
    }
    let elem = class_full(sh, api, ix, ek).ok_or("set slot class unresolved")?;
    let hdr = ix.layout.object_header;
    let find = |names: &[&str]| elem.fields.iter().find(|f| !f.is_static && names.contains(&f.name.as_str())).map(|f| f.offset.wrapping_sub(hdr));
    let (Some(h_off), Some(n_off), Some(v_off)) = (find(&hash_names), find(&next_names), find(&value_names)) else {
        return Err(format!("set slot layout not recognised ({})", elem.full_name));
    };
    let len = mem::read::<usize>(arr + ix.layout.array_length_offset).unwrap_or(0);
    let data = arr + ix.layout.array_header;
    for i in 0..n.min(len) {
        let e = data + i * stride as usize;
        let live = if mono {
            mem::read::<i32>(e + h_off).is_some_and(|h| h >= 0)
        } else {
            mem::read::<i32>(e + n_off).is_some_and(|nx| nx >= -1)
        };
        if live {
            if let Some(v) = mem::read::<i32>(e + v_off) {
                out.insert(v as i64);
            }
        }
    }
    Ok(out)
}

fn field_exists(sh: &Shared, api: &Api, ix: &Index, obj: usize, name: &str) -> bool {
    crate::player::field(sh, api, ix, obj, name).is_ok()
}

/// Integer value stored in a slot whose element class is an enum or int.
fn slot_int(elem: &Class, addr: usize) -> Option<i64> {
    let base = elem.fields.iter().find(|f| !f.is_static).map(|f| f.kind);
    match base {
        Some(Kind::I8) | Some(Kind::U8) => mem::read::<i64>(addr),
        _ => mem::read::<i32>(addr).map(i64::from),
    }
}

/// Instance-field lookup by name for one class, resolved once per snapshot.
pub(crate) struct Layout(HashMap<String, Field>);

impl Layout {
    pub(crate) fn of(sh: &Shared, cls: &Arc<Class>) -> Self {
        Layout(sh.instance_fields(cls).into_iter().map(|(_, f)| (f.name.clone(), f)).collect())
    }
    pub(crate) fn get(&self, n: &str) -> Option<&Field> {
        self.0.get(n)
    }
    pub(crate) fn int(&self, obj: usize, n: &str) -> Option<i64> {
        let f = self.get(n)?;
        let a = obj.wrapping_add(f.offset);
        match f.kind {
            Kind::Enum(sz, signed, _) => read_int(a, sz, signed),
            Kind::I4 => mem::read::<i32>(a).map(i64::from),
            Kind::U4 => mem::read::<u32>(a).map(i64::from),
            Kind::I8 => mem::read::<i64>(a),
            Kind::Bool | Kind::U1 => mem::read::<u8>(a).map(i64::from),
            _ => None,
        }
    }
    pub(crate) fn ptr(&self, obj: usize, n: &str) -> Option<usize> {
        mem::read_ptr(obj.wrapping_add(self.get(n)?.offset)).filter(|&p| p != 0)
    }
}

/// CombatSystem._damageModels by each model's own DamageModelId.
pub(crate) fn damage_model_map(sh: &Shared, api: &Api, ix: &Index, battle: usize) -> HashMap<i64, usize> {
    let mut damage_models: HashMap<i64, usize> = HashMap::new();
    if let Ok(dmp) = obj_field(sh, api, ix, battle, "_combatSystem").and_then(|c| obj_field(sh, api, ix, c, "_damageModels")) {
        if let Ok(e) = obj_field(sh, api, ix, dmp, "_entries") {
            if let Ok((_, slots)) = list_items(sh, api, ix, e) {
                let mut lay: Option<(usize, Layout)> = None;
                for s in slots {
                    let Some(o) = mem::read_ptr(s).filter(|&p| p != 0) else { continue };
                    let Some(k) = mem::read_ptr(o) else { continue };
                    if lay.as_ref().is_none_or(|(lk, _)| *lk != k) {
                        let Some(c) = class_full(sh, api, ix, k) else { continue };
                        lay = Some((k, Layout::of(sh, &c)));
                    }
                    if let Some(id) = lay.as_ref().unwrap().1.int(o, "DamageModelId") {
                        damage_models.insert(id, o);
                    }
                }
            }
        }
    }
    damage_models
}

/// (SyncCurrentHealth, SyncMaxHealth) and _latestDamageTakenTick of one DamageModel.
pub(crate) fn dm_health(sh: &Shared, api: &Api, ix: &Index, o: usize, dm_layout: &mut Option<(usize, Layout)>) -> (Option<(f32, f32)>, i64) {
    let k = mem::read_ptr(o).unwrap_or(0);
    if dm_layout.as_ref().is_none_or(|(lk, _)| *lk != k) {
        if let Some(c) = class_full(sh, api, ix, k) {
            *dm_layout = Some((k, Layout::of(sh, &c)));
        }
    }
    match dm_layout.as_ref() {
        Some((_, l)) => {
            let f = |n: &str| l.get(n).and_then(|f| mem::read::<f32>(o + f.offset)).filter(|v| v.is_finite());
            let h = match (f("<SyncCurrentHealth>k__BackingField"), f("<SyncMaxHealth>k__BackingField")) {
                (Some(c), Some(m)) if m > 0.0 => Some((c, m)),
                _ => None,
            };
            (h, l.int(o, "_latestDamageTakenTick").unwrap_or(-1))
        }
        None => (None, -1),
    }
}

pub fn build_snapshot(sh: &Shared, slot: i64) -> UnitsSnapshot {
    let mut snap = UnitsSnapshot { slot, ..Default::default() };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        snap.error = "index not ready".into();
        return snap;
    };
    let r = (|| -> Result<(), String> {
        let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
        let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
        let sb = crate::index::static_base(api, battle_cls.ptr);
        let battle = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0) };
        if battle == 0 {
            return Err("no battle in progress".into());
        }
        let us = obj_field(sh, api, ix, battle, "_unitSystem")?;
        let pool = obj_field(sh, api, ix, us, "_units")?;
        let entries = obj_field(sh, api, ix, pool, "_entries")?;
        let active = obj_field(sh, api, ix, pool, "_activeList")?;

        let (id_cls, id_slots) = list_items(sh, api, ix, active)?;
        let active_ids: HashSet<i64> = id_slots.iter().filter_map(|&a| slot_int(&id_cls, a)).collect();
        snap.active = id_slots.len();

        snap.tick = int_field(sh, api, ix, battle, "_currentTick").unwrap_or(-1);

        // Damage models by their own DamageModelId (CombatSystem._damageModels), resolved once.
        let damage_models = damage_model_map(sh, api, ix, battle);
        let mut dm_layout: Option<(usize, Layout)> = None;


        // Units inside bunkers (game: ManableStructureSystem.IsInManableStructure -> _occupiedStructures).
        let occupied: HashSet<i64> = obj_field(sh, api, ix, battle, "_manableStructureSystem")
            .and_then(|m| obj_field(sh, api, ix, m, "_occupiedStructures"))
            .and_then(|d| crate::player::dict_entries(sh, api, ix, d))
            .map(|v| v.into_iter().filter_map(|(ka, _, _, _)| mem::read::<i32>(ka).map(i64::from)).collect())
            .unwrap_or_default();

        let (_, unit_slots) = list_items(sh, api, ix, entries)?;
        let mut unit_layout: Option<(usize, Layout)> = None;
        let mut list_size: HashMap<usize, Option<usize>> = HashMap::new(); // List klass -> _size offset
        let mut hero_off: HashMap<usize, Option<usize>> = HashMap::new(); // member klass -> <IsHero> offset
        // Commander identifiers the game tracks: Battle._heroSystem._heroUnits[*].<Identifier>.
        let hero_ids: HashSet<String> = obj_field(sh, api, ix, battle, "_heroSystem")
            .and_then(|h| obj_field(sh, api, ix, h, "_heroUnits"))
            .and_then(|p| obj_field(sh, api, ix, p, "_entries"))
            .and_then(|e| list_items(sh, api, ix, e))
            .map(|(_, slots)| {
                slots
                    .into_iter()
                    .filter_map(|a| mem::read_ptr(a).filter(|&p| p != 0))
                    .filter_map(|h| obj_field(sh, api, ix, h, "<Identifier>k__BackingField").ok())
                    .filter_map(|s| mem::read_il2cpp_string(s, ix.layout.object_header, 128))
                    .collect()
            })
            .unwrap_or_default();

        for slot_addr in unit_slots {
            let Some(u) = mem::read_ptr(slot_addr).filter(|&p| p != 0) else { continue };
            let Some(k) = mem::read_ptr(u) else { continue };
            // Every entry must be a Unit; resolve its field layout once.
            if unit_layout.as_ref().is_none_or(|(lk, _)| *lk != k) {
                let cls = class_full(sh, api, ix, k).ok_or("unit class unresolved")?;
                if cls.full_name != "KingArt.BattleLib.Entities.Unit" {
                    continue;
                }
                unit_layout = Some((k, Layout::of(sh, &cls)));
            }
            let (_, lay) = unit_layout.as_ref().unwrap();
            let Some(uid) = lay.int(u, "<UnitId>k__BackingField") else { continue };
            if !active_ids.contains(&uid) {
                continue;
            }
            snap.live_found += 1;
            if lay.int(u, "<BattleSlotId>k__BackingField") != Some(slot) {
                continue;
            }
            let identifier = lay
                .ptr(u, "<Identifier>k__BackingField")
                .and_then(|p| mem::read_il2cpp_string(p, ix.layout.object_header, 96))
                .unwrap_or_else(|| "?".into());
            let (x, y) = lay
                .get("<Position>k__BackingField")
                .map(|f| {
                    let a = u.wrapping_add(f.offset);
                    (mem::read::<f32>(a).unwrap_or(f32::NAN), mem::read::<f32>(a + 4).unwrap_or(f32::NAN))
                })
                .unwrap_or((f32::NAN, f32::NAN));
            let members = match lay.ptr(u, "_members") {
                Some(list) => {
                    let lk = mem::read_ptr(list).unwrap_or(0);
                    let off = *list_size.entry(lk).or_insert_with(|| {
                        class_full(sh, api, ix, lk)
                            .and_then(|c| sh.instance_fields(&c).into_iter().find(|(_, f)| f.name == "_size").map(|(_, f)| f.offset))
                    });
                    off.and_then(|o| mem::read::<i32>(list + o)).map(i64::from).unwrap_or(-1)
                }
                None => 0,
            };
            let is_hero = hero_ids.contains(&identifier)
                || lay
                .ptr(u, "_members")
                .and_then(|l| list_items(sh, api, ix, l).ok())
                .map(|(_, slots)| {
                    slots.into_iter().filter_map(|a| mem::read_ptr(a).filter(|&p| p != 0)).any(|m| {
                        let Some(k) = mem::read_ptr(m) else { return false };
                        let off = *hero_off.entry(k).or_insert_with(|| {
                            class_full(sh, api, ix, k).and_then(|c| {
                                sh.instance_fields(&c).into_iter().find(|(_, f)| f.name == "<IsHero>k__BackingField").map(|(_, f)| f.offset)
                            })
                        });
                        off.and_then(|o| mem::read::<u8>(m + o)).is_some_and(|v| v != 0)
                    })
                })
                .unwrap_or(false);
            let dm = lay.int(u, "<DamageModelId>k__BackingField").and_then(|id| damage_models.get(&id).copied());
            let (health, latest_damage_tick) = match dm {
                Some(o) => dm_health(sh, api, ix, o, &mut dm_layout),
                None => (None, -1),
            };
            let (armor, tag, invuln) = match (dm, dm_layout.as_ref()) {
                (Some(o), Some((_, l))) => (
                    l.get("<Armor>k__BackingField").and_then(|f| mem::read::<f32>(o + f.offset)).filter(|v| v.is_finite()).unwrap_or(0.0),
                    l.int(o, "Tag").unwrap_or(0),
                    l.get("<SyncInvulnerabilitySave>k__BackingField").and_then(|f| mem::read::<f32>(o + f.offset)).filter(|v| v.is_finite()).unwrap_or(0.0),
                ),
                _ => (0.0, 0, 0.0),
            };

            snap.rows.push(UnitRow {
                health,
                latest_damage_tick,
                armor,
                tag,
                invuln,
                is_hero,
                retreating: false,
                identifier,
                in_structure: lay.int(u, "<EntityId>k__BackingField").is_some_and(|e| occupied.contains(&e)),
                attached_to: lay.int(u, "<AttachedToUnitId>k__BackingField").unwrap_or(-1),
                attached_to_name: String::new(),
                entity_id: lay.int(u, "<EntityId>k__BackingField").unwrap_or(-1),
                unit_id: uid,
                x,
                y,
                members,
                base_members: lay.int(u, "_baseMemberCount").unwrap_or(-1),
                in_reserve: lay.int(u, "<SyncIsInReserve>k__BackingField").unwrap_or(0) != 0,
                addr: u,
            });
        }
        snap.check_ok = snap.live_found == snap.active;
        if !snap.check_ok {
            return Err(format!("self-check failed: {} live entries vs {} active ids", snap.live_found, snap.active));
        }
        // Retreating: the game's IsRunning on each unit's retreat ability state.
        let eids: Vec<i64> = snap.rows.iter().map(|r| r.entity_id).collect();
        let states = crate::dossier::retreat_states(sh, &eids);
        for r in snap.rows.iter_mut() {
            r.retreating = states.get(&r.entity_id).is_some_and(|&s| crate::dossier::ability_is_running(s));
        }
        // Name the unit each attached squad belongs to.
        let names: HashMap<i64, String> = snap.rows.iter().map(|r| (r.unit_id, r.identifier.clone())).collect();
        for r in snap.rows.iter_mut().filter(|r| r.attached_to >= 0) {
            r.attached_to_name = names.get(&r.attached_to).cloned().unwrap_or_else(|| format!("unit {}", r.attached_to));
        }
        snap.rows.sort_by(|a, b| a.identifier.cmp(&b.identifier).then(a.unit_id.cmp(&b.unit_id)));
        Ok(())
    })();
    if let Err(e) = r {
        snap.error = e;
    }
    snap
}
