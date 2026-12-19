// Modified for IronSandbox (2026-12-19) — GPLv3-only
//! Short-lived Marshal script control leases (`src/sim/cheats_script_leases.rs`).
//!
//! Tracks units temporarily under explicit Marshal script orders so general AI
//! rally/sweep routines do not overwrite their active movement or attack orders.

use std::collections::BTreeMap;

use crate::sim::intern::InternedId;
use crate::sim::mission::MissionType;
use crate::sim::world::Simulation;

use super::DebugSessionContext;

#[derive(Clone, Debug)]
pub(super) struct ScriptControlLease {
    pub(super) owner: InternedId,
    pub(super) expires_frame: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ScriptLeaseRuntimeState {
    pub(super) leases: BTreeMap<u64, ScriptControlLease>,
}

impl Simulation {
    #[inline]
    fn is_offline_sandbox_active(&self) -> bool {
        self.debug_tools.context == DebugSessionContext::Offline
            && !self.session.execution_topology().is_lockstep()
    }

    pub(crate) fn record_script_control_lease(
        &mut self,
        owner: InternedId,
        entity_id: u64,
        script_tag: &'static str,
        ordered_mission: MissionType,
        ttl_frames: u32,
    ) {
        if !self.is_offline_sandbox_active() {
            return;
        }
        if script_tag != "chrono_staged"
            && matches!(
                ordered_mission,
                MissionType::Guard | MissionType::AreaGuard | MissionType::None
            )
        {
            return;
        }
        if !self.substrate.entities.contains(entity_id) {
            return;
        }
        let frame = self.session.binary_frame();
        let leases = &mut self.debug_tools.script_leases.leases;
        if leases.len() > 512 {
            leases.retain(|_, l| l.expires_frame >= frame);
        }
        leases.insert(
            entity_id,
            ScriptControlLease {
                owner,
                expires_frame: frame.saturating_add(ttl_frames.max(15)),
            },
        );
    }

    pub(super) fn cleanup_script_leases_for_house(&mut self, ai_id: InternedId) {
        self.debug_tools
            .script_leases
            .leases
            .retain(|_, lease| lease.owner != ai_id);
    }
}
