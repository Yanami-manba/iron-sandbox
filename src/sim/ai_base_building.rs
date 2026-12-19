// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! The computer's production choices, its building choice, the BasePlan
//! node it builds from and the Construction Yard's placement of the finished
//! building.
//!
//! Native owners: `HouseClass` holds the production mode (`+0x1E4`), the
//! BuildingType its Construction Yard makes next (`+0x564C`) and the naval
//! latch (`+0x1F0`); its update makes its choices every eight frames
//! (`HouseClass::Update @ 0x004F9038..0x004F9265`,
//! [`update_production_choices`]: `AI_Choose_Building @ 0x004FE3E0` and the
//! unit choosers of `sim::ai_unit_choice`, by mode) and the exit of a
//! produced object steps the mode (`EconomyStateMachine @ 0x00509700`). The
//! node lookup is `BaseClass`'s (`0x0042EB50` with `0x0042E780`,
//! `0x0042E820` and `0x0050CAD0`); a `-1` node walls in a
//! `ProtectWithWall=` building ([`build_walls`]) or becomes a base defense
//! (`sim::ai_base_defense`). The yard
//! (`production::factory_ai`) makes the choice (`Suggest_New_Object @
//! 0x004FBD80`), places it (`BuildingClass::Exit_Object @ 0x00443C60`'s
//! building case, with the site search in `sim::ai_base_site` and the site
//! clearing in `sim::build_site`) and records it (`Record_Last_Built @
//! 0x004FB6B0`, owned by `production::factory_lifecycle`, which also takes
//! the player's placements and every delivered unit).
//!
//! Evidence: instruction reading of the bodies named on each function; the
//! draws, the mode table and the walls are executed by
//! `tools/ai_base_building_oracle.py` (see the tests in
//! `ai_base_building_tests.rs`), whose chooser rows run the walls and answer
//! the defense choice with failure.
//!
//! The strategy tick's economic recovery (`AI_Manage_Build_Queue @
//! 0x004FDD10`, `sim::ai_build_need`) also writes the mode, clears the
//! choices, sells and splices nodes and makes the building choice.
//!
//! RESIDUALS:
//! - Native reads VERA defines: the wall percent is read unchecked at the
//!   House difficulty (VERA takes 0, no walls, past the vector's end, which
//!   retail's three values never reach).
//! - Authored perimeter scans whose selected wall/gate type is null fault
//!   natively (508720/5087DC/50892E/5089F9). VERA stops the scan before
//!   appending or committing bounds. Stock GADUMY gates admit Allied owners;
//!   a Soviet/Yuri authored -3 can reach this invalid native dereference.
//!   All fourteen stock campaign plans were read without a -3 node.
//! - Dormant in retail data: the `PowersUpBuilding=` arms of `0x0042E820` and
//!   `AI_Choose_Building` (`0x004FE953..0x004FEA3A`); no retail type sets the
//!   key and VERA reads no upgrade (as `production_sell` and
//!   `building_missions` record). The exit's `FirestormWall=` placement
//!   after Unlimbo (`0x00445355..0x004453AE`, `0x00588570`); retail
//!   `rulesmd.ini` sets the key on no type.
//! - `Record_Last_Built` and Building discovery retain class-local type indices
//!   through HouseState for built-type triggers19..22. The remaining `+0x246`
//!   notification restarts a90-frame House timer (`0x004F8DF6..0x004F8E21`);
//!   no gameplay consumer of that retained timer has been established.
//!   The shared production owner now requests the existing House+1FC recheck
//!   after accounting and the produced type's CreateSound/class fallback
//!   (4FB7CA..4FB804). General retained-cameo admission has its separate
//!   residual in production_tech; this does not close the whole House tail.
//! - Native crash or out-of-range reads that VERA defines: a node index past
//!   the BuildingType array or a negative control other than -1/-2/-3 reads
//!   memory past the array (`0x004FE537`, `0x004FE6F6`); a null power plant
//!   slot is dereferenced (`0x004FE8A9`, `0x00505368`). VERA makes no choice
//!   for such a node and splices nothing for a missing plant. Read the Ares way, a
//!   house whose country lists no plant and whose side has none (side 3 and
//!   later, or unset `[General]` plants) stops the game (`0x1001DEF6`, "did
//!   not find any powerplants it could construct"); VERA splices nothing.

use crate::sim::ai_base_defense::is_disallowed_one_shot_defense;
use std::hash::{Hash, Hasher};

use crate::map::entities::EntityCategory;
use crate::map::resolved_terrain::ResolvedTerrainGrid;
use crate::rules::object_type::{FactoryType, ObjectCategory, ObjectType};
use crate::rules::overlay_types::OverlayTypeRegistry;
use crate::rules::rule_policy::AiBasePolicy;
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_base_defense::{
    base_plan_tech_allowed, dynamic_ai_preset_for_rules, dynamic_power_surplus,
    emp_power_plants_suppress_splice,
};
use crate::sim::ai_base_site::{SiteKey, find_base_building_site, reserved_near};
use crate::sim::ai_unit_choice::{self, UnitChoiceKind};
use crate::sim::base_plan::{BasePlanNode, pack_base_plan_cell, unpack_base_plan_cell};
use crate::sim::build_site::{Flush, RuinPlacementGuard, can_place_building_at, flush_for_placement_with_ruins};
use crate::sim::cell_rect::CellReservationGrid;
use crate::sim::cell_rect::PlayfieldBounds;
use crate::sim::entity_store::EntityStore;
use crate::sim::ext_modules::ExtModules;
use crate::sim::ext_modules::module_claims;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::intern::StringInterner;
use crate::sim::mission::{MissionId, MissionType};
use crate::sim::movement::locomotor::MovementLayer;
use crate::sim::occupancy::OccupancyGrid;
use crate::sim::occupancy::RawCellOccupationGrid;
use crate::sim::overlay_grid::OverlayGrid;
use crate::sim::pathfinding::PathGrid;
use crate::sim::pathfinding::zone_map::ZoneGrid;
use crate::sim::power_system::{PowerState, PowerStates};
use crate::sim::production::ProductionState;
use crate::sim::production::find_factory;
use crate::sim::rng::SimRng;
use crate::sim::scenario_session::ScenarioSession;
use crate::sim::slave_manager::slave_manager_hand_off;
use crate::sim::teams::TeamRoster;
use crate::sim::terrain_object::TerrainObjectStore;
use crate::sim::trigger_runtime::TriggerRuntime;
use crate::sim::world::FrameEffects;
use crate::sim::world::ObjectSubstrate;
use crate::sim::world::TypeTechLevels;
use crate::sim::world::cell_overlay;
use crate::sim::world::gated::DebugTools;
use crate::sim::world::terrain_cell_level;
use crate::sim::world::{PlacementEvidence, Simulation};

/// VERA: the most building types a computer keeps behind its current choice.
/// The player queue is bounded by `MaximumQueuedObjects`; this AI-only tail
/// is deliberately small so a base plan cannot flood one yard.
const AI_BUILDING_QUEUE_CAPACITY: usize = 4;

/// The computer's production state on its House.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HouseAiProduction {
    /// `HouseClass+0x1E4`, the mode `EconomyStateMachine` steps and the
    /// chooser block dispatches on.
    mode: i32,
    /// `HouseClass+0x564C`, the BuildingType index the yard's next factory
    /// makes (`Suggest_New_Object @ 0x004FBD80`, `0x004FBDDC`); -1 is none.
    building_choice: i32,
    /// `HouseClass+0x1F0`: while clear, the choice skips naval nodes. A naval
    /// building the yard could not place clears it (`0x00450219..0x00450220`);
    /// nothing sets it again (the other clearing writer, `0x005048A0`, has no
    /// caller).
    naval_allowed: bool,
    /// NPSE 2.0 House+160D4..160E4, zeroed at C31206..C3121E:
    /// aircraft, land vehicle, naval vehicle, infantry, building. These
    /// reservations survive failed starts and PointerExpired independently
    /// of any Factory's lifetime; this House production owner retains them.
    #[serde(default)]
    parallel_reservations: [i32; 5],
    /// Ares' or Phobos' HouseExt `Factory_BuildingType`/`Factory_InfantryType`/
    /// `Factory_VehicleType`/`Factory_NavyType`/`Factory_AircraftType`:
    /// the factory building the house currently uses for each category, in
    /// `AiFactorySlot` order. None is the null pointer.
    #[serde(default)]
    parallel_factories: [Option<u64>; 5],
    /// VERA: building types the computer's base planner keeps after its
    /// current choice while `[General] BuildingProductionQueue=` is on.
    /// Stock `Choose_Building` requests one at a time, so this is empty in
    /// a game without the switch.
    #[serde(default)]
    queued_buildings: [i32; AI_BUILDING_QUEUE_CAPACITY],
    #[serde(default)]
    queued_buildings_len: u8,
}

impl Default for HouseAiProduction {
    /// `HouseClass::Constructor`: mode 0 (`0x004F56DF`, EBX), choice -1
    /// (`0x004F5BC0`, ESI), naval 1 (`0x004F56FD`).
    fn default() -> Self {
        Self {
            mode: 0,
            building_choice: -1,
            naval_allowed: true,
            parallel_reservations: [0; 5],
            parallel_factories: [None; 5],
            queued_buildings: [0; AI_BUILDING_QUEUE_CAPACITY],
            queued_buildings_len: 0,
        }
    }
}

impl Hash for HouseAiProduction {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        // Preserve the previous hash when no extension reservation exists.
        self.mode.hash(hasher);
        self.building_choice.hash(hasher);
        self.naval_allowed.hash(hasher);
        if self.parallel_reservations != [0; 5] {
            b"npse-parallel-reservations-v1".hash(hasher);
            self.parallel_reservations.hash(hasher);
        }
        // Phobos extension state; keep the older hash while unset.
        if self.parallel_factories != [None; 5] {
            b"phobos-parallel-ai-factories-v1".hash(hasher);
            self.parallel_factories.hash(hasher);
        }
        if self.queued_buildings_len != 0 {
            b"vera-ai-building-queue-v1".hash(hasher);
            self.queued_buildings[..self.queued_len()].hash(hasher);
        }
    }
}

/// The per-house factory building pointers, one slot per producing building
/// category (`HouseExt::Factory_*Type`). Ares' serial queues and Phobos'
/// forbids each keep such a set; `AllowParallelAIQueues=` lets only one of
/// them act in a game, so both use this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiFactorySlot {
    Building,
    Infantry,
    Vehicle,
    Navy,
    Aircraft,
}

impl AiFactorySlot {
    const fn index(self) -> usize {
        match self {
            Self::Building => 0,
            Self::Infantry => 1,
            Self::Vehicle => 2,
            Self::Navy => 3,
            Self::Aircraft => 4,
        }
    }

    /// The slot a producing building's `Factory=` RTTI and `Naval=` select
    /// (`pThis->Type->Factory`/`Naval` in `0x4502F4`).
    pub(crate) const fn for_producer(factory_rtti: i32, naval: bool) -> Option<Self> {
        match factory_rtti {
            7 => Some(Self::Building),
            16 => Some(Self::Infantry),
            40 => Some(if naval { Self::Navy } else { Self::Vehicle }),
            3 => Some(Self::Aircraft),
            _ => None,
        }
    }

    /// The slot a produced object's category and `Naval=` select.
    pub(crate) const fn for_product(category: ObjectCategory, naval: bool) -> Self {
        match category {
            ObjectCategory::Building => Self::Building,
            ObjectCategory::Infantry => Self::Infantry,
            ObjectCategory::Vehicle => {
                if naval {
                    Self::Navy
                } else {
                    Self::Vehicle
                }
            }
            ObjectCategory::Aircraft => Self::Aircraft,
        }
    }
}

impl HouseAiProduction {
    fn parallel_slot_mut(&mut self, category: ObjectCategory, naval: bool) -> &mut i32 {
        let index = match category {
            ObjectCategory::Aircraft => 0,
            ObjectCategory::Vehicle => {
                if naval {
                    2
                } else {
                    1
                }
            }
            ObjectCategory::Infantry => 3,
            ObjectCategory::Building => 4,
        };
        &mut self.parallel_reservations[index]
    }

    /// NPSE 2.0 Factory_AI C2F07C..C2F11F reserves before naval
    /// compatibility, allocation and StartProduction. Only vehicles split
    /// on Naval. Failure and PointerExpired do not compensate this write.
    pub(crate) fn reserve_parallel(&mut self, category: ObjectCategory, naval: bool) -> bool {
        let counter = self.parallel_slot_mut(category, naval);
        if *counter > 0 {
            return false;
        }
        *counter = counter.wrapping_add(1);
        true
    }

    /// NPSE 2.0 Exit_Object C2EF95/C3395E/C3397F/C2F184/C2F1A9
    /// and AbandonProduction C2EFB4..C2F06D decrement unconditionally,
    /// then clamp signed negatives to zero. Callers own the admission phase
    /// and House identity; no per-object reservation flag changes that rule.
    pub(crate) fn release_parallel(&mut self, category: ObjectCategory, naval: bool) {
        let counter = self.parallel_slot_mut(category, naval);
        *counter = counter.wrapping_sub(1).max(0);
    }
    /// `BuildingClass_Update_Factory` at `0x4502F4` (Ares `10024E00`, and
    /// Phobos' hook there) remembers the first factory building of a
    /// category; a second one consults it.
    pub(crate) fn parallel_factory(&self, slot: AiFactorySlot) -> Option<u64> {
        self.parallel_factories[slot.index()]
    }

    pub(crate) fn set_parallel_factory(&mut self, slot: AiFactorySlot, building: Option<u64>) {
        self.parallel_factories[slot.index()] = building;
    }

    /// Phobos' `BuildingClass_KickOutUnit_*` (`0x444119`, `0x444131`,
    /// `0x443CCA`) clear the pointer only while it still names the same
    /// factory building. Ares' hooks there and both
    /// `FactoryClass_AbandonProduction` hooks (`0x4CA07A`) have no such test
    /// and use [`Self::set_parallel_factory`] instead.
    pub(crate) fn clear_parallel_factory(&mut self, slot: AiFactorySlot, building: u64) {
        let entry = &mut self.parallel_factories[slot.index()];
        if *entry == Some(building) {
            *entry = None;
        }
    }

