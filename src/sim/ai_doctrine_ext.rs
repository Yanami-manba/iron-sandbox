// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Extended AI doctrine preset schema (`AiPresetExt`), helper queries, and zero-dependency
//! TOML value/subtable parsing for specialized single-player AI commander profiles.
//!
//! Pure deterministic data structures — driven generically by `RuleSet` with zero mutable globals.

/// Per-category factory expansion caps configured on an [`AiPresetExt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiFactoryCaps {
    pub barracks: Option<u8>,
    pub war_factory: Option<u8>,
    pub airfield: Option<u8>,
    pub runway: Option<u8>,
    pub shipyard: Option<u8>,
    pub runway_types: &'static [&'static str],
}

impl AiFactoryCaps {
    pub const EMPTY: Self = Self {
        barracks: None,
        war_factory: None,
        airfield: None,
        runway: None,
        shipyard: None,
        runway_types: &[],
    };
}

impl Default for AiFactoryCaps {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Weighted production queue entry (`type_id` + relative integer `weight`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiRatioItem {
    pub type_id: &'static str,
    pub weight: u16,
}

impl AiRatioItem {
    pub const EMPTY: Self = Self {
        type_id: "",
        weight: 0,
    };
}

impl Default for AiRatioItem {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Per-type live + queued unit count ceiling for an AI house.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiUnitCap {
    pub type_id: &'static str,
    pub max_alive: u16,
}

impl AiUnitCap {
    pub const EMPTY: Self = Self {
        type_id: "",
        max_alive: 0,
    };
}

impl Default for AiUnitCap {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Difficulty-tier-scaled (`[1x, 2x, 4x, 11x]`) live + queued unit ceiling that also bypasses `BuildLimit=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiScaledUnitCap {
    pub type_id: &'static str,
    pub caps_by_tier: [u16; 4],
}

impl AiScaledUnitCap {
    pub const EMPTY: Self = Self {
        type_id: "",
        caps_by_tier: [0; 4],
    };
}

impl Default for AiScaledUnitCap {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Automatic passenger loadout boarded onto a matching transport vehicle or absorber structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiTransportPayload {
    pub transport_type: &'static str,
    pub passengers: &'static [(&'static str, u8)],
    pub overcapacity: bool,
    pub replace_initial_payload: bool,
}

impl AiTransportPayload {
    pub const EMPTY: Self = Self {
        transport_type: "",
        passengers: &[],
        overcapacity: false,
        replace_initial_payload: false,
    };
}

impl Default for AiTransportPayload {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Gunner turret / weapon-slot whitelist for `Gunner=yes` multi-turret vehicles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiGunnerLoadout {
    pub unit_type: &'static str,
    pub weapon_slots: &'static [u8],
}

impl AiGunnerLoadout {
    pub const EMPTY: Self = Self {
        unit_type: "",
        weapon_slots: &[],
    };
}

impl Default for AiGunnerLoadout {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Periodic airborne transport reinforcement rule anchored on an owned airfield/structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiAirdropReinforcement {
    pub transport_type: &'static str,
    pub passengers: &'static [(&'static str, u8)],
    pub base_interval_frames: u32,
    pub anchor_buildings: &'static [&'static str],
}

impl AiAirdropReinforcement {
    pub const EMPTY: Self = Self {
        transport_type: "",
        passengers: &[],
        base_interval_frames: 1800,
        anchor_buildings: &[],
    };
}

impl Default for AiAirdropReinforcement {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Periodic structure-anchored unit reinforcement, `3x3` Chrono-ambush staging, frontline
/// drop-pod/defense deployment, or overloaded amphibious/subterranean ferry delivery rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiPeriodicSpawn {
    pub anchor_buildings: &'static [&'static str],
    pub composition: &'static [(&'static str, u8)],
    pub interval_frames: u32,
    pub maintain_count: bool,
    pub chrono_strike: bool,
    pub is_naval_staging: bool,
    pub spawn_at_frontline_defense: bool,
    pub drop_pod_frontline: bool,
    pub ferry_transport_type: &'static str,
}

impl AiPeriodicSpawn {
    pub const EMPTY: Self = Self {
        anchor_buildings: &[],
        composition: &[],
        interval_frames: 600,
        maintain_count: false,
        chrono_strike: false,
        is_naval_staging: false,
        spawn_at_frontline_defense: false,
        drop_pod_frontline: false,
        ferry_transport_type: "",
    };
}

impl Default for AiPeriodicSpawn {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Periodic unmanned-vehicle + paradropped-hijacker capture event anchored on an owned structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiUnmannedHijackEvent {
    pub anchor_buildings: &'static [&'static str],
    pub hijacker_type: &'static str,
    pub candidate_vehicles: &'static [&'static str],
    pub interval_frames: u32,
    pub count: u8,
}

impl AiUnmannedHijackEvent {
    pub const EMPTY: Self = Self {
        anchor_buildings: &[],
        hijacker_type: "",
        candidate_vehicles: &[],
        interval_frames: 1800,
        count: 1,
    };
}

impl Default for AiUnmannedHijackEvent {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Multi-gunship wave spawn & dispersed 4-sector orbital strike rule anchored on owned structures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiMultiGunshipSpawn {
    pub anchor_buildings: &'static [&'static str],
    pub gunship_type: &'static str,
    pub wave_count: u8,
    pub max_alive: u8,
    pub min_sector_spacing_cells: u16,
    pub interval_frames: u32,
}

impl AiMultiGunshipSpawn {
    pub const EMPTY: Self = Self {
        anchor_buildings: &[],
        gunship_type: "",
        wave_count: 4,
        max_alive: 8,
        min_sector_spacing_cells: 14,
        interval_frames: 900,
    };
}

impl Default for AiMultiGunshipSpawn {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Periodic strategic mass-airdrop division rule (`8..=10` cargo planes in echelon formation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiStrategicAirdropRule {
    pub plane_count: u8,
    pub base_interval_frames: u32,
    pub extra_vehicles: &'static [&'static str],
}

impl AiStrategicAirdropRule {
    pub const EMPTY: Self = Self {
        plane_count: 10,
        base_interval_frames: 2400,
        extra_vehicles: &[],
    };
}

impl Default for AiStrategicAirdropRule {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Mode-switching micro rule pairing an offensive form (`attack_type`) and defensive shield form (`shield_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiDeployShieldHunter {
    pub attack_type: &'static str,
    pub shield_type: &'static str,
    pub engage_range_leptons: i32,
    pub shield_hp_pct: u8,
}

impl AiDeployShieldHunter {
    pub const EMPTY: Self = Self {
        attack_type: "",
        shield_type: "",
        engage_range_leptons: 0,
        shield_hp_pct: 50,
    };
}

impl Default for AiDeployShieldHunter {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Optional offline warhead EMP stun override configured in `[tuning].warhead_emp_overrides`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiWarheadEmpOverride {
    pub warhead: &'static str,
    pub duration: i32,
    pub cap: i32,
}

impl AiWarheadEmpOverride {
    pub const EMPTY: Self = Self {
        warhead: "",
        duration: 0,
        cap: 0,
    };
}

impl Default for AiWarheadEmpOverride {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Periodic forward deployment of a weighted defense, gated by an owned structure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AiChronoDefensePush {
    pub anchor_buildings: &'static [&'static str],
    pub defense_pool: &'static [(&'static str, u16)],
    pub base_interval_frames: u32,
    pub max_alive: u16,
    pub step_cells: u16,
    pub min_dist_to_target: u16,
    pub max_dist_to_target: u16,
    pub act_as_rally_beacon: bool,
}

/// Extended tactical production, staging, and micro-control schema attached to [`super::AiDoctrinePreset`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiPresetExt {
    pub bypass_campaign_tech_cap: bool,
    pub cross_subfaction: bool,
    pub strict_queues: bool,
    pub factory_caps: AiFactoryCaps,
    pub max_primary_sw: Option<u8>,
    pub max_secondary_sw: Option<u8>,
    pub defense_after_production: bool,
    pub defense_build_time_pct: u16,
    pub defense_power_drain_pct: u16,
    pub bypass_build_limit_types: &'static [&'static str],
    pub forbidden_buildings: &'static [&'static str],
    pub defense_crawl: bool,
    pub infantry_queue: &'static [AiRatioItem],
    pub vehicle_queue: &'static [AiRatioItem],
    pub aircraft_queue: &'static [AiRatioItem],
    pub naval_queue: &'static [AiRatioItem],
    pub defense_queue: &'static [AiRatioItem],
    pub unit_caps: &'static [AiUnitCap],
    pub scaled_unit_caps: &'static [AiScaledUnitCap],
    pub pre_t3_only_units: &'static [&'static str],
    pub transport_payloads: &'static [AiTransportPayload],
    pub gunner_loadouts: &'static [AiGunnerLoadout],
    pub airdrop_reinforcements: &'static [AiAirdropReinforcement],
    pub building_periodic_spawns: &'static [AiPeriodicSpawn],
    pub unmanned_hijack_events: &'static [AiUnmannedHijackEvent],
    pub multi_gunship_spawns: &'static [AiMultiGunshipSpawn],
    pub seizer_hit_and_run_units: &'static [&'static str],
    pub strategic_airdrop: Option<AiStrategicAirdropRule>,
    pub disable_default_offensive_chrono: bool,
    pub abductor_auto_release_units: &'static [&'static str],
    pub deploy_shield_hunters: &'static [AiDeployShieldHunter],
    pub high_threat_only_units: &'static [&'static str],
    pub building_hunter_units: &'static [&'static str],
    pub decapitation_units: &'static [&'static str],
    pub kamikaze_rush_units: &'static [&'static str],
    pub chrono_defense_push: Option<AiChronoDefensePush>,
    pub frontline_defense_anchor_types: &'static [&'static str],
}

impl Default for AiPresetExt {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl AiPresetExt {
    pub const EMPTY: Self = Self {
        bypass_campaign_tech_cap: false,
        cross_subfaction: false,
        strict_queues: false,
        factory_caps: AiFactoryCaps::EMPTY,
        max_primary_sw: None,
        max_secondary_sw: None,
        defense_after_production: false,
        defense_build_time_pct: 100,
        defense_power_drain_pct: 100,
        bypass_build_limit_types: &[],
        forbidden_buildings: &[],
        defense_crawl: false,
        infantry_queue: &[],
        vehicle_queue: &[],
        aircraft_queue: &[],
        naval_queue: &[],
        defense_queue: &[],
        unit_caps: &[],
        scaled_unit_caps: &[],
        pre_t3_only_units: &[],
        transport_payloads: &[],
        gunner_loadouts: &[],
        airdrop_reinforcements: &[],
        building_periodic_spawns: &[],
        unmanned_hijack_events: &[],
        multi_gunship_spawns: &[],
        seizer_hit_and_run_units: &[],
        strategic_airdrop: None,
        disable_default_offensive_chrono: false,
        abductor_auto_release_units: &[],
        deploy_shield_hunters: &[],
        high_threat_only_units: &[],
        building_hunter_units: &[],
        decapitation_units: &[],
        kamikaze_rush_units: &[],
        chrono_defense_push: None,
        frontline_defense_anchor_types: &[],
    };

    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }

