//! UNITS > AUTO: "auto-cast all abilities".
//!
//! While enabled, every auto-capable ability (AbstractAbilitySimulationData.
//! AutoAbilityInfoIdentifier non-empty) on the local player's units that is not
//! auto-executing (AbstractAbilityState.IsAutoExecuting) gets switched on, which
//! covers new units and newly added/upgraded abilities on the next pass.
//!
//! How: the game's auto-cast button sends ToggleAutoAbilityCommand, whose executor
//! builds a KingArt.BattleLib.Control.Actions.ToggleAbilitiesAutoExecuteAction from
//! the player's *current selection* and queues it with ActionLauncher.Add. We build
//! the same action through the game's own constructors, but with a one-element
//! entity list (just the target unit) instead of the selection:
//!   new List<int>{ unitEntityId }
//!   new ToggleAbilitiesAutoExecuteAction(list, toggle=true, type, identifier, unitEntityId,
//!                                        useModifier/saveForFuture=false)
//!   Battle._actions.Add(action)       // queued; runs in the simulation's action phase
//! Its Execute calls AbilitySystem.ToggleAutoExecute(type, abilityId, true, false),
//! which *sets* auto-cast on (it does not flip). This bypasses the command stream,
//! so it is not recorded in replays. Everything runs on the game's main thread from
//! a hook on the live battle command handler's Update.

use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use hudhook::mh::{MH_DisableHook, MH_EnableHook, MH_STATUS, MhHook};

use crate::dossier::AutoScan;
use crate::il2cpp::{Api, P};
use crate::shared::Shared;
use crate::{log, mem};

/// One queued request, executed on the main thread from the Update hook.
#[derive(Clone, Debug)]
struct Req {
    ability_type: i32,
    identifier: String,
    owner: i32,
    /// false: ToggleAbilitiesAutoExecuteAction (auto-cast on); true: UseAbilityAction (retreat).
    retreat: bool,
}

/// Queue a retreat for one unit: new UseAbilityAction(unitEntityId, AbilityType.Retreat(6),
/// identifier, targetEntityId -1 (game picks the retreat point), (0,0), (0,0)), then
/// Battle._actions.Add. Same action the retreat button's UseAbilityCommand produces,
/// but for this unit only (not the UI selection).
pub fn queue_retreat(owner: i64, ability_type: i64, identifier: &str) {
    if let Ok(mut q) = QUEUE.lock() {
        if !q.iter().any(|r| r.retreat && r.owner as i64 == owner) {
            q.push(Req { ability_type: ability_type as i32, identifier: identifier.to_string(), owner: owner as i32, retreat: true });
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub scan: Option<Arc<AutoScan>>,
    pub hook: String,
    pub sent: u64,
    pub refused: usize,
    pub last: String,
}

static QUEUE: Mutex<Vec<Req>> = Mutex::new(Vec::new());
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static HOOK_CALLS: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
// Resolved once on the worker (addresses only; never managed objects).
static TARGET: AtomicUsize = AtomicUsize::new(0);
// Each detour keeps its original trampoline for this DLL's lifetime. A callback
// suspended before entering Rust can still resume after a battle reset.
static TRAMPOLINES: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
static ACTIVE_HOOK: AtomicUsize = AtomicUsize::new(usize::MAX);
static UPDATE_HOOKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static ACTION_CLASS: AtomicUsize = AtomicUsize::new(0);
static ACTION_CTOR: AtomicUsize = AtomicUsize::new(0);
static LIST_CLASS: AtomicUsize = AtomicUsize::new(0);
static LIST_CTOR: AtomicUsize = AtomicUsize::new(0);
static LIST_ADD: AtomicUsize = AtomicUsize::new(0);
static LAUNCHER_ADD: AtomicUsize = AtomicUsize::new(0);
static USE_CLASS: AtomicUsize = AtomicUsize::new(0);
static USE_CTOR: AtomicUsize = AtomicUsize::new(0);
pub static RETREATS_SENT: AtomicU64 = AtomicU64::new(0);
/// Battle class, static offset of Battle.Instance, and instance offset of Battle._actions.
static BATTLE_CLASS: AtomicUsize = AtomicUsize::new(0);
static BATTLE_INSTANCE_OFF: AtomicUsize = AtomicUsize::new(0);
static BATTLE_ACTIONS_OFF: AtomicUsize = AtomicUsize::new(0);
static BATTLE_HANDLER_OFF: AtomicUsize = AtomicUsize::new(0);

pub static STATUS: Mutex<Status> = Mutex::new(Status { scan: None, hook: String::new(), sent: 0, refused: 0, last: String::new() });

type UpdateFn = unsafe extern "C" fn(P, f32, bool, P);

/// Decrements IN_FLIGHT even if something below unwinds.
struct FlightGuard;
impl Drop for FlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

unsafe extern "C" fn update_detour<const SLOT: usize>(this: P, dt: f32, running: bool, mi: P) {
    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    let _g = FlightGuard;
    // The game's own Update runs first and unconditionally, outside catch_unwind.
    let orig: UpdateFn = unsafe { std::mem::transmute(TRAMPOLINES[SLOT].load(Ordering::SeqCst)) };
    unsafe { orig(this, dt, running, mi) };
    if INSTALLED.load(Ordering::SeqCst) && ACTIVE_HOOK.load(Ordering::SeqCst) == SLOT {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // Hooking a method also observes any old instances of that class.
            // Only the current battle's actual handler may drain its action queues.
            let Some(sh) = crate::shared::get() else { return };
            let Some(api) = sh.api.get() else { return };
            let sb = crate::index::static_base(api, BATTLE_CLASS.load(Ordering::Relaxed));
            let battle = if sb == 0 { 0 } else { mem::read_ptr(sb + BATTLE_INSTANCE_OFF.load(Ordering::Relaxed)).unwrap_or(0) };
            if battle != 0 && mem::read_ptr(battle + BATTLE_HANDLER_OFF.load(Ordering::Relaxed)) == Some(this as usize) {
                unsafe { drain() };
            }
        }));
    }
}