    /// Phobos `HouseExt::OnDetach` and Ares `HouseExt::InvalidatePointer`,
    /// which each extension's `AnnounceInvalidPointer` hook (`0x7258D0`) runs
    /// on every house for a removed building: each slot that names the
    /// building is cleared. Answers whether one did.
    pub(crate) fn forget_parallel_factory(&mut self, building: u64) -> bool {
        let mut named = false;
        for entry in &mut self.parallel_factories {
            if *entry == Some(building) {
                *entry = None;
                named = true;
            }
        }
        named
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn mode(&self) -> i32 {
        self.mode
    }

    pub const fn building_choice(&self) -> i32 {
        self.building_choice
    }

    /// A computer house's abandoned building (`FactoryClass::AbandonProduction`,
    /// `0x004CA0DD`) and any external reset. The building exit goes through
    /// [`Self::advance_building_choice`] instead, which may promote VERA's AI
    /// building tail. Dropping the choice also drops that tail, so an external
    /// reset cannot later promote a stale type.
    pub(crate) fn clear_building_choice(&mut self) {
        self.building_choice = -1;
        self.queued_buildings_len = 0;
    }

    /// VERA: complete the current choice and promote the next building the
    /// base planner queued under `BuildingProductionQueue=`. Without the
    /// option this is the stock clear.
    pub(crate) fn advance_building_choice(&mut self, queue_depth: bool) {
        let len = self.queued_len();
        if !queue_depth || len == 0 {
            self.clear_building_choice();
            return;
        }
        self.building_choice = self.queued_buildings[0];
        self.queued_buildings.copy_within(1..len, 0);
        self.queued_buildings[len - 1] = 0;
        self.queued_buildings_len = (len - 1) as u8;
    }

    /// VERA: append a planned building behind the current choice when the
    /// option is on. Returns false when the tail is full or already holds it.
    pub(crate) fn push_queued_building(&mut self, type_index: i32) -> bool {
        let len = self.queued_len();
        if len >= AI_BUILDING_QUEUE_CAPACITY || self.queued_buildings[..len].contains(&type_index) {
            return false;
        }
        self.queued_buildings[len] = type_index;
        self.queued_buildings_len = (len + 1) as u8;
        true
    }

    /// VERA: drop queued types whose plan node is no longer open. A base-plan
    /// edit, a filled node or a removed node can leave a type behind; the
    /// factory would otherwise build it without a plan node.
    pub(crate) fn retain_queued_buildings(&mut self, mut keep: impl FnMut(i32) -> bool) {
        let mut kept = [0; AI_BUILDING_QUEUE_CAPACITY];
        let mut kept_len = 0;
        for index in 0..self.queued_len() {
            let type_index = self.queued_buildings[index];
            if keep(type_index) {
                kept[kept_len] = type_index;
                kept_len += 1;
            }
        }
        self.queued_buildings = kept;
        self.queued_buildings_len = kept_len as u8;
    }

    pub(crate) fn queued_buildings(&self) -> &[i32] {
        &self.queued_buildings[..self.queued_len()]
    }

    /// A save's `queued_buildings_len` is external data; clamp it before
    /// slicing or indexing the fixed tail.
    fn queued_len(&self) -> usize {
        usize::from(self.queued_buildings_len).min(AI_BUILDING_QUEUE_CAPACITY)
    }

    /// `BuildingClass::Factory_AI`'s refused naval building (`0x00450220`).
    /// Whether the house still chooses naval buildings.
    pub const fn naval_allowed(&self) -> bool {
        self.naval_allowed
    }

    pub(crate) fn forbid_naval(&mut self) {
        self.naval_allowed = false;
    }

    /// The house chooses naval buildings again, as VERA AI's commander lets
    /// it once a Construction Yard can place a Naval Yard.
    pub(crate) fn allow_naval(&mut self) {
        self.naval_allowed = true;
    }

    /// `AI_Manage_Build_Queue`'s mode: 2 for a harvester (`0x004FE109`), 1
    /// for a building (`0x004FE3AB`).
    pub(crate) fn set_mode(&mut self, mode: i32) {
        self.mode = mode;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_for_test(&mut self, mode: i32, building_choice: i32, naval_allowed: bool) {
        self.mode = mode;
        self.building_choice = building_choice;
        self.naval_allowed = naval_allowed;
    }
}

/// `HouseClass::AI_EconomyStateMachine @ 0x00509700`, from a produced
/// object's exit: `building_exit` is the Building exit's kind 6
/// (`0x00444F34`); the unit and infantry exit passes the object's kind
/// (`0x00444102`), the aircraft exit 2 (`0x00443CBC`).
///
/// A house no human controls in a skirmish steps its mode against
/// `AIAlternateProductionCreditCutoff=`: below it, mode 0 moves to 2 for a
/// building and 1 otherwise, mode 1 moves to 2 for a building; mode 2 stays
/// only if it owns a barracks and a war factory, has enough power and draws
/// 1 from `RandomRanged(0,1)` (`0x00509863`), else a non-building exit moves
/// it to 1; at or above it, modes 1 and 2 return to 0, and mode 3 only above.
pub(crate) fn economy_state_machine(
    interner: &StringInterner,
    session: &ScenarioSession,
    scenario_rng: &mut SimRng,
    houses: &mut Houses,
    power_states: &PowerStates,
    rules: &RuleSet,
    owner: InternedId,
    building_exit: bool,
) {
    let policy = session.rule_policy();
    let Some(house) = houses.get(&owner) else {
        return;
    };
    if house.is_controlled_by_human(policy) || !policy.uses_managed_ai_base() {
        return;
    }
    let mode = house.ai_production().mode;
    let money = crate::sim::credit_income::available_money(houses, owner);
    let cutoff = rules.general.ai_alternate_production_credit_cutoff;
    let next = match mode {
        0 => (money < cutoff).then_some(if building_exit { 2 } else { 1 }),
        1 if money >= cutoff => Some(0),
        1 => building_exit.then_some(2),
        2 if money >= cutoff => Some(0),
        2 => {
            // `0x005097A2..0x0050983A`: one owned (on-map, `+0x5550`) type
            // from each list.
            let owns_any = |types: &[String]| {
                types.iter().any(|name| {
                    interner.get(name).is_some_and(|id| {
                        house
                            .tracking()
                            .active_count(crate::map::entities::EntityCategory::Structure, id)
                            > 0
                    })
                })
            };
            let (output, drain) = power_states
                .get(&owner)
                .map_or((0, 0), |power| (power.total_output(), power.total_drain()));
            let may_stay = owns_any(&rules.build_barracks_types)
                && owns_any(&rules.build_weapons_types)
                && drain <= output;
            if may_stay && scenario_rng.next_range_i32_inclusive(0, 1) != 0 {
                None
            } else {
                (!building_exit).then_some(1)
            }
        }
        3 => (money > cutoff).then_some(0),
        // Modes above 3 (unsigned, `0x00509742`) change nothing.
        _ => None,
    };
    if let Some(next) = next
        && let Some(house) = houses.get_mut(&owner)
    {
        house.ai_production_mut().mode = next;
    }
}

/// `HouseClass::Update`'s chooser block (`0x004F9038..0x004F9265`): a house
/// no human controls, whose HouseType is not `MultiplayPassive=`, on every
/// eighth (signed) frame, by its production mode (`+0x1E4`):
/// - mode 0, and every mode in a campaign: the building choice, then the
///   Unit, Infantry and Aircraft choosers (`sim::ai_unit_choice`);
/// - mode 1: the building choice, then the three unit choosers unless it
///   holds a choice some factory of the house can build (`FindFactory`,
///   `vt+0x94`, with all three flags: [`find_factory`]);
/// - mode 2: the Unit chooser, then the Infantry and Aircraft choosers
///   unless the Unit choice is the house's harvester (the first `[General]
///   HarvesterUnit=` its country owns, `0x004F90F7..0x004F9194`); then the
///   building choice when all three choices are -1 or a chosen type has no
///   such factory (`0x004F91A4..0x004F9242`);
/// - other modes: nothing.
///
/// Original RA2 runs the block on every frame: `HouseClass::AI @
/// 0x004E4110` reaches its choosers (`0x004E4C23..0x004E4DE9`) without
/// gamemd's frame test (`0x004F9074..0x004F9085`).
pub(crate) fn update_production_choices(
    playfield_bounds: Option<PlayfieldBounds>,
    playfield_size_height: Option<i32>,
    object_placement_scope_depth: u32,
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    teams: &dyn TeamRoster,
    houses: &mut Houses,
    zone_grid: Option<&ZoneGrid>,
    path_grid: Option<&PathGrid>,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    power_states: &PowerStates,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
) {
    let policy = session.rule_policy();
    let Some(house) = houses.get(&owner) else {
        return;
    };
    if house.is_controlled_by_human(policy)
        || crate::sim::cheats::house_is_effective_passive(houses, interner, rules, owner)
    {
        return;
    }
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let prod_speed = debug_tools.ai_doctrine().prod_speed;
    let bug_rush = debug_tools.ai_doctrine().build_mode.allows_dense_multi_factory();
    let fast_cadence =
        is_dynamic_ai && (bug_rush || prod_speed != crate::sim::ai_doctrine::AiProdSpeed::Normal1x);
    if !rules.ra2() {
        let house_count = houses.order().len();
        if fast_cadence {
            // Tier-staggered cadence: crisp enough to feed accelerated Construction Yards
            // without burning redundant per-frame base-plan scans when 3+ AIs run.
            let base_stagger = match prod_speed {
                crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 4,
                crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 4,
                crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 6,
                crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 4,
            };
            let stagger = if house_count > 16 {
                base_stagger + 2
            } else {
                base_stagger
            };
            let slot = houses.index_of(owner).unwrap_or(0) as i32;
            if ((session.binary_frame() as i32).wrapping_add(slot)) % stagger != 0 {
                return;
            }
        } else if (is_dynamic_ai && house_count >= 5) || house_count > 16 {
            // Massive-AI / dynamic-AI staggering: spread production decisions
            // evenly across frames instead of slamming all 8 AllyAIs on frame % 8 == 0,
            // while preserving native YR `binary_frame % 8 == 0` parity for regular AIs.
            let stagger = (house_count / 12).clamp(8, 16) as i32;
            let slot = houses.index_of(owner).unwrap_or(0) as i32;
            if ((session.binary_frame() as i32).wrapping_add(slot)) % stagger != 0 {
                return;
            }
        } else if !session.binary_frame().is_multiple_of(8) {
            return;
        }
    }
    // VERA: a Wasm module that claimed `Production` chooses instead
    // (RFC 0001 6i, `sim::ext_modules::claims`).
    if module_claims(
        &*houses,
        ext_modules,
        owner,
        vera20k_wasm_ext_abi::DOMAIN_PRODUCTION,
    ) {
        return;
    }
    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let choose_units = |entities: &EntityStore,
                        interner: &StringInterner,
                        type_tech_levels: &TypeTechLevels,
                        production: &ProductionState,
                        session: &ScenarioSession,
                        debug_tools: &DebugTools,
                        rng: &mut SimRng,
                        teams: &dyn TeamRoster,
                        houses: &mut Houses,
                        triggers: &TriggerRuntime,
                        ext_modules: &ExtModules,
                        kinds: &[UnitChoiceKind]| {
        for &kind in kinds {
            ai_unit_choice::choose(
                entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                &mut *rng,
                teams,
                &mut *houses,
                triggers,
                ext_modules,
                rules,
                owner,
                kind,
            );
            // NPSE 2.0 House::Update's C33AB0 wrapper (4F90F2/4F9252)
            // always asks land, then naval. Dynamic sandbox AIs also run the
            // independent naval channel under Ares/YR rules so shipyards never
            // starve behind war factories.
            if ai_unit_choice::split_naval_unit_choice(rules, debug_tools, owner)
                && kind == UnitChoiceKind::Unit
            {
                ai_unit_choice::choose(
                    entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    &mut *rng,
                    teams,
                    &mut *houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    UnitChoiceKind::NavalUnit,
                );
            }
        }
    };
    const ALL: [UnitChoiceKind; 3] = [
        UnitChoiceKind::Unit,
        UnitChoiceKind::Infantry,
        UnitChoiceKind::Aircraft,
    ];
    if house.commander_last_stand()
        || !house_has_live_building_yard(&substrate.entities, interner, &*houses, rules, owner)
    {
        if let Some(house) = houses.get_mut(&owner) {
            house.ai_production_mut().clear_building_choice();
        }
        choose_units(
            &substrate.entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            rng,
            teams,
            houses,
            triggers,
            ext_modules,
            &ALL,
        );
        return;
    }
    // A campaign runs mode 0's choices (`0x004F9099..0x004F90A1`).
    // Dynamic Helper/Warlord AI ALWAYS runs mode 0 (simultaneous relentless base expansion
    // + nonstop unit production) and never stalls construction in mode 1 or mode 2!
    let mode = if is_dynamic_ai || !session.rule_policy().uses_managed_ai_base() {
        0
    } else {
        house.ai_production().mode
    };
    match mode {
        0 => {
            choose_building(
                playfield_bounds,
                playfield_size_height,
                object_placement_scope_depth,
                substrate,
                interner,
                type_tech_levels,
                production,
                terrain_objects,
                session,
                debug_tools,
                rng,
                houses,
                zone_grid,
                path_grid,
                terrain,
                overlays,
                power_states,
                triggers,
                ext_modules,
                rules,
                owner,
                registry,
            );
            choose_units(
                &substrate.entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                rng,
                teams,
                houses,
                triggers,
                ext_modules,
                &ALL,
            );
        }
        1 => {
            choose_building(
                playfield_bounds,
                playfield_size_height,
                object_placement_scope_depth,
                substrate,
                interner,
                type_tech_levels,
                production,
                terrain_objects,
                session,
                debug_tools,
                rng,
                houses,
                zone_grid,
                path_grid,
                terrain,
                overlays,
                power_states,
                triggers,
                ext_modules,
                rules,
                owner,
                registry,
            );
            let choice = houses
                .get(&owner)
                .map_or(-1, |house| house.ai_production().building_choice);
            let buildable = rules.building_type_at(choice).is_some_and(|ty| {
                find_factory(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    &*houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    ty,
                    true,
                    true,
                    true,
                )
                .is_some()
            });
            if !buildable {
                choose_units(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    rng,
                    teams,
                    houses,
                    triggers,
                    ext_modules,
                    &ALL,
                );
            }
        }
        2 => {
            choose_units(
                &substrate.entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                rng,
                teams,
                houses,
                triggers,
                ext_modules,
                &[UnitChoiceKind::Unit],
            );
            if !unit_choice_is_harvester(interner, &*houses, rules, owner) {
                choose_units(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    rng,
                    teams,
                    houses,
                    triggers,
                    ext_modules,
                    &[UnitChoiceKind::Infantry, UnitChoiceKind::Aircraft],
                );
            }
            let Some(choices) = houses.get(&owner).map(|house| house.ai_unit_choices()) else {
                return;
            };
            let none_chosen = ALL.iter().all(|&kind| choices.get(kind) == -1);
            let unbuildable = ALL.iter().any(|&kind| {
                let index = choices.get(kind);
                index != -1
                    && !rules
                        .type_array_at(kind.category(), index)
                        .is_some_and(|ty| {
                            find_factory(
                                &substrate.entities,
                                interner,
                                type_tech_levels,
                                production,
                                session,
                                debug_tools,
                                &*houses,
                                triggers,
                                ext_modules,
                                rules,
                                owner,
                                ty,
                                true,
                                true,
                                true,
                            )
                            .is_some()
                        })
            });
            if none_chosen || unbuildable {
                choose_building(
                    playfield_bounds,
                    playfield_size_height,
                    object_placement_scope_depth,
                    substrate,
                    interner,
                    type_tech_levels,
                    production,
                    terrain_objects,
                    session,
                    debug_tools,
                    rng,
                    houses,
                    zone_grid,
                    path_grid,
                    terrain,
                    overlays,
                    power_states,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    registry,
                );
            }
        }
        _ => {}
    }
}

/// Whether the house's Unit choice is its first owner-compatible `[General]
/// HarvesterUnit=` type (`0x004F90F7..0x004F9194`, the type's array index
/// `+0xDF8`).
fn unit_choice_is_harvester(
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let country_bit = rules.country_owner_mask(interner.resolve(house.house_type_id()));
    crate::sim::ai_buildable::first_owner_compatible_harvester(rules, country_bit)
        .and_then(|harvester| rules.type_array_index(ObjectCategory::Vehicle, &harvester.id))
        .is_some_and(|index| index == house.ai_unit_choices().get(UnitChoiceKind::Unit))
}

/// VERA: the next concrete node a computer keeps behind its current building
/// when `[General] BuildingProductionQueue=` is on. The plan node stays open;
/// only its type joins the AI tail, which
/// [`HouseAiProduction::advance_building_choice`] promotes after the current
/// building leaves the yard.
/// Whether `ty` is a true terminal strategic/tactical superweapon building
/// rather than a tech lab, airfield, factory, or `PowersUpBuilding=` plug that
/// merely attaches a minor Ares support power (`DisableableFromShell=no`).
pub(crate) fn is_superweapon_building(
    rules: &RuleSet,
    type_tech_levels: &TypeTechLevels,
    ty: &ObjectType,
) -> bool {
    crate::sim::ai_buildable::is_terminal_superweapon_building(rules, ty, type_tech_levels.get(ty))
}

/// Whether `owner` currently owns at least one living, non-limbo, non-dying
/// Construction Yard or `Factory=BuildingType` structure capable of producing
/// buildings.
pub(crate) fn house_has_live_building_yard(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let const_order = house.build_const_order();
    entities
        .owned_ids(owner, EntityCategory::Structure)
        .iter()
        .copied()
        .any(|id| {
            let Some(entity) = entities.get(id) else {
                return false;
            };
            if !entity.lifecycle.object_alive()
                || entity.lifecycle.in_limbo()
                || entity.death.is_dying()
                || entity.health.current() <= 0
            {
                return false;
            }
            if const_order.contains(&id) || entity.seldom.type_facts.build_const_eligible() {
                return true;
            }
            interner.object_type(entity.type_ref(), rules).is_some_and(|ty| {
                ty.construction_yard
                    || ty.build_const_eligible()
                    || ty.factory_type() == Some(FactoryType::BuildingType)
            })
        })
}

/// Ranked superweapon buildings for side `side` that `country` may own,
/// discovered purely by `(TechLevel, Cost, RechargeTime)` descending rank.
fn faction_ranked_superweapons<'r>(
    rules: &'r RuleSet,
    type_tech_levels: &TypeTechLevels,
    house_tech_level: i32,
    country: &str,
    side: i32,
) -> impl Iterator<Item = &'r ObjectType> {
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
    let ranked = crate::sim::ai_buildable::rank_faction_superweapon_buildings(
        rules,
        |ty| type_tech_levels.get(ty),
        house_tech_level,
        country_masks,
        side,
        true,
    );
    ranked
        .into_iter()
        .filter_map(move |idx| rules.building_type_at(idx))
}

/// Single-player Enemy Superweapon Mutation (`enemy_sw_mutation`): a mutated
/// enemy AI house that has reached T3 but whose (often fixed campaign)
/// `BasePlan` lacks its faction's primary superweapon gets one planned, at the
/// first node not standing. `None` when the mutation is off, the house's
/// superweapons are disabled (`sw_enemy_rate == 0`), it lacks T3, already owns
/// or plans one, or its faction has none.
fn enemy_sw_mutation_injection(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
) -> Option<(usize, i32)> {
    if !session.game_options().super_weapons
        || !crate::sim::cheats::trainer_enemy_sw_mutation_for(
            session,
            debug_tools,
            houses,
            interner,
            rules,
            owner,
        )
        || crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner)
    {
        return None;
    }
    let house = houses.get(&owner)?;
    if !crate::sim::armory::house_owns_t3_tech(&substrate.entities, interner, rules, house) {
        return None;
    }
    let country = interner.resolve(house.house_type_id());
    let sw = faction_ranked_superweapons(
        rules,
        type_tech_levels,
        house.tech_level(),
        country,
        house.side_index(),
    )
    .find(|sw| {
        sw.building_upgrade().host().is_none()
            && crate::sim::production::owns_prerequisites(
                &substrate.entities,
                interner,
                rules,
                house,
                sw,
            )
            && (!rules.ares_form()
                || !sw
                    .techno_combat()
                    .prerequisites()
                    .negatives()
                    .iter()
                    .any(|&entry| {
                        house_owns_prereq_entry_for_building(interner, rules, house, entry)
                    }))
    })?;
    let index = sw.base_plan_type_index;
    let nodes = house.base_plan().nodes();
    if nodes.iter().any(|node| node.type_or_control == index) {
        return None;
    }
    let already_owned = substrate
        .entities
        .owned_ids(owner, EntityCategory::Structure)
        .iter()
        .filter_map(|&id| substrate.entities.get(id))
        .any(|b| {
            b.is_alive()
                && interner
                    .resolve(b.type_ref())
                    .eq_ignore_ascii_case(&sw.id)
        });
    if already_owned {
        return None;
    }
    let stands =
        |node: &BasePlanNode| node_satisfied(substrate, overlays, rules, owner, node, registry);
    let at = nodes
        .iter()
        .position(|node| !stands(node))
        .unwrap_or(nodes.len())
        .max(1)
        .min(nodes.len());
    Some((at, index))
}

#[allow(clippy::too_many_arguments)]
fn queue_next_planned_building(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
    sw_disabled: bool,
    dyn_preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    tech_allowed: impl Fn(&ObjectType) -> bool,
    disallowed_for_dynamic_ai: impl Fn(&ObjectType) -> bool,
) {
    if let Some(house) = houses.get_mut(&owner) {
        house.prune_ai_building_queue();
    }
    let Some(house) = houses.get(&owner) else {
        return;
    };
    let current = house.ai_production().building_choice;
    let queued = house.ai_production().queued_buildings();
    let naval_allowed = house.ai_production().naval_allowed;
    let candidate = house
        .base_plan()
        .nodes()
        .iter()
        .find(|node| {
            node.type_or_control >= 0
                && !node.filled
                && node.type_or_control != current
                && !queued.contains(&node.type_or_control)
                && !node_satisfied(substrate, overlays, rules, owner, node, registry)
                && rules
                    .building_type_at(node.type_or_control)
                    .is_some_and(|ty| {
                        (naval_allowed || !ty.naval)
                            && tech_allowed(ty)
                            && !disallowed_for_dynamic_ai(ty)
                            && !crate::sim::ai_base_defense::dynamic_ai_bypass_anchor_building_cap(
                                debug_tools,
                                dyn_preset,
                                ty,
                            )
                            .is_some_and(|cap| {
                                crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
                                    interner, production, houses, rules, owner, dyn_preset, ty,
                                ) >= cap as i32
                            })
                            && !(sw_disabled
                                && is_superweapon_building(rules, type_tech_levels, ty))
                    })
        })
        .map(|node| node.type_or_control);
    let Some(type_index) = candidate else {
        return;
    };
    if let Some(house) = houses.get_mut(&owner) {
        house.ai_production_mut().push_queued_building(type_index);
    }
}