    /// Case-insensitive membership check across all 5 production/defense queues, `unit_caps`,
    /// `scaled_unit_caps`, `pre_t3_only_units`, `bypass_build_limit_types`, `factory_caps.runway_types`,
    /// `transport_payloads` (transport + passengers), `gunner_loadouts`, `airdrop_reinforcements`
    /// (transport + passengers + anchors), `building_periodic_spawns` (composition + anchors +
    /// `ferry_transport_type`), `unmanned_hijack_events`, `multi_gunship_spawns`,
    /// `seizer_hit_and_run_units`, `strategic_airdrop.extra_vehicles`, `deploy_shield_hunters`
    /// (attack + shield), chrono defense anchors and pool, and all 6 specialized micro unit lists.
    pub fn is_whitelisted_type(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        if q.is_empty() {
            return false;
        }
        let eq = |s: &str| !s.is_empty() && s.eq_ignore_ascii_case(q);
        let in_slice = |list: &[&str]| list.iter().any(|s| eq(s));
        let in_queue = |list: &[AiRatioItem]| list.iter().any(|item| eq(item.type_id));
        let in_pairs = |list: &[(&str, u8)]| list.iter().any(|(id, _)| eq(id));

        in_queue(self.infantry_queue)
            || in_queue(self.vehicle_queue)
            || in_queue(self.aircraft_queue)
            || in_queue(self.naval_queue)
            || in_queue(self.defense_queue)
            || self.unit_caps.iter().any(|c| eq(c.type_id))
            || self.scaled_unit_caps.iter().any(|c| eq(c.type_id))
            || in_slice(self.pre_t3_only_units)
            || in_slice(self.bypass_build_limit_types)
            || in_slice(self.factory_caps.runway_types)
            || self
                .transport_payloads
                .iter()
                .any(|p| eq(p.transport_type) || in_pairs(p.passengers))
            || self.gunner_loadouts.iter().any(|g| eq(g.unit_type))
            || self.airdrop_reinforcements.iter().any(|a| {
                eq(a.transport_type) || in_pairs(a.passengers) || in_slice(a.anchor_buildings)
            })
            || self.building_periodic_spawns.iter().any(|s| {
                in_pairs(s.composition)
                    || in_slice(s.anchor_buildings)
                    || eq(s.ferry_transport_type)
            })
            || self.unmanned_hijack_events.iter().any(|u| {
                eq(u.hijacker_type)
                    || in_slice(u.candidate_vehicles)
                    || in_slice(u.anchor_buildings)
            })
            || self
                .multi_gunship_spawns
                .iter()
                .any(|m| eq(m.gunship_type) || in_slice(m.anchor_buildings))
            || in_slice(self.seizer_hit_and_run_units)
            || self
                .strategic_airdrop
                .as_ref()
                .is_some_and(|sa| in_slice(sa.extra_vehicles))
            || self
                .deploy_shield_hunters
                .iter()
                .any(|h| eq(h.attack_type) || eq(h.shield_type))
            || in_slice(self.abductor_auto_release_units)
            || in_slice(self.high_threat_only_units)
            || in_slice(self.building_hunter_units)
            || in_slice(self.decapitation_units)
            || in_slice(self.kamikaze_rush_units)
            || self.chrono_defense_push.is_some_and(|push| {
                in_slice(push.anchor_buildings) || push.defense_pool.iter().any(|(id, _)| eq(id))
            })
            || in_slice(self.frontline_defense_anchor_types)
    }

    /// Alias of [`Self::is_whitelisted_type`] for explicit unit/type unlock checks.
    pub fn is_explicitly_whitelisted_unit(&self, type_id: &str) -> bool {
        self.is_whitelisted_type(type_id)
    }

    /// Whether `type_id` is explicitly listed with positive weight in `infantry_queue`,
    /// `vehicle_queue`, `aircraft_queue`, or `naval_queue`.
    pub fn explicitly_queues_unit(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        if q.is_empty() {
            return false;
        }
        let in_queue = |list: &[AiRatioItem]| {
            list.iter()
                .any(|item| item.weight > 0 && item.type_id.eq_ignore_ascii_case(q))
        };
        in_queue(self.infantry_queue)
            || in_queue(self.vehicle_queue)
            || in_queue(self.aircraft_queue)
            || in_queue(self.naval_queue)
    }

    /// Whether `type_id` is explicitly listed with positive weight in `defense_queue`.
    pub fn is_in_defense_queue(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .defense_queue
                .iter()
                .any(|item| item.weight > 0 && item.type_id.eq_ignore_ascii_case(q))
    }

    /// Configured static maximum alive + queued count for `type_id`, if capped in `unit_caps`.
    pub fn unit_cap_for(&self, type_id: &str) -> Option<u16> {
        let q = type_id.trim();
        if q.is_empty() {
            return None;
        }
        self.unit_caps
            .iter()
            .find(|c| c.type_id.eq_ignore_ascii_case(q))
            .map(|c| c.max_alive)
    }

    /// Effective per-tier (`0 = 1x`, `1 = 2x`, `2 = 4x`, `3 = 11x`) maximum alive + queued count
    /// for `type_id`, checking `scaled_unit_caps` first and falling back to `unit_caps`.
    pub fn effective_unit_cap(&self, type_id: &str, tier_idx: usize) -> Option<u16> {
        let q = type_id.trim();
        if q.is_empty() {
            return None;
        }
        let clamped_tier = tier_idx.min(3);
        if let Some(scaled) = self
            .scaled_unit_caps
            .iter()
            .find(|c| c.type_id.eq_ignore_ascii_case(q))
        {
            return Some(scaled.caps_by_tier[clamped_tier]);
        }
        self.unit_cap_for(q)
    }

    /// Whether `type_id` ignores its ruleset `BuildLimit=` for this AI preset (either listed in
    /// `bypass_build_limit_types` or governed by `scaled_unit_caps`).
    pub fn bypasses_build_limit(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && (self
                .bypass_build_limit_types
                .iter()
                .any(|s| s.eq_ignore_ascii_case(q))
                || self
                    .scaled_unit_caps
                    .iter()
                    .any(|c| c.type_id.eq_ignore_ascii_case(q)))
    }

    /// Whether `type_id` is an early-game feint unit that stops producing once T3 tech stands.
    pub fn is_pre_t3_only_unit(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .pre_t3_only_units
                .iter()
                .any(|s| s.eq_ignore_ascii_case(q))
    }

    /// Configured `Gunner=yes` weapon-slot loadout for `type_id`, if any.
    pub fn find_gunner_loadout(&self, type_id: &str) -> Option<&AiGunnerLoadout> {
        let q = type_id.trim();
        if q.is_empty() {
            return None;
        }
        self.gunner_loadouts
            .iter()
            .find(|g| g.unit_type.eq_ignore_ascii_case(q))
    }

    /// Whether `type_id` is managed by `multi_gunship_spawns` dispersed sector micro.
    pub fn is_multi_gunship_unit(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .multi_gunship_spawns
                .iter()
                .any(|m| m.gunship_type.eq_ignore_ascii_case(q))
    }

    /// Whether `type_id` is managed by `seizer_hit_and_run_units` 1-capture RTB micro.
    pub fn is_seizer_hit_and_run_unit(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .seizer_hit_and_run_units
                .iter()
                .any(|s| s.eq_ignore_ascii_case(q))
    }

    /// Whether `type_id` is an aircraft owned by specialized hit-and-run or 4-sector gunship micro
    /// (excluded from generic `vera_commander` strike groups and `air_interception` dogfights).
    pub fn is_special_micro_aircraft(&self, type_id: &str) -> bool {
        self.is_seizer_hit_and_run_unit(type_id) || self.is_multi_gunship_unit(type_id)
    }

    /// Whether `type_id` is forbidden from being constructed by this AI preset.
    pub fn forbids_building(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .forbidden_buildings
                .iter()
                .any(|s| s.eq_ignore_ascii_case(q))
    }

    /// Whether `type_id` is counted against `factory_caps.runway` rather than `factory_caps.airfield`.
    pub fn is_runway_type(&self, type_id: &str) -> bool {
        let q = type_id.trim();
        !q.is_empty()
            && self
                .factory_caps
                .runway_types
                .iter()
                .any(|s| s.eq_ignore_ascii_case(q))
    }

    /// Configured automatic passenger loadout for `transport_id`, if any.
    pub fn payload_for(&self, transport_id: &str) -> Option<&AiTransportPayload> {
        let q = transport_id.trim();
        if q.is_empty() {
            return None;
        }
        self.transport_payloads
            .iter()
            .find(|p| p.transport_type.eq_ignore_ascii_case(q))
    }
}

/// Owned representation of [`AiFactoryCaps`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiFactoryCaps {
    pub barracks: Option<u8>,
    pub war_factory: Option<u8>,
    pub airfield: Option<u8>,
    pub runway: Option<u8>,
    pub shipyard: Option<u8>,
    pub runway_types: Vec<String>,
}

/// Owned representation of [`AiRatioItem`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiRatioItem {
    pub type_id: String,
    pub weight: u16,
}

/// Owned representation of [`AiUnitCap`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiUnitCap {
    pub type_id: String,
    pub max_alive: u16,
}

/// Owned representation of [`AiScaledUnitCap`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiScaledUnitCap {
    pub type_id: String,
    pub caps_by_tier: [u16; 4],
}

/// Owned representation of [`AiTransportPayload`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiTransportPayload {
    pub transport_type: String,
    pub passengers: Vec<(String, u8)>,
    pub overcapacity: bool,
    pub replace_initial_payload: bool,
}

/// Owned representation of [`AiGunnerLoadout`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiGunnerLoadout {
    pub unit_type: String,
    pub weapon_slots: Vec<u8>,
}

/// Owned representation of [`AiAirdropReinforcement`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiAirdropReinforcement {
    pub transport_type: String,
    pub passengers: Vec<(String, u8)>,
    pub base_interval_frames: u32,
    pub anchor_buildings: Vec<String>,
}

impl Default for OwnedAiAirdropReinforcement {
    fn default() -> Self {
        Self {
            transport_type: String::new(),
            passengers: Vec::new(),
            base_interval_frames: 1800,
            anchor_buildings: Vec::new(),
        }
    }
}