macro_rules! update_detours {
    ($($slot:literal),* $(,)?) => {
        const UPDATE_DETOURS: [UpdateFn; 64] = [$(update_detour::<$slot>),*];
    };
}
update_detours!(
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
    32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47,
    48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63,
);

/// Reuse disabled registrations; never free or repurpose a delayed callback's original.
fn enable_update_hook(target: usize) -> Result<(), String> {
    let mut hooks = UPDATE_HOOKS.lock().map_err(|_| "Update hook registry poisoned")?;
    let slot = match hooks.iter().position(|&t| t == target) {
        Some(slot) => slot,
        None => {
            let slot = hooks.len();
            let detour = UPDATE_DETOURS.get(slot).ok_or("Update hook registration capacity exhausted")?;
            let hook = unsafe { MhHook::new(target as *mut c_void, *detour as *mut c_void) }
                .map_err(|e| format!("MH_CreateHook: {e:?}"))?;
            TRAMPOLINES[slot].store(hook.trampoline() as usize, Ordering::SeqCst);
            hooks.push(target);
            slot
        }
    };
    TARGET.store(target, Ordering::SeqCst);
    ACTIVE_HOOK.store(slot, Ordering::SeqCst);
    HOOK_CALLS.store(0, Ordering::Relaxed);
    unsafe { MH_EnableHook(target as *mut c_void) }.ok_context("MH_EnableHook").map_err(|e| format!("{e:?}"))?;
    INSTALLED.store(true, Ordering::SeqCst);
    Ok(())
}