/// Promote or insert 1–3 early base defenses (right after War Factory + Refinery,
/// Radar, and Tech Lab) so commander and dynamic AIs establish early perimeter and
/// anti-air protection instead of starving `-1` defense nodes until the end of the plan.
#[allow(clippy::too_many_arguments)]
fn interleave_early_base_defense(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    overlays: Option<&OverlayGrid>,
    power_states: &PowerStates,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
) {
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let Some(house) = houses.get(&owner) else {
        return;
    };
    if !is_dynamic_ai && !house.plays_commander() {
        return;
    }
    let dyn_preset = crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
        debug_tools, &*houses, rules, owner,
    );
    if dyn_preset.is_some_and(|p| p.ext.defense_after_production) {
        return;
    }
    let has_defense_types = !rules.base_defense_types(house.side_index()).is_empty()
        || dyn_preset.is_some_and(|p| !p.ext.defense_queue.is_empty());
    if !has_defense_types
        || house.economy().available_money() < 600
        || power_states
            .get(&owner)
            .is_some_and(crate::sim::power_system::PowerState::has_low_power)
        || defer_new_defenses(substrate, house, rules, owner, session.binary_frame())
    {
        return;
    }

    let mut has_barracks = dyn_preset.is_some_and(|p| p.ext.factory_caps.barracks == Some(0));
    let mut has_war_factory = false;
    let mut has_refinery = false;
    let mut has_radar = false;
    let mut has_tech = false;
    let mut live_defenses = 0usize;
    for &bid in substrate.entities.owned_ids(owner, EntityCategory::Structure) {
        let Some(e) = substrate.entities.get(bid) else {
            continue;
        };
        if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
            continue;
        }
        let Some(ty) = interner.object_type(e.type_ref(), rules) else {
            continue;
        };
        if ty.factory_type() == Some(FactoryType::InfantryType) && !ty.is_base_defense {
            has_barracks = true;
        }
        if ty.factory_type() == Some(FactoryType::UnitType) && !ty.naval {
            has_war_factory = true;
        }
        if crate::sim::commander_bridge::is_refinery(rules, ty) {
            has_refinery = true;
        }
        if rules
            .build_radar_types
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&ty.id))
        {
            has_radar = true;
        }
        if rules
            .build_tech_types
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&ty.id))
        {
            has_tech = true;
        }
        if ty.is_base_defense && crate::sim::ai_base_defense::is_offensive_defense(ty, rules) {
            live_defenses += 1;
        }
    }
    if !has_war_factory || !has_refinery || !has_barracks {
        return;
    }
    let player_rules = house.commander_uses_player_rules(session.rule_policy());
    let defense_is_buildable = |ty: &ObjectType| -> bool {
        if (is_dynamic_ai && is_disallowed_one_shot_defense(dyn_preset, ty))
            || dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
        {
            return false;
        }
        if (player_rules || is_dynamic_ai)
            && !base_plan_tech_allowed(type_tech_levels, dyn_preset, rules, ty)
        {
            return false;
        }
        crate::sim::production::can_build(
            &substrate.entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            &*houses,
            triggers,
            ext_modules,
            rules,
            owner,
            ty,
            false,
            false,
        ) == crate::sim::production::CanBuild::Yes
            && crate::sim::production::owns_prerequisites(
                &substrate.entities,
                interner,
                rules,
                house,
                ty,
            )
    };
    let any_buildable_defense = rules
        .base_defense_types(house.side_index())
        .iter()
        .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
        .any(&defense_is_buildable)
        || dyn_preset.is_some_and(|p| {
            p.ext
                .defense_queue
                .iter()
                .filter(|item| item.weight > 0)
                .filter_map(|item| rules.object_in_category(ObjectCategory::Building, item.type_id))
                .any(&defense_is_buildable)
        });
    if !any_buildable_defense {
        return;
    }
    if !has_radar {
        has_radar = crate::sim::armory::house_owns_t2_tech(&substrate.entities, interner, rules, house);
    }
    if !has_tech {
        has_tech = crate::sim::armory::house_owns_t3_tech(&substrate.entities, interner, rules, house);
    }
    let milestone = 1usize + usize::from(has_radar) + usize::from(has_tech);
    if live_defenses >= milestone {
        return;
    }

    let nodes = house.base_plan().nodes();
    let nodes_len = nodes.len();
    let stands =
        |node: &BasePlanNode| node_satisfied(substrate, overlays, rules, owner, node, registry);
    let Some(first_unsat) = nodes.iter().position(|n| !stands(n)) else {
        if is_dynamic_ai
            && nodes_len < 64
            && let Some(house) = houses.get_mut(&owner)
        {
            house.base_plan_mut().insert(
                nodes_len,
                BasePlanNode {
                    type_or_control: -1,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            );
        }
        return;
    };

    // Never preempt an unsatisfied core opening building (ConYard, Power, Refinery,
    // first Barracks, first War Factory, or building upgrade plug).
    let is_opening_core = |node: &BasePlanNode| -> bool {
        let Some(ty) = rules.building_type_at(node.type_or_control) else {
            return false;
        };
        ty.construction_yard
            || ty.power > 0
            || ty.building_upgrade().host().is_some()
            || crate::sim::commander_bridge::is_refinery(rules, ty)
            || (!has_barracks && ty.factory_type() == Some(FactoryType::InfantryType))
            || (!has_war_factory
                && ty.factory_type() == Some(FactoryType::UnitType)
                && !ty.naval)
    };
    if is_opening_core(&nodes[first_unsat]) {
        return;
    }
    // Check if an unsatisfied defense node is already at `first_unsat`.
    let is_defense_node = |node: &BasePlanNode| -> bool {
        node.type_or_control == -1
            || rules
                .building_type_at(node.type_or_control)
                .is_some_and(|t| t.is_base_defense)
    };
    if is_defense_node(&nodes[first_unsat]) {
        return;
    }

    let later_def_pos = nodes
        .iter()
        .enumerate()
        .skip(first_unsat + 1)
        .find(|(_, n)| !stands(n) && n.type_or_control == -1)
        .map(|(i, _)| i);
    let insert_at = first_unsat.max(1);
    if let Some(pos) = later_def_pos {
        if let Some(house) = houses.get_mut(&owner) {
            house.base_plan_mut().move_ahead(pos, insert_at);
        }
    } else if is_dynamic_ai
        && nodes_len < 64
        && let Some(house) = houses.get_mut(&owner)
    {
        house.base_plan_mut().insert(
            insert_at,
            BasePlanNode {
                type_or_control: -1,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        );
    }
}

/// `HouseClass::AI_Choose_Building @ 0x004FE3E0`.
pub(crate) fn choose_building(
    playfield_bounds: Option<PlayfieldBounds>,
    playfield_size_height: Option<i32>,
    object_placement_scope_depth: u32,
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &mut Houses,
    zone_grid: Option<&ZoneGrid>,
    path_grid: Option<&PathGrid>,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    power_states: &PowerStates,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
) {
    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    crate::sim::ai_base_defense::rebind_converted_dynamic_ai_nodes(substrate, houses, debug_tools, owner);
    if !house_has_live_building_yard(&substrate.entities, interner, &*houses, rules, owner) {
        if let Some(house) = houses.get_mut(&owner) {
            house.ai_production_mut().clear_building_choice();
        }
        return;
    }
    let Some(house) = houses.get(&owner) else {
        return;
    };
    let player_rules = house.commander_uses_player_rules(session.rule_policy());
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let dyn_preset = dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner);
    let tech_allowed = |ty: &ObjectType| {
        !(player_rules || is_dynamic_ai)
            || base_plan_tech_allowed(type_tech_levels, dyn_preset, rules, ty)
    };
    let sw_disabled =
        crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, &*houses, owner);
    let campaign_quant_econ = crate::sim::cheats::trainer_uses_campaign_quantitative_economy(
        debug_tools,
        session,
        owner,
    );
    let has_live_or_building_refinery = campaign_quant_econ
        && house_has_live_or_building_refinery(
            &substrate.entities,
            interner,
            production,
            &*houses,
            rules,
            owner,
        );
    let disallowed_for_dynamic_ai = |ty: &ObjectType| {
        is_dynamic_ai
            && crate::sim::ai_base_defense::is_dynamic_ai_disallowed_plan_building(
                rules,
                dyn_preset,
                ty,
                campaign_quant_econ,
                has_live_or_building_refinery,
            )
    };
    // `0x004FE3E9..0x004FE416`: a choice already waits, the house has no
    // Construction Yard (`+0x60`, the ConYards count), or no node is open.
    if house.ai_production().building_choice != -1 {
        // VERA: with `BuildingProductionQueue=`, keep the base planner
        // running behind the current choice. Stock still waits for the
        // yard's factory before choosing another node.
        if rules.general.building_production_queue && !player_rules {
            queue_next_planned_building(
                substrate,
                interner,
                type_tech_levels,
                production,
                debug_tools,
                houses,
                overlays,
                rules,
                owner,
                registry,
                sw_disabled,
                dyn_preset,
                tech_allowed,
                disallowed_for_dynamic_ai,
            );
        }
        return;
    }
    if house.build_const_order().is_empty()
        && !house_has_live_building_yard(&substrate.entities, interner, &*houses, rules, owner)
    {
        return;
    }
    let naval_allowed = house.ai_production().naval_allowed;
    let preset_tech_chain = crate::sim::ai_base_defense::sync_dynamic_ai_preset_base_plan(
        substrate,
        interner,
        type_tech_levels,
        debug_tools,
        houses,
        terrain,
        overlays,
        rules,
        owner,
        registry,
        sw_disabled,
        campaign_quant_econ,
        has_live_or_building_refinery,
    );
    let defers_defense = crate::sim::ai_base_defense::dynamic_ai_defers_defense_until_production_ready(
        &substrate.entities,
        interner,
        debug_tools,
        &*houses,
        terrain,
        rules,
        owner,
        preset_tech_chain.as_deref(),
    );
    if !defers_defense {
        interleave_early_base_defense(
            substrate,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            overlays,
            power_states,
            triggers,
            ext_modules,
            rules,
            owner,
            registry,
        );
    }
    // VERA improvement: a VERA AI house with money to spare plans another war
    // factory as its next building ([`vera_extra_factory`]).
    if let Some((at, factory)) = vera_extra_factory(
        substrate,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        &*houses,
        overlays,
        triggers,
        ext_modules,
        rules,
        owner,
        registry,
    ) && rules.building_type_at(factory).is_some_and(tech_allowed)
    {
        if let Some(house) = houses.get_mut(&owner) {
            house.base_plan_mut().insert(
                at,
                BasePlanNode {
                    type_or_control: factory,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            );
        }
        return;
    }
    // Dynamic Helper/Warlord AI: hyper-expansion engine (up to 16-20x War Factories,
    // 10x Barracks, 8x Airfields, 12x Primary Superweapons + 4x Secondary SW).
    // Falls straight through to `find_node` on the SAME frame so zero ticks are wasted!
    if let Some((at, factory)) = dynamic_ai_crazy_expansion(
        substrate, interner, type_tech_levels, production, session, debug_tools, &*houses,
        terrain, overlays, triggers, ext_modules, rules, owner, registry, defers_defense,
    ) {
        crate::sim::ai_base_defense::insert_or_promote_dynamic_ai_plan_node(
            substrate, interner, type_tech_levels, houses, overlays, rules, owner, registry, at,
            factory,
        );
    }
    // Enemy Superweapon Mutation: a T3 mutated enemy whose plan lacks its
    // faction superweapon gets one planned (still gated by can_build).
    if let Some((at, sw_index)) = enemy_sw_mutation_injection(
        substrate,
        interner,
        type_tech_levels,
        session,
        debug_tools,
        &*houses,
        overlays,
        rules,
        owner,
        registry,
    ) && rules.building_type_at(sw_index).is_some_and(|sw| {
        tech_allowed(sw) && [false, true].into_iter().all(|skip_tech| {
            crate::sim::production::can_build(
                &substrate.entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                &*houses,
                triggers,
                ext_modules,
                rules,
                owner,
                sw,
                skip_tech,
                false,
            ) == crate::sim::production::CanBuild::Yes
        })
    }) && let Some(house) = houses.get_mut(&owner)
    {
        house.base_plan_mut().insert(
            at,
            BasePlanNode {
                type_or_control: sw_index,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        );
    }
    crate::sim::ai_base_defense::splice_ready_building_upgrade(
        substrate,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        overlays,
        triggers,
        ext_modules,
        rules,
        owner,
        registry,
        player_rules,
        dyn_preset,
        preset_tech_chain.as_deref(),
    );
    let Some(mut index) = find_node(
        substrate,
        session,
        &mut *houses,
        overlays,
        rules,
        owner,
        -1,
        registry,
    ) else {
        return;
    };
    // `0x004FE41C..0x004FE4A4`: a naval node while naval building is off is
    // removed, and the lookup runs once more. For player rules and dynamic AI, strip
    // dead `TechLevel < 0` AI-only clones that `player_factory_for_new_order`
    // can never build so they never clog `open`.
    let node_is_dead = |houses: &Houses, idx: usize| -> bool {
        let node_type = plan_node(houses, owner, idx).type_or_control;
        rules.building_type_at(node_type).is_some_and(|ty| {
            (!naval_allowed && ty.naval)
                || disallowed_for_dynamic_ai(ty)
                || !tech_allowed(ty)
        })
    };
    for _ in 0..8 {
        if !node_is_dead(&*houses, index) {
            break;
        }
        remove_node(&mut *houses, owner, index);
        let Some(next) = find_node(
            substrate,
            session,
            &mut *houses,
            overlays,
            rules,
            owner,
            -1,
            registry,
        ) else {
            return;
        };
        index = next;
    }
    // If all 8 removals were consumed and the next node is STILL dead/forbidden
    // (e.g. a 9th consecutive naval node on a dry map), stop cleanly this tick
    // rather than letting an ineligible node fall through into `building_choice`.
    if node_is_dead(&*houses, index) {
        return;
    }
    let is_deferred_def = |n: &BasePlanNode| -> bool {
        n.type_or_control == -1
            || rules.building_type_at(n.type_or_control).is_some_and(|t| {
                t.building_upgrade().host().is_none()
                    && (t.is_base_defense
                        || dyn_preset.is_some_and(|p| {
                            p.ext
                                .defense_queue
                                .iter()
                                .any(|i| i.type_id.eq_ignore_ascii_case(&t.id))
                        }))
            })
    };
    if defers_defense {
        if is_deferred_def(&plan_node(&*houses, owner, index)) {
            let alt_non_def = houses.get(&owner).and_then(|house| {
                house
                    .base_plan()
                    .nodes()
                    .iter()
                    .enumerate()
                    .find(|(_, n)| {
                        let forbid_yard_node = rules.phobos()
                            && rules.general.ai_forbid_con_yard
                            && n.filled
                            && rules
                                .building_type_at(n.type_or_control)
                                .is_some_and(|t| t.construction_yard);
                        n.type_or_control >= 0
                            && !forbid_yard_node
                            && !is_deferred_def(n)
                            && (naval_allowed
                                || !rules
                                    .building_type_at(n.type_or_control)
                                    .is_some_and(|t| t.naval))
                            && !node_satisfied_with_interner(
                                substrate,
                                overlays,
                                rules,
                                owner,
                                n,
                                registry,
                                Some(interner),
                            )
                    })
                    .map(|(i, _)| i)
            });
            if let Some(alt_idx) = alt_non_def {
                index = alt_idx;
            } else {
                return;
            }
        }
    }
    let mut node = plan_node(&*houses, owner, index);
    // Original ChooseBuilding4FE4B0..4FE518 removes the control, calls
    // ScanBasePerimeter5082C0 and returns. New nodes wait for a later choice.
    if node.type_or_control == -3 {
        remove_node(&mut *houses, owner, index);
        scan_base_perimeter(
            playfield_bounds,
            &substrate.occupancy,
            interner,
            terrain_objects,
            session,
            debug_tools,
            &mut *houses,
            terrain,
            overlays,
            rules,
            owner,
            tech_allowed,
        );
        return;
    }
    let wall_tower = rules.building_type_at(node.type_or_control).filter(|ty| {
        rules
            .general
            .building_types
            .wall_tower
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(&ty.id))
    });
    if node.type_or_control == -1 || (wall_tower.is_some() && node.packed_cell == 0) {
        // `0x004FE58C..0x004FE5B8`: below the difficulty's
        // `AIPickWallDefensePercent=` the house first tries walls; when they
        // go in, the node (found again by value) goes.
        let draw = rng.next_range_i32_inclusive(0, 99);
        let percent = houses.get(&owner).map_or(0, |house| {
            if house.commander_skips_walls(rules)
                || crate::sim::cheats::trainer_is_hyper_ai_house(debug_tools, owner)
            {
                0
            } else {
                house.difficulty_value(&rules.general.ai_pick_wall_defense_percent)
            }
        });
        if draw < percent
            && build_walls(interner, substrate, houses, rules, owner, index, tech_allowed)
        {
            if let Some(house) = houses.get_mut(&owner) {
                house.base_plan_mut().remove_equal(node);
            }
            return;
        }
        if !crate::sim::ai_base_defense::choose_next_production(
            playfield_bounds,
            playfield_size_height,
            object_placement_scope_depth,
            &substrate.occupancy,
            &substrate.raw_cell_occupation,
            &substrate.base_reservations,
            &substrate.entities,
            interner,
            type_tech_levels,
            terrain_objects,
            session,
            debug_tools,
            rng,
            houses,
            zone_grid,
            path_grid,
            terrain,
            overlays,
            rules,
            owner,
            index,
        ) {
            // `0x004FE640..0x004FE6D2`: a WallTower node goes first, then
            // the node at its index.
            if wall_tower.is_some() {
                remove_node(&mut *houses, owner, index);
                remove_node(&mut *houses, owner, index);
                return;
            }
            remove_node(&mut *houses, owner, index);
            if !player_rules && !is_dynamic_ai {
                return;
            }
            // Fall through to the next eligible non-defense node via `find_node`
            // (preserving `find_node`'s `!filled` / `node_may_replan` / ConYard guards)
            // so an unbuildable `-1` defense slot never freezes tech climbing.
            let Some(next_idx) = find_node(
                substrate,
                session,
                &mut *houses,
                overlays,
                rules,
                owner,
                -1,
                registry,
            ) else {
                return;
            };
            let next_node = plan_node(&*houses, owner, next_idx);
            if next_node.type_or_control < 0
                || (defers_defense && is_deferred_def(&next_node))
                || (!naval_allowed
                    && rules
                        .building_type_at(next_node.type_or_control)
                        .is_some_and(|t| t.naval))
            {
                return;
            }
            index = next_idx;
        }
        // `0x004FE6E1`: the node now holds the defense (or the WallTower its
        // cell) and takes the ordinary path.
        node = plan_node(&*houses, owner, index);
    }
    if node.type_or_control == -2 {
        return;
    }
    let mut splice_pass = 0u8;
    let (ty, is_periodic_sw_anchor) = loop {
        let Some(ty) = rules.building_type_at(node.type_or_control) else {
            return;
        };
        if !tech_allowed(ty) || disallowed_for_dynamic_ai(ty) {
            remove_node(&mut *houses, owner, index);
            return;
        }
        let is_periodic_sw_anchor = dyn_preset.is_some_and(|p| {
            p.ext.bypasses_build_limit(&ty.id)
                || p.ext.is_in_defense_queue(&ty.id)
                || p.ext
                    .building_periodic_spawns
                    .iter()
                    .any(|s| s.anchor_buildings.iter().any(|a| a.eq_ignore_ascii_case(&ty.id)))
                || p.ext
                    .airdrop_reinforcements
                    .iter()
                    .any(|a| a.anchor_buildings.iter().any(|b| b.eq_ignore_ascii_case(&ty.id)))
                || p.ext
                    .multi_gunship_spawns
                    .iter()
                    .any(|m| m.anchor_buildings.iter().any(|b| b.eq_ignore_ascii_case(&ty.id)))
                || p.ext
                    .unmanned_hijack_events
                    .iter()
                    .any(|u| u.anchor_buildings.iter().any(|b| b.eq_ignore_ascii_case(&ty.id)))
        });
        // `友方AI超武: 禁用` / `敌方AI超武: 禁用` (`sw_ally_rate` / `sw_enemy_rate == 0`):
        // the house never starts a superweapon building. The node waits at the end
        // of the plan so re-enabling resumes it and the rest of the base proceeds.
        if sw_disabled
            && !is_periodic_sw_anchor
            && !preset_tech_chain
                .as_deref()
                .is_some_and(|c| c.contains(&ty.base_plan_type_index))
            && is_superweapon_building(rules, type_tech_levels, ty)
        {
            if let Some(house) = houses.get_mut(&owner) {
                house.base_plan_mut().move_to_end(index);
            }
            return;
        }
        // Defer a `PowersUpBuilding=` upgrade until an owned host has a free slot.
        if ty.building_upgrade().host().is_some()
            && find_upgrade_host_cell(substrate, interner, &*houses, rules, owner, ty).is_none()
        {
            if let Some(house) = houses.get_mut(&owner) {
                house.base_plan_mut().move_to_end(index);
            }
            return;
        }
        // Dynamic AI: cap non-damaging support aura buildings (`Damage=0` / `NeverUse=yes`)
        // at 2 living + in-production per house unless explicitly whitelisted/bypassed.
        let exempt_aura_cap = dyn_preset.is_some_and(|p| {
            p.ext.bypasses_build_limit(&ty.id)
                || p.ext
                    .defense_queue
                    .iter()
                    .any(|item| item.weight > 0 && item.type_id.eq_ignore_ascii_case(&ty.id))
        });
        if is_dynamic_ai
            && !exempt_aura_cap
            && crate::sim::ai_base_defense::is_support_aura_building(ty, rules)
            && houses.get(&owner).is_some_and(|house| {
                interner.get(&ty.id).is_some_and(|tid| {
                    house
                        .tracking()
                        .owned_count(EntityCategory::Structure, tid)
                        >= crate::sim::ai_base_defense::SUPPORT_AURA_BUILDING_CAP
                })
            })
        {
            if let Some(house) = houses.get_mut(&owner) {
                house.base_plan_mut().move_to_end(index);
            }
            return;
        }
        if splice_pass == 0
            && let Some(plant) = power_plant_to_splice(
                &substrate.entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                &mut *rng,
                &*houses,
                power_states,
                triggers,
                ext_modules,
                rules,
                owner,
                ty,
            )
            && rules.building_type_at(plant).is_some_and(tech_allowed)
        {
            // `0x004FE893..0x004FE943`: the plant takes the node's index, the
            // node and the rest shift up.
            if let Some(house) = houses.get_mut(&owner) {
                // A vetoed or capped plant stays in the plan for a later try.
                // Leave the drain building behind it so other work can proceed.
                let existing_plant_pos = house.base_plan().nodes().iter().position(|existing| {
                    existing.type_or_control == plant
                        && !node_satisfied(substrate, overlays, rules, owner, existing, registry)
                });
                if is_dynamic_ai && let Some(pos) = existing_plant_pos {
                    if pos > index {
                        house.base_plan_mut().move_ahead(pos, index);
                    } else {
                        house.base_plan_mut().move_to_end(index);
                        return;
                    }
                } else {
                    if player_rules && existing_plant_pos.is_some() {
                        house.base_plan_mut().move_to_end(index);
                        return;
                    }
                    // Prevent unbounded duplicate power-plant splicing for legacy AI houses when
                    // repeated placement failures leave multiple unsatisfied plant nodes in the plan.
                    if !is_dynamic_ai && !player_rules {
                        let unsatisfied_plants = house
                            .base_plan()
                            .nodes()
                            .iter()
                            .filter(|existing| {
                                existing.type_or_control == plant
                                    && !node_satisfied(
                                        substrate, overlays, rules, owner, existing, registry,
                                    )
                            })
                            .count();
                        if unsatisfied_plants >= 2 {
                            house.base_plan_mut().move_to_end(index);
                            return;
                        }
                    }
                    house.base_plan_mut().insert(
                        index,
                        BasePlanNode {
                            type_or_control: plant,
                            packed_cell: 0,
                            filled: false,
                            retry_count: 0,
                        },
                    );
                    if !is_dynamic_ai {
                        return;
                    }
                }
            } else {
                return;
            }
            // Dynamic AI re-runs every guard above on the spliced `plant` immediately so it
            // commits on the same tick without bypassing `forbids_building`/`sw_disabled`/host.
            node = plan_node(&*houses, owner, index);
            splice_pass = 1;
            continue;
        }
        break (ty, is_periodic_sw_anchor);
    };
    // `0x004FEA3C..0x004FEA42`.
    if player_rules
        && crate::sim::production::player_factory_for_new_order(
            &substrate.entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            ty,
        )
        .is_none()
    {
        // Keep the node for a later tech unlock or a restored yard; let
        // another currently legal building run ahead of it.
        houses
            .get_mut(&owner)
            .expect("choosing house")
            .base_plan_mut()
            .move_to_end(index);
        return;
    }
    // Dynamic AI rule-integrity guard: even when `!player_rules` (e.g. campaign),
    // never allow cross-subfaction, `AILock`, or `TechLevel=-1` (non-ConYard) buildings;
    // in Conservative mode (`!is_bug_rush`), also enforce prerequisites and `BuildLimit`.
    if !player_rules && crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        let is_bug_rush = debug_tools
            .ai_doctrine()
            .build_mode
            .allows_dense_multi_factory();
        let blocked = houses.get(&owner).is_some_and(|house| {
            let country = interner.resolve(house.house_type_id());
            let country_masks =
                crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
            let has_ai_lock = rules
                .base_tech_manifest()
                .get(&ty.id)
                .is_some_and(|e| e.has_ai_lock);
            let cap_bypass = crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
                dyn_preset, rules, ty,
            );
            let cross = dyn_preset.is_some_and(|p| p.ext.cross_subfaction);
            let tl = if cap_bypass {
                rules
                    .base_tech_manifest()
                    .get(&ty.id)
                    .map_or(ty.tech_level, |e| e.tech_level)
                    .clamp(1, 12)
            } else {
                type_tech_levels.get(ty)
            };
            let allowed = if cap_bypass {
                true
            } else if cross {
                !crate::sim::ai_buildable::building_requires_foreign_con_yard(
                    rules,
                    ty,
                    country,
                    country_masks,
                    house.side_index(),
                    true,
                ) && crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                    ty,
                    country,
                    house.side_index(),
                    !sw_disabled || is_periodic_sw_anchor,
                    rules,
                )
            } else {
                crate::sim::ai_buildable::candidate_allowed(
                    ty,
                    country_masks,
                    house.side_index(),
                    !sw_disabled || is_periodic_sw_anchor,
                    rules,
                )
            };
            let forbidden_type = has_ai_lock
                || dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
                || (tl < 0 && !ty.construction_yard && !ty.is_base_defense)
                || !allowed;
            if forbidden_type {
                return true;
            }
            let is_terminal_sw = is_superweapon_building(rules, type_tech_levels, ty);
            let sw_multi_bypass = crate::sim::ai_base_defense::dynamic_ai_allows_multi_superweapon_bypass(
                interner, session, debug_tools, houses, rules, type_tech_levels, owner, ty,
            );
            let enforce_limit = !is_bug_rush
                || sw_multi_bypass
                || crate::sim::ai_base_defense::dynamic_ai_bypass_anchor_building_cap(
                    debug_tools,
                    dyn_preset,
                    ty,
                )
                .is_some()
                || (dyn_preset.is_some_and(|p| !p.ext.is_empty())
                    && !dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id)));
            if !is_bug_rush || enforce_limit || is_terminal_sw {
                let prereqs_ok = (is_bug_rush && !is_terminal_sw)
                    || crate::sim::production::owns_prerequisites(
                        &substrate.entities,
                        interner,
                        rules,
                        house,
                        ty,
                    );
                let limit_ok = !enforce_limit
                    || crate::sim::production::can_build(
                        &substrate.entities,
                        interner,
                        type_tech_levels,
                        production,
                        session,
                        debug_tools,
                        &*houses,
                        triggers,
                        ext_modules,
                        rules,
                        owner,
                        ty,
                        true,
                        false,
                    ) == crate::sim::production::CanBuild::Yes;
                return !prereqs_ok || !limit_ok;
            }
            false
        });
        if blocked {
            if let Some(house) = houses.get_mut(&owner) {
                house.base_plan_mut().move_to_end(index);
            }
            return;
        }
    }
    if let Some(house) = houses.get_mut(&owner) {
        house.ai_production_mut().building_choice = node.type_or_control;
    }
}