/// Owned representation of [`AiPeriodicSpawn`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiPeriodicSpawn {
    pub anchor_buildings: Vec<String>,
    pub composition: Vec<(String, u8)>,
    pub interval_frames: u32,
    pub maintain_count: bool,
    pub chrono_strike: bool,
    pub is_naval_staging: bool,
    pub spawn_at_frontline_defense: bool,
    pub drop_pod_frontline: bool,
    pub ferry_transport_type: String,
}

impl Default for OwnedAiPeriodicSpawn {
    fn default() -> Self {
        Self {
            anchor_buildings: Vec::new(),
            composition: Vec::new(),
            interval_frames: 600,
            maintain_count: false,
            chrono_strike: false,
            is_naval_staging: false,
            spawn_at_frontline_defense: false,
            drop_pod_frontline: false,
            ferry_transport_type: String::new(),
        }
    }
}

/// Owned representation of [`AiUnmannedHijackEvent`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiUnmannedHijackEvent {
    pub anchor_buildings: Vec<String>,
    pub hijacker_type: String,
    pub candidate_vehicles: Vec<String>,
    pub interval_frames: u32,
    pub count: u8,
}

impl Default for OwnedAiUnmannedHijackEvent {
    fn default() -> Self {
        Self {
            anchor_buildings: Vec::new(),
            hijacker_type: String::new(),
            candidate_vehicles: Vec::new(),
            interval_frames: 1800,
            count: 1,
        }
    }
}

/// Owned representation of [`AiMultiGunshipSpawn`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiMultiGunshipSpawn {
    pub anchor_buildings: Vec<String>,
    pub gunship_type: String,
    pub wave_count: u8,
    pub max_alive: u8,
    pub min_sector_spacing_cells: u16,
    pub interval_frames: u32,
}

impl Default for OwnedAiMultiGunshipSpawn {
    fn default() -> Self {
        Self {
            anchor_buildings: Vec::new(),
            gunship_type: String::new(),
            wave_count: 4,
            max_alive: 8,
            min_sector_spacing_cells: 14,
            interval_frames: 900,
        }
    }
}

/// Owned representation of [`AiStrategicAirdropRule`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiStrategicAirdropRule {
    pub plane_count: u8,
    pub base_interval_frames: u32,
    pub extra_vehicles: Vec<String>,
}

impl Default for OwnedAiStrategicAirdropRule {
    fn default() -> Self {
        Self {
            plane_count: 10,
            base_interval_frames: 2400,
            extra_vehicles: Vec::new(),
        }
    }
}

/// Owned representation of [`AiDeployShieldHunter`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiDeployShieldHunter {
    pub attack_type: String,
    pub shield_type: String,
    pub engage_range_leptons: i32,
    pub shield_hp_pct: u8,
}

impl Default for OwnedAiDeployShieldHunter {
    fn default() -> Self {
        Self {
            attack_type: String::new(),
            shield_type: String::new(),
            engage_range_leptons: 2176,
            shield_hp_pct: 50,
        }
    }
}

/// Owned representation of [`AiWarheadEmpOverride`] prior to static catalog interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiWarheadEmpOverride {
    pub warhead: String,
    pub duration: i32,
    pub cap: i32,
}

/// Owned representation of [`AiChronoDefensePush`] before profile interning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiChronoDefensePush {
    pub anchor_buildings: Vec<String>,
    pub defense_pool: Vec<OwnedAiRatioItem>,
    pub base_interval_frames: u32,
    pub max_alive: u16,
    pub step_cells: u16,
    pub min_dist_to_target: u16,
    pub max_dist_to_target: u16,
    pub act_as_rally_beacon: bool,
}

/// Owned representation of [`AiPresetExt`] prior to static catalog interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiPresetExt {
    pub bypass_campaign_tech_cap: bool,
    pub cross_subfaction: bool,
    pub strict_queues: bool,
    pub factory_caps: OwnedAiFactoryCaps,
    pub max_primary_sw: Option<u8>,
    pub max_secondary_sw: Option<u8>,
    pub defense_after_production: bool,
    pub defense_build_time_pct: u16,
    pub defense_power_drain_pct: u16,
    pub bypass_build_limit_types: Vec<String>,
    pub forbidden_buildings: Vec<String>,
    pub defense_crawl: bool,
    pub infantry_queue: Vec<OwnedAiRatioItem>,
    pub vehicle_queue: Vec<OwnedAiRatioItem>,
    pub aircraft_queue: Vec<OwnedAiRatioItem>,
    pub naval_queue: Vec<OwnedAiRatioItem>,
    pub defense_queue: Vec<OwnedAiRatioItem>,
    pub unit_caps: Vec<OwnedAiUnitCap>,
    pub scaled_unit_caps: Vec<OwnedAiScaledUnitCap>,
    pub pre_t3_only_units: Vec<String>,
    pub transport_payloads: Vec<OwnedAiTransportPayload>,
    pub gunner_loadouts: Vec<OwnedAiGunnerLoadout>,
    pub airdrop_reinforcements: Vec<OwnedAiAirdropReinforcement>,
    pub building_periodic_spawns: Vec<OwnedAiPeriodicSpawn>,
    pub unmanned_hijack_events: Vec<OwnedAiUnmannedHijackEvent>,
    pub multi_gunship_spawns: Vec<OwnedAiMultiGunshipSpawn>,
    pub seizer_hit_and_run_units: Vec<String>,
    pub strategic_airdrop: Option<OwnedAiStrategicAirdropRule>,
    pub disable_default_offensive_chrono: bool,
    pub abductor_auto_release_units: Vec<String>,
    pub deploy_shield_hunters: Vec<OwnedAiDeployShieldHunter>,
    pub high_threat_only_units: Vec<String>,
    pub building_hunter_units: Vec<String>,
    pub decapitation_units: Vec<String>,
    pub kamikaze_rush_units: Vec<String>,
    pub chrono_defense_push: Option<OwnedAiChronoDefensePush>,
    pub frontline_defense_anchor_types: Vec<String>,
}

impl Default for OwnedAiPresetExt {
    fn default() -> Self {
        Self {
            bypass_campaign_tech_cap: false,
            cross_subfaction: false,
            strict_queues: false,
            factory_caps: OwnedAiFactoryCaps::default(),
            max_primary_sw: None,
            max_secondary_sw: None,
            defense_after_production: false,
            defense_build_time_pct: 100,
            defense_power_drain_pct: 100,
            bypass_build_limit_types: Vec::new(),
            forbidden_buildings: Vec::new(),
            defense_crawl: false,
            infantry_queue: Vec::new(),
            vehicle_queue: Vec::new(),
            aircraft_queue: Vec::new(),
            naval_queue: Vec::new(),
            defense_queue: Vec::new(),
            unit_caps: Vec::new(),
            scaled_unit_caps: Vec::new(),
            pre_t3_only_units: Vec::new(),
            transport_payloads: Vec::new(),
            gunner_loadouts: Vec::new(),
            airdrop_reinforcements: Vec::new(),
            building_periodic_spawns: Vec::new(),
            unmanned_hijack_events: Vec::new(),
            multi_gunship_spawns: Vec::new(),
            seizer_hit_and_run_units: Vec::new(),
            strategic_airdrop: None,
            disable_default_offensive_chrono: false,
            abductor_auto_release_units: Vec::new(),
            deploy_shield_hunters: Vec::new(),
            high_threat_only_units: Vec::new(),
            building_hunter_units: Vec::new(),
            decapitation_units: Vec::new(),
            kamikaze_rush_units: Vec::new(),
            chrono_defense_push: None,
            frontline_defense_anchor_types: Vec::new(),
        }
    }
}

impl OwnedAiPresetExt {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub(super) fn leak_str(s: String) -> &'static str {
    if s.is_empty() {
        ""
    } else {
        Box::leak(s.into_boxed_str())
    }
}

fn leak_str_slice(list: Vec<String>) -> &'static [&'static str] {
    if list.is_empty() {
        return &[];
    }
    let leaked: Vec<&'static str> = list.into_iter().map(leak_str).collect();
    Box::leak(leaked.into_boxed_slice())
}

fn leak_u8_slice(list: Vec<u8>) -> &'static [u8] {
    if list.is_empty() {
        return &[];
    }
    Box::leak(list.into_boxed_slice())
}

fn leak_box_slice<T>(list: Vec<T>) -> &'static [T] {
    if list.is_empty() {
        &[]
    } else {
        Box::leak(list.into_boxed_slice())
    }
}

fn leak_pair_slice(list: Vec<(String, u8)>) -> &'static [(&'static str, u8)] {
    if list.is_empty() {
        return &[];
    }
    let leaked: Vec<(&'static str, u8)> = list
        .into_iter()
        .map(|(id, count)| (leak_str(id), count))
        .collect();
    Box::leak(leaked.into_boxed_slice())
}

fn leak_ratio_slice(list: Vec<OwnedAiRatioItem>) -> &'static [AiRatioItem] {
    if list.is_empty() {
        return &[];
    }
    let leaked: Vec<AiRatioItem> = list
        .into_iter()
        .map(|item| AiRatioItem {
            type_id: leak_str(item.type_id),
            weight: item.weight,
        })
        .collect();
    Box::leak(leaked.into_boxed_slice())
}

pub(super) fn leak_emp_override_slice(
    list: Vec<OwnedAiWarheadEmpOverride>,
) -> &'static [AiWarheadEmpOverride] {
    let leaked: Vec<AiWarheadEmpOverride> = list
        .into_iter()
        .map(|e| AiWarheadEmpOverride {
            warhead: leak_str(e.warhead),
            duration: e.duration,
            cap: e.cap,
        })
        .collect();
    leak_box_slice(leaked)
}