unsafe fn drain() {
    let n = HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
    let Some(sh) = crate::shared::get() else { return };
    let Some(api) = sh.api.get() else { return };
    if n == 0 {
        let vm = unsafe { (api.is_vm_thread)() };
        log!(
            "autocast hook: first live-handler Update on thread {:?} (il2cpp vm thread: {vm})",
            std::thread::current().id()
        );
    }
    let reqs: Vec<Req> = match QUEUE.try_lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    // WARGEAR > AUTO requests (separate queue; only filled once install_upgrade succeeded).
    let upgrades: Vec<UpgradeReq> = match UPGRADE_QUEUE.try_lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    // BUILDINGS > AUTO research requests (third queue; only filled once install_research succeeded).
    let research: Vec<ResearchReq> = match RESEARCH_QUEUE.try_lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    // BUILDINGS > AUTO unit production requests (fourth queue; only filled once install_production succeeded).
    let production: Vec<ProductionReq> = match PRODUCTION_QUEUE.try_lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    if reqs.is_empty() && upgrades.is_empty() && research.is_empty() && production.is_empty() {
        return;
    }
    // Battle._actions, re-read every time from the Battle.Instance static (no cached managed pointers).
    let sb = unsafe { (api.class_get_static_field_data)(BATTLE_CLASS.load(Ordering::Relaxed) as P) } as usize;
    let battle = if sb == 0 { 0 } else { mem::read_ptr(sb + BATTLE_INSTANCE_OFF.load(Ordering::Relaxed)).unwrap_or(0) };
    let launcher = if battle == 0 { 0 } else { mem::read_ptr(battle + BATTLE_ACTIONS_OFF.load(Ordering::Relaxed)).unwrap_or(0) };
    if launcher == 0 {
        log!("autocast: no Battle._actions; dropped {} request(s)", reqs.len() + upgrades.len() + research.len() + production.len());
        return;
    }
    for u in &upgrades {
        unsafe { send_upgrade(api, launcher, u) };
    }
    for r in &research {
        unsafe { send_research(api, launcher, r) };
    }
    for r in &production {
        unsafe { send_production(api, launcher, r) };
    }
    for r in reqs {
        // List, string, action and Add all happen within this one call on the main thread.
        let Ok(ident) = CString::new(r.identifier.clone()) else { continue };
        if r.retreat {
            unsafe { send_retreat(api, launcher, &r, &ident) };
            continue;
        }
        unsafe {
            let invoke = |m: usize, obj: P, args: &mut [*mut c_void]| -> Result<(), usize> {
                let mut exc: P = std::ptr::null_mut();
                (api.runtime_invoke)(m as P, obj, args.as_mut_ptr(), &mut exc);
                if exc.is_null() { Ok(()) } else { Err(exc as usize) }
            };
            let list = (api.object_new)(LIST_CLASS.load(Ordering::Relaxed) as P);
            let s = (api.string_new)(ident.as_ptr());
            let action = (api.object_new)(ACTION_CLASS.load(Ordering::Relaxed) as P);
            if list.is_null() || s.is_null() || action.is_null() {
                ERRORS.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let mut owner: i32 = r.owner;
            let mut toggle: u8 = 1;
            let mut ty: i32 = r.ability_type;
            let mut save_for_future: u8 = 0;
            let step = invoke(LIST_CTOR.load(Ordering::Relaxed), list, &mut [])
                .and_then(|_| invoke(LIST_ADD.load(Ordering::Relaxed), list, &mut [&mut owner as *mut i32 as *mut c_void]))
                .and_then(|_| {
                    // Value types by pointer; reference types (list, string) as the object.
                    invoke(
                        ACTION_CTOR.load(Ordering::Relaxed),
                        action,
                        &mut [
                            list,
                            &mut toggle as *mut u8 as *mut c_void,
                            &mut ty as *mut i32 as *mut c_void,
                            s,
                            &mut owner as *mut i32 as *mut c_void,
                            &mut save_for_future as *mut u8 as *mut c_void,
                        ],
                    )
                })
                .and_then(|_| invoke(LAUNCHER_ADD.load(Ordering::Relaxed), launcher as P, &mut [action]));
            match step {
                Ok(()) => {
                    SENT.fetch_add(1, Ordering::Relaxed);
                    log!("autocast: queued auto-cast ON for {} (unit entity {}, type {})", r.identifier, r.owner, r.ability_type);
                }
                Err(exc) => {
                    ERRORS.fetch_add(1, Ordering::Relaxed);
                    log!("autocast: game threw (exception 0x{exc:X}) for {}", r.identifier);
                }
            }
        }
    }
}

/// WARGEAR > AUTO: start one upgrade on one entity. Same action the game's
/// StartUpgradeCommandExecutor builds from a StartUpgradeCommand (entity, slot, option and
/// upgrade-slot ids copied verbatim), queued with ActionLauncher.Add. Its Execute checks the
/// option status and CanPayResources, UpgradeSystem.StartUpgrade checks the option's
/// conditions, EntityUpgrades.StartUpgrade checks the slot (Free, slot type, executable);
/// resources are paid only when the upgrade really started.
#[derive(Clone, Debug)]
pub struct UpgradeReq {
    pub eid: i32,
    pub battle_slot: i32,
    pub option_id: i32,
    pub slot_id: i32,
    pub label: String,
}

static UPGRADE_QUEUE: Mutex<Vec<UpgradeReq>> = Mutex::new(Vec::new());
static UPG_CLASS: AtomicUsize = AtomicUsize::new(0);
static UPG_CTOR: AtomicUsize = AtomicUsize::new(0);
static UPG_READY: AtomicBool = AtomicBool::new(false);
pub static UPGRADES_SENT: AtomicU64 = AtomicU64::new(0);

/// Resolve StartUpgradeAction(int, BattleSlotId, UpgradeOptionId, int) and verify it against
/// its dump RVA. Separate from `install` so a failure here never affects auto-cast/retreat.
pub fn install_upgrade(sh: &Shared) -> Result<(), String> {
    install(sh)?;
    if UPG_READY.load(Ordering::SeqCst) {
        return Ok(());
    }
    let api = sh.api.get().ok_or("api not ready")?;
    let ix = sh.index.get().ok_or("index not ready")?;
    let cls = sh.find_class("KingArt.BattleLib.Public.Upgrades.Actions.StartUpgradeAction").ok_or("StartUpgradeAction not found")?;
    let ctor = method(api, cls.ptr, ".ctor", 4)?;
    let rva = cls
        .methods
        .iter()
        .find(|m| m.signature.contains(".ctor(System.Int32 entityId, KingArt.BattleLib.Factions.BattleSlotId battleSlotId, KingArt.BattleLib.Upgrades.UpgradeOptionId upgradeOptionId"))
        .and_then(|m| m.rva);
    if rva.is_none() || mem::read_ptr(ctor).map(|p| p - ix.ga_base) != rva {
        return Err("StartUpgradeAction 4-arg .ctor did not resolve to its dump RVA".into());
    }
    UPG_CLASS.store(cls.ptr, Ordering::SeqCst);
    UPG_CTOR.store(ctor, Ordering::SeqCst);
    UPG_READY.store(true, Ordering::SeqCst);
    log!("autowargear: StartUpgradeAction ctor resolved (RVA 0x{:X})", rva.unwrap_or(0));
    Ok(())
}

pub fn queue_upgrade(r: UpgradeReq) {
    if !UPG_READY.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut q) = UPGRADE_QUEUE.lock() {
        if !q.iter().any(|x| x.eid == r.eid && x.slot_id == r.slot_id) {
            q.push(r);
        }
    }
}