/// VERA improvement (docs/en/vera-ai.md): the war factory a house that plays
/// VERA AI plans as its next building, and the plan index it goes in at (the
/// first node not standing, after node 0, the Construction Yard's, and after
/// the war factories it plans). Each war
/// factory accelerates the house's vehicle production (`MultipleFactory=`).
/// Legacy computers can also run their factories in parallel. Money the
/// house cannot spend turns into units, as much as the map and the match give
/// it. It plans one while it holds `ExtraFactoryCredits=`, every war factory
/// in its plan stands, the plan holds fewer than `WarFactoryCounts=`, and it
/// may build one now. A computer house's CanBuild asks neither prerequisites
/// nor build limits, so this asks them itself, with CanBuild's own limit route
/// and, for legacy computers, Factory_AI's NPatch limit: a planned building the house may not build
/// stops its base building. One that finds no site waits at the end of the
/// plan ([`forget_failed_site`]). A destroyed war factory keeps its node and
/// is built again, as any planned building is.
fn vera_extra_factory(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    overlays: Option<&OverlayGrid>,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
) -> Option<(usize, i32)> {
    use crate::sim::production::{
        CanBuild, can_build, npatch_ai_limit_reached, owns_prerequisites,
    };
    let house = houses.get(&owner)?;
    if crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner)
        .is_some_and(|p| p.ext.factory_caps != crate::sim::ai_doctrine::AiFactoryCaps::EMPTY)
    {
        return None;
    }
    let ai_rules = house.ai_rules(rules);
    let credits = house.difficulty_value(ai_rules.vera_extra_factory_credits()?);
    let most = house.difficulty_value(ai_rules.vera_war_factory_counts()?);
    if house.economy().available_money() < credits {
        return None;
    }
    let sw_allowed = session.game_options().super_weapons
        && !crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner);
    let factory = crate::sim::ai_buildable::first_buildable_from_array(
        rules,
        &rules.build_weapons_types,
        interner.resolve(house.house_type_id()),
        house.side_index(),
        sw_allowed,
    )?;
    let nodes = house.base_plan().nodes();
    let stands =
        |node: &BasePlanNode| node_satisfied(substrate, overlays, rules, owner, node, registry);
    // For dynamically spawned AI houses, let the house finish its first Radar (T2) and
    // Battle Lab / Tech Center (T3) before splicing extra War Factories #2+ in front of them.
    if crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        let pending_tech = nodes.iter().any(|node| {
            node.retry_count < 3
                && !stands(node)
                && rules.building_type_at(node.type_or_control).is_some_and(|ty| {
                    rules
                        .build_radar_types
                        .iter()
                        .chain(rules.build_tech_types.iter())
                        .any(|id| id.eq_ignore_ascii_case(&ty.id))
                })
        });
        if pending_tech {
            return None;
        }
    }
    let planned = || {
        nodes
            .iter()
            .filter(|node| node.type_or_control == factory.base_plan_type_index)
    };
    let count = planned().count() as i32;
    if count == 0 || count >= most || !planned().all(|node| stands(node)) {
        return None;
    }
    // Without `skip_tech` CanBuild asks the technology and country gates and
    // answers a computer house Yes there; with it, only the build limit.
    let may_build = |skip_tech| {
        can_build(
            &substrate.entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            factory,
            skip_tech,
            false,
        ) == CanBuild::Yes
    };
    if !may_build(false)
        || !may_build(true)
        || !house.commander_uses_player_rules(session.rule_policy())
            && npatch_ai_limit_reached(interner, houses, rules, owner, factory)
        || !owns_prerequisites(&substrate.entities, interner, rules, house, factory)
    {
        return None;
    }
    // At the first node not standing, but after the war factories it plans,
    // so one that finds no site is known as the extra one
    // ([`vera_extra_factory_node`]) and waits at the end of the plan.
    let after_factories = planned_after(nodes, factory.base_plan_type_index);
    let at = nodes
        .iter()
        .position(|node| !stands(node))
        .unwrap_or(nodes.len())
        .max(1)
        .max(after_factories);
    Some((at, factory.base_plan_type_index))
}