pub(super) fn leak_owned_preset_ext(owned: OwnedAiPresetExt) -> &'static AiPresetExt {
    if owned.is_empty() {
        return &AiPresetExt::EMPTY;
    }
    let unit_caps: Vec<AiUnitCap> = owned
        .unit_caps
        .into_iter()
        .map(|c| AiUnitCap {
            type_id: leak_str(c.type_id),
            max_alive: c.max_alive,
        })
        .collect();
    let scaled_caps: Vec<AiScaledUnitCap> = owned
        .scaled_unit_caps
        .into_iter()
        .map(|c| AiScaledUnitCap {
            type_id: leak_str(c.type_id),
            caps_by_tier: c.caps_by_tier,
        })
        .collect();
    let payloads: Vec<AiTransportPayload> = owned
        .transport_payloads
        .into_iter()
        .map(|p| AiTransportPayload {
            transport_type: leak_str(p.transport_type),
            passengers: leak_pair_slice(p.passengers),
            overcapacity: p.overcapacity,
            replace_initial_payload: p.replace_initial_payload,
        })
        .collect();
    let gunners: Vec<AiGunnerLoadout> = owned
        .gunner_loadouts
        .into_iter()
        .map(|g| AiGunnerLoadout {
            unit_type: leak_str(g.unit_type),
            weapon_slots: leak_u8_slice(g.weapon_slots),
        })
        .collect();
    let airdrops: Vec<AiAirdropReinforcement> = owned
        .airdrop_reinforcements
        .into_iter()
        .map(|a| AiAirdropReinforcement {
            transport_type: leak_str(a.transport_type),
            passengers: leak_pair_slice(a.passengers),
            base_interval_frames: a.base_interval_frames,
            anchor_buildings: leak_str_slice(a.anchor_buildings),
        })
        .collect();
    let periodic: Vec<AiPeriodicSpawn> = owned
        .building_periodic_spawns
        .into_iter()
        .map(|s| AiPeriodicSpawn {
            anchor_buildings: leak_str_slice(s.anchor_buildings),
            composition: leak_pair_slice(s.composition),
            interval_frames: s.interval_frames,
            maintain_count: s.maintain_count,
            chrono_strike: s.chrono_strike,
            is_naval_staging: s.is_naval_staging,
            spawn_at_frontline_defense: s.spawn_at_frontline_defense,
            drop_pod_frontline: s.drop_pod_frontline,
            ferry_transport_type: leak_str(s.ferry_transport_type),
        })
        .collect();
    let hijacks: Vec<AiUnmannedHijackEvent> = owned
        .unmanned_hijack_events
        .into_iter()
        .map(|u| AiUnmannedHijackEvent {
            anchor_buildings: leak_str_slice(u.anchor_buildings),
            hijacker_type: leak_str(u.hijacker_type),
            candidate_vehicles: leak_str_slice(u.candidate_vehicles),
            interval_frames: u.interval_frames,
            count: u.count,
        })
        .collect();
    let gunships: Vec<AiMultiGunshipSpawn> = owned
        .multi_gunship_spawns
        .into_iter()
        .map(|m| AiMultiGunshipSpawn {
            anchor_buildings: leak_str_slice(m.anchor_buildings),
            gunship_type: leak_str(m.gunship_type),
            wave_count: m.wave_count,
            max_alive: m.max_alive,
            min_sector_spacing_cells: m.min_sector_spacing_cells,
            interval_frames: m.interval_frames,
        })
        .collect();
    let strategic_airdrop = owned.strategic_airdrop.map(|sa| AiStrategicAirdropRule {
        plane_count: sa.plane_count,
        base_interval_frames: sa.base_interval_frames,
        extra_vehicles: leak_str_slice(sa.extra_vehicles),
    });
    let shield_hunters: Vec<AiDeployShieldHunter> = owned
        .deploy_shield_hunters
        .into_iter()
        .map(|h| AiDeployShieldHunter {
            attack_type: leak_str(h.attack_type),
            shield_type: leak_str(h.shield_type),
            engage_range_leptons: h.engage_range_leptons,
            shield_hp_pct: h.shield_hp_pct,
        })
        .collect();
    let ext = AiPresetExt {
        bypass_campaign_tech_cap: owned.bypass_campaign_tech_cap,
        cross_subfaction: owned.cross_subfaction,
        strict_queues: owned.strict_queues,
        factory_caps: AiFactoryCaps {
            barracks: owned.factory_caps.barracks,
            war_factory: owned.factory_caps.war_factory,
            airfield: owned.factory_caps.airfield,
            runway: owned.factory_caps.runway,
            shipyard: owned.factory_caps.shipyard,
            runway_types: leak_str_slice(owned.factory_caps.runway_types),
        },
        max_primary_sw: owned.max_primary_sw,
        max_secondary_sw: owned.max_secondary_sw,
        defense_after_production: owned.defense_after_production,
        defense_build_time_pct: owned.defense_build_time_pct,
        defense_power_drain_pct: owned.defense_power_drain_pct,
        bypass_build_limit_types: leak_str_slice(owned.bypass_build_limit_types),
        forbidden_buildings: leak_str_slice(owned.forbidden_buildings),
        defense_crawl: owned.defense_crawl,
        infantry_queue: leak_ratio_slice(owned.infantry_queue),
        vehicle_queue: leak_ratio_slice(owned.vehicle_queue),
        aircraft_queue: leak_ratio_slice(owned.aircraft_queue),
        naval_queue: leak_ratio_slice(owned.naval_queue),
        defense_queue: leak_ratio_slice(owned.defense_queue),
        unit_caps: leak_box_slice(unit_caps),
        scaled_unit_caps: leak_box_slice(scaled_caps),
        pre_t3_only_units: leak_str_slice(owned.pre_t3_only_units),
        transport_payloads: leak_box_slice(payloads),
        gunner_loadouts: leak_box_slice(gunners),
        airdrop_reinforcements: leak_box_slice(airdrops),
        building_periodic_spawns: leak_box_slice(periodic),
        unmanned_hijack_events: leak_box_slice(hijacks),
        multi_gunship_spawns: leak_box_slice(gunships),
        seizer_hit_and_run_units: leak_str_slice(owned.seizer_hit_and_run_units),
        strategic_airdrop,
        disable_default_offensive_chrono: owned.disable_default_offensive_chrono,
        abductor_auto_release_units: leak_str_slice(owned.abductor_auto_release_units),
        deploy_shield_hunters: leak_box_slice(shield_hunters),
        high_threat_only_units: leak_str_slice(owned.high_threat_only_units),
        building_hunter_units: leak_str_slice(owned.building_hunter_units),
        decapitation_units: leak_str_slice(owned.decapitation_units),
        kamikaze_rush_units: leak_str_slice(owned.kamikaze_rush_units),
        chrono_defense_push: owned.chrono_defense_push.map(|push| AiChronoDefensePush {
            anchor_buildings: leak_str_slice(push.anchor_buildings),
            defense_pool: leak_box_slice(
                push.defense_pool
                    .into_iter()
                    .map(|item| (leak_str(item.type_id), item.weight))
                    .collect(),
            ),
            base_interval_frames: push.base_interval_frames,
            max_alive: push.max_alive,
            step_cells: push.step_cells,
            min_dist_to_target: push.min_dist_to_target,
            max_dist_to_target: push.max_dist_to_target,
            act_as_rally_beacon: push.act_as_rally_beacon,
        }),
        frontline_defense_anchor_types: leak_str_slice(owned.frontline_defense_anchor_types),
    };
    Box::leak(Box::new(ext))
}

// ============================================================================
// Recursive TOML 1.0 Value & Subtable Parser Helpers
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TomlVal {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<TomlVal>),
    Table(Vec<(String, TomlVal)>),
}

/// Returns `Ok(true)` when `[` / `{` brackets and `"` quotes in `expr` are fully balanced.
pub(super) fn is_toml_value_balanced(expr: &str, line_no: usize) -> Result<bool, String> {
    let mut in_quotes = false;
    let mut escaped = false;
    let mut brackets: i32 = 0;
    let mut braces: i32 = 0;
    for ch in expr.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        match ch {
            '[' => brackets += 1,
            ']' => {
                brackets -= 1;
                if brackets < 0 {
                    return Err(format!("line {line_no}: unmatched closing ']'"));
                }
            }
            '{' => braces += 1,
            '}' => {
                braces -= 1;
                if braces < 0 {
                    return Err(format!("line {line_no}: unmatched closing '}}'"));
                }
            }
            _ => {}
        }
    }
    if in_quotes {
        return Err(format!("line {line_no}: unterminated string literal"));
    }
    Ok(brackets == 0 && braces == 0)
}

