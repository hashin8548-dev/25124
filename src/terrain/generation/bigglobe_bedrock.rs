//! Exact, source-derived Big Globe 3.12.0 Overworld bedrock decorator.
//!
//! This adapter ports the owner's local bytecode/resource evidence. It is intentionally gated:
//! the target's canonical registry must explicitly admit Minecraft Bedrock as a static,
//! unbreakable state. An unresolved generic placement fallback is never source Bedrock.

use crate::voxel::{BlockBehaviorHandler, BlockStateKey, BlockStateRegistry, NamespacedId};

const PHI64: u64 = 0x9E37_79B9_7F4A_7C15;
const BEDROCK_SEED_SALT: u64 = (-448_076_595_389_590_839_i64) as u64;
const STAFFORD_MULTIPLIER_1: u64 = (-4_658_895_280_553_007_687_i64) as u64;
const STAFFORD_MULTIPLIER_2: u64 = (-7_723_592_293_110_705_685_i64) as u64;
const POSITIVE_DOUBLE_SCALE: f64 = f64::from_bits(0x3CA0_0000_0000_0000);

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

/// Source script profile; offset zero is certain and consumes no draw. Offsets 1..15
/// consume one nextDouble each, in increasing Y order, from an independently seeded column RNG.
pub(super) fn source_offset_mask(world_seed: u64, x: i64, z: i64) -> Result<u16, String> {
    let x = i32::try_from(x).map_err(|_| {
        format!("Big Globe 3.12.0 bedrock X coordinate {x} is outside signed 32-bit range")
    })?;
    let z = i32::try_from(z).map_err(|_| {
        format!("Big Globe 3.12.0 bedrock Z coordinate {z} is outside signed 32-bit range")
    })?;

    let mut random_state = permute_column(world_seed ^ BEDROCK_SEED_SALT, x, z);
    let mut mask = 1_u16;
    for offset in 1..16_u32 {
        let remainder = 1.0_f64 - f64::from(offset) * 0.0625_f64;
        if next_positive_double(&mut random_state) < remainder * remainder {
            mask |= 1_u16 << offset;
        }
    }
    Ok(mask)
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
fn next_positive_double(state: &mut u64) -> f64 {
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
    use super::{source_offset_mask, source_state_if_admitted};
    use crate::voxel::{BlockBehaviorHandler, BlockStateDefinition, BlockStateRegistry};

    #[test]
    fn source_rng_matches_golden_column_profiles() {
        for (seed, x, z, expected) in [
            (0_u64, 0_i64, 0_i64, 0x053F_u16),
            (0x25124_u64, -41_i64, -1_i64, 0x00CF_u16),
            (0x1234_5678_9ABC_DEF0_u64, i32::MAX as i64, i32::MIN as i64, 0x0157_u16),
            (u64::MAX, -1_i64, -1_i64, 0x0097_u16),
            (0x25124_u64, 15_i64, 15_i64, 0x000F_u16),
            (0x25124_u64, 16_i64, 0_i64, 0x011F_u16),
        ] {
            assert_eq!(
                source_offset_mask(seed, x, z).unwrap(),
                expected,
                "world seed {seed:#018x}, column [{x}, {z}]"
            );
        }
    }

    #[test]
    fn source_rng_rejects_columns_outside_minecraft_coordinate_domain() {
        assert!(source_offset_mask(1, i64::from(i32::MAX) + 1, 0).is_err());
        assert!(source_offset_mask(1, 0, i64::from(i32::MIN) - 1).is_err());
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