unsafe fn send_upgrade(api: &Api, launcher: usize, r: &UpgradeReq) {
    unsafe {
        let action = (api.object_new)(UPG_CLASS.load(Ordering::Relaxed) as P);
        if action.is_null() {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (mut eid, mut bs, mut opt, mut sid) = (r.eid, r.battle_slot, r.option_id, r.slot_id);
        let mut args: [*mut c_void; 4] = [
            &mut eid as *mut i32 as *mut c_void,
            &mut bs as *mut i32 as *mut c_void,
            &mut opt as *mut i32 as *mut c_void,
            &mut sid as *mut i32 as *mut c_void,
        ];
        let mut exc: P = std::ptr::null_mut();
        (api.runtime_invoke)(UPG_CTOR.load(Ordering::Relaxed) as P, action, args.as_mut_ptr(), &mut exc);
        if exc.is_null() {
            let mut add_args: [*mut c_void; 1] = [action];
            (api.runtime_invoke)(LAUNCHER_ADD.load(Ordering::Relaxed) as P, launcher as P, add_args.as_mut_ptr(), &mut exc);
        }
        if exc.is_null() {
            UPGRADES_SENT.fetch_add(1, Ordering::Relaxed);
            log!("autowargear: queued StartUpgradeAction {} (entity {}, option {}, slot {})", r.label, r.eid, r.option_id, r.slot_id);
        } else {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            log!("autowargear: game threw (exception 0x{:X}) for {}", exc as usize, r.label);
        }
    }
}

/// BUILDINGS > AUTO: start one research on one building. Same action the game's
/// StartResearchCommandExecutor builds from a StartResearchCommand (slot, option and researcher
/// copied verbatim), queued with ActionLauncher.Add. Its Execute checks CanPayResources and
/// ResearchSystem.CanBeResearched before PayResource + StartResearch.
#[derive(Clone, Debug)]
pub struct ResearchReq {
    pub battle_slot: i32,
    pub option_id: i32,
    pub eid: i32,
    pub label: String,
}

static RESEARCH_QUEUE: Mutex<Vec<ResearchReq>> = Mutex::new(Vec::new());
static RES_CLASS: AtomicUsize = AtomicUsize::new(0);
static RES_CTOR: AtomicUsize = AtomicUsize::new(0);
static RES_READY: AtomicBool = AtomicBool::new(false);
pub static RESEARCH_SENT: AtomicU64 = AtomicU64::new(0);

/// Resolve StartResearchAction(BattleSlotId, ResearchOptionId, int) against its dump RVA.
/// Separate from `install`, so a failure here never affects auto-cast/retreat/auto-buy.
pub fn install_research(sh: &Shared) -> Result<(), String> {
    install(sh)?;
    if RES_READY.load(Ordering::SeqCst) {
        return Ok(());
    }
    let api = sh.api.get().ok_or("api not ready")?;
    let ix = sh.index.get().ok_or("index not ready")?;
    let cls = sh.find_class("KingArt.BattleLib.Research.Actions.StartResearchAction").ok_or("StartResearchAction not found")?;
    let ctor = method(api, cls.ptr, ".ctor", 3)?;
    let rva = cls
        .methods
        .iter()
        .find(|m| m.signature.contains(".ctor(KingArt.BattleLib.Factions.BattleSlotId battleSlotId, KingArt.BattleLib.Research.ResearchOptionId researchOptionId, System.Int32 researcherEntityId"))
        .and_then(|m| m.rva);
    if rva.is_none() || mem::read_ptr(ctor).map(|p| p - ix.ga_base) != rva {
        return Err("StartResearchAction 3-arg .ctor did not resolve to its dump RVA".into());
    }
    RES_CLASS.store(cls.ptr, Ordering::SeqCst);
    RES_CTOR.store(ctor, Ordering::SeqCst);
    RES_READY.store(true, Ordering::SeqCst);
    log!("autoresearch: StartResearchAction ctor resolved (RVA 0x{:X})", rva.unwrap_or(0));
    Ok(())
}

pub fn queue_research(r: ResearchReq) {
    if !RES_READY.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut q) = RESEARCH_QUEUE.lock() {
        if !q.iter().any(|x| x.eid == r.eid) {
            q.push(r);
        }
    }
}