fn split_top_level_comma(body: &str, line_no: usize) -> Result<Vec<&str>, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    let mut brackets = 0i32;
    let mut braces = 0i32;
    for (idx, ch) in trimmed.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        match ch {
            '[' => brackets += 1,
            ']' => brackets -= 1,
            '{' => braces += 1,
            '}' => braces -= 1,
            ',' if brackets == 0 && braces == 0 => {
                let seg = trimmed[start..idx].trim();
                if !seg.is_empty() {
                    parts.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if in_quotes || brackets != 0 || braces != 0 {
        return Err(format!("line {line_no}: unbalanced delimiters in '{trimmed}'"));
    }
    let tail = trimmed[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    Ok(parts)
}

const MAX_TOML_NESTING_DEPTH: usize = 32;

pub(super) fn parse_toml_val(raw: &str, line_no: usize) -> Result<TomlVal, String> {
    parse_toml_val_depth(raw, line_no, 0)
}

fn parse_toml_val_depth(raw: &str, line_no: usize, depth: usize) -> Result<TomlVal, String> {
    if depth > MAX_TOML_NESTING_DEPTH {
        return Err(format!(
            "line {line_no}: TOML value nesting exceeds max depth ({MAX_TOML_NESTING_DEPTH})"
        ));
    }
    let t = raw.trim();
    if t.is_empty() {
        return Err(format!("line {line_no}: empty TOML value"));
    }
    if t.starts_with('"') {
        let s = super::parse_toml_quoted_string(t, line_no)?;
        return Ok(TomlVal::Str(s));
    }
    if t == "true" {
        return Ok(TomlVal::Bool(true));
    }
    if t == "false" {
        return Ok(TomlVal::Bool(false));
    }
    if t.starts_with('[') && t.ends_with(']') {
        if depth >= MAX_TOML_NESTING_DEPTH {
            return Err(format!(
                "line {line_no}: TOML value nesting exceeds max depth ({MAX_TOML_NESTING_DEPTH})"
            ));
        }
        let inner = &t[1..t.len() - 1];
        let elems = split_top_level_comma(inner, line_no)?;
        let mut out = Vec::with_capacity(elems.len());
        for e in elems {
            out.push(parse_toml_val_depth(e, line_no, depth + 1)?);
        }
        return Ok(TomlVal::Array(out));
    }
    if t.starts_with('{') && t.ends_with('}') {
        if depth >= MAX_TOML_NESTING_DEPTH {
            return Err(format!(
                "line {line_no}: TOML value nesting exceeds max depth ({MAX_TOML_NESTING_DEPTH})"
            ));
        }
        let inner = &t[1..t.len() - 1];
        let fields = split_top_level_comma(inner, line_no)?;
        let mut out = Vec::with_capacity(fields.len());
        for f in fields {
            let Some((rk, rv)) = f.split_once('=') else {
                return Err(format!(
                    "line {line_no}: expected 'key = value' inside inline table, got '{f}'"
                ));
            };
            let k = parse_table_key(rk, line_no)?;
            let v = parse_toml_val_depth(rv, line_no, depth + 1)?;
            out.push((k, v));
        }
        return Ok(TomlVal::Table(out));
    }
    let clean_num = t.replace('_', "");
    if let Ok(i) = clean_num.parse::<i64>() {
        return Ok(TomlVal::Int(i));
    }
    if let Ok(f) = clean_num.parse::<f64>()
        && f.is_finite()
    {
        return Ok(TomlVal::Float(f));
    }
    Err(format!("line {line_no}: invalid TOML value '{t}'"))
}

pub(super) fn parse_table_key(raw: &str, line_no: usize) -> Result<String, String> {
    let t = raw.trim();
    if t.starts_with('"') {
        super::parse_toml_quoted_string(t, line_no)
    } else if !t.is_empty()
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Ok(t.to_owned())
    } else {
        Err(format!("line {line_no}: invalid TOML key '{t}'"))
    }
}

pub(super) fn val_as_string(v: &TomlVal, line_no: usize, ctx: &str) -> Result<String, String> {
    match v {
        TomlVal::Str(s) => Ok(s.clone()),
        _ => Err(format!("line {line_no}: expected string for '{ctx}'")),
    }
}

pub(super) fn val_as_bool(v: &TomlVal, line_no: usize, ctx: &str) -> Result<bool, String> {
    match v {
        TomlVal::Bool(b) => Ok(*b),
        _ => Err(format!("line {line_no}: expected boolean for '{ctx}'")),
    }
}

pub(super) fn val_as_i64(v: &TomlVal, line_no: usize, ctx: &str) -> Result<i64, String> {
    match v {
        TomlVal::Int(n) => Ok(*n),
        _ => Err(format!("line {line_no}: expected integer for '{ctx}'")),
    }
}

fn val_as_f64(v: &TomlVal, line_no: usize, ctx: &str) -> Result<f64, String> {
    match v {
        TomlVal::Float(f) => Ok(*f),
        TomlVal::Int(n) => Ok(*n as f64),
        _ => Err(format!("line {line_no}: expected number for '{ctx}'")),
    }
}

pub(super) fn val_as_string_vec(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<Vec<String>, String> {
    let TomlVal::Array(items) = v else {
        return Err(format!("line {line_no}: expected string array for '{ctx}'"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(val_as_string(item, line_no, ctx)?);
    }
    Ok(out)
}

pub(super) fn val_as_four_string_vecs(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<[Vec<String>; 4], String> {
    let TomlVal::Array(items) = v else {
        return Err(format!("line {line_no}: expected 4-element array for '{ctx}'"));
    };
    if items.len() != 4 {
        return Err(format!(
            "line {line_no}: '{ctx}' must have 4 entries, got {}",
            items.len()
        ));
    }
    Ok([
        val_as_string_vec(&items[0], line_no, ctx)?,
        val_as_string_vec(&items[1], line_no, ctx)?,
        val_as_string_vec(&items[2], line_no, ctx)?,
        val_as_string_vec(&items[3], line_no, ctx)?,
    ])
}

pub(super) fn parse_warhead_emp_overrides_val(
    v: &TomlVal,
    line_no: usize,
) -> Result<Vec<OwnedAiWarheadEmpOverride>, String> {
    let TomlVal::Array(items) = v else {
        return Err(format!(
            "line {line_no}: expected array of tables for 'warhead_emp_overrides'"
        ));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let TomlVal::Table(fields) = item else {
            return Err(format!(
                "line {line_no}: expected inline table in 'warhead_emp_overrides'"
            ));
        };
        let mut entry = OwnedAiWarheadEmpOverride::default();
        for (fk, fv) in fields {
            apply_warhead_emp_override_kv(&mut entry, fk, fv, line_no)?;
        }
        if entry.warhead.trim().is_empty() {
            return Err(format!(
                "line {line_no}: warhead_emp_overrides entry missing 'warhead'"
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

pub(super) fn apply_warhead_emp_override_kv(
    entry: &mut OwnedAiWarheadEmpOverride,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "warhead" | "warhead_id" | "id" => {
            entry.warhead = val_as_string(val, line_no, key)?;
        }
        "duration" => {
            let d = val_as_i64(val, line_no, key)?;
            if !(i32::MIN as i64..=i32::MAX as i64).contains(&d) {
                return Err(format!("line {line_no}: invalid duration {d}"));
            }
            entry.duration = d as i32;
        }
        "cap" => {
            let c = val_as_i64(val, line_no, key)?;
            if !(i32::MIN as i64..=i32::MAX as i64).contains(&c) {
                return Err(format!("line {line_no}: invalid cap {c}"));
            }
            entry.cap = c as i32;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown warhead_emp_overrides key '{other}'"
            ));
        }
    }
    Ok(())
}

fn parse_colon_or_eq_pair(s: &str, line_no: usize, ctx: &str) -> Result<(String, u16), String> {
    let Some((lhs, rhs)) = s.split_once(':').or_else(|| s.split_once('=')) else {
        return Err(format!(
            "line {line_no}: expected 'TYPE:NUMBER' in '{ctx}', got '{s}'"
        ));
    };
    let id = lhs.trim();
    let num: u16 = rhs
        .trim()
        .parse()
        .map_err(|_| format!("line {line_no}: invalid number in '{s}' for '{ctx}'"))?;
    if id.is_empty() {
        return Err(format!("line {line_no}: empty type_id in '{ctx}'"));
    }
    Ok((id.to_owned(), num))
}

fn parse_ratio_queue_val(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<Vec<OwnedAiRatioItem>, String> {
    match v {
        TomlVal::Table(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                let w = val_as_i64(val, line_no, ctx)?;
                if w <= 0 || w > u16::MAX as i64 {
                    return Err(format!(
                        "line {line_no}: queue weight {w} out of range 1..=65535 in '{ctx}'"
                    ));
                }
                out.push(OwnedAiRatioItem {
                    type_id: k.clone(),
                    weight: w as u16,
                });
            }
            Ok(out)
        }
        TomlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    TomlVal::Str(s) => {
                        let (type_id, weight) = parse_colon_or_eq_pair(s, line_no, ctx)?;
                        if weight == 0 {
                            return Err(format!(
                                "line {line_no}: queue weight must be >= 1 in '{ctx}'"
                            ));
                        }
                        out.push(OwnedAiRatioItem { type_id, weight });
                    }
                    TomlVal::Array(pair) if pair.len() == 2 => {
                        let type_id = val_as_string(&pair[0], line_no, ctx)?;
                        let w = val_as_i64(&pair[1], line_no, ctx)?;
                        if type_id.trim().is_empty() || w <= 0 || w > u16::MAX as i64 {
                            return Err(format!(
                                "line {line_no}: invalid [type_id, weight] pair in '{ctx}'"
                            ));
                        }
                        out.push(OwnedAiRatioItem {
                            type_id,
                            weight: w as u16,
                        });
                    }
                    TomlVal::Table(fields) => {
                        let mut type_id = None;
                        let mut weight = None;
                        for (fk, fv) in fields {
                            match fk.as_str() {
                                "type_id" | "type" | "id" => {
                                    type_id = Some(val_as_string(fv, line_no, ctx)?);
                                }
                                "weight" | "ratio" | "count" => {
                                    let w = val_as_i64(fv, line_no, ctx)?;
                                    if w <= 0 || w > u16::MAX as i64 {
                                        return Err(format!(
                                            "line {line_no}: invalid weight {w} in '{ctx}'"
                                        ));
                                    }
                                    weight = Some(w as u16);
                                }
                                other => {
                                    return Err(format!(
                                        "line {line_no}: unknown queue item field '{other}' in '{ctx}'"
                                    ));
                                }
                            }
                        }
                        let (Some(tid), Some(w)) = (type_id, weight) else {
                            return Err(format!(
                                "line {line_no}: queue table in '{ctx}' requires 'type_id' and 'weight'"
                            ));
                        };
                        if tid.trim().is_empty() {
                            return Err(format!("line {line_no}: empty type_id in '{ctx}'"));
                        }
                        out.push(OwnedAiRatioItem {
                            type_id: tid,
                            weight: w,
                        });
                    }
                    _ => {
                        return Err(format!(
                            "line {line_no}: invalid entry in '{ctx}' (expected table, [id, weight], or 'ID:W')"
                        ));
                    }
                }
            }
            Ok(out)
        }
        _ => Err(format!(
            "line {line_no}: expected array or inline table for '{ctx}'"
        )),
    }
}

fn parse_unit_caps_val(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<Vec<OwnedAiUnitCap>, String> {
    match v {
        TomlVal::Table(entries) => {
            let mut out: Vec<OwnedAiUnitCap> = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                let cap = val_as_i64(val, line_no, ctx)?;
                if !(0..=u16::MAX as i64).contains(&cap) {
                    return Err(format!(
                        "line {line_no}: unit_cap {cap} out of range in '{ctx}'"
                    ));
                }
                if let Some(existing) = out
                    .iter_mut()
                    .find(|item| item.type_id.eq_ignore_ascii_case(k))
                {
                    existing.max_alive = cap as u16;
                } else {
                    out.push(OwnedAiUnitCap {
                        type_id: k.clone(),
                        max_alive: cap as u16,
                    });
                }
            }
            Ok(out)
        }
        TomlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    TomlVal::Str(s) => {
                        let (type_id, max_alive) = parse_colon_or_eq_pair(s, line_no, ctx)?;
                        out.push(OwnedAiUnitCap { type_id, max_alive });
                    }
                    TomlVal::Array(pair) if pair.len() == 2 => {
                        let type_id = val_as_string(&pair[0], line_no, ctx)?;
                        let cap = val_as_i64(&pair[1], line_no, ctx)?;
                        if type_id.trim().is_empty() || !(0..=u16::MAX as i64).contains(&cap) {
                            return Err(format!(
                                "line {line_no}: invalid [type_id, max_alive] pair in '{ctx}'"
                            ));
                        }
                        out.push(OwnedAiUnitCap {
                            type_id,
                            max_alive: cap as u16,
                        });
                    }
                    TomlVal::Table(fields) => {
                        let mut type_id = None;
                        let mut max_alive = None;
                        for (fk, fv) in fields {
                            match fk.as_str() {
                                "type_id" | "type" | "id" => {
                                    type_id = Some(val_as_string(fv, line_no, ctx)?);
                                }
                                "max_alive" | "max" | "cap" => {
                                    let c = val_as_i64(fv, line_no, ctx)?;
                                    if !(0..=u16::MAX as i64).contains(&c) {
                                        return Err(format!(
                                            "line {line_no}: invalid max_alive {c} in '{ctx}'"
                                        ));
                                    }
                                    max_alive = Some(c as u16);
                                }
                                other => {
                                    return Err(format!(
                                        "line {line_no}: unknown unit_caps field '{other}'"
                                    ));
                                }
                            }
                        }
                        let (Some(tid), Some(cap)) = (type_id, max_alive) else {
                            return Err(format!(
                                "line {line_no}: unit_caps table requires 'type_id' and 'max_alive'"
                            ));
                        };
                        out.push(OwnedAiUnitCap {
                            type_id: tid,
                            max_alive: cap,
                        });
                    }
                    _ => {
                        return Err(format!("line {line_no}: invalid entry in '{ctx}'"));
                    }
                }
            }
            Ok(out)
        }
        _ => Err(format!(
            "line {line_no}: expected array or inline table for '{ctx}'"
        )),
    }
}

fn parse_tier_caps_array(v: &TomlVal, line_no: usize, ctx: &str) -> Result<[u16; 4], String> {
    let TomlVal::Array(arr) = v else {
        return Err(format!(
            "line {line_no}: expected 4-element integer array for '{ctx}'"
        ));
    };
    if arr.len() != 4 {
        return Err(format!(
            "line {line_no}: '{ctx}' expected 4 tier caps [1x, 2x, 4x, 11x], got {}",
            arr.len()
        ));
    }
    let mut out = [0u16; 4];
    for (idx, elem) in arr.iter().enumerate() {
        let c = val_as_i64(elem, line_no, ctx)?;
        if !(0..=u16::MAX as i64).contains(&c) {
            return Err(format!(
                "line {line_no}: tier cap {c} out of range in '{ctx}'"
            ));
        }
        out[idx] = c as u16;
    }
    Ok(out)
}

pub(super) fn apply_scaled_unit_cap_kv(
    item: &mut OwnedAiScaledUnitCap,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "type_id" | "type" | "id" => item.type_id = val_as_string(val, line_no, key)?,
        "caps" | "caps_by_tier" | "tiers" => {
            item.caps_by_tier = parse_tier_caps_array(val, line_no, key)?;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown scaled_unit_caps key '{other}'"
            ));
        }
    }
    Ok(())
}

