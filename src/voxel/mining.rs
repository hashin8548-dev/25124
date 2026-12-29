use super::{BlockPosition, BlockRayHit, BlockStateKey, ItemStack};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelMiningTargetKey {
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub position: BlockPosition,
    pub state: BlockStateKey,
    pub selected_tool: Option<ItemStack>,
}

impl VoxelMiningTargetKey {
    pub fn from_hit(
        world_id: impl Into<String>,
        hit: &BlockRayHit,
        selected_tool: Option<ItemStack>,
    ) -> Self {
        Self {
            world_id: world_id.into(),
            world_revision: hit.world_revision,
            owner_epoch_sequence: hit.owner_epoch_sequence,
            source_chunk_coord: hit.source_chunk_coord,
            chunk_revision: hit.chunk_revision,
            position: hit.position,
            state: hit.state.clone(),
            selected_tool,
        }
    }
}

/// Held-button survival mining progress pinned to one immutable world/owner/chunk/state hit.
#[derive(bevy::prelude::Resource, Clone, Debug, Default, PartialEq)]
pub struct VoxelMiningSession {
    target: Option<VoxelMiningTargetKey>,
    progress: f32,
    blocked: bool,
}

impl VoxelMiningSession {
    pub fn reset(&mut self) {
        self.target = None;
        self.progress = 0.0;
        self.blocked = false;
    }

    pub fn progress(&self) -> f32 {
        self.progress.clamp(0.0, 1.0)
    }

    pub fn target(&self) -> Option<&VoxelMiningTargetKey> {
        self.target.as_ref()
    }

    pub fn block_current_target(&mut self, target: VoxelMiningTargetKey) {
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.progress = 0.0;
        }
        self.blocked = true;
    }

    pub fn is_blocked_for(&self, target: &VoxelMiningTargetKey) -> bool {
        self.blocked && self.target.as_ref() == Some(target)
    }

    /// Returns true once the target is completely mined.
    /// Minecraft's 20-tick progress rate is expressed in seconds; frame deltas are bounded
    /// so a debugger pause or single hitch cannot complete a block in one update.
    pub fn advance(
        &mut self,
        target: VoxelMiningTargetKey,
        hardness: f32,
        tool_speed: f32,
        can_harvest: bool,
        delta_seconds: f32,
    ) -> Result<bool, String> {
        if !hardness.is_finite() || hardness < 0.0 {
            return Err("unbreakable or invalid block hardness cannot be mined".to_owned());
        }
        if !tool_speed.is_finite() || tool_speed <= 0.0 {
            return Err("voxel mining tool speed must be finite and positive".to_owned());
        }
        if !delta_seconds.is_finite() || delta_seconds < 0.0 {
            return Err("voxel mining frame delta must be finite and non-negative".to_owned());
        }
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.progress = 0.0;
            self.blocked = false;
        }
        if self.blocked {
            return Ok(false);
        }
        if hardness == 0.0 {
            self.progress = 1.0;
            return Ok(true);
        }
        let bounded_delta = delta_seconds.min(0.25);
        let harvest_divisor = if can_harvest { 30.0 } else { 100.0 };
        let progress_per_second = (tool_speed / hardness) * (20.0 / harvest_divisor);
        if !progress_per_second.is_finite() || progress_per_second <= 0.0 {
            return Err("voxel mining progress rate is invalid".to_owned());
        }
        self.progress = (self.progress + bounded_delta * progress_per_second).clamp(0.0, 1.0);
        Ok(self.progress >= 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::BlockStateKey;

    fn target(position: BlockPosition) -> VoxelMiningTargetKey {
        VoxelMiningTargetKey {
            world_id: "mining-test-world".to_owned(),
            world_revision: 1,
            owner_epoch_sequence: 2,
            source_chunk_coord: [0, 0],
            chunk_revision: 3,
            position,
            state: BlockStateKey::simple("minecraft:stone").unwrap(),
            selected_tool: None,
        }
    }

    #[test]
    fn selected_tool_identity_is_part_of_the_mining_target() {
        let mut session = VoxelMiningSession::default();
        let base = target(BlockPosition { x: 0, y: 0, z: 0 });
        let tool = VoxelMiningTargetKey {
            selected_tool: Some(ItemStack {
                item_id: crate::voxel::NamespacedId::parse("minecraft:iron_pickaxe").unwrap(),
                count: 1,
                damage: 0,
                enchantments: Vec::new(),
            }),
            ..base.clone()
        };
        session.block_current_target(base.clone());
        assert!(session.is_blocked_for(&base));
        assert!(!session.is_blocked_for(&tool));
        session.advance(tool.clone(), 1.5, 6.0, true, 0.01).unwrap();
        assert_eq!(session.target(), Some(&tool));
        assert!(!session.is_blocked_for(&tool));
    }

    #[test]
    fn mining_progress_uses_hardness_tool_speed_and_harvest_penalty() {
        let mut effective = VoxelMiningSession::default();
        let mut ineffective = VoxelMiningSession::default();
        let key = target(BlockPosition { x: 0, y: 0, z: 0 });
        let done = effective.advance(key.clone(), 1.5, 6.0, true, 0.1).unwrap();
        let _ = ineffective.advance(key, 1.5, 1.0, false, 0.1).unwrap();
        assert!(!done);
        assert!(effective.progress() > ineffective.progress());
    }

    #[test]
    fn mining_target_change_cancels_accumulated_progress() {
        let mut session = VoxelMiningSession::default();
        let first = target(BlockPosition { x: 0, y: 0, z: 0 });
        let second = target(BlockPosition { x: 1, y: 0, z: 0 });
        session.advance(first, 1.0, 1.0, true, 0.25).unwrap();
        let previous_progress = session.progress();
        session
            .advance(second.clone(), 1.0, 1.0, true, 0.01)
            .unwrap();
        assert!(session.progress() < previous_progress);
        assert_eq!(session.target(), Some(&second));
    }

    #[test]
    fn mining_progress_rejects_unbreakable_or_invalid_inputs_and_caps_hitches() {
        let mut session = VoxelMiningSession::default();
        let key = target(BlockPosition { x: 0, y: 0, z: 0 });
        assert!(session.advance(key.clone(), -1.0, 1.0, true, 1.0).is_err());
        assert!(
            session
                .advance(key.clone(), 1.0, f32::NAN, true, 1.0)
                .is_err()
        );
        assert!(
            session
                .advance(key.clone(), 1.0, 1.0, true, f32::INFINITY)
                .is_err()
        );
        session.advance(key, 1.0, 1.0, true, 10.0).unwrap();
        assert!(session.progress() < 1.0);
    }

    #[test]
    fn zero_hardness_completes_and_reset_cancels() {
        let mut session = VoxelMiningSession::default();
        let key = target(BlockPosition { x: 0, y: 0, z: 0 });
        assert!(session.advance(key, 0.0, 1.0, true, 0.0).unwrap());
        session.reset();
        assert_eq!(session.progress(), 0.0);
        assert!(session.target().is_none());
    }
}