/// Tier-aware industrial & superweapon expansion for dynamically spawned AIs:
/// - `Normal1x` ("标准困难电脑") + `Conservative`: disabled (standard Hard AI).
/// - `Fast2x` ("2倍生产速度"): after Radar + Tech Lab, expands up to 2 WF / 2 Rax / 2 Air / 1 SW.
/// - `Ultra4x` ("4倍生产速度"): after Radar + Tech Lab, expands up to 4 WF / 3 Rax / 2 Air / 2 SW.
/// - `Burst1000` ("Bug级建造") or `BugRush`: rapid rule-breaking expansion up to 6 WF / 4 Rax /
///   3 Air / 4 SW / 2 SecSW, strictly bounded at `<= 72` base-plan nodes to prevent lag.
#[allow(clippy::too_many_arguments)]
fn dynamic_ai_crazy_expansion(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&OverlayTypeRegistry>,
    defers_defense: bool,
) -> Option<(usize, i32)> {
    use crate::sim::production::{CanBuild, can_build, owns_prerequisites};

    if !crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        return None;
    }
    let doctrine = debug_tools.ai_doctrine();
    let preset =
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner);
    let has_ext_expansion = preset.is_some_and(|p| {
        p.ext.factory_caps != crate::sim::ai_doctrine::AiFactoryCaps::EMPTY
            || p.ext.defense_after_production
            || !p.ext.defense_queue.is_empty()
            || p.ext.defense_crawl
            || !p.ext.bypass_build_limit_types.is_empty()
            || !p.ext.multi_gunship_spawns.is_empty()
            || p.ext.max_primary_sw.is_some()
            || p.ext.max_secondary_sw.is_some()
    });
    let style = preset
        .map(|p| p.style)
        .unwrap_or(crate::sim::ai_doctrine::AiTacticalStyle::InfantryArmorCombined);
    let bug_rush = doctrine.build_mode.allows_dense_multi_factory();
    // Base tier caps; styles with explicit structural demands or configured `preset.ext`
    // expand across ALL 4 `AiProdSpeed` tiers (`1x`, `2x`, `4x`, `11x`)!
    let (base_wf, base_rax, base_air, mut max_nodes) =
        match doctrine.prod_speed.extra_factory_caps(bug_rush) {
            Some((wf, rax, air, _, _, nodes)) => (wf, rax, air, nodes),
            None => match style {
                crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush => (1, 1, 1, 52),
                crate::sim::ai_doctrine::AiTacticalStyle::MassAirAndFlyingArmor => (2, 1, 3, 52),
                crate::sim::ai_doctrine::AiTacticalStyle::NavalAirAmphibious => (1, 1, 3, 54),
                crate::sim::ai_doctrine::AiTacticalStyle::ArmorPlusFlyingInfantry
                | crate::sim::ai_doctrine::AiTacticalStyle::InfantryArmorCombined => {
                    if has_ext_expansion {
                        (1, 1, 1, 72)
                    } else {
                        (0, 0, 0, 56)
                    }
                }
            },
        };
    let (sw_c, sec_sw_cap) = crate::sim::ai_base_defense::dynamic_ai_superweapon_target_caps(
        debug_tools,
        houses,
        rules,
        owner,
    );
    if has_ext_expansion {
        max_nodes = max_nodes.max(96);
    }
    let house = houses.get(&owner)?;
    if house.economy().available_money() < 500 {
        return None;
    }
    let country = interner.resolve(house.house_type_id());
    let side = house.side_index();
    let nodes = house.base_plan().nodes();
    let sw_disabled =
        crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner);
    let at_node_cap = nodes.len() >= max_nodes;
    // Anti-lag hard cap on total base-plan growth (exempts missing first superweapons below).
    if at_node_cap && (sw_disabled || (sw_c == 0 && sec_sw_cap == 0)) {
        return None;
    }
    let stands =
        |node: &BasePlanNode| node_satisfied(substrate, overlays, rules, owner, node, registry);

    // Finish Radar (T2) and Battle Lab / Tech Center (T3) (plus any inferred `PowersUpBuilding=`
    // tech plug) before splicing extra factories, except `MassAirAndFlyingArmor` early airfields.
    let pending_core_tech = nodes.iter().any(|node| {
        node.retry_count < 3
            && !stands(node)
            && rules.building_type_at(node.type_or_control).is_some_and(|ty| {
                ty.building_upgrade().host().is_some()
                    || ty.building_upgrade().slots() > 0
                    || rules
                        .build_radar_types
                        .iter()
                        .chain(rules.build_tech_types.iter())
                        .any(|id| id.eq_ignore_ascii_case(&ty.id))
            })
    });

    let cross_subfaction = preset.is_some_and(|p| p.ext.cross_subfaction);
    let has_ext = preset.is_some_and(|p| !p.ext.is_empty());
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
    let is_legal_expansion_type = |ty: &ObjectType| -> bool {
        if preset.is_some_and(|p| p.ext.forbids_building(&ty.id)) {
            return false;
        }
        let cap_bypass =
            crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(preset, rules, ty);
        let tl = if cap_bypass {
            rules
                .base_tech_manifest()
                .get(&ty.id)
                .map_or(ty.tech_level, |e| e.tech_level)
                .clamp(1, 12)
        } else {
            type_tech_levels.get(ty)
        };
        let eff_house_tl = if cap_bypass {
            house.tech_level().max(12)
        } else {
            house.tech_level()
        };
        let has_ai_lock = rules
            .base_tech_manifest()
            .get(&ty.id)
            .is_some_and(|e| e.has_ai_lock);
        let allowed = if cap_bypass {
            true
        } else if cross_subfaction {
            !crate::sim::ai_buildable::building_requires_foreign_con_yard(
                rules,
                ty,
                country,
                country_masks,
                side,
                true,
            ) && crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                ty,
                country,
                side,
                !sw_disabled,
                rules,
            )
        } else {
            crate::sim::ai_buildable::candidate_allowed(
                ty,
                country_masks,
                side,
                !sw_disabled,
                rules,
            )
        };
        tl >= 0
            && tl <= eff_house_tl
            && !has_ai_lock
            && ty.building_upgrade().host().is_none()
            && allowed
    };
    let can_add_type = |ty: &ObjectType| -> bool {
        let has_anchor_cap = crate::sim::ai_base_defense::dynamic_ai_bypass_anchor_building_cap(
            debug_tools,
            preset,
            ty,
        )
        .is_some();
        let bypass_bl = (preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id))
            && !has_anchor_cap)
            || (!has_ext && bug_rush);
        is_legal_expansion_type(ty)
            && can_build(
                &substrate.entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                houses,
                triggers,
                ext_modules,
                rules,
                owner,
                ty,
                false,
                false,
            ) == CanBuild::Yes
            && (bypass_bl
                || can_build(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    ty,
                    true,
                    false,
                ) == CanBuild::Yes)
            && owns_prerequisites(&substrate.entities, interner, rules, house, ty)
    };

    // Resolve faction's key industrial & superweapon building indices.
    let war_factory = crate::sim::ai_buildable::first_buildable_from_array_for_side(
        rules,
        &rules.build_weapons_types,
        country,
        side,
        !sw_disabled,
        cross_subfaction,
    )
    .filter(|ty| !preset.is_some_and(|p| p.ext.forbids_building(&ty.id)));
    let barracks = crate::sim::ai_buildable::first_buildable_from_array_for_side(
        rules,
        &rules.build_barracks_types,
        country,
        side,
        !sw_disabled,
        cross_subfaction,
    )
    .filter(|ty| !preset.is_some_and(|p| p.ext.forbids_building(&ty.id)));
    let bldg_count = rules
        .type_array_ids(crate::rules::object_type::ObjectCategory::Building)
        .len();
    let airfield = (0..bldg_count)
        .filter_map(|i| rules.building_type_at(i as i32))
        .find(|ty| {
            ty.factory_type() == Some(crate::rules::object_type::FactoryType::AircraftType)
                && !ty.naval
                && !ty.is_base_defense
                && !preset.is_some_and(|p| p.ext.is_runway_type(&ty.id))
                && is_legal_expansion_type(ty)
                && can_add_type(ty)
        });
    let runway_building = preset.and_then(|p| {
        p.ext
            .factory_caps
            .runway_types
            .iter()
            .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
            .find(|ty| is_legal_expansion_type(ty) && can_add_type(ty))
    });
    let naval_yard = (house.ai_production().naval_allowed
        && (!has_ext || crate::sim::ai_base_defense::map_has_water_cells(terrain)))
        .then(|| {
            crate::sim::ai_buildable::first_buildable_from_array_for_side(
                rules,
                &rules.shipyard_types,
                country,
                side,
                !sw_disabled,
                cross_subfaction,
            )
            .filter(|ty| is_legal_expansion_type(ty) && can_add_type(ty))
            .or_else(|| {
                (0..bldg_count)
                    .filter_map(|i| rules.building_type_at(i as i32))
                    .find(|ty| {
                        ty.naval
                            && !ty.is_base_defense
                            && ty.factory_type()
                                == Some(crate::rules::object_type::FactoryType::UnitType)
                            && is_legal_expansion_type(ty)
                            && can_add_type(ty)
                    })
            })
        })
        .flatten();
    let ranked_sw = crate::sim::ai_buildable::rank_faction_superweapon_buildings_for_side(
        rules,
        |ty| type_tech_levels.get(ty),
        house.tech_level(),
        country,
        country_masks,
        side,
        !sw_disabled,
        cross_subfaction,
    );
    let mut eligible_ranked_sw = ranked_sw
        .iter()
        .copied()
        .filter_map(|idx| rules.building_type_at(idx))
        .filter(|ty| is_legal_expansion_type(ty));
    let superweapon = eligible_ranked_sw.next();
    let secondary_sw = eligible_ranked_sw.next();

    let defense_interleave_state = if defers_defense {
        None
    } else {
        let is_bunker = style == crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush
            || preset.is_some_and(|p| p.ext.defense_crawl || !p.ext.defense_queue.is_empty());
        let def_cap = if preset.is_some_and(|p| p.ext.defense_crawl || !p.ext.defense_queue.is_empty()) {
            36
        } else if is_bunker {
            match doctrine.prod_speed {
                crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 8,
                crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 14,
                crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 20,
                crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 26,
            }
        } else {
            match doctrine.prod_speed {
                crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 6,
                crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 10,
                crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 14,
                crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 18,
            }
        };
        let has_defs = !rules.base_defense_types(side).is_empty()
            || preset.is_some_and(|p| !p.ext.defense_queue.is_empty());
        if !has_defs {
            None
        } else {
            let mut def_standing = 0usize;
            let mut def_pending = 0usize;
            for n in nodes.iter() {
                if n.type_or_control == -1 {
                    def_pending += 1;
                } else if rules.building_type_at(n.type_or_control).is_some_and(|t| {
                    (t.is_base_defense && crate::sim::ai_base_defense::is_offensive_defense(t, rules))
                        || preset.is_some_and(|p| {
                            p.ext
                                .defense_queue
                                .iter()
                                .any(|i| i.type_id.eq_ignore_ascii_case(&t.id))
                        })
                }) {
                    if stands(n) {
                        def_standing += 1;
                    } else {
                        def_pending += 1;
                    }
                }
            }
            Some((def_standing, def_pending, def_cap, if is_bunker { 3 } else { 2 }))
        }
    };

    let (mut wf_cap, wf_div, mut rax_cap, rax_div, mut air_cap, air_div, mut naval_cap, naval_div) =
        match style {
            crate::sim::ai_doctrine::AiTacticalStyle::ArmorPlusFlyingInfantry => {
                let wf_c = if base_wf > 0 && airfield.is_none() {
                    base_wf.saturating_add(1).min(7)
                } else {
                    base_wf
                };
                (wf_c, 2, base_rax.min(1), 1, base_air.min(1), 1, 0, 1)
            }
            crate::sim::ai_doctrine::AiTacticalStyle::InfantryArmorCombined => {
                let wf_c = if base_wf > 0 && airfield.is_none() {
                    base_wf.saturating_add(1).min(7)
                } else {
                    base_wf
                };
                (wf_c, 2, base_rax, 2, base_air.min(2), 1, 0, 1)
            }
            crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush => {
                let wf_c = if base_wf > 0 && airfield.is_none() {
                    base_wf.saturating_add(1).min(7)
                } else {
                    base_wf
                };
                (wf_c, 2, base_rax.min(2), 1, base_air.min(2), 1, 0, 1)
            }
            crate::sim::ai_doctrine::AiTacticalStyle::MassAirAndFlyingArmor => {
                let air_c = match doctrine.prod_speed {
                    crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 3,
                    crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 4,
                    crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 6,
                    crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 8,
                };
                let wf_c = if airfield.is_none() {
                    base_wf.saturating_add(2).min(8)
                } else {
                    base_wf.max(2)
                };
                (wf_c, 2, base_rax.min(2), 1, air_c, 3, 0, 1)
            }
            crate::sim::ai_doctrine::AiTacticalStyle::NavalAirAmphibious => {
                let naval_c = match doctrine.prod_speed {
                    crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 2,
                    crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 3,
                    crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 3,
                    crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 4,
                };
                let air_c = match doctrine.prod_speed {
                    crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 3,
                    crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 4,
                    crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 5,
                    crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 6,
                };
                let mut wf_c = if airfield.is_none() {
                    base_wf.saturating_add(1).min(7)
                } else {
                    base_wf.max(2)
                };
                if naval_yard.is_none() {
                    wf_c = wf_c.saturating_add(1).min(8);
                }
                (wf_c, 2, base_rax.min(2), 1, air_c, 3, naval_c, 3)
            }
        };
    let mut runway_cap = 0usize;
    if let Some(p) = preset {
        if let Some(c) = p.ext.factory_caps.barracks {
            rax_cap = usize::from(c);
        }
        if let Some(c) = p.ext.factory_caps.war_factory {
            wf_cap = usize::from(c);
        }
        if let Some(c) = p.ext.factory_caps.airfield {
            air_cap = usize::from(c);
        }
        if let Some(c) = p.ext.factory_caps.runway {
            runway_cap = usize::from(c);
        }
        if let Some(c) = p.ext.factory_caps.shipyard {
            naval_cap = usize::from(c);
        }
    }
    if style == crate::sim::ai_doctrine::AiTacticalStyle::MassAirAndFlyingArmor
        && !at_node_cap
        && let Some(early_air) = crate::sim::ai_base_defense::dynamic_ai_mass_air_early_airfield_pick(
            interner, house, rules, preset, nodes, &stands, &can_add_type, airfield, air_cap,
            runway_building, runway_cap,
        )
    {
        return Some(early_air);
    }
    if pending_core_tech {
        return None;
    }
    let sw_front_at = nodes
        .iter()
        .position(|n| !stands(n))
        .unwrap_or(nodes.len())
        .max(1)
        .min(nodes.len());
    // Prioritize missing/buried 1st primary/secondary superweapon ahead of 36 defense
    // towers once core T3 + basic production stand, exempting `max_nodes` once per SW slot.
    let missing_first_sw_slots = if !sw_disabled {
        let basic_prod_ready = crate::sim::ai_base_defense::dynamic_ai_basic_production_ready(
            interner, house, war_factory, wf_cap, barracks, rax_cap, airfield, air_cap, naval_yard,
            naval_cap,
        );
        let (priority_sw, missing_slots) = crate::sim::ai_base_defense::dynamic_ai_priority_first_sw(
            interner, house, nodes, &stands, &can_add_type, superweapon, sw_c, secondary_sw,
            sec_sw_cap, sw_front_at, max_nodes, basic_prod_ready,
        );
        if let Some(idx) = priority_sw {
            return Some((sw_front_at, idx));
        }
        missing_slots
    } else {
        0
    };
    if at_node_cap {
        return None;
    }
    let (bypass_anchor_bldg, bypass_anchor_cap) =
        crate::sim::ai_base_defense::pick_dynamic_ai_bypass_anchor_expansion(
            interner, debug_tools, house, rules, preset, nodes, &stands, &is_legal_expansion_type,
            &can_add_type,
        );
    // Priority expansion targets: (type, standing_cap, priority_weight_divisor, is_runway_pool, is_sw)
    let targets: [(Option<&ObjectType>, usize, usize, bool, bool); 8] = [
        (naval_yard.filter(|_| naval_cap > 0), naval_cap, naval_div, false, false),
        (airfield, air_cap, air_div, false, false),
        (runway_building.filter(|_| runway_cap > 0), runway_cap, 3, true, false),
        (war_factory, wf_cap, wf_div, false, false),
        (barracks, rax_cap, rax_div, false, false),
        (bypass_anchor_bldg, bypass_anchor_cap, 2, false, false),
        (superweapon.filter(|_| !sw_disabled && sw_c > 0), sw_c, 1, false, true),
        (secondary_sw.filter(|_| !sw_disabled && sec_sw_cap > 0), sec_sw_cap, 1, false, true),
    ];

    let mut best: Option<(usize, usize, i32)> = None;
    for (ty_opt, cap, weight_div, is_runway_pool, is_sw_slot) in targets {
        let Some(ty) = ty_opt else {
            continue;
        };
        let sw_multi_bypass = is_sw_slot
            && crate::sim::ai_base_defense::dynamic_ai_allows_multi_superweapon_bypass(
                interner, session, debug_tools, houses, rules, type_tech_levels, owner, ty,
            );
        let bypass_bl = preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id))
            || (!has_ext && bug_rush)
            || sw_multi_bypass;
        let effective_cap = if !bypass_bl && ty.build_limit > 0 {
            cap.min(ty.build_limit as usize)
        } else {
            cap
        };
        if effective_cap == 0 {
            continue;
        }
        let type_idx = ty.base_plan_type_index;
        let matches_pool = |node_ty_idx: i32| -> bool {
            if is_runway_pool {
                rules
                    .building_type_at(node_ty_idx)
                    .is_some_and(|t| preset.is_some_and(|p| p.ext.is_runway_type(&t.id)))
            } else {
                node_ty_idx == type_idx
            }
        };
        let mut standing_count = 0usize;
        let mut pending_count = 0usize;
        for n in nodes.iter().filter(|n| matches_pool(n.type_or_control)) {
            if stands(n) {
                standing_count += 1;
            } else {
                pending_count += 1;
            }
        }
        let owned_live = if is_runway_pool {
            preset.map_or(0usize, |p| {
                p.ext
                    .factory_caps
                    .runway_types
                    .iter()
                    .filter_map(|id| interner.get(id))
                    .map(|tid| {
                        house
                            .tracking()
                            .owned_count(EntityCategory::Structure, tid)
                            .max(0) as usize
                    })
                    .sum()
            })
        } else {
            interner.get(&ty.id).map_or(0usize, |tid| {
                house
                    .tracking()
                    .owned_count(EntityCategory::Structure, tid)
                    .max(0) as usize
            })
        };
        let effective_standing = standing_count.max(owned_live);
        let has_explicit_cap = preset.is_some_and(|p| match ty.factory_type() {
            Some(FactoryType::InfantryType) => p.ext.factory_caps.barracks.is_some(),
            Some(FactoryType::UnitType) if !ty.naval => p.ext.factory_caps.war_factory.is_some(),
            Some(FactoryType::UnitType) if ty.naval => p.ext.factory_caps.shipyard.is_some(),
            Some(FactoryType::AircraftType) if is_runway_pool => p.ext.factory_caps.runway.is_some(),
            Some(FactoryType::AircraftType) => p.ext.factory_caps.airfield.is_some(),
            _ => false,
        });
        // Strictly obey configured `factory_caps`, superweapon tier caps, bypass anchor caps,
        // and non-bypassed `BuildLimit`!
        let is_bypass_anchor =
            bypass_anchor_bldg.is_some_and(|a| a.base_plan_type_index == ty.base_plan_type_index);
        if has_explicit_cap || is_sw_slot || is_bypass_anchor || (!bypass_bl && ty.build_limit > 0)
        {
            if effective_standing + pending_count >= effective_cap {
                continue;
            }
        } else if effective_standing >= effective_cap
            || pending_count >= 2
            || effective_standing + pending_count >= effective_cap + 2
        {
            continue;
        }
        if !can_add_type(ty) {
            continue;
        }
        let rank = (effective_standing + pending_count) / weight_div.max(1);
        if best.is_none_or(|(best_rank, best_cnt, _)| {
            rank < best_rank || (rank == best_rank && effective_standing < best_cnt)
        }) {
            best = Some((rank, effective_standing, type_idx));
        }
    }

    // Interleave defense towers with factory expansion so defenses establish early
    // and scale steadily without ever starving factories or superweapons.
    let chosen_type = if let Some((def_standing, def_pending, def_cap, ratio_div)) =
        defense_interleave_state
        && def_standing < def_cap
        && def_pending == 0
        && nodes.len().saturating_add(missing_first_sw_slots) < max_nodes
    {
        let def_rank = def_standing / ratio_div.max(1);
        match best {
            Some((best_rank, _, factory_type)) if best_rank < def_rank || (def_standing >= 2 && best_rank == def_rank) => {
                factory_type
            }
            _ => -1,
        }
    } else {
        let (_, _, chosen) = best?;
        chosen
    };
    Some((sw_front_at, chosen_type))
}

/// The plan index after the last node of `type_index`, 0 without one.
fn planned_after(nodes: &[BasePlanNode], type_index: i32) -> usize {
    nodes
        .iter()
        .rposition(|node| node.type_or_control == type_index)
        .map_or(0, |index| index + 1)
}

/// VERA improvement: whether plan node `index` is an extra war factory of a
/// house whose `WarFactoryCounts=` plans more than one: a `BuildWeapons=`
/// type with a node of the same type before it.
fn vera_extra_factory_node(
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    index: usize,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let counts = house.ai_rules(rules).vera_war_factory_counts();
    if counts.is_none_or(|counts| house.difficulty_value(counts) <= 1) {
        return false;
    }
    let nodes = house.base_plan().nodes();
    let Some(node) = nodes.get(index) else {
        return false;
    };
    rules
        .building_type_at(node.type_or_control)
        .is_some_and(|ty| {
            rules
                .build_weapons_types
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&ty.id))
        })
        && nodes[..index]
            .iter()
            .any(|earlier| earlier.type_or_control == node.type_or_control)
}

/// Original gamemd.exe HouseClass::AI_ScanBasePerimeter5082C0. Grow the
/// reservation rectangle, scan its four edges, then append all walls before
/// all gates. No RNG draw, timer write or detach belongs to this helper.
/// Native+5764 staging is raw-save-only (BaseSave42F070/Load42EE30); every
/// call overwrites it before use. Only the committed+5754 bounds are needed
/// after return, including for a later expansion after loading.
fn scan_base_perimeter(
    playfield_bounds: Option<PlayfieldBounds>,
    occupancy: &OccupancyGrid,
    interner: &StringInterner,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    resolved_terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    tech_allowed: impl Fn(&ObjectType) -> bool,
) {
    use crate::map::cell_index::NativeCellIdentity;
    use crate::map::resolved_terrain::NativeCellQuery;

    let sw_allowed = session.game_options().super_weapons
        && !crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner);
    let (Some(house), Some(terrain)) = (houses.get(&owner), resolved_terrain) else {
        // Mapless component fixtures have no native CellClass receiver.
        return;
    };
    let country = interner.resolve(house.house_type_id());
    //5083EF..508443: ConcreteWalls, EWGates, NSGates. This is5051E0's
    // country/side predicate, not the different50C340 wall_type lookup.
    let [wall_type, ew_gate, ns_gate] = [
        &rules.concrete_wall_types,
        &rules.ew_gate_types,
        &rules.ns_gate_types,
    ]
    .map(|types| {
        crate::sim::ai_buildable::first_buildable_from_array(
            rules,
            types,
            country,
            house.side_index(),
            sw_allowed,
        )
        .filter(|ty| tech_allowed(ty))
        .and_then(|ty| rules.building_type_index(&ty.id))
    });
    let (x, y, width, height) = house.base_reservation().bounds();
    let grown = (
        x.wrapping_sub(1),
        y.wrapping_sub(1),
        width.wrapping_add(2),
        height.wrapping_add(2),
    );
    let left = grown.0 as i16;
    let top = grown.1 as i16;
    let right = grown.0.wrapping_add(grown.2) as i16;
    let bottom = grown.1.wrapping_add(grown.3).wrapping_sub(1) as i16;
    let cells = NativeCellQuery::canonical(terrain);
    let center = house.base_plan_center();
    let center = cells.lookup((center.0 as i16, center.1 as i16));
    let center_level = i32::from(cells.ground_fields(center).0 as i8);
    let mut nodes = (Vec::new(), Vec::new());
    //508338..5083EB, tables7EA790/7EA7A0: corners occur on the horizontal
    // edges only. Native word additions wrap at every coordinate step.
    for (start, end, step, outside, gate_type) in [
        ((left, top), (right, top), (1, 0), (0, -1), ew_gate),
        ((left, bottom), (right, bottom), (1, 0), (0, 1), ew_gate),
        (
            (left, top.wrapping_add(1)),
            (left, bottom),
            (0, 1),
            (-1, 0),
            ns_gate,
        ),
        (
            (right.wrapping_sub(1), top.wrapping_add(1)),
            (right.wrapping_sub(1), bottom),
            (0, 1),
            (1, 0),
            ns_gate,
        ),
    ] {
        let mut cell = start;
        let mut run_start = start;
        let mut run_length = 0;
        let mut soft_breaks = 0;
        while cell != end {
            //5084E7..50860A evaluates every query before classifying the
            // break. Retain both identities across the shared-Dummy stamps.
            let current = cells.lookup(cell);
            let outer = cells.lookup((
                cell.0.wrapping_add(outside.0),
                cell.1.wrapping_add(outside.1),
            ));
            let height_clear =
                (i32::from(cells.ground_fields(current).0 as i8) - center_level).abs() <= 2;
            let lands = [cells.land_type(current), cells.land_type(outer)];
            let land_clear = lands.into_iter().all(|land| !matches!(land, 2 | 3 | 8));
            let overlay_clear = cell_overlay(resolved_terrain, overlays, current)
                .overlay_id
                .is_none();
            let building_clear = [current, outer].into_iter().all(|identity| {
                if let NativeCellIdentity::Real(_) = identity {
                    let (x, y) = cells.coord(identity);
                    occupancy
                        .first_building_on_layer(x as u16, y as u16, MovementLayer::Ground)
                        .is_none()
                } else {
                    true
                }
            });
            let terrain_clear = [current, outer].into_iter().all(|identity| {
                if let NativeCellIdentity::Real(_) = identity {
                    let (x, y) = cells.coord(identity);
                    terrain_objects.id_at((x as u16, y as u16)).is_none()
                } else {
                    true
                }
            });
            let slope_clear = cells.ground_fields(current).1 == 0;
            // Map578460 mode1 performs another lookup of the requested cell.
            let in_playfield = crate::sim::cell_rect::cell_is_in_playfield_height_aware_in_query(
                (i32::from(cell.0), i32::from(cell.1)),
                playfield_bounds,
                Some(terrain),
                Some(&cells),
            );
            let hard_break =
                !height_clear || !land_clear || !building_clear || !terrain_clear || !in_playfield;
            if !hard_break && overlay_clear && slope_clear {
                if run_length == 0 {
                    run_start = cell;
                }
                run_length += 1;
            } else {
                //508672..5086E7: overlay/slope breaks flush short runs as
                // walls and suppress a gate at the following hard break.
                let gate_allowed = hard_break && soft_breaks == 0;
                if hard_break {
                    soft_breaks = 0;
                } else {
                    soft_breaks += 1;
                }
                if (run_length >= 5 || !gate_allowed)
                    && !append_perimeter_run(
                        &mut nodes,
                        run_start,
                        step,
                        run_length,
                        gate_allowed,
                        (wall_type, gate_type),
                    )
                {
                    return;
                }
                run_length = 0;
            }
            cell = (cell.0.wrapping_add(step.0), cell.1.wrapping_add(step.1));
        }
        //5088D8..508A96 always permits a gate in a long trailing run,
        // independently of the edge's earlier soft-break counter.
        if run_length >= 5
            && !append_perimeter_run(
                &mut nodes,
                run_start,
                step,
                run_length,
                true,
                (wall_type, gate_type),
            )
        {
            return;
        }
    }
    let house = houses.get_mut(&owner).expect("retained perimeter owner");
    //508ABA..508BA0 appends after every preexisting node, walls then gates.
    for node in nodes.0.into_iter().chain(nodes.1) {
        let plan = house.base_plan_mut();
        plan.insert(plan.nodes().len(), node);
    }
    house
        .base_reservation_mut()
        .commit_perimeter_expansion(grown);
}

/// Shared internal/trailing run emission of ScanBasePerimeter5086AD..508A90.
/// A gate begins at length/2-1 and consumes three cells. Native null Type
/// dereferences terminate execution; the caller drops the uncommitted scan.
fn append_perimeter_run(
    nodes: &mut (Vec<BasePlanNode>, Vec<BasePlanNode>),
    mut cell: (i16, i16),
    step: (i16, i16),
    length: i32,
    gate_allowed: bool,
    (wall_type, gate_type): (Option<i32>, Option<i32>),
) -> bool {
    let mut index = 0;
    while index < length {
        let is_gate = gate_allowed && index == length / 2 - 1;
        let Some(type_or_control) = (if is_gate { gate_type } else { wall_type }) else {
            return false;
        };
        let node = BasePlanNode {
            type_or_control,
            packed_cell: pack_base_plan_cell(i32::from(cell.0), i32::from(cell.1)),
            filled: false,
            retry_count: 0,
        };
        let advance = if is_gate {
            nodes.1.push(node);
            3
        } else {
            nodes.0.push(node);
            1
        };
        index += advance;
        cell = (
            cell.0.wrapping_add(step.0.wrapping_mul(advance as i16)),
            cell.1.wrapping_add(step.1.wrapping_mul(advance as i16)),
        );
    }
    true
}