fn parse_scaled_unit_caps_val(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<Vec<OwnedAiScaledUnitCap>, String> {
    match v {
        TomlVal::Table(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                let caps_by_tier = parse_tier_caps_array(val, line_no, ctx)?;
                out.push(OwnedAiScaledUnitCap {
                    type_id: k.clone(),
                    caps_by_tier,
                });
            }
            Ok(out)
        }
        TomlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in '{ctx}'"
                    ));
                };
                let mut entry = OwnedAiScaledUnitCap::default();
                let mut has_tier_value = false;
                for (fk, fv) in fields {
                    if !matches!(fk.as_str(), "type" | "type_id" | "unit") {
                        has_tier_value = true;
                    }
                    apply_scaled_unit_cap_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.type_id.trim().is_empty() {
                    return Err(format!(
                        "line {line_no}: scaled_unit_caps entry missing 'type'"
                    ));
                }
                if !has_tier_value {
                    return Err(format!(
                        "line {line_no}: scaled_unit_caps entry '{}' missing tier cap values",
                        entry.type_id
                    ));
                }
                if let Some(existing) = out
                    .iter_mut()
                    .find(|item: &&mut OwnedAiScaledUnitCap| item.type_id.eq_ignore_ascii_case(&entry.type_id))
                {
                    *existing = entry;
                } else {
                    out.push(entry);
                }
            }
            Ok(out)
        }
        _ => Err(format!("line {line_no}: expected array or table for '{ctx}'")),
    }
}

fn parse_u8_array(v: &TomlVal, line_no: usize, ctx: &str) -> Result<Vec<u8>, String> {
    let TomlVal::Array(arr) = v else {
        return Err(format!("line {line_no}: expected integer array for '{ctx}'"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for elem in arr {
        let n = val_as_i64(elem, line_no, ctx)?;
        if !(0..=u8::MAX as i64).contains(&n) {
            return Err(format!(
                "line {line_no}: weapon slot {n} out of range 0..=255 in '{ctx}'"
            ));
        }
        out.push(n as u8);
    }
    Ok(out)
}

pub(super) fn apply_gunner_loadout_kv(
    item: &mut OwnedAiGunnerLoadout,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "unit_type" | "type_id" | "type" | "id" => {
            item.unit_type = val_as_string(val, line_no, key)?;
        }
        "weapon_slots" | "slots" => {
            item.weapon_slots = parse_u8_array(val, line_no, key)?;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown gunner_loadouts key '{other}'"
            ));
        }
    }
    Ok(())
}

fn parse_counted_pairs_val(
    v: &TomlVal,
    line_no: usize,
    ctx: &str,
) -> Result<Vec<(String, u8)>, String> {
    match v {
        TomlVal::Table(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                let c = val_as_i64(val, line_no, ctx)?;
                if !(1..=u8::MAX as i64).contains(&c) {
                    return Err(format!(
                        "line {line_no}: count {c} out of range 1..=255 in '{ctx}'"
                    ));
                }
                out.push((k.clone(), c as u8));
            }
            Ok(out)
        }
        TomlVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    TomlVal::Str(s) => {
                        let (tid, cnt) = parse_colon_or_eq_pair(s, line_no, ctx)?;
                        if cnt == 0 || cnt > u8::MAX as u16 {
                            return Err(format!(
                                "line {line_no}: count {cnt} out of range 1..=255 in '{ctx}'"
                            ));
                        }
                        out.push((tid, cnt as u8));
                    }
                    TomlVal::Array(pair) if pair.len() == 2 => {
                        let tid = val_as_string(&pair[0], line_no, ctx)?;
                        let cnt = val_as_i64(&pair[1], line_no, ctx)?;
                        if tid.trim().is_empty() || !(1..=u8::MAX as i64).contains(&cnt) {
                            return Err(format!(
                                "line {line_no}: invalid [type_id, count] pair in '{ctx}'"
                            ));
                        }
                        out.push((tid, cnt as u8));
                    }
                    TomlVal::Table(fields) => {
                        let mut tid = None;
                        let mut cnt = None;
                        for (fk, fv) in fields {
                            match fk.as_str() {
                                "type_id" | "type" | "id" => {
                                    tid = Some(val_as_string(fv, line_no, ctx)?);
                                }
                                "count" | "num" | "weight" => {
                                    let c = val_as_i64(fv, line_no, ctx)?;
                                    if !(1..=u8::MAX as i64).contains(&c) {
                                        return Err(format!(
                                            "line {line_no}: count {c} out of range 1..=255 in '{ctx}'"
                                        ));
                                    }
                                    cnt = Some(c as u8);
                                }
                                other => {
                                    return Err(format!(
                                        "line {line_no}: unknown field '{other}' in '{ctx}'"
                                    ));
                                }
                            }
                        }
                        let (Some(t), Some(c)) = (tid, cnt) else {
                            return Err(format!(
                                "line {line_no}: entry in '{ctx}' requires 'type_id' and 'count'"
                            ));
                        };
                        out.push((t, c));
                    }
                    _ => {
                        return Err(format!("line {line_no}: invalid pair entry in '{ctx}'"));
                    }
                }
            }
            Ok(out)
        }
        _ => Err(format!("line {line_no}: expected array or table for '{ctx}'")),
    }
}