unsafe fn send_research(api: &Api, launcher: usize, r: &ResearchReq) {
    unsafe {
        let action = (api.object_new)(RES_CLASS.load(Ordering::Relaxed) as P);
        if action.is_null() {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (mut bs, mut opt, mut eid) = (r.battle_slot, r.option_id, r.eid);
        let mut args: [*mut c_void; 3] = [
            &mut bs as *mut i32 as *mut c_void,
            &mut opt as *mut i32 as *mut c_void,
            &mut eid as *mut i32 as *mut c_void,
        ];
        let mut exc: P = std::ptr::null_mut();
        (api.runtime_invoke)(RES_CTOR.load(Ordering::Relaxed) as P, action, args.as_mut_ptr(), &mut exc);
        if exc.is_null() {
            let mut add_args: [*mut c_void; 1] = [action];
            (api.runtime_invoke)(LAUNCHER_ADD.load(Ordering::Relaxed) as P, launcher as P, add_args.as_mut_ptr(), &mut exc);
        }
        if exc.is_null() {
            RESEARCH_SENT.fetch_add(1, Ordering::Relaxed);
            log!("autoresearch: queued StartResearchAction {} (building entity {}, option {})", r.label, r.eid, r.option_id);
        } else {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            log!("autoresearch: game threw (exception 0x{:X}) for {}", exc as usize, r.label);
        }
    }
}

/// BUILDINGS > AUTO: start one unit on one production building. Same action the game's
/// StartProductionCommandExecutor (RVA 0x319FFE0) builds from a StartProductionCommand: slot,
/// option and producer entity copied verbatim and `_payResourceCost` = true, then
/// ActionLauncher.Add. StartProductionAction.Execute (RVA 0x3204230) needs the option active and
/// Visible, builds the cost (BuildCosts x producer multiplier, plus population), checks
/// CanPayResources, pays, then StartProduction, whose only other exits are exceptions.
#[derive(Clone, Debug)]
pub struct ProductionReq {
    pub battle_slot: i32,
    pub option_id: i32,
    pub eid: i32,
    pub label: String,
}

static PRODUCTION_QUEUE: Mutex<Vec<ProductionReq>> = Mutex::new(Vec::new());
static PROD_CLASS: AtomicUsize = AtomicUsize::new(0);
static PROD_CTOR: AtomicUsize = AtomicUsize::new(0);
static PROD_READY: AtomicBool = AtomicBool::new(false);
pub static PRODUCTION_SENT: AtomicU64 = AtomicU64::new(0);

/// Resolve StartProductionAction(BattleSlotId, ProductionOptionId, int, bool) against its dump
/// RVA. Separate from `install`, so a failure here never affects the other features.
pub fn install_production(sh: &Shared) -> Result<(), String> {
    install(sh)?;
    if PROD_READY.load(Ordering::SeqCst) {
        return Ok(());
    }
    let api = sh.api.get().ok_or("api not ready")?;
    let ix = sh.index.get().ok_or("index not ready")?;
    let cls = sh.find_class("KingArt.BattleLib.Control.Actions.StartProductionAction").ok_or("StartProductionAction not found")?;
    let ctor = method(api, cls.ptr, ".ctor", 4)?;
    let rva = cls
        .methods
        .iter()
        .find(|m| {
            m.signature.contains(
                ".ctor(KingArt.BattleLib.Factions.BattleSlotId battleSlotId, KingArt.BattleLib.Production.ProductionOptionId productionOptionId, System.Int32 entityId, System.Boolean payResourceCost",
            )
        })
        .and_then(|m| m.rva);
    if rva.is_none() || mem::read_ptr(ctor).map(|p| p - ix.ga_base) != rva {
        return Err("StartProductionAction 4-arg .ctor did not resolve to its dump RVA".into());
    }
    PROD_CLASS.store(cls.ptr, Ordering::SeqCst);
    PROD_CTOR.store(ctor, Ordering::SeqCst);
    PROD_READY.store(true, Ordering::SeqCst);
    log!("autounits: StartProductionAction ctor resolved (RVA 0x{:X})", rva.unwrap_or(0));
    Ok(())
}

pub fn queue_production(r: ProductionReq) {
    if !PROD_READY.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut q) = PRODUCTION_QUEUE.lock() {
        if !q.iter().any(|x| x.eid == r.eid) {
            q.push(r);
        }
    }
}

