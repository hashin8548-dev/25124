//! Exact, source-derived Big Globe 3.12.0 Overworld bedrock decorator.
//!
//! This adapter ports the owner's local bytecode/resource evidence. It is intentionally gated:
//! the target's canonical registry must explicitly admit Minecraft Bedrock as a static,
//! unbreakable state. An unresolved generic placement fallback is never source Bedrock.
//! Owner-local source evidence (read-only extraction; SHA-256 per exact file):
//! Root: C:\Users\sfesg\Downloads\NexusMods\Big Globe 3.12.0-EXTRACT_ME\Big Globe-3.12.0-MC1.19.2
//!
//! - builderb0y/bigglobe/chunkgen/BigGlobeOverworldChunkGenerator.class
//!   SHA-256 67d3bd9aa52fb800b2132c373ab0b4ae47bdc3b871a69e612e6f2f2d9da433e1
//!   lambda$generateFeatures$21(Lbuilderb0y/bigglobe/noise/Permuter;Lbuilderb0y/bigglobe/columns/ChunkOfColumns;Lnet/minecraft/class_2338$class_2339;Lnet/minecraft/class_5281;Z)V
//!   XORs worldSeed with -448076595389590839, permutes X then Z, and passes
//!   getFinalBottomHeightI() - 1 to runDecorators.
//! - builderb0y/bigglobe/chunkgen/BigGlobeChunkGenerator.class
//!   SHA-256 9912c1e1119b2eff4221ad1be31d19676d3fb05963465582af9d72d90c2576d4
//!   runDecorators(Lnet/minecraft/class_5281;Lnet/minecraft/class_2338$class_2339;Lbuilderb0y/bigglobe/noise/MojangPermuter;Lbuilderb0y/bigglobe/features/SortedFeatureTag;I)V
//!   lambda$runDecorators$6(Lbuilderb0y/bigglobe/noise/MojangPermuter;Lnet/minecraft/class_2338$class_2339;I[Lnet/minecraft/class_6880;Lnet/minecraft/class_5281;)V
//!   Re-seeds on Y, then Identifier.hashCode(), invokes the configured feature,
//!   and restores the incoming column seed after iterating the feature list.
//! - builderb0y/bigglobe/columns/OverworldColumn.class
//!   SHA-256 6db809e2ed0aa9592b8bed6fd03803602a80e76c34dd518871c2f09c2d165c8c
//!   getFinalBottomHeightI()I
//! - builderb0y/bigglobe/noise/Permuter.class
//!   SHA-256 fabbdfe203aac4d39ddb87c43f27d9b07f639faccd639a35c8ba6b5d3ad074bf
//!   permute(JI)J, permute(JII)J, stafford(J)J, nextLong()J, nextDouble()D,
//!   toPositiveDouble(J)D, nextChancedBoolean(RandomGenerator,D)Z.
//! - builderb0y/bigglobe/noise/MojangPermuter.class
//!   SHA-256 3e78f8de9e54e15a1172f07d59422be323c6b0cbab169ec44d7a57c9fb381eba
//!   method_43058()D delegates to Permuter.nextDouble()D.
//! - builderb0y/bigglobe/scripting/environments/RandomScriptEnvironment.class
//!   SHA-256 425c53e3d9dbc43e100ac583cdd68caf9eaf7093cac32828368d2a5f59de5cd3
//!   randomIf(Lbuilderb0y/scripting/parsing/ExpressionParser;Lbuilderb0y/scripting/bytecode/tree/InsnTree;Z)Lbuilderb0y/scripting/bytecode/tree/InsnTree;
//!   Double random.if expressions select NEXT_CHANCED_BOOLEAN_D; the D chance
//!   overload short-circuits p <= 0 and p >= 1 before requesting nextDouble().
//! - builderb0y/bigglobe/features/ScriptedFeature.class
//!   SHA-256 f50dafbd1ef2ae85dd2e879956142872e08d9807fd8eabbb07e5651a1d59f0bd
//! - builderb0y/bigglobe/features/ScriptedFeature$FeatureScript.class
//!   SHA-256 3c6b47eeb234d33558d16092e4a833d8f1e1a0474344705e7c038fd3efde659c
//! - builderb0y/bigglobe/features/BigGlobeConfiguredFeatureTagKeys.class
//!   SHA-256 d267fe9ea8e880d2a635a68d4ab19796548ad24f59300ec4e25c34fd4f9ca8f3
//! - builderb0y/bigglobe/features/BigGlobeFeatures.class
//!   SHA-256 d5ac3f270efc109d9d0f55266a4965a3095a4e129baf249405de284c13d86712
//! - data/bigglobe/worldgen/configured_feature/overworld/bedrock.json
//!   SHA-256 3db636f786cb01c99f6a69feb100abe1ddb1c565c43f50a7874eb9fafb25f344
//! - data/bigglobe/tags/worldgen/configured_feature/overworld/bedrock_decorators.json
//!   SHA-256 f82154f03beab62948d39afd1b925e0ae7b268450349e5418e6a2fc583fbb864
//!   Tag includes bigglobe:overworld/bedrock; JSON increments originY then loops
//!   offsetY=0..15 and evaluates random.if ((1 - offsetY * 0.0625)^2).
//!
//! This is a per-file byte hash inventory, not an archive hash or a full worldgen
//! parity assertion. The runtime vertical anchor below remains an explicit adaptation.