/// The power splice gates of `AI_Choose_Building` (`0x004FE6F6..0x004FE8A6`):
/// the building's drain would exceed the house's output less its spare power
/// (`+0x160B4`, [`PowerState::power_surplus`]: zero unless Phobos'
/// `EnablePowerSurplus` is on), it is not a `BuildConst=` type,
/// it drains power, no blackout remains and no powered building is being
/// drained (`+0x577B`). Returns the plant's BuildingType index: the side 0
/// house's `GDIPowerPlant=`, the side 2 house's `ThirdPowerPlant=`, any other
/// side's `NodAdvancedPower=` when `0x00505360` admits it, else
/// `NodRegularPower=`. In a game read the Ares way, [`ares_power_plant`]
/// chooses instead. Original RA2 (game.exe `AI_Choose_Building @
/// 0x004E9660`, `0x004E9985..0x004E9A95`) has neither the blackout nor the
/// drained-building gate, and every side but 0 takes the Nod branch.
///
/// [`PowerState::power_surplus`]: crate::sim::power_system::PowerState::power_surplus
fn power_plant_to_splice(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &Houses,
    power_states: &PowerStates,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
) -> Option<i32> {
    let side = houses.get(&owner)?.side_index();
    let unpowered = PowerState::default();
    let power = power_states.get(&owner).unwrap_or(&unpowered);
    let drain = crate::sim::power_system::scale_building_drain_for_preset_ext(
        ty.power_drain(),
        ty,
        power.offline_preset_ext(),
    );
    let is_dynamic = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let dyn_preset = dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner);
    let dynamic_surplus = if is_dynamic {
        dynamic_power_surplus(entities, interner, rules, owner, dyn_preset)
    } else {
        0
    };
    let surplus = power.power_surplus(rules).max(dynamic_surplus);
    // `0x004FE6FC..0x004FE71D`: dword SUB, ADD and a signed compare.
    let output = power.total_output().wrapping_sub(surplus);
    let already_low = power.total_drain() > power.total_output();
    let short = power.total_drain().wrapping_add(drain.max(0)) > output;
    // Allow splicing power plants even when the planned node has `drain <= 0` (e.g.
    // walls/pillboxes) if the house is already in low power or a dynamic AI fell below
    // its power safety margin, while never interrupting another power plant or ConYard.
    let offline_mode = crate::sim::cheats::trainer_available(session, debug_tools, houses);
    let filter_plant = is_dynamic || offline_mode;
    let skip_zero_drain = drain <= 0 && !(offline_mode && already_low) && !(is_dynamic && short);
    if !short
        || ty.build_const_eligible()
        || ty.power > 0
        || skip_zero_drain
        || (!rules.ra2()
            && (power.blackout_remaining(session.binary_frame()) > 0
                || power.has_drained_power_source()))
        || (filter_plant
            && emp_power_plants_suppress_splice(
                entities, interner, rules, owner, power, drain, surplus,
            ))
    {
        return None;
    }
    // A non-producing or forbidden plant would be removed and reinserted every tick.
    let plant_usable = |&idx: &i32| {
        !filter_plant
            || rules.building_type_at(idx).is_some_and(|p| {
                p.power > 0 && !dyn_preset.is_some_and(|pr| pr.ext.forbids_building(&p.id))
            })
    };
    let picked = if rules.ares_form() {
        ares_power_plant(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            rng,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            side,
        )
    } else {
        let plants = &rules.general.building_types;
        let index = |name: Option<&str>| name.and_then(|name| rules.building_type_index(name));
        match side {
            0 => index(plants.gdi_power_plant.as_deref()),
            2 if !rules.ra2() => index(plants.third_power_plant.as_deref()),
            // `0x004FE7A7..0x004FE85D`: the list handed to `0x00505360` holds
            // the house's BuildingClass objects (`+0x6C`, reversed) where the
            // helper compares BuildingTypes, so a prerequisite never matches
            // and the advanced plant passes only when it has no prerequisite
            // (`+0x648`, `0x00505368..0x00505379`). Retail NANRCT needs NATECH
            // and NACNST, so every such house splices NAPOWR.
            _ => index(plants.nod_advanced_power.as_deref())
                .filter(|&advanced| {
                    rules
                        .building_type_at(advanced)
                        .is_some_and(|advanced| advanced.prerequisite.is_empty())
                })
                .filter(plant_usable)
                .or_else(|| index(plants.nod_regular_power.as_deref())),
        }
    };
    picked.filter(plant_usable)
}

/// Ares 3.0 replaces the stock choice (`0x004FE782`, six bytes, resuming at
/// `0x004FE893` with the plant in EDI) for every house with its hook body
/// `0x1001DDC0`. The candidates are `GetPowerplants @ 0x1001BD20`
/// ([`RuleSet::ares_power_plants`]: the country's `AI.PowerPlants=`, else the
/// side's `[General]` plants). It keeps those CanBuild `0x10021B00(house,
/// type, 0, 1)` answers 1 and `0x10021CA0` admits (the house owns the type's
/// prerequisites, [`owns_prerequisites`]), in list order, and draws
/// `Randomizer(0, count-1)` on Scenario+0x218 (`0x1000AC70` ->
/// `0x0065C7E0`, which draws nothing for one) to pick one. When none passes
/// it takes the first candidate (`0x1001DEA2..0x1001DEC6`, logged "Fall back
/// to the first one").
///
/// [`owns_prerequisites`]: crate::sim::production::owns_prerequisites
fn ares_power_plant(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    side: i32,
) -> Option<i32> {
    use crate::sim::production::{CanBuild, can_build, owns_prerequisites};
    let house = houses.get(&owner)?;
    let candidates = rules.ares_power_plants(interner.resolve(house.house_type_id()), side);
    let is_dynamic = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let player_rules = house.commander_uses_player_rules(session.rule_policy());
    let offline_guard =
        crate::sim::cheats::trainer_available(session, debug_tools, houses) || is_dynamic;
    let dyn_preset = crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
        debug_tools,
        houses,
        rules,
        owner,
    );
    let buildable: Vec<i32> = candidates
        .iter()
        .copied()
        .filter(|&index| {
            rules.building_type_at(index).is_some_and(|plant| {
                if dyn_preset.is_some_and(|pr| pr.ext.forbids_building(&plant.id)) {
                    return false;
                }
                // Allow `PowersUpBuilding=` power upgrades (e.g. power turbines) whenever an
                // owned host has a free slot; exclude `TechLevel < 0` AI-only clones under
                // `player_rules` (which `player_factory_for_new_order` rejects); and in offline
                // mode exclude any plant whose map-overridden `Power<=0`.
                let host_ready = plant.building_upgrade().host().is_none()
                    || find_upgrade_host_cell_in(entities, interner, houses, rules, owner, plant)
                        .is_some();
                let tl_ok = (!player_rules && !offline_guard) || type_tech_levels.get(plant) >= 0;
                (!offline_guard || plant.power > 0)
                    && tl_ok
                    && host_ready
                    && can_build(
                        entities,
                        interner,
                        type_tech_levels,
                        production,
                        session,
                        debug_tools,
                        houses,
                        triggers,
                        ext_modules,
                        rules,
                        owner,
                        plant,
                        false,
                        true,
                    ) == CanBuild::Yes
                    && owns_prerequisites(entities, interner, rules, house, plant)
            })
        })
        .collect();
    if buildable.is_empty() {
        // In offline/dynamic/player-rules AI mode, never force-splice an unbuildable/locked
        // or `TechLevel=-1` power plant (which would strip-then-re-splice forever).
        if offline_guard || player_rules {
            return None;
        }
        return candidates
            .iter()
            .copied()
            .find(|&idx| {
                rules
                    .building_type_at(idx)
                    .is_some_and(|p| p.building_upgrade().host().is_none())
            })
            .or_else(|| candidates.first().copied());
    }
    // For dynamic or commander AIs, prefer zero-footprint `PowersUpBuilding=` power upgrades
    // onto bare hosts first (e.g. power turbines), then pick the highest-output standalone plant
    // (e.g. nuclear reactor over basic reactor) instead of burning Yard time on tiny plants.
    if is_dynamic || player_rules {
        return buildable.iter().copied().max_by_key(|&idx| {
            rules
                .building_type_at(idx)
                .map_or((false, 0), |p| (p.building_upgrade().host().is_some(), p.power))
        });
    }
    let last = buildable.len() as i32 - 1;
    let picked = rng.next_range_i32_inclusive(0, last);
    buildable.get(picked as usize).copied()
}

/// What the Construction Yard's exit answers `Factory_AI`
/// (`BuildingClass::Exit_Object @ 0x00443C60`'s return value).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildingExit {
    /// 0: nothing was placed; the yard abandons the object.
    Failed,
    /// 1: units were told to clear the site; the yard tries again later.
    TryLater,
    /// 2: the building stands, or its wall is stamped.
    Placed,
}

/// The building case of `BuildingClass::Exit_Object @ 0x00443C60`
/// (`0x00444F19..0x00445696`): yard `factory` places its finished building
/// `product`. The prelude that marks the product a playfield member
/// (`0x00443C81`) is the caller's (`production_queue::exit_produced_object`);
/// a placement's Unlimbo then sets it exactly.
///
/// A human's yard places nothing. Otherwise the exit steps the production
/// mode, forgets the building choice and looks up the product's open node
/// ([`find_node`]). The site is the node's cell while a reservation of the
/// house lies near it, else a new one that the node keeps ([`building_site`]).
/// Units in the way are told to leave (`Flush_For_Placement`): the yard tries
/// later and the node counts a failure. Anything else in the way, or a refused
/// placement, fails ([`forget_failed_site`]).
pub(crate) fn exit_building(
    sim: &mut Simulation,
    rules: &RuleSet,
    factory: u64,
    product: u64,
    registry: Option<&OverlayTypeRegistry>,
    effects: &mut FrameEffects<'_>,
) -> BuildingExit {
    let Some((owner, yard_alive)) = sim.substrate.entities.get(factory).map(|yard| {
        let is_yard_type = yard.seldom.type_facts.build_const_eligible()
            || sim
                .interner
                .object_type(yard.type_ref(), rules)
                .is_some_and(|ty| {
                    ty.construction_yard
                        || ty.build_const_eligible()
                        || ty.factory_type() == Some(FactoryType::BuildingType)
                });
        let alive = yard.category() == EntityCategory::Structure
            && yard.lifecycle.object_alive()
            && !yard.lifecycle.in_limbo()
            && !yard.death.is_dying()
            && yard.health.current() > 0
            && is_yard_type;
        (yard.owner(), alive)
    }) else {
        return BuildingExit::Failed;
    };
    let policy = sim.session.rule_policy();
    // `0x00444F19..0x00444F2A` (`0x0050B730`).
    if sim
        .houses
        .get(&owner)
        .is_none_or(|house| house.is_controlled_by_human(policy))
    {
        return BuildingExit::Failed;
    }
    if !yard_alive
        || !house_has_live_building_yard(
            &sim.substrate.entities,
            &sim.interner,
            &sim.houses,
            rules,
            owner,
        )
    {
        if let Some(house) = sim.houses.get_mut(&owner) {
            house.ai_production_mut().clear_building_choice();
        }
        return BuildingExit::Failed;
    }
    let Some(ty) = sim
        .substrate
        .entities
        .get(product)
        .and_then(|object| sim.object_type(object.type_ref(), rules))
    else {
        return BuildingExit::Failed;
    };
    economy_state_machine(
        &sim.interner,
        &sim.session,
        &mut sim.scenario_rng,
        &mut sim.houses,
        &sim.power_states,
        rules,
        owner,
        true,
    );
    if let Some(house) = sim.houses.get_mut(&owner) {
        house.prune_ai_building_queue();
        house
            .ai_production_mut()
            .advance_building_choice(rules.general.building_production_queue);
    }
    // `0x0042EB20` with the product type's index (`+0xDF8`): the node or none.
    let node = rules.building_type_index(&ty.id).and_then(|index| {
        find_node(
            &sim.substrate,
            &sim.session,
            &mut sim.houses,
            sim.map.overlay_grid.as_ref(),
            rules,
            owner,
            index,
            registry,
        )
    });
    // Phobos `BuildingClass_KickOutUnit_CleanUpAIBuildingSpace @ 0x4451F8`:
    // `AIForbidConYard=yes` marks the node `Find_Node` returned and fails the
    // build before any site search; the `BuildFailed` path at `0x445696`
    // keeps the node. A null node is not marked.
    if rules.phobos() && rules.general.ai_forbid_con_yard && ty.construction_yard {
        if let Some(index) = node
            && let Some(house) = sim.houses.get_mut(&owner)
        {
            house.base_plan_mut().mark_placed(index);
        }
        return BuildingExit::Failed;
    }
    let site = building_site(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        sim.object_placement_scope_depth(),
        &sim.substrate.occupancy,
        &sim.substrate.raw_cell_occupation,
        &sim.substrate.base_reservations,
        &sim.substrate.entities,
        &sim.interner,
        &sim.terrain_objects,
        &sim.session,
        &sim.debug_tools,
        &mut sim.houses,
        sim.map.zone_grid.as_ref(),
        sim.map.path_grid.as_deref(),
        sim.map.resolved_terrain.as_ref(),
        sim.map.overlay_grid.as_ref(),
        rules,
        owner,
        ty,
        node,
    );
    // Install a `PowersUpBuilding=` upgrade directly onto the host building's cell.
    if ty.building_upgrade().host().is_some() {
        if site == (0, 0)
            || !place_building(sim, rules, owner, ty, product, site, registry, effects)
        {
            forget_failed_site(&mut sim.houses, &sim.debug_tools, rules, owner, node, site);
            return BuildingExit::Failed;
        }
        if let Some(index) = node
            && let Some(house) = sim.houses.get_mut(&owner)
        {
            house.base_plan_mut().assign_site(
                index,
                pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
            );
            house.base_plan_mut().mark_placed(index);
        }
        log::info!(
            "{} installed upgrade {} at ({}, {})",
            sim.interner.resolve(owner),
            ty.id,
            site.0,
            site.1
        );
        return BuildingExit::Placed;
    }
    // VERA improvement (docs/en/vera-ai.md): where the retail search finds no
    // site, a house VERA AI's commander plays takes an open one
    // ([`open_site`]), so the building it built still goes up.
    let house = &sim.houses[&owner];
    let commander = house.plays_commander();
    let is_dynamic_ai = crate::sim::cheats::trainer_is_hyper_ai_house(&sim.debug_tools, owner);
    let player_rules = house.commander_uses_player_rules(policy);
    let needs_open_site =
        site == (0, 0) || player_rules && !sim.player_build_area_admits(rules, owner, ty, site);
    let site = if (commander || is_dynamic_ai) && needs_open_site {
        match open_site(
            sim.playfield_bounds(),
            sim.object_placement_scope_depth(),
            &sim.substrate,
            &sim.interner,
            &sim.terrain_objects,
            &sim.session,
            &sim.debug_tools,
            &sim.house_alliances,
            &sim.houses,
            &sim.map,
            rules,
            owner,
            ty,
        ) {
            Some(open) => {
                if let Some(index) = node
                    && let Some(house) = sim.houses.get_mut(&owner)
                {
                    house.base_plan_mut().assign_site(
                        index,
                        pack_base_plan_cell(i32::from(open.0), i32::from(open.1)),
                    );
                }
                open
            }
            None if player_rules => {
                forget_failed_site(&mut sim.houses, &sim.debug_tools, rules, owner, node, site);
                return BuildingExit::Failed;
            }
            None => site,
        }
    } else {
        site
    };
    // Phobos `AICleanWallNode=yes` (`0x4451F8`): a wall with no
    // `ProtectWithWall=` building among its eight neighbours is refused; the
    // `0x4454E6` failure path removes the wall node.
    if rules.phobos()
        && rules.general.ai_clean_wall_node
        && ty.wall
        && !wall_protected_by_neighbour(
            &sim.substrate.entities,
            &sim.interner,
            &sim.substrate.occupancy,
            rules,
            site,
        )
    {
        forget_failed_site(&mut sim.houses, &sim.debug_tools, rules, owner, node, site);
        return BuildingExit::Failed;
    }
    let is_any_dynamic_ai =
        crate::sim::cheats::trainer_is_dynamic_ai_house(&sim.debug_tools, owner);
    let allow_ruins = if is_any_dynamic_ai {
        sim.debug_tools
            .ai_doctrine()
            .build_mode
            .allows_clutter_bulldoze()
    } else {
        crate::sim::cheats::trainer_build_on_ruins_for(
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            owner,
        )
    };
    let mut site = site;
    let mut flush = flush_for_placement_with_ruins(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        &sim.substrate.occupancy,
        &sim.substrate.entities,
        &mut sim.substrate.call_follow_ups,
        &sim.interner,
        &sim.terrain_objects,
        &sim.house_alliances,
        &sim.houses,
        sim.map.overlay_grid.as_ref(),
        rules,
        ty,
        site,
        owner,
        RuinPlacementGuard::from_flags(allow_ruins, &sim.trigger_runtime, &sim.debug_tools.protected_entity_ids),
    );
    sim.apply_call_follow_ups(rules, effects);
    // For dynamic Helper/Warlord AI: if the first site is blocked or crowded by units,
    // immediately leap via `open_site` (up to 72 cells across cliffs/plateaus) in the SAME
    // frame instead of abandoning or stalling the finished factory!
    if is_dynamic_ai && flush != Flush::Clear {
        if let Some(open) = open_site(
            sim.playfield_bounds(),
            sim.object_placement_scope_depth(),
            &sim.substrate,
            &sim.interner,
            &sim.terrain_objects,
            &sim.session,
            &sim.debug_tools,
            &sim.house_alliances,
            &sim.houses,
            &sim.map,
            rules,
            owner,
            ty,
        ) && open != site
            && !(rules.phobos()
                && rules.general.ai_clean_wall_node
                && ty.wall
                && !wall_protected_by_neighbour(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.substrate.occupancy,
                    rules,
                    open,
                ))
        {
            site = open;
            if let Some(index) = node
                && let Some(house) = sim.houses.get_mut(&owner)
            {
                house.base_plan_mut().assign_site(
                    index,
                    pack_base_plan_cell(i32::from(open.0), i32::from(open.1)),
                );
            }
            flush = flush_for_placement_with_ruins(
                sim.playfield_bounds(),
                sim.playfield_size_height(),
                &sim.substrate.occupancy,
                &sim.substrate.entities,
                &mut sim.substrate.call_follow_ups,
                &sim.interner,
                &sim.terrain_objects,
                &sim.house_alliances,
                &sim.houses,
                sim.map.overlay_grid.as_ref(),
                rules,
                ty,
                site,
                owner,
                RuinPlacementGuard::from_flags(allow_ruins, &sim.trigger_runtime, &sim.debug_tools.protected_entity_ids),
            );
            sim.apply_call_follow_ups(rules, effects);
        }
    }
    match flush {
        Flush::Scattered => {
            // `0x00445237..0x004452C3`.
            if let Some(index) = node
                && let Some(house) = sim.houses.get_mut(&owner)
            {
                house.base_plan_mut().count_placement_failure(
                    index,
                    sim.session.rule_policy().ai_base(),
                    rules.general.maximum_building_placement_failures,
                );
            }
            BuildingExit::TryLater
        }
        Flush::Blocked => {
            forget_failed_site(&mut sim.houses, &sim.debug_tools, rules, owner, node, site);
            BuildingExit::Failed
        }
        Flush::Clear => {
            if !place_building(sim, rules, owner, ty, product, site, registry, effects) {
                forget_failed_site(&mut sim.houses, &sim.debug_tools, rules, owner, node, site);
                return BuildingExit::Failed;
            }
            carry_wall_tower_site(&mut sim.houses, rules, owner, ty, node, site);
            if is_any_dynamic_ai {
                crate::sim::ai_base_defense::on_dynamic_ai_building_placed(
                    &sim.substrate.entities, &mut sim.houses, &mut sim.debug_tools, owner, ty, product, node, site,
                );
            }
            log::info!(
                "{} placed {} at ({}, {})",
                sim.interner.resolve(owner),
                ty.id,
                site.0,
                site.1
            );
            BuildingExit::Placed
        }
    }
}