unsafe fn send_production(api: &Api, launcher: usize, r: &ProductionReq) {
    unsafe {
        let action = (api.object_new)(PROD_CLASS.load(Ordering::Relaxed) as P);
        if action.is_null() {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (mut bs, mut opt, mut eid) = (r.battle_slot, r.option_id, r.eid);
        let mut pay: u8 = 1;
        let mut args: [*mut c_void; 4] = [
            &mut bs as *mut i32 as *mut c_void,
            &mut opt as *mut i32 as *mut c_void,
            &mut eid as *mut i32 as *mut c_void,
            &mut pay as *mut u8 as *mut c_void,
        ];
        let mut exc: P = std::ptr::null_mut();
        (api.runtime_invoke)(PROD_CTOR.load(Ordering::Relaxed) as P, action, args.as_mut_ptr(), &mut exc);
        if exc.is_null() {
            let mut add_args: [*mut c_void; 1] = [action];
            (api.runtime_invoke)(LAUNCHER_ADD.load(Ordering::Relaxed) as P, launcher as P, add_args.as_mut_ptr(), &mut exc);
        }
        if exc.is_null() {
            PRODUCTION_SENT.fetch_add(1, Ordering::Relaxed);
            log!("autounits: queued StartProductionAction {} (building entity {}, option {})", r.label, r.eid, r.option_id);
        } else {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            log!("autounits: game threw (exception 0x{:X}) for {}", exc as usize, r.label);
        }
    }
}

unsafe fn send_retreat(api: &Api, launcher: usize, r: &Req, ident: &CString) {
    unsafe {
        let s = (api.string_new)(ident.as_ptr());
        let action = (api.object_new)(USE_CLASS.load(Ordering::Relaxed) as P);
        if s.is_null() || action.is_null() {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let mut owner: i32 = r.owner;
        let mut ty: i32 = r.ability_type;
        let mut target: i32 = -1;
        let mut pos: [f32; 2] = [0.0, 0.0];
        let mut dir: [f32; 2] = [0.0, 0.0];
        let mut args: [*mut c_void; 6] = [
            &mut owner as *mut i32 as *mut c_void,
            &mut ty as *mut i32 as *mut c_void,
            s,
            &mut target as *mut i32 as *mut c_void,
            pos.as_mut_ptr() as *mut c_void,
            dir.as_mut_ptr() as *mut c_void,
        ];
        let mut exc: P = std::ptr::null_mut();
        (api.runtime_invoke)(USE_CTOR.load(Ordering::Relaxed) as P, action, args.as_mut_ptr(), &mut exc);
        if exc.is_null() {
            let mut add_args: [*mut c_void; 1] = [action];
            (api.runtime_invoke)(LAUNCHER_ADD.load(Ordering::Relaxed) as P, launcher as P, add_args.as_mut_ptr(), &mut exc);
        }
        if exc.is_null() {
            RETREATS_SENT.fetch_add(1, Ordering::Relaxed);
            log!("autoretreat: queued retreat for unit entity {} ({})", r.owner, r.identifier);
        } else {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            log!("autoretreat: game threw (exception 0x{:X}) for unit entity {}", exc as usize, r.owner);
        }
    }
}

/// Il2CppClass* of System.Collections.Generic.List<System.Int32>, read from the local
/// operator's selection list (Operator._selection._selectedEntityIds).
fn list_int_class(sh: &Shared) -> Option<usize> {
    let p = sh.player.lock().ok()?.clone()?;
    let (api, ix) = (sh.api.get()?, sh.index.get()?);
    let sel = crate::player::obj_field(sh, api, ix, p.operator, "_selection").ok()?;
    let list = crate::player::obj_field(sh, api, ix, sel, "_selectedEntityIds").ok()?;
    let k = mem::read_ptr(list)?;
    // Inflated generic: resolve inline on the worker (it is not a type definition in the index).
    let cls = crate::player::class_full(sh, api, ix, k)?;
    (cls.full_name.contains("List`1") || cls.name.starts_with("List")).then_some(k)
}

fn method(api: &Api, class: usize, name: &str, argc: i32) -> Result<usize, String> {
    let c = CString::new(name).unwrap();
    let m = unsafe { (api.class_get_method_from_name)(class as P, c.as_ptr(), argc) } as usize;
    if m == 0 { Err(format!("method {name}/{argc} not found")) } else { Ok(m) }
}

/// Resolve classes/methods and install the Update hook (worker thread). Idempotent.
pub fn install(sh: &Shared) -> Result<(), String> {
    if INSTALLED.load(Ordering::SeqCst) {
        return Ok(());
    }
    // Retry a previous disable failure before activating a different registration.
    if TARGET.load(Ordering::SeqCst) != 0 {
        uninstall();
        if TARGET.load(Ordering::SeqCst) != 0 {
            return Err("previous Update hook could not be disabled".into());
        }
    }
    let api = sh.api.get().ok_or("api not ready")?;
    let ix = sh.index.get().ok_or("index not ready")?;
    let battle = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle not found")?;
    let inst_off = battle.fields.iter().find(|f| f.is_static && f.name == "Instance").map(|f| f.offset).ok_or("Battle.Instance")?;
    let sb = crate::index::static_base(api, battle.ptr);
    let instance = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst_off)).unwrap_or(0) };
    if instance == 0 {
        return Err("no battle in progress".into());
    }
    let participants = crate::player::obj_field(sh, api, ix, instance, "_battleParticipantSystem")?;
    crate::player::obj_field(sh, api, ix, participants, "<LocalOperator>k__BackingField")?;
    let handler_off = battle.fields.iter().find(|f| !f.is_static && f.name == "_commandHandler").map(|f| f.offset).ok_or("Battle._commandHandler")?;
    let handler_obj = crate::player::obj_field(sh, api, ix, instance, "_commandHandler")?;
    let handler_class = mem::read_ptr(handler_obj).ok_or("battle command handler class unreadable")?;
    let handler = crate::player::class_full(sh, api, ix, handler_class).ok_or("battle command handler class unresolved")?;
    let action = sh.find_class("KingArt.BattleLib.Control.Actions.ToggleAbilitiesAutoExecuteAction").ok_or("ToggleAbilitiesAutoExecuteAction not found")?;
    let launcher = sh.find_class("KingArt.BattleLib.Control.ActionLauncher").ok_or("ActionLauncher not found")?;
    let update = method(api, handler.ptr, "Update", 2)?;
    // Only one 6-argument .ctor and one 1-argument Add exist (checked in dump.cs).
    let action_ctor = method(api, action.ptr, ".ctor", 6)?;
    let launcher_add = method(api, launcher.ptr, "Add", 1)?;
    // UseAbilityAction(int entityId, AbilityType, string identifier, int target, Vector2D, Vector2D):
    // the only 6-argument constructor (checked in dump.cs), verified against its RVA.
    let use_cls = sh.find_class("KingArt.BattleLib.Control.Actions.UseAbilityAction").ok_or("UseAbilityAction not found")?;
    let use_ctor = method(api, use_cls.ptr, ".ctor", 6)?;
    let use_rva = use_cls
        .methods
        .iter()
        .find(|m| m.signature.contains(".ctor(System.Int32 entityId, KingArt.BattleLib.Abilities.AbilityType abilityType, System.String identifier"))
        .and_then(|m| m.rva);
    if mem::read_ptr(use_ctor).map(|p| p - ix.ga_base) != use_rva {
        return Err("UseAbilityAction 6-arg .ctor did not resolve to its dump RVA".into());
    }
    let ctor_rva = action.methods.iter().find(|m| m.signature.contains(".ctor(System.Collections.Generic.List")).and_then(|m| m.rva);
    if mem::read_ptr(action_ctor).map(|p| p - ix.ga_base) != ctor_rva {
        return Err("ToggleAbilitiesAutoExecuteAction 6-arg .ctor did not resolve to its dump RVA".into());
    }
    // List<int> class taken from a live List<System.Int32> (OperatorSelection._selectedEntityIds).
    let list_cls = list_int_class(sh).ok_or("could not find a live List<int> to take its class from")?;
    let list_ctor = method(api, list_cls, ".ctor", 0)?;
    let list_add = method(api, list_cls, "Add", 1)?;
    let actions_off = battle.fields.iter().find(|f| !f.is_static && f.name == "_actions").map(|f| f.offset).ok_or("Battle._actions")?;
    // MethodInfo.methodPointer (first member) must be the Update body listed in dump.cs.
    let target = mem::read_ptr(update).ok_or("Update method pointer unreadable")?;
    let expected = handler
        .methods
        .iter()
        .find(|m| {
            m.name == "Update"
                && m.signature.starts_with("System.Void Update(System.Single ")
                && m.signature.contains(", System.Boolean ")
                && m.signature.matches(',').count() == 1
        })
        .and_then(|m| m.rva)
        .and_then(|r| ix.ga_base.checked_add(r));
    if Some(target) != expected {
        return Err(format!("Update pointer 0x{target:X} != dump RVA {:?}", expected));
    }
    ACTION_CLASS.store(action.ptr, Ordering::SeqCst);
    ACTION_CTOR.store(action_ctor, Ordering::SeqCst);
    LIST_CLASS.store(list_cls, Ordering::SeqCst);
    LIST_CTOR.store(list_ctor, Ordering::SeqCst);
    LIST_ADD.store(list_add, Ordering::SeqCst);
    LAUNCHER_ADD.store(launcher_add, Ordering::SeqCst);
    USE_CLASS.store(use_cls.ptr, Ordering::SeqCst);
    USE_CTOR.store(use_ctor, Ordering::SeqCst);
    BATTLE_CLASS.store(battle.ptr, Ordering::SeqCst);
    BATTLE_INSTANCE_OFF.store(inst_off, Ordering::SeqCst);
    BATTLE_ACTIONS_OFF.store(actions_off, Ordering::SeqCst);
    BATTLE_HANDLER_OFF.store(handler_off, Ordering::SeqCst);
    enable_update_hook(target)?;
    log!("autocast: hooked {}.Update at 0x{target:X} (RVA 0x{:X})", handler.full_name, target - ix.ga_base);
    Ok(())
}