use crate::voxel::{BlockBehaviorHandler, BlockStateKey, BlockStateRegistry, NamespacedId};

const PHI64: u64 = 0x9E37_79B9_7F4A_7C15;
const BEDROCK_SEED_SALT: u64 = (-448_076_595_389_590_839_i64) as u64;
const STAFFORD_MULTIPLIER_1: u64 = (-4_658_895_280_553_007_687_i64) as u64;
const STAFFORD_MULTIPLIER_2: u64 = (-7_723_592_293_110_705_685_i64) as u64;
const POSITIVE_DOUBLE_SCALE: f64 = f64::from_bits(0x3CA0_0000_0000_0000);
/// Java Identifier.hashCode() for bigglobe:overworld/bedrock:
/// 31 * "bigglobe".hashCode() + "overworld/bedrock".hashCode().
const BEDROCK_FEATURE_IDENTIFIER_HASH: i32 = -665_291_192;

pub(super) fn source_state_if_admitted(
    registry: &BlockStateRegistry,
) -> Result<Option<BlockStateKey>, String> {
    let id = NamespacedId::parse("minecraft:bedrock")?;
    let Some(definition) = registry.definition(&id) else {
        return Ok(None);
    };
    if !matches!(&definition.capabilities.behavior, BlockBehaviorHandler::Static)
        || definition.capabilities.interactions.breakable
        || definition.capabilities.mining.hardness != Some(-1.0)
        || definition.capabilities.mining.diggable != Some(false)
    {
        return Ok(None);
    }
    let state = BlockStateKey::simple("minecraft:bedrock")?;
    registry.canonicalize(&state).map(Some)
}

/// Source-derived bedrock profile for one absolute world column.
/// Offset zero is certain and consumes no draw. Offsets 1..15 consume one nextDouble each.
///
/// The source seed path is, in call order:
/// 1. BigGlobeOverworldChunkGenerator: permute(worldSeed XOR salt, x, z).
/// 2. BigGlobeChunkGenerator::runDecorators: permute(columnSeed, decorator_y).
/// 3. runDecorators reseeds each configured feature with
///    permute(ySeed, Identifier(feature).hashCode()).
/// 4. ScriptedFeature wraps that MojangPermuter and the bedrock script consumes the draws.
///
/// decorator_y is exactly the Y argument passed to runDecorators. VoxelTerrain's current
/// vertical adaptation anchors the 16-cell bedrock band at dimension.min_y, and passes
/// dimension.min_y - 1 because the source JSON increments originY before its first write.
pub(super) fn source_offset_mask(
    world_seed: u64,
    x: i64,
    z: i64,
    decorator_y: i32,
) -> Result<u16, String> {
    let x = i32::try_from(x).map_err(|_| {
        format!("Big Globe 3.12.0 bedrock X coordinate {x} is outside signed 32-bit range")
    })?;
    let z = i32::try_from(z).map_err(|_| {
        format!("Big Globe 3.12.0 bedrock Z coordinate {z} is outside signed 32-bit range")
    })?;

    let (_, _, mut random_state) = source_seed_chain(world_seed, x, z, decorator_y);

    let mut mask = 0_u16;
    for offset in 0..16_u32 {
        let remainder = 1.0_f64 - f64::from(offset) * 0.0625_f64;
        if source_random_if(&mut random_state, remainder * remainder) {
            mask |= 1_u16 << offset;
        }
    }
    Ok(mask)
}