/// VERA improvement (docs/en/vera-ai.md): the cells out from its plan centre
/// that a house VERA AI's commander plays looks for an open site.
const OPEN_SITE_REACH: i32 = 20;

/// VERA improvement (docs/en/vera-ai.md): where the retail search found no site
/// for `ty`, the site nearest the plan centre, ring by ring out to
/// `OPEN_SITE_REACH` cells, where the house's player could place it by hand
/// (within its build area, `Simulation::is_within_build_area`, on ground that
/// takes it, `can_place_building_at`), with a ring of one cell round the
/// foundation free of buildings and terrain objects for units to pass, and
/// within two levels of the centre as the retail search keeps it. The retail
/// search also keeps its border clear of slopes, overlays and the cells the
/// base plan reserves, and tries only sites off the base's edge; this one
/// does not, so on a cramped or hilly base a big building still finds room.
/// A player-rules commander also searches its construction areas for a legal naval site.
fn open_site(
    bounds: Option<PlayfieldBounds>,
    placement_depth: u32,
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    alliances: &crate::sim::house_diplomacy::HouseAlliances,
    houses: &Houses,
    map: &crate::sim::world::WorldMap,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
) -> Option<(i16, i16)> {
    let house = houses.get(&owner)?;
    if ty.naval && !house.commander_uses_player_rules(session.rule_policy()) {
        return None;
    }
    let base_center = match house.base_plan_center() {
        (0, 0) => house.base_origin(),
        center => center,
    };
    let is_crawl_def =
        crate::sim::build_site::is_defense_crawl_anchor_for_house(debug_tools, houses, owner, ty);
    let center = if is_crawl_def
        && let Some(target) = crate::sim::ai_base_site::nearest_enemy_structure_cell(
            &substrate.entities,
            interner,
            debug_tools,
            houses,
            rules,
            owner,
            house.enemy_house(),
            (base_center.0 as i16, base_center.1 as i16),
        )
    {
        substrate
            .entities
            .owned_ids(owner, EntityCategory::Structure)
            .iter()
            .filter_map(|&id| substrate.entities.get(id).map(|e| (id, e)))
            .filter(|&(_, e)| {
                e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && interner.object_type(e.type_ref(), rules).is_some_and(|ety| {
                        ety.base_normal
                            || crate::sim::build_site::is_defense_crawl_anchor_for_house(
                                debug_tools, houses, owner, ety,
                            )
                    })
            })
            .min_by_key(|&(id, e)| {
                let dx = i32::from(e.position.rx()) - i32::from(target.0);
                let dy = i32::from(e.position.ry()) - i32::from(target.1);
                (dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)), id)
            })
            .map(|(_, e)| (e.position.rx(), e.position.ry()))
            .unwrap_or(base_center)
    } else {
        base_center
    };
    let terrain = map.resolved_terrain.as_ref()?;
    let level = |x: i32, y: i32| {
        i32::from(crate::sim::cell_rect::get_cellclass_fallback(Some(terrain), x, y).signed_level())
    };
    let is_dynamic_ai = crate::sim::cheats::trainer_is_hyper_ai_house(debug_tools, owner);
    let (width, height) = crate::sim::ai_base_site::foundation_size(ty);
    let name = interner.resolve(owner);
    let search = |anchor: (u16, u16), max_reach: i32, require_ring: bool, require_flat: bool| {
        if anchor == (0, 0) {
            return None;
        }
        let center = (i32::from(anchor.0), i32::from(anchor.1));
        let center_level = level(center.0, center.1);
        let try_offset = |dx: i32, dy: i32| -> Option<(i16, i16)> {
            let (x, y) = (center.0 + dx - width / 2, center.1 + dy - height / 2);
            let (Ok(sx), Ok(sy), Ok(ux), Ok(uy)) = (
                i16::try_from(x),
                i16::try_from(y),
                u16::try_from(x),
                u16::try_from(y),
            ) else {
                return None;
            };
            if (sx, sy) == (0, 0) {
                return None;
            }
            if !(ty.naval || is_dynamic_ai || (level(x, y) - center_level).abs() < 3) {
                return None;
            }
            if require_flat
                && !ty.foundation.cell_offsets().all(|(fx, fy)| {
                    let (Ok(cx), Ok(cy)) = (
                        u16::try_from(x + i32::from(fx)),
                        u16::try_from(y + i32::from(fy)),
                    ) else {
                        return false;
                    };
                    terrain.cell(cx, cy).is_some_and(|c| c.slope_type == 0)
                })
            {
                return None;
            }
            if !can_place_building_at(
                bounds,
                placement_depth,
                &substrate.occupancy,
                &substrate.raw_cell_occupation,
                &substrate.entities,
                interner,
                terrain_objects,
                session,
                debug_tools,
                houses,
                Some(terrain),
                map.overlay_grid.as_ref(),
                rules,
                Some(rules.overlay_registry()),
                ty,
                (sx, sy),
                Some(owner),
                None,
                None,
            ) {
                return None;
            }
            if (!is_dynamic_ai || is_crawl_def)
                && !crate::sim::production::is_within_build_area(
                    &substrate.occupancy,
                    &substrate.entities,
                    interner,
                    session,
                    debug_tools,
                    alliances,
                    houses,
                    rules,
                    name,
                    ty,
                    ux,
                    uy,
                )
            {
                return None;
            }
            let is_any_dynamic_ai =
                crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
            let allow_ruins = if is_any_dynamic_ai {
                debug_tools
                    .ai_doctrine()
                    .build_mode
                    .allows_clutter_bulldoze()
            } else {
                crate::sim::cheats::trainer_build_on_ruins_for(
                    session,
                    debug_tools,
                    houses,
                    owner,
                )
            };
            let ring_free = !require_ring
                || ty.naval
                || (x - 1..=x + width).all(|cx| {
                    (y - 1..=y + height).all(|cy| {
                        let inner = (x..x + width).contains(&cx) && (y..y + height).contains(&cy);
                        let (Ok(cx), Ok(cy)) = (u16::try_from(cx), u16::try_from(cy)) else {
                            return true;
                        };
                        inner
                            || substrate
                                .occupancy
                                .first_building_on_layer(cx, cy, MovementLayer::Ground)
                                .is_none_or(|bid| {
                                    allow_ruins
                                        && crate::sim::cheats::is_clearable_ruin_entity(
                                            &substrate.entities,
                                            interner,
                                            houses,
                                            rules,
                                            bid,
                                        )
                                })
                                && (allow_ruins
                                    || !terrain_objects.cell_index().contains_key(&(cx, cy)))
                    })
                });
            ring_free.then_some((sx, sy))
        };
        for reach in 0..=max_reach {
            if reach == 0 {
                if let Some(found) = try_offset(0, 0) {
                    return Some(found);
                }
                continue;
            }
            // Walk only the 4 perimeter edges of ring `reach` (O(reach) instead of O(reach^2))
            // so 72-cell cross-cliff sweeps stay blazing fast and symmetric in all 4 directions!
            let step = if is_dynamic_ai && reach > 40 {
                3
            } else if is_dynamic_ai && reach > 12 {
                2
            } else {
                1
            };
            let mut d = -reach;
            while d <= reach {
                if let Some(found) = try_offset(d, -reach) {
                    return Some(found);
                }
                if let Some(found) = try_offset(d, reach) {
                    return Some(found);
                }
                d += step;
            }
            let mut d = -reach + step;
            while d < reach {
                if let Some(found) = try_offset(-reach, d) {
                    return Some(found);
                }
                if let Some(found) = try_offset(reach, d) {
                    return Some(found);
                }
                d += step;
            }
        }
        None
    };
    if is_dynamic_ai && !ty.naval {
        // Pass 1: clean flat land with 1-cell walking gap across any cliff out to 36 cells!
        if let Some(site) = search(center, 36, true, true) {
            return Some(site);
        }
        // Pass 2: tight-packed flat land across cliffs/rivers/ally bases out to 72 cells!
        if let Some(site) = search(center, 72, false, true) {
            return Some(site);
        }
        // Pass 3: ultimate fallback — any non-water, non-bridge land cell out to 72 cells!
        return search(center, 72, false, false);
    }
    let max_reach = if houses.order().len() > 32 {
        14
    } else {
        OPEN_SITE_REACH
    };
    if let Some(site) = search(center, max_reach, true, false) {
        return Some(site);
    }
    if !ty.naval {
        return None;
    }
    // A distant expansion or an allied construction area may be the first
    // part of this house's build area to reach a usable shore.
    substrate.entities.iter_sorted().find_map(|(_, provider)| {
        if provider.category() != EntityCategory::Structure
            || provider.lifecycle.in_limbo()
            || provider.death.is_dying()
        {
            return None;
        }
        let provider_type = interner.object_type(provider.type_ref(), rules)?;
        let own = provider.owner() == owner;
        let allied = session.game_options().build_off_ally
            && provider_type.eligibile_for_ally_building
            && (own
                || crate::map::houses::is_allied_with(
                    alliances.as_map(),
                    interner.resolve(provider.owner()),
                    name,
                ));
        let anchor = (provider.position.rx(), provider.position.ry());
        let own_provider = own
            && (provider_type.base_normal
                || crate::sim::build_site::is_defense_crawl_anchor_for_house(
                    debug_tools,
                    houses,
                    owner,
                    provider_type,
                ));
        if anchor == center || !(own_provider || allied) {
            return None;
        }
        let (w, h) = provider_type.foundation.dimensions();
        let reach = crate::sim::production::build_area_reach_cells(ty)
            .saturating_add(i32::from(w.max(h)))
            .clamp(0, OPEN_SITE_REACH);
        search(anchor, reach, true, false)
    })
}

/// `0x00444F65..0x004451AA`: the node's cell when it has one and
/// [`reserved_near`] admits it (`0x00444F9B`; the `PowersUpBuilding=` arm is
/// dormant), else a new site (`0x00444FE1`, `0x004450BD`) that the node, if
/// any, keeps (`0x00445055`, `0x0044519F`). The site's coordinate is its
/// centre at height 0; no ordinary site answers the null coordinate that
/// would take the upgrade arm at `0x00445614`, so a site of (0, 0) goes on to
/// be refused.
fn building_site(
    playfield_bounds: Option<PlayfieldBounds>,
    playfield_size_height: Option<i32>,
    object_placement_scope_depth: u32,
    occupancy: &OccupancyGrid,
    raw_occupation: &RawCellOccupationGrid,
    base_reservations: &CellReservationGrid,
    entities: &EntityStore,
    interner: &StringInterner,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    zone_grid: Option<&ZoneGrid>,
    path_grid: Option<&PathGrid>,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
    node: Option<usize>,
) -> (i16, i16) {
    if ty.building_upgrade().host().is_some() {
        let site = find_upgrade_host_cell_in(entities, interner, &*houses, rules, owner, ty)
            .unwrap_or((0, 0));
        if site != (0, 0)
            && let Some(index) = node
            && let Some(house) = houses.get_mut(&owner)
        {
            house.base_plan_mut().assign_site(
                index,
                pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
            );
        }
        return site;
    }
    let node_cell = node
        .map(|index| plan_node(&*houses, owner, index).packed_cell)
        .filter(|&packed| packed != 0);
    if let Some(packed) = node_cell {
        let cell = unpack_base_plan_cell(packed);
        if reserved_near(
            playfield_bounds,
            object_placement_scope_depth,
            occupancy,
            raw_occupation,
            base_reservations,
            entities,
            interner,
            terrain_objects,
            session,
            debug_tools,
            &*houses,
            terrain,
            overlays,
            rules,
            owner,
            ty,
            cell,
        ) {
            return cell;
        }
    }
    let site = find_base_building_site(
        playfield_bounds,
        playfield_size_height,
        object_placement_scope_depth,
        occupancy,
        raw_occupation,
        base_reservations,
        entities,
        interner,
        terrain_objects,
        session,
        debug_tools,
        &*houses,
        zone_grid,
        path_grid,
        terrain,
        overlays,
        rules,
        owner,
        ty,
        SiteKey::Ordinary,
    );
    if let Some(index) = node
        && let Some(house) = houses.get_mut(&owner)
    {
        house.base_plan_mut().assign_site(
            index,
            pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
        );
    }
    site
}

/// The product's `Unlimbo(coord, 0)` at `site` (`0x004452D7`) and what follows
/// it up to the wall fill. `BuildingClass::Unlimbo` admits the site through
/// its `Can_Enter_Cell` (`sim::build_site`). A wall stamps its overlay and
/// deletes the object (`0x00440774..0x00440865`), then fills towards the
/// house's walls (`0x00445408`). Any other building stands and runs its
/// Unlimbo's grant pass (`0x0050B1D0`); its Unlimbo queued Construction
/// (`crate::sim::world::world_spawn::building_enter_idle_mode`), which keeps its owner's
/// discovery from opening it; its slave manager takes the hand-off
/// (`0x004452F0..0x004452FA`) and the queued Construction commences with no
/// readiness check (`0x00445329..0x0044533F`). A computer house's yard stands
/// in the Logic vector, which is re-read, so the new building's first Update
/// follows later in the same frame.
fn place_building(
    sim: &mut Simulation,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
    product: u64,
    site: (i16, i16),
    registry: Option<&OverlayTypeRegistry>,
    effects: &mut FrameEffects<'_>,
) -> bool {
    let is_any_dynamic_ai =
        crate::sim::cheats::trainer_is_dynamic_ai_house(&sim.debug_tools, owner);
    if ty.building_upgrade().host().is_some() {
        let (Ok(rx), Ok(ry)) = (u16::try_from(site.0), u16::try_from(site.1)) else {
            return false;
        };
        let z = terrain_cell_level(sim.map.resolved_terrain.as_ref(), rx, ry).unwrap_or(0);
        if sim
            .reveal_constructed_object_at_height(
                product,
                rx,
                ry,
                0,
                z,
                PlacementEvidence::EvaluateMark,
                rules,
                effects,
            )
            .is_none()
        {
            return false;
        }
        if rules.npatch()
            && let Some(house) = sim.houses.get_mut(&owner)
        {
            house
                .ai_production_mut()
                .release_parallel(ObjectCategory::Building, false);
        }
        sim.houses.request_house_tech_tree_recheck(owner);
        if is_any_dynamic_ai && ty.power > 0 {
            Simulation::invalidate_house_power(&sim.houses, &mut sim.power_states, owner, false);
        }
        return true;
    }
    if !can_place_building_at(
        sim.playfield_bounds(),
        sim.object_placement_scope_depth(),
        &sim.substrate.occupancy,
        &sim.substrate.raw_cell_occupation,
        &sim.substrate.entities,
        &sim.interner,
        &sim.terrain_objects,
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        sim.map.resolved_terrain.as_ref(),
        sim.map.overlay_grid.as_ref(),
        rules,
        registry,
        ty,
        site,
        Some(owner),
        None,
        None,
    ) {
        return false;
    }
    let (Ok(rx), Ok(ry)) = (u16::try_from(site.0), u16::try_from(site.1)) else {
        return false;
    };
    if !is_any_dynamic_ai
        || sim
            .debug_tools
            .ai_doctrine()
            .build_mode
            .allows_clutter_bulldoze()
    {
        sim.trainer_clear_ruins_under_footprint(owner, ty, site, rules, registry, effects);
    }
    if ty.wall {
        let Some(registry) = registry else {
            return false;
        };
        if sim
            .reveal_constructed_object_at_coord_with_overlay_context(
                product,
                crate::sim::components::DriveCoord {
                    x: i32::from(rx) * 256 + 128,
                    y: i32::from(ry) * 256 + 128,
                    z: 0,
                },
                0,
                PlacementEvidence::EvaluateMark,
                rules,
                Some(registry),
                effects,
            )
            .is_none()
        {
            return false;
        }
        // NPSE 2.0 building Exit_Object C2F1A3 releases only after
        // Unlimbo succeeds, including a wall that deleted its own object.
        if rules.npatch()
            && let Some(house) = sim.houses.get_mut(&owner)
        {
            house
                .ai_production_mut()
                .release_parallel(ObjectCategory::Building, false);
        }
        crate::sim::production::autofill_walls(sim, rules, registry, ty, (rx, ry), owner, effects);
        return true;
    }
    let z = terrain_cell_level(sim.map.resolved_terrain.as_ref(), rx, ry).unwrap_or(0);
    if sim
        .reveal_constructed_object_at_height(
            product,
            rx,
            ry,
            0,
            z,
            PlacementEvidence::EvaluateMark,
            rules,
            effects,
        )
        .is_none()
    {
        return false;
    }
    // NPSE 2.0 building Exit_Object C2F1A3 precedes slave handoff and
    // mission callbacks after successful Unlimbo; failed placement retains it.
    if rules.npatch()
        && let Some(house) = sim.houses.get_mut(&owner)
    {
        house
            .ai_production_mut()
            .release_parallel(ObjectCategory::Building, false);
    }
    sim.note_mission_spawned_entities();
    slave_manager_hand_off(&mut sim.substrate, product);
    sim.apply_call_follow_ups(rules, effects);
    // The choice clear at `0x0044531F` compares the product with the choice
    // the exit cleared at its start; nothing in between sets it.
    let now = sim.session.binary_frame();
    if let Some(building) = sim.substrate.entities.get_mut(product)
        && building.mission.current() == MissionId::NONE
        && building.mission.queued() == MissionId::from_known(MissionType::Construction)
    {
        crate::sim::mission::authority::commence_entity_mission(building, now);
    }
    // Ares BuildingClass_KickOutUnit_Firewall (10014A50, hook 0x445355):
    // a firestorm wall section fills the gaps to the sections it links to.
    if rules.ares_form() {
        sim.ares_build_lines(product, (rx, ry), owner, rules, registry, effects);
    }
    if !ty.base_normal
        && crate::sim::build_site::is_defense_crawl_anchor_for_house(
            &sim.debug_tools,
            &sim.houses,
            owner,
            ty,
        )
    {
        crate::sim::ai_base_defense::stamp_defense_crawl_reservation(
            &mut sim.substrate.base_reservations,
            &mut sim.houses,
            sim.map.resolved_terrain.as_ref(),
            rules,
            owner,
            ty,
            rx,
            ry,
        );
    }
    if is_any_dynamic_ai && ty.power > 0 {
        // Immediately invalidate dynamic AI power upon placement so fast 4x/11x
        // construction sees the new plant's output right away instead of over-splicing
        // duplicate plants while the first one is still playing its buildup animation.
        Simulation::invalidate_house_power(&sim.houses, &mut sim.power_states, owner, false);
    }
    true
}

/// VERA improvement: the failures to find a site after which a house VERA
/// AI's commander plays moves the node to the end of its plan.
const COMMANDER_SITE_TRIES: i32 = 3;

/// `0x004454E6..0x00445611`: after a failure, a wall or gate node
/// (`+0x1571`, `+0x16B7`) is removed; any other node's site is forgotten by
/// every node that holds it. Without a node nothing changes.
///
/// VERA improvement: a VERA AI house's extra war factory
/// ([`vera_extra_factory_node`]) then moves to the end of the plan, so the
/// buildings planned after it still go up; the original would choose it
/// again at once and fail again.
fn forget_failed_site(
    houses: &mut Houses,
    debug_tools: &DebugTools,
    rules: &RuleSet,
    owner: InternedId,
    node: Option<usize>,
    site: (i16, i16),
) {
    let Some(index) = node else {
        return;
    };
    let node_type = plan_node(houses, owner, index).type_or_control;
    if rules
        .building_type_at(node_type)
        .is_some_and(|ty| ty.wall || ty.gate)
    {
        remove_node(houses, owner, index);
        return;
    }
    let extra_factory = vera_extra_factory_node(houses, rules, owner, index);
    let is_dynamic_ai = crate::sim::cheats::trainer_is_hyper_ai_house(debug_tools, owner);
    if let Some(house) = houses.get_mut(&owner) {
        // VERA improvement (docs/en/vera-ai.md): a house VERA AI's commander
        // (or dynamic Helper/Warlord AI) counts failures and rotates blocked
        // nodes to the end instead of stalling forever on cramped terrain.
        let commander = house.plays_commander();
        let plan = house.base_plan_mut();
        plan.clear_failed_site(pack_base_plan_cell(i32::from(site.0), i32::from(site.1)));
        if commander || is_dynamic_ai {
            plan.count_failed_site(index);
        }
        let tries_cap = if is_dynamic_ai { 2 } else { COMMANDER_SITE_TRIES };
        let given_up = (commander || is_dynamic_ai)
            && plan
                .nodes()
                .get(index)
                .is_some_and(|node| node.retry_count >= tries_cap);
        if extra_factory || given_up {
            plan.move_to_end(index);
        }
    }
}

