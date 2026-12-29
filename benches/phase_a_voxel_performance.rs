//! P1-27 source-level performance microbenchmark harness.
//!
//! Cargo auto-discovers this file as a bench target. It measures only stable public voxel
//! substrate contracts available at this baseline: region materialization and session-overlay
//! snapshot/replay. Mesh/collider build/install, scheduler queue and GPU timing require P1-23/P1-25
//! observability APIs; no substitute or guessed proxy is introduced.
//!
//! Suggested later command (not executed in this swarm):
//! cargo bench --offline --profile ci --bench phase_a_voxel_performance -- --nocapture

#[path = "../src/config/mod.rs"]
mod config;

#[path = "../src/voxel/mod.rs"]
mod voxel;

use std::{hint::black_box, time::Instant};

use voxel::{
    BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry, DimensionBounds,
    VoxelChunk, VoxelChunkRegion, VoxelEditLedger,
};

const REGION_ITERATIONS: u32 = 48;
const CHUNK_WRITE_ITERATIONS: u32 = 48;

fn bounds() -> DimensionBounds {
    DimensionBounds::new(-64, 192).unwrap()
}

fn registry() -> BlockStateRegistry {
    let mut registry = BlockStateRegistry::new();
    registry
        .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
        .unwrap();
    registry
}

fn empty_region() -> VoxelChunkRegion {
    let mut chunks = Vec::with_capacity(64);
    for z in 0_i64..8 {
        for x in 0_i64..8 {
            chunks.push(VoxelChunk::new([x, z], bounds()).unwrap());
        }
    }
    VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
}

fn measure(label: &str, operations: u32, mut operation: impl FnMut()) {
    for _ in 0..8 {
        operation();
    }
    let start = Instant::now();
    for _ in 0..operations {
        operation();
    }
    let elapsed = start.elapsed();
    println!(
        "PHASE_A_BENCH name={label} operations={operations} total_ns={} ns_per_op={}",
        elapsed.as_nanos(),
        elapsed.as_nanos() / u128::from(operations)
    );
}

#[test]
fn phase_a_voxel_performance_public_substrate_microbenchmarks() {
    let registry = registry();

    measure(
        "empty_region_materialization_64_chunks",
        REGION_ITERATIONS,
        || {
            let region = empty_region();
            assert_eq!(region.source_chunk_count(), 64);
            black_box(region);
        },
    );

    let region = empty_region();
    let mut ledger = VoxelEditLedger::default();
    ledger
        .record(
            "bench-world",
            BlockPosition { x: 15, y: 2, z: 15 },
            BlockStateKey::simple("minecraft:granite").unwrap(),
        )
        .unwrap();
    ledger
        .record(
            "bench-world",
            BlockPosition { x: 16, y: 2, z: 15 },
            BlockStateKey::air(),
        )
        .unwrap();

    measure(
        "overlay_snapshot_and_replay_64_chunk_region",
        REGION_ITERATIONS,
        || {
            let snapshot = ledger.snapshot_region("bench-world", [0, 0]).unwrap();
            let replayed = snapshot.apply_to_region(&region, &registry).unwrap();
            assert_eq!(replayed.source_chunk_count(), 64);
            black_box(replayed);
        },
    );

    measure(
        "single_chunk_16_registered_state_writes",
        CHUNK_WRITE_ITERATIONS,
        || {
            let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
            for offset in 0_i64..16 {
                chunk
                    .set_block_state_registered(
                        BlockPosition {
                            x: offset,
                            y: 2,
                            z: 0,
                        },
                        BlockStateKey::simple("minecraft:granite").unwrap(),
                        &registry,
                    )
                    .unwrap();
            }
            black_box(chunk);
        },
    );
}