#[inline]
pub(super) fn source_seed_chain(
    world_seed: u64,
    x: i32,
    z: i32,
    decorator_y: i32,
) -> (u64, u64, u64) {
    let column_seed = permute_column(world_seed ^ BEDROCK_SEED_SALT, x, z);
    let y_seed = permute(column_seed, decorator_y);
    let feature_seed = permute(y_seed, BEDROCK_FEATURE_IDENTIFIER_HASH);
    (column_seed, y_seed, feature_seed)
}

/// Mirrors RandomScriptEnvironment.randomIf + Permuter.nextChancedBoolean(RandomGenerator,D):
/// boundary probabilities return directly and do not consume RandomGenerator.nextDouble().
#[inline]
pub(super) fn source_random_if(state: &mut u64, probability: f64) -> bool {
    if probability <= 0.0 {
        false
    } else if probability >= 1.0 {
        true
    } else {
        next_positive_double(state) < probability
    }
}

#[inline]
fn permute_column(seed: u64, x: i32, z: i32) -> u64 {
    permute(permute(seed, x), z)
}

#[inline]
fn permute(seed: u64, coordinate: i32) -> u64 {
    let offset = (i64::from(coordinate) as u64).wrapping_mul(PHI64);
    stafford(seed.wrapping_add(offset))
}

#[inline]
pub(super) fn next_positive_double(state: &mut u64) -> f64 {
    *state = state.wrapping_add(PHI64);
    (stafford(*state) >> 11) as f64 * POSITIVE_DOUBLE_SCALE
}