/// `0x0044540D..0x004454D4`: a placed `WallTower=` building hands its cell to
/// the first base defense node (`+0x1706`) after its own.
fn carry_wall_tower_site(
    houses: &mut Houses,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
    node: Option<usize>,
    site: (i16, i16),
) {
    let wall_tower = rules
        .general
        .building_types
        .wall_tower
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case(&ty.id));
    // Without a node the index lookup (`vt+0x14`, `0x0042F3D0`) maps the null
    // pointer to `(0 - items) >> 4`, past the count, so no node takes the
    // cell.
    let (true, Some(index)) = (wall_tower, node) else {
        return;
    };
    let Some(house) = houses.get_mut(&owner) else {
        return;
    };
    let defense = house
        .base_plan()
        .nodes()
        .iter()
        .enumerate()
        .skip(index + 1)
        .find(|(_, next)| {
            rules
                .building_type_at(next.type_or_control)
                .is_some_and(|ty| ty.is_base_defense)
        })
        .map(|(defense, _)| defense);
    if let Some(defense) = defense {
        house.base_plan_mut().assign_site(
            defense,
            pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
        );
    }
}

/// `HouseClass::Suggest_New_Object @ 0x004FBD80` for a factory that makes
/// `factory_rtti`: the house's choice of that kind, unchecked: the building
/// choice (`+0x564C`, `0x004FBDDC`) or a choice of `sim::ai_unit_choice`
/// (`+0x5650`, `+0x5654`, `+0x5658`).
///
/// `producer_naval` is the producing building's `Naval=`. NPSE's hook for this
/// read (`0x4FBDAF -> 0xC2F130`) takes the vehicle choice from `+0x16130`
/// while the producer is naval and from `+0x5650` otherwise, so a shipyard
/// stops reading a war factory's pick; an ordinary build has no naval slot and
/// always reads `+0x5650`.
pub(crate) fn suggest_new_object<'r>(
    houses: &Houses,
    rules: &'r RuleSet,
    owner: InternedId,
    factory_rtti: i32,
    producer_naval: bool,
) -> Option<&'r ObjectType> {
    suggest_new_object_with_split(
        houses,
        rules,
        owner,
        factory_rtti,
        producer_naval,
        rules.npatch(),
    )
}

pub(crate) fn suggest_new_object_with_split<'r>(
    houses: &Houses,
    rules: &'r RuleSet,
    owner: InternedId,
    factory_rtti: i32,
    producer_naval: bool,
    split_naval: bool,
) -> Option<&'r ObjectType> {
    let house = houses.get(&owner)?;
    let unit_choice = |kind: UnitChoiceKind| {
        rules.type_array_at(kind.category(), house.ai_unit_choices().get(kind))
    };
    // Steam gamemd, two-level tables4FBE0C/4FBDF8. This one
    // consumer and factory accounting accept object/type aliases, unlike
    // FindFactory's exact class comparison. Other RTTIs return null.
    match FactoryType::for_production_rtti(factory_rtti)? {
        FactoryType::BuildingType => rules.building_type_at(house.ai_production().building_choice),
        FactoryType::UnitType => unit_choice(UnitChoiceKind::of(
            ObjectCategory::Vehicle,
            producer_naval,
            split_naval,
        )?),
        FactoryType::InfantryType => unit_choice(UnitChoiceKind::Infantry),
        FactoryType::AircraftType => unit_choice(UnitChoiceKind::Aircraft),
    }
}

/// `HouseClass`'s `NumConYards` (`ConYards.Count`): the owner's living
/// Construction Yards, limbo excluded. The Phobos `[AI]` gates read it at
/// `0x740A11` (`AIAutoDeployMCV`), `0x739889` (`AISetBaseCenter`) and
/// `0x4FD538` (`AIBiasSpawnCell`). `ConYards` holds `BuildingClass` objects, so
/// a unit whose type carries the flag does not count.
pub(crate) fn con_yard_count(
    entities: &crate::sim::entity_store::EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
) -> usize {
    entities
        .owned_ids(owner, EntityCategory::Structure)
        .iter()
        .filter_map(|&id| entities.get(id))
        .filter(|entity| entity.lifecycle.object_alive() && !entity.in_limbo())
        .filter(|entity| {
            interner
                .object_type(entity.type_ref(), rules)
                .is_some_and(|ty| ty.construction_yard)
        })
        .count()
}

/// `NumConYards > 0`, the `AIAutoDeployMCV` gate's test.
pub(crate) fn owner_has_con_yard(
    entities: &crate::sim::entity_store::EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    con_yard_count(entities, interner, rules, owner) > 0
}

/// Keep enough for a mobile response before expanding the perimeter.
/// A recent major raid justifies more coverage. Surplus cash removes
/// the limit, and existing emplacements can always be replaced.
fn defer_new_defenses(
    substrate: &ObjectSubstrate,
    house: &crate::sim::house_state::HouseState,
    rules: &RuleSet,
    owner: InternedId,
    frame: u32,
) -> bool {
    if !house.plays_commander()
        || house.economy().available_money() >= 3000
        || !house
            .ai_rules(rules)
            .vera_brain_tuning()
            .is_some_and(|t| t.next_gen && !t.turtle)
    {
        return false;
    }
    let under_pressure = house.vera_commander().is_some_and(|commander| {
        let army = &commander.army;
        army.raid >= 3000 && frame.saturating_sub(army.raid_frame) < 1800
    });
    let limit = if under_pressure { 7 } else { 4 };
    house
        .base_plan()
        .nodes()
        .iter()
        .filter(|node| {
            node.filled
                && rules
                    .building_type_at(node.type_or_control)
                    .is_some_and(|ty| ty.is_base_defense)
                && node_building(substrate, owner, node).is_some()
        })
        .nth(limit - 1)
        .is_some()
}

/// `BaseClass::Find_Node @ 0x0042EB50` for BuildingType index `wanted`, or
/// the first open node when `wanted` is -1. A node is open when
/// [`node_satisfied`] rejects it. The nonzero mode arm for -1 (`0x0042EB76`)
/// also asks [`node_may_replan`] for filled nodes and clears the cell if it
/// admits the node (`0x0042EBC3..0x0042EBD1`, zeroed static `0x0089C310`).
pub(crate) fn find_node(
    substrate: &ObjectSubstrate,
    session: &ScenarioSession,
    houses: &mut Houses,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    wanted: i32,
    registry: Option<&OverlayTypeRegistry>,
) -> Option<usize> {
    let policy = session.rule_policy().ai_base();
    let mut index = 0;
    let mut defer = None;
    // The count is re-read every step (`0x0042EBAE`).
    while index < houses.get(&owner)?.base_plan().nodes().len() {
        let node = plan_node(&*houses, owner, index);
        if wanted == -1 {
            // Only generic, unassigned defense slots wait. Leave the slot
            // in the plan and keep looking for economy or tech work.
            if node.type_or_control == -1 && !node.filled {
                let house = houses.get(&owner)?;
                if *defer.get_or_insert_with(|| {
                    defer_new_defenses(substrate, house, rules, owner, session.binary_frame())
                }) {
                    index += 1;
                    continue;
                }
            }
            // Phobos `BaseClass_GetBaseNodeIndex_CheckValidBaseNode @
            // 0x42EB8E` hooks this arm's `0x50CAD0` call: a placed node whose
            // own type is a Construction Yard is invalid, so the plan moves
            // on instead of replanning the yard forever. The mode test
            // (`0x0042EB76`) and the placed byte (`0x0042EB84`) return the
            // node before the hook is reached.
            let forbid_yard_node = rules.phobos()
                && rules.general.ai_forbid_con_yard
                && node.filled
                && rules
                    .building_type_at(node.type_or_control)
                    .is_some_and(|ty| ty.construction_yard);
            if !node_satisfied(substrate, overlays, rules, owner, &node, registry) {
                if policy == AiBasePolicy::RetainAuthoredNodes || !node.filled {
                    return Some(index);
                }
                if !forbid_yard_node
                    && node_may_replan(
                        &substrate.occupancy,
                        &substrate.entities,
                        &*houses,
                        session.binary_frame(),
                        rules,
                        owner,
                        &node,
                    )
                {
                    if let Some(house) = houses.get_mut(&owner) {
                        house.base_plan_mut().assign_site(index, 0);
                    }
                    return Some(index);
                }
            }
        } else if node.type_or_control == wanted
            && !node_satisfied(substrate, overlays, rules, owner, &node, registry)
        {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// `BaseClass @ 0x0042E780`: the node's building stands ([`node_building`]),
/// or a wall node's cell holds its wall overlay or any building.
pub(crate) fn node_satisfied(
    substrate: &ObjectSubstrate,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    node: &BasePlanNode,
    registry: Option<&OverlayTypeRegistry>,
) -> bool {
    node_satisfied_with_interner(substrate, overlays, rules, owner, node, registry, None)
}

pub(crate) fn node_satisfied_with_interner(
    substrate: &ObjectSubstrate,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    node: &BasePlanNode,
    registry: Option<&OverlayTypeRegistry>,
    interner: Option<&StringInterner>,
) -> bool {
    if node_building(substrate, owner, node).is_some() {
        return true;
    }
    let Some(ty) = rules.building_type_at(node.type_or_control) else {
        return false;
    };
    if ty.building_upgrade().host().is_some() {
        if !node.filled {
            return false;
        }
        let Some((rx, ry)) = map_cell(node.packed_cell) else {
            return false;
        };
        return substrate
            .occupancy
            .first_building_on_layer(rx, ry, MovementLayer::Ground)
            .and_then(|id| substrate.entities.get(id))
            .is_some_and(|host| {
                host.owner() == owner
                    && host.is_alive()
                    && !host.in_limbo()
                    && if let Some(int) = interner {
                        host.building_upgrades().types().iter().flatten().any(|&up| {
                            int.resolve(up).eq_ignore_ascii_case(&ty.id)
                        })
                    } else {
                        host.building_upgrades().count() > 0
                    }
            });
    }
    if !ty.wall {
        return false;
    }
    let Some((rx, ry)) = map_cell(node.packed_cell) else {
        return false;
    };
    // `cell+0x44 == ToOverlay(+0xE54)->ArrayIndex` (`0x0042E7CA..0x0042E7D9`).
    let wall_overlay = ty
        .to_overlay
        .as_deref()
        .and_then(|name| registry?.id_for_name(name));
    let overlay = overlays.and_then(|grid| grid.cell(rx, ry).overlay_id);
    (wall_overlay.is_some() && overlay == wall_overlay)
        || substrate
            .occupancy
            .first_building_on_layer(rx, ry, MovementLayer::Ground)
            .is_some()
}

/// `BaseClass @ 0x0042E820`: the house's building of the node's type whose
/// top-left cell is the node's cell. The `PowersUpBuilding=` arm is dormant
/// (module residual).
pub(crate) fn node_building(
    substrate: &ObjectSubstrate,
    owner: InternedId,
    node: &BasePlanNode,
) -> Option<u64> {
    if node.packed_cell == 0 || node.type_or_control < 0 {
        return None;
    }
    let (rx, ry) = map_cell(node.packed_cell)?;
    let id = substrate
        .occupancy
        .first_building_on_layer(rx, ry, MovementLayer::Ground)?;
    let building = substrate.entities.get(id)?;
    ((building.position.rx(), building.position.ry()) == (rx, ry)
        && building.owner() == owner
        && building.seldom.type_facts.base_plan_type_index() == node.type_or_control)
        .then_some(id)
}

/// `HouseClass @ 0x0050CAD0`: whether a filled node whose building is gone
/// may be planned again in the nonzero mode arm of Find_Node. A control node
/// may; a refinery that gathers (a deployed Slave Miner) only while the
/// house has fewer gatherers on the map
/// (`+0x158`) than `AISlaveMinerNumber=` allows. An armed type,
/// a wall next to one of the house's buildings or a power plant may; any other
/// type only once `AIRestrictReplaceTime=` frames have passed since a
/// building of the house was attacked (`+0x54D8`).
fn node_may_replan(
    occupancy: &OccupancyGrid,
    entities: &EntityStore,
    houses: &Houses,
    binary_frame: u32,
    rules: &RuleSet,
    owner: InternedId,
    node: &BasePlanNode,
) -> bool {
    if node.type_or_control < 0 {
        return true;
    }
    let Some(ty) = rules.building_type_at(node.type_or_control) else {
        return false;
    };
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    if ty.resource_destination && ty.resource_gatherer {
        // The Recalc preflight validated this row before the plan existed.
        return rules
            .ai_slave_miner_number
            .get(house.difficulty().table_index())
            .is_some_and(|&allowed| house.tracking().resource_gatherers() < allowed);
    }
    // The only caller already took Find_Node's nonzero mode arm. Native
    // `0x0050CB39` repeats that test here after the refinery case.
    // `TechnoTypeClass::GetWeapon(0) @ 0x007177C0`: the Primary slot.
    if ty.primary().is_some() {
        return true;
    }
    if ty.wall {
        let Some((rx, ry)) = map_cell(node.packed_cell) else {
            return false;
        };
        // `0x00481810` over the eight directions, `0x0047C520` on each.
        return crate::util::direction::DIRECTION_DELTAS
            .iter()
            .any(|&(dx, dy)| {
                let neighbor = map_cell_offset(rx, ry, dx, dy);
                neighbor
                    .and_then(|(nx, ny)| {
                        occupancy.first_building_on_layer(nx, ny, MovementLayer::Ground)
                    })
                    .and_then(|id| entities.get(id))
                    .is_some_and(|building| building.owner() == owner)
            });
    }
    if ty.power > 0 {
        return true;
    }
    house
        .strategy_emergency()
        .last_building_attack_frame()
        .wrapping_add(rules.general.ai_restrict_replace_time)
        <= binary_frame as i32
}

fn plan_node(houses: &Houses, owner: InternedId, index: usize) -> BasePlanNode {
    houses[&owner].base_plan().nodes()[index]
}

/// Phobos `AICleanWallNode` (`0x4451F8`: `MapClass::GetCellAt` then the eight
/// `GetNeighbourCell` directions): any neighbouring building whose type sets
/// `ProtectWithWall=` keeps the wall node.
fn wall_protected_by_neighbour(
    entities: &crate::sim::entity_store::EntityStore,
    interner: &crate::sim::intern::StringInterner,
    occupancy: &crate::sim::occupancy::OccupancyGrid,
    rules: &RuleSet,
    site: (i16, i16),
) -> bool {
    let (Ok(sx), Ok(sy)) = (u16::try_from(site.0), u16::try_from(site.1)) else {
        return false;
    };
    for (dx, dy) in [
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
    ] {
        let Some((cx, cy)) = map_cell_offset(sx, sy, dx, dy) else {
            continue;
        };
        let Some(id) = occupancy.first_building_on_layer(cx, cy, MovementLayer::Ground) else {
            continue;
        };
        let Some(building) = entities.get(id) else {
            continue;
        };
        if interner
            .object_type(building.type_ref(), rules)
            .is_some_and(|ty| ty.protect_with_wall)
        {
            return true;
        }
    }
    false
}

/// `HouseClass::AI_BuildWalls @ 0x0050C340` for house `owner`'s node at
/// `index`: walls the nearest `ProtectWithWall=` building before it
/// ([`wall_nodes`]) with the house's wall type. Whether it wrote any; it
/// makes no draw.
fn build_walls(
    interner: &StringInterner,
    substrate: &ObjectSubstrate,
    houses: &mut Houses,
    rules: &RuleSet,
    owner: InternedId,
    index: usize,
    tech_allowed: impl Fn(&ObjectType) -> bool,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let wall = wall_type(rules, house.side_index());
    if rules.building_type_at(wall).is_some_and(|ty| !tech_allowed(ty)) {
        return false;
    }
    let nodes = house.base_plan().nodes();
    let walls = wall_nodes(nodes, index, wall, |at| {
        let building = substrate
            .entities
            .get(node_building(substrate, owner, &nodes[at])?)?;
        let ty = interner.object_type(building.type_ref(), rules)?;
        ty.protect_with_wall.then(|| {
            (
                (building.position.rx() as i16, building.position.ry() as i16),
                crate::sim::ai_base_site::foundation_size(ty),
            )
        })
    });
    let Some((at, walls)) = walls else {
        return false;
    };
    if let Some(house) = houses.get_mut(&owner) {
        for node in walls {
            house.base_plan_mut().insert_after(at, node);
        }
    }
    true
}

/// `0x0050C346..0x0050C39D`: the first `[AI] ConcreteWalls=` type planned
/// for the side, as its array index; -1 without one, which then inserts `-1`
/// nodes as native does.
fn wall_type(rules: &RuleSet, side_index: i32) -> i32 {
    rules
        .concrete_wall_types
        .iter()
        .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
        .find(|ty| ty.planned_for_side(side_index))
        .map_or(-1, |ty| ty.base_plan_type_index)
}

/// The nodes `0x0050C340` writes, and after which node. From the node before
/// `index` down, the first whose building is `ProtectWithWall=` (`protected`
/// of its index, `0x0042E820`: the building's top-left cell, `+0x9C / 256`,
/// and its foundation) and whose next node is not already of type `wall`
/// (`0x0050C3A1..0x0050C3EB`) gets `wall` nodes on every cell around its
/// foundation, in the order native inserts each right after that node
/// (`0x0050EB70` and its inlined copies), so the plan holds them reversed:
/// per column the top then the bottom cell (`0x0050C4AA..0x0050C604`), per
/// row the left then the right cell (`0x0050C63B..0x0050C793`), then the
/// corners top-left, top-right, bottom-left, bottom-right
/// (`0x0050C79D..0x0050C89A`). Cells are 16-bit words.
fn wall_nodes(
    nodes: &[BasePlanNode],
    index: usize,
    wall: i32,
    mut protected: impl FnMut(usize) -> Option<((i16, i16), (i32, i32))>,
) -> Option<(usize, Vec<BasePlanNode>)> {
    let (at, (x, y), (width, height)) = (0..index.min(nodes.len().saturating_sub(1)))
        .rev()
        .find_map(|at| {
            let (cell, size) = protected(at)?;
            (nodes[at + 1].type_or_control != wall).then_some((at, cell, size))
        })?;
    let (x, y) = (i32::from(x), i32::from(y));
    let (left, top, right, bottom) = (x - 1, y - 1, x + width, y + height);
    let node = |cx: i32, cy: i32| BasePlanNode {
        type_or_control: wall,
        packed_cell: pack_base_plan_cell(cx, cy),
        filled: false,
        retry_count: 0,
    };
    let mut walls = Vec::new();
    for column in 1..=width {
        walls.push(node(left + column, top));
        walls.push(node(left + column, bottom));
    }
    for row in 1..=height {
        walls.push(node(left, top + row));
        walls.push(node(right, top + row));
    }
    for (cx, cy) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        walls.push(node(cx, cy));
    }
    Some((at, walls))
}

#[path = "ai_base_building_helpers.rs"]
mod helpers;
pub(crate) use helpers::{find_upgrade_host_cell_in, house_has_live_or_building_refinery};
use helpers::{
    find_upgrade_host_cell, house_owns_prereq_entry_for_building, map_cell, map_cell_offset,
    remove_node,
};

#[cfg(all(test, tests_sim_a_b))]
#[path = "ai_base_building_tests.rs"]
mod tests;

#[cfg(all(test, tests_sim_a_b))]
#[path = "ai_base_perimeter_tests.rs"]
mod perimeter_tests;