pub(super) fn apply_factory_caps_kv(
    caps: &mut OwnedAiFactoryCaps,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    let parse_opt_u8 = |v: &TomlVal| -> Result<Option<u8>, String> {
        let n = val_as_i64(v, line_no, key)?;
        if !(0..=u8::MAX as i64).contains(&n) {
            return Err(format!("line {line_no}: factory cap {n} out of range 0..=255"));
        }
        Ok(Some(n as u8))
    };
    match key {
        "barracks" => caps.barracks = parse_opt_u8(val)?,
        "war_factory" => caps.war_factory = parse_opt_u8(val)?,
        "airfield" => caps.airfield = parse_opt_u8(val)?,
        "runway" => caps.runway = parse_opt_u8(val)?,
        "shipyard" => caps.shipyard = parse_opt_u8(val)?,
        "runway_types" => caps.runway_types = val_as_string_vec(val, line_no, key)?,
        other => {
            return Err(format!(
                "line {line_no}: unknown factory_caps key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_transport_payload_kv(
    item: &mut OwnedAiTransportPayload,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "transport_type" => item.transport_type = val_as_string(val, line_no, key)?,
        "overcapacity" => item.overcapacity = val_as_bool(val, line_no, key)?,
        "replace_initial_payload" => item.replace_initial_payload = val_as_bool(val, line_no, key)?,
        "passengers" => item.passengers = parse_counted_pairs_val(val, line_no, key)?,
        other => {
            return Err(format!(
                "line {line_no}: unknown transport_payloads key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_airdrop_kv(
    item: &mut OwnedAiAirdropReinforcement,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "transport_type" => item.transport_type = val_as_string(val, line_no, key)?,
        "passengers" => item.passengers = parse_counted_pairs_val(val, line_no, key)?,
        "base_interval_frames" => {
            let f = val_as_i64(val, line_no, key)?;
            if f <= 0 || f > u32::MAX as i64 {
                return Err(format!("line {line_no}: invalid base_interval_frames {f}"));
            }
            item.base_interval_frames = f as u32;
        }
        "anchor_buildings" => item.anchor_buildings = val_as_string_vec(val, line_no, key)?,
        other => {
            return Err(format!(
                "line {line_no}: unknown airdrop_reinforcements key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_periodic_spawn_kv(
    item: &mut OwnedAiPeriodicSpawn,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "anchor_buildings" => item.anchor_buildings = val_as_string_vec(val, line_no, key)?,
        "composition" => item.composition = parse_counted_pairs_val(val, line_no, key)?,
        "interval_frames" => {
            let f = val_as_i64(val, line_no, key)?;
            if f <= 0 || f > u32::MAX as i64 {
                return Err(format!("line {line_no}: invalid interval_frames {f}"));
            }
            item.interval_frames = f as u32;
        }
        "maintain_count" => item.maintain_count = val_as_bool(val, line_no, key)?,
        "chrono_strike" => item.chrono_strike = val_as_bool(val, line_no, key)?,
        "is_naval_staging" => item.is_naval_staging = val_as_bool(val, line_no, key)?,
        "spawn_at_frontline_defense" => {
            item.spawn_at_frontline_defense = val_as_bool(val, line_no, key)?;
        }
        "drop_pod_frontline" => {
            item.drop_pod_frontline = val_as_bool(val, line_no, key)?;
        }
        "ferry_transport_type" => {
            item.ferry_transport_type = val_as_string(val, line_no, key)?;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown building_periodic_spawns key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_unmanned_hijack_kv(
    item: &mut OwnedAiUnmannedHijackEvent,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "anchor_buildings" => item.anchor_buildings = val_as_string_vec(val, line_no, key)?,
        "hijacker_type" => item.hijacker_type = val_as_string(val, line_no, key)?,
        "candidate_vehicles" => item.candidate_vehicles = val_as_string_vec(val, line_no, key)?,
        "interval_frames" => {
            let f = val_as_i64(val, line_no, key)?;
            if f <= 0 || f > u32::MAX as i64 {
                return Err(format!("line {line_no}: invalid interval_frames {f}"));
            }
            item.interval_frames = f as u32;
        }
        "count" => {
            let c = val_as_i64(val, line_no, key)?;
            if !(1..=u8::MAX as i64).contains(&c) {
                return Err(format!("line {line_no}: invalid count {c}"));
            }
            item.count = c as u8;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown unmanned_hijack_events key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_multi_gunship_kv(
    item: &mut OwnedAiMultiGunshipSpawn,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "anchor_buildings" => item.anchor_buildings = val_as_string_vec(val, line_no, key)?,
        "gunship_type" => item.gunship_type = val_as_string(val, line_no, key)?,
        "wave_count" => {
            let c = val_as_i64(val, line_no, key)?;
            if !(1..=u8::MAX as i64).contains(&c) {
                return Err(format!("line {line_no}: invalid wave_count {c}"));
            }
            item.wave_count = c as u8;
        }
        "max_alive" => {
            let m = val_as_i64(val, line_no, key)?;
            if !(1..=u8::MAX as i64).contains(&m) {
                return Err(format!("line {line_no}: invalid max_alive {m}"));
            }
            item.max_alive = m as u8;
        }
        "min_sector_spacing_cells" => {
            let s = val_as_i64(val, line_no, key)?;
            if !(0..=u16::MAX as i64).contains(&s) {
                return Err(format!(
                    "line {line_no}: invalid min_sector_spacing_cells {s}"
                ));
            }
            item.min_sector_spacing_cells = s as u16;
        }
        "interval_frames" => {
            let f = val_as_i64(val, line_no, key)?;
            if f <= 0 || f > u32::MAX as i64 {
                return Err(format!("line {line_no}: invalid interval_frames {f}"));
            }
            item.interval_frames = f as u32;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown multi_gunship_spawns key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_strategic_airdrop_kv(
    item: &mut OwnedAiStrategicAirdropRule,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "plane_count" => {
            let c = val_as_i64(val, line_no, key)?;
            if !(1..=u8::MAX as i64).contains(&c) {
                return Err(format!("line {line_no}: invalid plane_count {c}"));
            }
            item.plane_count = c as u8;
        }
        "base_interval_frames" => {
            let f = val_as_i64(val, line_no, key)?;
            if f <= 0 || f > u32::MAX as i64 {
                return Err(format!("line {line_no}: invalid base_interval_frames {f}"));
            }
            item.base_interval_frames = f as u32;
        }
        "extra_vehicles" => {
            item.extra_vehicles = val_as_string_vec(val, line_no, key)?;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown strategic_airdrop key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_deploy_shield_hunter_kv(
    item: &mut OwnedAiDeployShieldHunter,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    match key {
        "attack_type" => item.attack_type = val_as_string(val, line_no, key)?,
        "shield_type" => item.shield_type = val_as_string(val, line_no, key)?,
        "engage_range_leptons" => {
            let r = val_as_i64(val, line_no, key)?;
            if !(0..=i32::MAX as i64).contains(&r) {
                return Err(format!("line {line_no}: invalid engage_range_leptons {r}"));
            }
            item.engage_range_leptons = r as i32;
        }
        "shield_hp_pct" => {
            let p = val_as_i64(val, line_no, key)?;
            if !(1..=100).contains(&p) {
                return Err(format!(
                    "line {line_no}: shield_hp_pct {p} must be in 1..=100"
                ));
            }
            item.shield_hp_pct = p as u8;
        }
        other => {
            return Err(format!(
                "line {line_no}: unknown deploy_shield_hunters key '{other}'"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_chrono_defense_push_kv(
    push: &mut OwnedAiChronoDefensePush,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<(), String> {
    let as_u16 = || {
        u16::try_from(val_as_i64(val, line_no, key)?)
            .map_err(|_| format!("line {line_no}: '{key}' out of range 0..=65535"))
    };
    match key {
        "anchor_buildings" => push.anchor_buildings = val_as_string_vec(val, line_no, key)?,
        "defense_pool" => push.defense_pool = parse_ratio_queue_val(val, line_no, key)?,
        "base_interval_frames" => {
            push.base_interval_frames = u32::try_from(val_as_i64(val, line_no, key)?)
                .map_err(|_| format!("line {line_no}: '{key}' out of range for u32"))?;
        }
        "max_alive" => push.max_alive = as_u16()?,
        "step_cells" => push.step_cells = as_u16()?,
        "min_dist_to_target" => push.min_dist_to_target = as_u16()?,
        "max_dist_to_target" => push.max_dist_to_target = as_u16()?,
        "act_as_rally_beacon" => push.act_as_rally_beacon = val_as_bool(val, line_no, key)?,
        _ => return Err(format!("line {line_no}: unknown chrono_defense_push field '{key}'")),
    }
    Ok(())
}

impl OwnedAiChronoDefensePush {
    pub(super) fn validate(&self, line_no: usize) -> Result<(), String> {
        if self.anchor_buildings.is_empty() || self.anchor_buildings.iter().any(|s| s.trim().is_empty())
            || self.defense_pool.is_empty()
        {
            return Err(format!(
                "line {line_no}: chrono_defense_push requires nonempty anchor_buildings and defense_pool"
            ));
        }
        if self.min_dist_to_target > self.max_dist_to_target {
            return Err(format!(
                "line {line_no}: chrono_defense_push min_dist_to_target exceeds max_dist_to_target"
            ));
        }
        Ok(())
    }
}

pub(super) fn apply_preset_ext_kv(
    ext: &mut OwnedAiPresetExt,
    key: &str,
    val: &TomlVal,
    line_no: usize,
) -> Result<bool, String> {
    match key {
        "bypass_campaign_tech_cap" => {
            ext.bypass_campaign_tech_cap = val_as_bool(val, line_no, key)?;
        }
        "cross_subfaction" => {
            ext.cross_subfaction = val_as_bool(val, line_no, key)?;
        }
        "strict_queues" => {
            ext.strict_queues = val_as_bool(val, line_no, key)?;
        }
        "factory_caps" => {
            let TomlVal::Table(fields) = val else {
                return Err(format!(
                    "line {line_no}: expected inline table for 'factory_caps'"
                ));
            };
            for (fk, fv) in fields {
                apply_factory_caps_kv(&mut ext.factory_caps, fk, fv, line_no)?;
            }
        }
        "defense_after_production" => {
            ext.defense_after_production = val_as_bool(val, line_no, key)?;
        }
        "defense_build_time_pct" => {
            let pct = val_as_i64(val, line_no, key)?;
            if !(1..=1000).contains(&pct) {
                return Err(format!(
                    "line {line_no}: defense_build_time_pct {pct} out of range 1..=1000"
                ));
            }
            ext.defense_build_time_pct = pct as u16;
        }
        "defense_build_time_multiplier" => {
            let mult = val_as_f64(val, line_no, key)?;
            if !(0.01..=10.0).contains(&mult) {
                return Err(format!(
                    "line {line_no}: defense_build_time_multiplier {mult} out of range 0.01..=10.0"
                ));
            }
            let pct = ((mult * 100.0) + 0.5) as u16;
            ext.defense_build_time_pct = pct.clamp(1, 1000);
        }
        "defense_power_drain_pct" => {
            let pct = val_as_i64(val, line_no, key)?;
            if !(0..=1000).contains(&pct) {
                return Err(format!(
                    "line {line_no}: defense_power_drain_pct {pct} out of range 0..=1000"
                ));
            }
            ext.defense_power_drain_pct = pct as u16;
        }
        "defense_power_drain_multiplier" => {
            let mult = val_as_f64(val, line_no, key)?;
            if !(0.0..=10.0).contains(&mult) {
                return Err(format!(
                    "line {line_no}: defense_power_drain_multiplier {mult} out of range 0.0..=10.0"
                ));
            }
            let pct = ((mult * 100.0) + 0.5) as u16;
            ext.defense_power_drain_pct = pct.min(1000);
        }
        "bypass_build_limit_types" => {
            ext.bypass_build_limit_types = val_as_string_vec(val, line_no, key)?;
        }
        "forbidden_buildings" => {
            ext.forbidden_buildings = val_as_string_vec(val, line_no, key)?;
        }
        "defense_crawl" => {
            ext.defense_crawl = val_as_bool(val, line_no, key)?;
        }
        "infantry_queue" => {
            ext.infantry_queue = parse_ratio_queue_val(val, line_no, key)?;
        }
        "vehicle_queue" => {
            ext.vehicle_queue = parse_ratio_queue_val(val, line_no, key)?;
        }
        "aircraft_queue" => {
            ext.aircraft_queue = parse_ratio_queue_val(val, line_no, key)?;
        }
        "naval_queue" => {
            ext.naval_queue = parse_ratio_queue_val(val, line_no, key)?;
        }
        "defense_queue" => {
            ext.defense_queue = parse_ratio_queue_val(val, line_no, key)?;
        }
        "unit_caps" => {
            ext.unit_caps = parse_unit_caps_val(val, line_no, key)?;
        }
        "scaled_unit_caps" => {
            ext.scaled_unit_caps = parse_scaled_unit_caps_val(val, line_no, key)?;
        }
        "pre_t3_only_units" => {
            ext.pre_t3_only_units = val_as_string_vec(val, line_no, key)?;
        }
        "transport_payloads" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'transport_payloads'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'transport_payloads'"
                    ));
                };
                let mut entry = OwnedAiTransportPayload::default();
                for (fk, fv) in fields {
                    apply_transport_payload_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.transport_type.trim().is_empty() {
                    return Err(format!(
                        "line {line_no}: transport_payloads entry missing 'transport_type'"
                    ));
                }
                out.push(entry);
            }
            ext.transport_payloads = out;
        }
        "gunner_loadouts" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'gunner_loadouts'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'gunner_loadouts'"
                    ));
                };
                let mut entry = OwnedAiGunnerLoadout::default();
                for (fk, fv) in fields {
                    apply_gunner_loadout_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.unit_type.trim().is_empty() || entry.weapon_slots.is_empty() {
                    return Err(format!(
                        "line {line_no}: gunner_loadouts entry requires 'unit_type' and non-empty 'weapon_slots'"
                    ));
                }
                out.push(entry);
            }
            ext.gunner_loadouts = out;
        }
        "airdrop_reinforcements" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'airdrop_reinforcements'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'airdrop_reinforcements'"
                    ));
                };
                let mut entry = OwnedAiAirdropReinforcement::default();
                for (fk, fv) in fields {
                    apply_airdrop_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.transport_type.trim().is_empty() {
                    return Err(format!(
                        "line {line_no}: airdrop_reinforcements entry missing 'transport_type'"
                    ));
                }
                out.push(entry);
            }
            ext.airdrop_reinforcements = out;
        }
        "building_periodic_spawns" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'building_periodic_spawns'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'building_periodic_spawns'"
                    ));
                };
                let mut entry = OwnedAiPeriodicSpawn::default();
                for (fk, fv) in fields {
                    apply_periodic_spawn_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.composition.is_empty() {
                    return Err(format!(
                        "line {line_no}: building_periodic_spawns entry missing 'composition'"
                    ));
                }
                out.push(entry);
            }
            ext.building_periodic_spawns = out;
        }
        "unmanned_hijack_events" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'unmanned_hijack_events'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'unmanned_hijack_events'"
                    ));
                };
                let mut entry = OwnedAiUnmannedHijackEvent::default();
                for (fk, fv) in fields {
                    apply_unmanned_hijack_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.hijacker_type.trim().is_empty() || entry.candidate_vehicles.is_empty() {
                    return Err(format!(
                        "line {line_no}: unmanned_hijack_events requires 'hijacker_type' and 'candidate_vehicles'"
                    ));
                }
                out.push(entry);
            }
            ext.unmanned_hijack_events = out;
        }
        "multi_gunship_spawns" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'multi_gunship_spawns'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'multi_gunship_spawns'"
                    ));
                };
                let mut entry = OwnedAiMultiGunshipSpawn::default();
                for (fk, fv) in fields {
                    apply_multi_gunship_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.gunship_type.trim().is_empty() {
                    return Err(format!(
                        "line {line_no}: multi_gunship_spawns missing 'gunship_type'"
                    ));
                }
                out.push(entry);
            }
            ext.multi_gunship_spawns = out;
        }
        "seizer_hit_and_run_units" => {
            ext.seizer_hit_and_run_units = val_as_string_vec(val, line_no, key)?;
        }
        "strategic_airdrop" => {
            let TomlVal::Table(fields) = val else {
                return Err(format!(
                    "line {line_no}: expected inline table for 'strategic_airdrop'"
                ));
            };
            let mut rule = OwnedAiStrategicAirdropRule::default();
            for (fk, fv) in fields {
                apply_strategic_airdrop_kv(&mut rule, fk, fv, line_no)?;
            }
            ext.strategic_airdrop = Some(rule);
        }
        "disable_default_offensive_chrono" => {
            ext.disable_default_offensive_chrono = val_as_bool(val, line_no, key)?;
        }
        "abductor_auto_release_units" => {
            ext.abductor_auto_release_units = val_as_string_vec(val, line_no, key)?;
        }
        "deploy_shield_hunters" => {
            let TomlVal::Array(items) = val else {
                return Err(format!(
                    "line {line_no}: expected array of tables for 'deploy_shield_hunters'"
                ));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let TomlVal::Table(fields) = item else {
                    return Err(format!(
                        "line {line_no}: expected inline table in 'deploy_shield_hunters'"
                    ));
                };
                let mut entry = OwnedAiDeployShieldHunter::default();
                for (fk, fv) in fields {
                    apply_deploy_shield_hunter_kv(&mut entry, fk, fv, line_no)?;
                }
                if entry.attack_type.trim().is_empty() || entry.shield_type.trim().is_empty() {
                    return Err(format!(
                        "line {line_no}: deploy_shield_hunters entry requires 'attack_type' and 'shield_type'"
                    ));
                }
                out.push(entry);
            }
            ext.deploy_shield_hunters = out;
        }
        "high_threat_only_units" => {
            ext.high_threat_only_units = val_as_string_vec(val, line_no, key)?;
        }
        "building_hunter_units" => {
            ext.building_hunter_units = val_as_string_vec(val, line_no, key)?;
        }
        "decapitation_units" => {
            ext.decapitation_units = val_as_string_vec(val, line_no, key)?;
        }
        "kamikaze_rush_units" => {
            ext.kamikaze_rush_units = val_as_string_vec(val, line_no, key)?;
        }
        "chrono_defense_push" => {
            let TomlVal::Table(fields) = val else {
                return Err(format!("line {line_no}: expected table for 'chrono_defense_push'"));
            };
            let mut push = OwnedAiChronoDefensePush::default();
            for (field, value) in fields {
                apply_chrono_defense_push_kv(&mut push, field, value, line_no)?;
            }
            push.validate(line_no)?;
            ext.chrono_defense_push = Some(push);
        }
        "frontline_defense_anchor_types" => {
            ext.frontline_defense_anchor_types = val_as_string_vec(val, line_no, key)?;
        }
        "max_primary_sw" => {
            let v = val_as_i64(val, line_no, key)?;
            let cap = u8::try_from(v)
                .map_err(|_| format!("line {line_no}: '{key}' out of 0..=255 range: {v}"))?;
            ext.max_primary_sw = Some(cap);
        }
        "max_secondary_sw" => {
            let v = val_as_i64(val, line_no, key)?;
            let cap = u8::try_from(v)
                .map_err(|_| format!("line {line_no}: '{key}' out of 0..=255 range: {v}"))?;
            ext.max_secondary_sw = Some(cap);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(all(test, tests_sim_a_b))]
mod chrono_defense_push_tests {
    use super::*;
    use crate::sim::ai_doctrine::parse_ai_profile_toml_pack;

    fn parse(body: &str) -> Result<OwnedAiPresetExt, String> {
        let input = format!("[[presets]]\nid = \"push\"\nname_zh = \"Push\"\n{body}");
        Ok(parse_ai_profile_toml_pack(&input)?.presets.remove(0).ext)
    }

    #[test]
    fn table_headers_parse_weighted_entries_and_validate_the_complete_preset() {
        for header in [
            "[presets.chrono_defense_push]",
            "[presets.ext.chrono_defense_push]",
        ] {
            let body = format!(
                r#"{header}
anchor_buildings = ["Relay"]
defense_pool = [{{ type_id = "Tower", weight = 3 }}, {{ type_id = "Post", weight = 1 }}]"#
            );
            let push = parse(&body).unwrap().chrono_defense_push.unwrap();
            assert_eq!(push.anchor_buildings, ["Relay"]);
            let pool: Vec<_> = push
                .defense_pool
                .iter()
                .map(|e| (e.type_id.as_str(), e.weight))
                .collect();
            assert_eq!(pool, [("Tower", 3), ("Post", 1)]);
            assert!(parse(header).unwrap_err().contains("nonempty"));
            let invalid = format!("{body}\nmin_dist_to_target = 9\nmax_dist_to_target = 8");
            assert!(parse(&invalid).unwrap_err().contains("exceeds"));
        }
    }

    #[test]
    fn absent_by_default() {
        let ext = parse("").unwrap();
        assert_eq!(ext.chrono_defense_push, None);
        assert_eq!(leak_owned_preset_ext(ext).chrono_defense_push, None);
    }

    #[test]
    fn profile_round_trip_and_whitelist() {
        let owned = parse(
            r#"chrono_defense_push = {
            anchor_buildings = ["Relay", "Station"],
            defense_pool = { Tower = 3, Post = 1 },
            base_interval_frames = 120000,
            max_alive = 7,
            step_cells = 5,
            min_dist_to_target = 4,
            max_dist_to_target = 21,
            act_as_rally_beacon = true
        }"#,
        )
        .unwrap();
        let push = owned.chrono_defense_push.as_ref().unwrap();
        assert_eq!(push.anchor_buildings, ["Relay", "Station"]);
        assert_eq!(push.defense_pool[0].weight, 3);
        let ext = leak_owned_preset_ext(owned);
        assert_eq!(
            ext.chrono_defense_push,
            Some(AiChronoDefensePush {
                anchor_buildings: &["Relay", "Station"],
                defense_pool: &[("Tower", 3), ("Post", 1)],
                base_interval_frames: 120000,
                max_alive: 7,
                step_cells: 5,
                min_dist_to_target: 4,
                max_dist_to_target: 21,
                act_as_rally_beacon: true,
            })
        );
        for id in ["relay", "STATION", "tOwEr", "Post"] {
            assert!(ext.is_whitelisted_type(id));
        }
        assert!(!ext.is_whitelisted_type("Unknown"));
    }

    #[test]
    fn rejects_invalid_profiles() {
        let valid = r#"anchor_buildings = ["Relay"], defense_pool = { Tower = 1 }"#;
        for (value, error) in [
            ("false".to_owned(), "expected table"),
            (r#"{ anchor_buildings = ["Relay"] }"#.into(), "nonempty"),
            (
                r#"{ anchor_buildings = [" "], defense_pool = { Tower = 1 } }"#.into(),
                "nonempty",
            ),
            (r#"{ defense_pool = { Tower = 0 } }"#.into(), "weight"),
            (
                format!("{{ {valid}, min_dist_to_target = 9, max_dist_to_target = 8 }}"),
                "exceeds",
            ),
            (format!("{{ {valid}, max_alive = 65536 }}"), "max_alive"),
            (
                format!("{{ {valid}, base_interval_frames = -1 }}"),
                "base_interval_frames",
            ),
            (
                format!("{{ {valid}, act_as_rally_beacon = 1 }}"),
                "act_as_rally_beacon",
            ),
            (
                format!("{{ {valid}, typo = true }}"),
                "unknown chrono_defense_push",
            ),
        ] {
            let err = parse(&format!("chrono_defense_push = {value}")).unwrap_err();
            assert!(err.contains(error), "{value} produced {err}");
        }
    }

    #[test]
    fn max_superweapon_caps_default_none_and_parse_u8() {
        let default_ext = parse("").unwrap();
        assert_eq!(default_ext.max_primary_sw, None);
        assert_eq!(default_ext.max_secondary_sw, None);
        let leaked_default = leak_owned_preset_ext(default_ext);
        assert_eq!(leaked_default.max_primary_sw, None);
        assert_eq!(leaked_default.max_secondary_sw, None);

        let custom = parse("max_primary_sw = 0\nmax_secondary_sw = 2").unwrap();
        assert_eq!(custom.max_primary_sw, Some(0));
        assert_eq!(custom.max_secondary_sw, Some(2));
        let leaked_custom = leak_owned_preset_ext(custom);
        assert_eq!(leaked_custom.max_primary_sw, Some(0));
        assert_eq!(leaked_custom.max_secondary_sw, Some(2));

        assert!(parse("max_primary_sw = -1").is_err());
        assert!(parse("max_secondary_sw = 256").is_err());
    }
}