/// Stafford variant 13, using Java long overflow and unsigned right-shift semantics.
#[inline]
fn stafford(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(STAFFORD_MULTIPLIER_1);
    value ^= value >> 27;
    value = value.wrapping_mul(STAFFORD_MULTIPLIER_2);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::{
        source_offset_mask, source_random_if, source_seed_chain, source_state_if_admitted,
        BEDROCK_FEATURE_IDENTIFIER_HASH, PHI64, next_positive_double,
    };
    use crate::voxel::{BlockBehaviorHandler, BlockStateDefinition, BlockStateRegistry};

    #[test]
    fn source_rng_matches_golden_column_profiles_after_y_and_feature_reseeding() {
        for (seed, x, z, decorator_y, expected) in [
            (0_u64, 0_i64, 0_i64, -129_i32, 0x10DF_u16),
            (0x25124_u64, -41_i64, -1_i64, -65_i32, 0x009D_u16),
            (0x1234_5678_9ABC_DEF0_u64, i32::MAX as i64, i32::MIN as i64, -65_i32, 0x4A8F_u16),
            (u64::MAX, -1_i64, -1_i64, -1_i32, 0x040B_u16),
            (0x25124_u64, 15_i64, 15_i64, -65_i32, 0x038B_u16),
            (0x25124_u64, 16_i64, 0_i64, -65_i32, 0x0107_u16),
            (0x25124_u64, 1_i64, 2_i64, -64_i32, 0x0007_u16),
        ] {
            assert_eq!(
                source_offset_mask(seed, x, z, decorator_y).unwrap(),
                expected,
                "world seed {seed:#018x}, column [{x}, {z}], decorator Y {decorator_y}"
            );
        }
    }


    #[test]
    fn source_seed_stages_match_owner_bytecode_golden_vectors() {
        for (seed, x, z, decorator_y, expected) in [
            (
                0_u64, 0_i32, 0_i32, -129_i32,
                (0xB0C6_0ADF_8391_1D72, 0x989F_FCB5_55F7_71AF, 0x65E0_40DD_F323_80E6),
            ),
            (
                0x25124_u64, -41_i32, -1_i32, -65_i32,
                (0x89C4_8EA9_8808_266A, 0x21BA_512A_879A_1378, 0x1E42_B65B_8FBC_A784),
            ),
            (
                0x1234_5678_9ABC_DEF0_u64, i32::MAX, i32::MIN, -65_i32,
                (0xE4EE_09FA_A0EA_C9C7, 0xA718_E173_3CB1_3176, 0xE3F3_5B40_672A_BDF0),
            ),
            (
                u64::MAX, -1_i32, -1_i32, -1_i32,
                (0xE9FB_62B6_77DB_F192, 0xE7EF_BFD3_90A0_1E3E, 0x6D1D_B907_D8C7_CF00),
            ),
        ] {
            assert_eq!(
                source_seed_chain(seed, x, z, decorator_y),
                expected,
                "world seed {seed:#018x}, column [{x}, {z}], decorator Y {decorator_y}"
            );
        }
    }

    #[test]
    fn random_if_boundary_probabilities_do_not_consume_positive_double_draws() {
        let (_, _, feature_seed) = source_seed_chain(0, 0, 0, -129);
        let mut state = feature_seed;

        // The source bedrock JSON's first offset has probability 1.0.
        assert!(source_random_if(&mut state, 1.0));
        assert_eq!(state, feature_seed, "probability 1.0 must not draw");

        // The first three draws belong to offsets 1, 2 and 3 respectively.
        assert_eq!(next_positive_double(&mut state).to_bits(), 0x3FD5_F4EA_1DE9_9CC6);
        assert_eq!(next_positive_double(&mut state).to_bits(), 0x3FDF_3007_DC61_1084);
        assert_eq!(next_positive_double(&mut state).to_bits(), 0x3FA8_C4A6_F5E6_3470);

        let state_before_zero_probability = state;
        assert!(!source_random_if(&mut state, 0.0));
        assert_eq!(state, state_before_zero_probability);
        assert_eq!(
            state,
            feature_seed.wrapping_add(PHI64.wrapping_mul(3)),
            "three interior probabilities consume exactly three nextDouble calls"
        );
    }

    #[test]
    fn source_feature_offset_zero_is_written_without_rng_consumption() {
        assert_eq!(source_offset_mask(0, 0, 0, -129).unwrap() & 1, 1);
        assert_eq!(BEDROCK_FEATURE_IDENTIFIER_HASH as u32, 0xD858_7648);
    }


    #[test]
    fn bedrock_feature_identifier_hash_matches_java_identifier_contract() {
        fn java_string_hash(value: &str) -> i32 {
            value.bytes().fold(0_i32, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(i32::from(byte))
            })
        }

        let hash = java_string_hash("bigglobe")
            .wrapping_mul(31)
            .wrapping_add(java_string_hash("overworld/bedrock"));
        assert_eq!(hash, BEDROCK_FEATURE_IDENTIFIER_HASH);
        assert_eq!(hash as u32, 0xD858_7648);
    }

    #[test]
    fn source_rng_depends_on_decorator_y() {
        let base = source_offset_mask(0x25124, 1, 2, -65).unwrap();
        let moved = source_offset_mask(0x25124, 1, 2, -64).unwrap();
        assert_ne!(base, moved);
    }

    #[test]
    fn source_rng_rejects_columns_outside_minecraft_coordinate_domain() {
        assert!(source_offset_mask(1, i64::from(i32::MAX) + 1, 0, -65).is_err());
        assert!(source_offset_mask(1, 0, i64::from(i32::MIN) - 1, -65).is_err());
    }

    #[test]
    fn only_a_static_unbreakable_registry_state_enables_source_bedrock() {
        let mut registry = BlockStateRegistry::new();
        let mut breakable = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        breakable.capabilities.behavior = BlockBehaviorHandler::Static;
        registry.register(breakable).unwrap();
        assert!(source_state_if_admitted(&registry).unwrap().is_none());

        let mut admitted = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        admitted.capabilities.behavior = BlockBehaviorHandler::Static;
        admitted.capabilities.interactions.breakable = false;
        admitted.capabilities.mining.hardness = Some(-1.0);
        admitted.capabilities.mining.diggable = Some(false);
        registry = BlockStateRegistry::new();
        registry.register(admitted).unwrap();
        assert_eq!(
            source_state_if_admitted(&registry).unwrap().unwrap().block_id.to_string(),
            "minecraft:bedrock"
        );
    }

    #[test]
    fn unresolved_placement_fallback_never_enables_source_decorator() {
        let mut registry = BlockStateRegistry::new();
        let mut fallback = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        registry.register_placeable_unclassified(fallback).unwrap();
        assert!(source_state_if_admitted(&registry).unwrap().is_none());
    }
    #[test]
    fn static_unbreakable_state_without_exact_bedrock_mining_contract_stays_dormant() {
        let mut registry = BlockStateRegistry::new();
        let mut missing = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        missing.capabilities.behavior = BlockBehaviorHandler::Static;
        missing.capabilities.interactions.breakable = false;
        registry.register(missing).unwrap();
        assert!(source_state_if_admitted(&registry).unwrap().is_none());

        let mut mismatched = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        mismatched.capabilities.behavior = BlockBehaviorHandler::Static;
        mismatched.capabilities.interactions.breakable = false;
        mismatched.capabilities.mining.hardness = Some(1.5);
        mismatched.capabilities.mining.diggable = Some(true);
        registry = BlockStateRegistry::new();
        registry.register(mismatched).unwrap();
        assert!(source_state_if_admitted(&registry).unwrap().is_none());
    }

}