/// Disable the active hook and wait for callbacks. Registrations retain stable originals.
pub fn uninstall() {
    INSTALLED.store(false, Ordering::SeqCst);
    ACTIVE_HOOK.store(usize::MAX, Ordering::SeqCst);
    let target = TARGET.load(Ordering::SeqCst);
    if target == 0 {
        return;
    }
    let disabled = unsafe { MH_DisableHook(target as *mut c_void) };
    if !matches!(disabled, MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_DISABLED) {
        log!("autocast: could not disable Update hook: {disabled:?}");
        return;
    }
    TARGET.store(0, Ordering::SeqCst);
    // This wait preserves the existing eject behavior; reset never frees a trampoline.
    let t0 = std::time::Instant::now();
    while IN_FLIGHT.load(Ordering::SeqCst) > 0 && t0.elapsed().as_secs() < 3 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    log!("autocast: hook disabled (in flight {}; original retained)", IN_FLIGHT.load(Ordering::SeqCst));
}

/// Battle changed: entity ids restart, so drop anything aimed at the old battle.
pub fn reset_for_new_battle() {
    uninstall();
    if let Ok(mut q) = UPGRADE_QUEUE.lock() {
        q.clear();
    }
    if let Ok(mut q) = RESEARCH_QUEUE.lock() {
        q.clear();
    }
    if let Ok(mut q) = PRODUCTION_QUEUE.lock() {
        q.clear();
    }
    if let Ok(mut q) = QUEUE.lock() {
        q.clear();
    }
    if let Ok(mut a) = ATTEMPTS.lock() {
        *a = None;
    }
    if let Ok(mut st) = STATUS.lock() {
        st.scan = None;
        st.refused = 0;
        st.last.clear();
    }
}

pub fn hook_calls() -> u64 {
    HOOK_CALLS.load(Ordering::Relaxed)
}

/// Per (owner, identifier): (tries, tick of the last send).
static ATTEMPTS: Mutex<Option<HashMap<(i64, String), (u32, i32)>>> = Mutex::new(None);
const MAX_TRIES: u32 = 3;

fn should_include(sh: &Shared, auto_info: &str) -> bool {
    !auto_info.is_empty() && (sh.autocast_reinforce.load(Ordering::Relaxed) || auto_info != "general_reinforce")
}

