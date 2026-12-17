mod far_lod;
mod generation;
mod greedy_mesher;
mod ids;
mod lod;
mod player_spawn;
mod spawn;
mod streaming;

pub(crate) use generation::WorldOrigin;
pub(crate) use ids::{parse_voxel_instance_id, voxel_instance_id};
pub(crate) use player_spawn::{
    WorldSpawnCoordinationSet, WorldSpawnCoordinator, WorldSpawnDefaults, WorldSpawnPlayer,
    WorldSpawnStage,
};
pub(crate) use spawn::SpawnedVoxelBody;

use bevy::prelude::*;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ChunkStreamingUpdateSet;

#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChunkMembership(pub String);

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<streaming::ChunkStreamingState>()
            .init_resource::<far_lod::FarChunkLodState>()
            .init_resource::<generation::WorldOrigin>()
            .init_resource::<WorldSpawnCoordinator>()
            .init_resource::<WorldSpawnDefaults>()
            .add_systems(
                Update,
                generation::rebase_world_origin.after(crate::camera::CameraUpdateSet),
            )
            .add_systems(
                Update,
                player_spawn::coordinate_world_spawn
                    .after(crate::camera::CameraUpdateSet)
                    .after(generation::rebase_world_origin)
                    .before(crate::terrain::TerrainStreamingUpdateSet)
                    .in_set(WorldSpawnCoordinationSet),
            )
            .add_systems(
                Update,
                streaming::update_chunk_streaming
                    .after(crate::physics::ContactUpdateSet)
                    .after(generation::rebase_world_origin)
                    .in_set(ChunkStreamingUpdateSet),
            )
            .add_systems(
                Update,
                (
                    lod::update_chunk_lod,
                    lod::update_physics_body_lod,
                    lod::update_far_platform_lod,
                )
                    .after(ChunkStreamingUpdateSet),
            )
            .add_systems(
                Update,
                far_lod::update_far_chunk_lod
                    .after(ChunkStreamingUpdateSet)
                    .after(lod::update_far_platform_lod),
            );
    }
}