/// One pass of the feature (worker thread, about once a second).
/// Returns the scan so the UI can show it.
pub fn tick(sh: &Shared, enabled: bool, only: Option<(i64, String)>) -> Option<Arc<AutoScan>> {
    let p = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0 && p.operator != 0)?;
    let scan = Arc::new(crate::dossier::autocast_scan(sh, p.slot, p.slot_obj));
    let mut st = STATUS.lock().ok()?;
    st.scan = Some(scan.clone());
    st.sent = SENT.load(Ordering::Relaxed);
    st.hook = if INSTALLED.load(Ordering::Relaxed) {
        format!("hooked \u{2022} {} frames \u{2022} {} errors", hook_calls(), ERRORS.load(Ordering::Relaxed))
    } else {
        "not installed".into()
    };
    if !(enabled || only.is_some()) || !scan.error.is_empty() {
        return Some(scan);
    }
    if let Err(e) = install(sh) {
        st.last = format!("hook failed: {e}");
        return Some(scan);
    }
    let mut attempts = ATTEMPTS.lock().ok()?;
    let attempts = attempts.get_or_insert_with(HashMap::new);
    let mut queued = 0;
    let mut refused = 0;
    let mut q = QUEUE.lock().ok()?;
    for r in scan.rows.iter() {
        if r.on {
            // Seen on: forget earlier tries so a later manual "off" is handled again.
            attempts.remove(&(r.unit_eid, r.ability.clone()));
            continue;
        }
        if !should_include(sh, &r.auto_info) {
            continue;
        }
        if let Some((eid, id)) = &only {
            if *eid != r.unit_eid || *id != r.ability {
                continue;
            }
        }
        let key = (r.unit_eid, r.ability.clone());
        let e = attempts.entry(key).or_insert((0, i32::MIN));
        // Resend only after the simulation advanced (a paused match keeps commands queued).
        if e.1 == p.tick {
            continue;
        }
        if e.0 >= MAX_TRIES {
            refused += 1;
            continue;
        }
        if q.iter().any(|x| x.owner as i64 == r.unit_eid && x.identifier == r.ability) {
            continue;
        }
        e.0 += 1;
        e.1 = p.tick;
        q.push(Req { ability_type: r.ability_type as i32, identifier: r.ability.clone(), owner: r.unit_eid as i32, retreat: false });
        queued += 1;
    }
    st.refused = refused;
    if queued > 0 {
        st.last = format!("queued {queued} auto-cast command(s) at tick {}", p.tick);
    }
    Some(scan)
}


#[cfg(test)]
mod tests {
    use super::*;
    use hudhook::mh::{MH_Initialize, MH_STATUS};

    unsafe extern "system" {
        #[link_name = "MH_RemoveHook"]
        fn remove_test_hook(target: *mut c_void) -> MH_STATUS;
    }

    static ORIGINAL_A: AtomicU64 = AtomicU64::new(0);
    static ORIGINAL_B: AtomicU64 = AtomicU64::new(0);

    #[inline(never)]
    unsafe extern "C" fn update_a(_: P, dt: f32, running: bool, _: P) {
        ORIGINAL_A.fetch_add(std::hint::black_box(dt as u64 + u64::from(running)), Ordering::SeqCst);
    }

    #[inline(never)]
    unsafe extern "C" fn update_b(_: P, dt: f32, running: bool, _: P) {
        ORIGINAL_B.fetch_add(std::hint::black_box(dt as u64 * 3 + u64::from(running)), Ordering::SeqCst);
    }

    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for target in [update_a as *mut c_void, update_b as *mut c_void] {
                unsafe {
                    let _ = MH_DisableHook(target);
                    let _ = remove_test_hook(target);
                }
            }
            INSTALLED.store(false, Ordering::SeqCst);
            TARGET.store(0, Ordering::SeqCst);
            UPDATE_HOOKS.lock().unwrap().clear();
            for trampoline in &TRAMPOLINES {
                trampoline.store(0, Ordering::SeqCst);
            }
            ACTIVE_HOOK.store(usize::MAX, Ordering::SeqCst);
        }
    }

    fn attach(target: UpdateFn) {
        enable_update_hook(target as usize).unwrap();
    }

    fn call(target: UpdateFn) {
        unsafe { std::hint::black_box(target)(std::ptr::null_mut(), 2.0, true, std::ptr::null_mut()) };
    }

    #[test]
    fn battle_reset_disables_hook_and_allows_same_and_different_targets() {
        let init = unsafe { MH_Initialize() };
        assert!(matches!(init, MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED));
        let _cleanup = Cleanup;
        attach(update_a);
        call(update_a);
        assert_eq!(ORIGINAL_A.load(Ordering::SeqCst), 3);
        QUEUE.lock().unwrap().push(Req { ability_type: 0, identifier: "test".into(), owner: 1, retreat: false });
        reset_for_new_battle();
        assert!(!INSTALLED.load(Ordering::SeqCst));
        assert_eq!(TARGET.load(Ordering::SeqCst), 0);
        assert!(QUEUE.lock().unwrap().is_empty());
        let calls = hook_calls();
        call(update_a);
        assert_eq!(ORIGINAL_A.load(Ordering::SeqCst), 6);
        assert_eq!(hook_calls(), calls);
        // Returning to a handler type must not fail with MH_ERROR_ALREADY_CREATED.
        attach(update_a);
        call(update_a);
        assert_eq!(ORIGINAL_A.load(Ordering::SeqCst), 9);
        reset_for_new_battle();
        attach(update_b);
        call(update_b);
        assert_eq!(ORIGINAL_B.load(Ordering::SeqCst), 7);
        // Simulate A resuming in its detour after B has become active.
        // Its immutable trampoline must still call A, never B or a null pointer.
        call(UPDATE_DETOURS[0]);
        assert_eq!(ORIGINAL_A.load(Ordering::SeqCst), 12);
        assert_eq!(ORIGINAL_B.load(Ordering::SeqCst), 7);
        reset_for_new_battle();
        let calls = hook_calls();
        call(update_b);
        assert_eq!(ORIGINAL_B.load(Ordering::SeqCst), 14);
        assert_eq!(hook_calls(), calls);
    }
}
