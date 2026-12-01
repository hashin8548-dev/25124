#[cfg(test)]
use super::CHUNK_CELLS;
use super::{TerrainParameters, terrain_height};
use crate::terrain::water::{WaterBodyId, WaterfallSourceCell};

// Big Globe 3.12.0 lake structure-set and LakeStructure constants. The structure set uses
// vanilla random-spread placement in 32-chunk regions with 8-chunk separation.
pub(super) const BIG_GLOBE_LAKE_REGION_CHUNKS: i64 = 32;
pub(super) const BIG_GLOBE_LAKE_SEPARATION_CHUNKS: i32 = 8;
pub(super) const BIG_GLOBE_LAKE_REGION_SALT: i64 = 1_772_046_710;
pub(super) const BIG_GLOBE_LAKE_REGION_MULTIPLIER_X: i64 = 341_873_128_712;
pub(super) const BIG_GLOBE_LAKE_REGION_MULTIPLIER_Z: i64 = 132_897_987_541;
pub(super) const BIG_GLOBE_LAKE_RADIUS_MIN_M: f64 = 32.0;
pub(super) const BIG_GLOBE_LAKE_RADIUS_MAX_M: f64 = 96.0;
pub(super) const BIG_GLOBE_LAKE_DEPTH_FACTOR_MIN: f64 = 0.125;
pub(super) const BIG_GLOBE_LAKE_DEPTH_FACTOR_MAX: f64 = 0.25;
pub(super) const BIG_GLOBE_LAKE_BANK_BLEND_M: f64 = 16.0;
pub(super) const BIG_GLOBE_LAKE_MUD_BLEND_HEIGHT_M: f64 = 4.0;
pub(super) const BIG_GLOBE_WATERFALL_COLUMN_SEED_SALT: u64 = 0xF9C8_1CB5_E3A3_12C9;
pub(super) const BIG_GLOBE_LAKE_SURFACE_FEATURE_SEED_SALT: u64 = 0xA8E2_8B8E_72CA_658D;
// Minecraft 1.19.2 Identifier.hashCode(): 31 * namespace.hashCode() + path.hashCode().
pub(super) const BIG_GLOBE_LAKE_ICE_FEATURE_ID_HASH: i32 = 479_570_157;
pub(super) const BIG_GLOBE_LAKE_LILY_PAD_FEATURE_ID_HASH: i32 = 408_954_268;
pub(super) const BIG_GLOBE_LAKE_SUGAR_CANE_FEATURE_ID_HASH: i32 = -327_731_235;
// Java Identifier.hashCode("bigglobe:overworld/occasional_waterfall").
pub(super) const BIG_GLOBE_OCCASIONAL_WATERFALL_FEATURE_ID_HASH: i32 = 0x4667_3149;
const BIG_GLOBE_WATERFALL_CHANCE: f64 = 1.0 / 96.0;
const BIG_GLOBE_LAKE_SURFACE_CHANCE_SALT: u64 = 0x99D9_DE3E_D6D2_4D11;
const BIG_GLOBE_LAKE_SURFACE_DEPTH_SALT: u64 = 0x7EF4_E9F5_C88A_2506;
const BIG_GLOBE_LAKE_CLAY_DEPTH_MIN_M: f64 = 3.0;
const BIG_GLOBE_LAKE_CLAY_DEPTH_MAX_M: f64 = 7.0;
const MINECRAFT_CHUNK_RANDOM_SALT: i64 = 0x9E37_79B9_7F4A_7C15_u64 as i64;
pub(super) const BIG_GLOBE_LAKE_BODY_ID_SALT: u64 = 0xB6E8_3F21_6C45_9A17;
pub(super) const BIG_GLOBE_OCEAN_BODY_ID_SALT: u64 = 0x91D7_2A4C_5E83_B60F;
pub(super) const BIG_GLOBE_SEA_LEVEL_M: f32 = 0.0;
pub(super) const BIG_GLOBE_OCEAN_ID_KEY_HASH: i32 = 2_049_706_166;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BigGlobeLakePlacement {
    pub(super) start_chunk: [i64; 2],
    pub(super) center_x: f64,
    pub(super) center_z: f64,
    pub(super) surface_reference_y: f64,
    pub(super) horizontal_radius: f64,
    pub(super) vertical_depth: f64,
    pub(super) radial_seed: u64,
    pub(super) body_id: WaterBodyId,
}

impl BigGlobeLakePlacement {
    pub(super) fn water_surface_y(self) -> f64 {
        self.surface_reference_y.ceil() - BIG_GLOBE_LAKE_MUD_BLEND_HEIGHT_M
    }

    pub(super) fn distance(self, x: f64, z: f64) -> f64 {
        (x - self.center_x).hypot(z - self.center_z)
    }

    /// Apply LakeStructure.Piece.getDip() and the OverworldColumn bank-height override.
    pub(super) fn apply_height(self, base_height: f64, x: f64, z: f64) -> f64 {
        let distance = self.distance(x, z);
        let mut height = base_height;
        if distance < self.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M
            && height < self.surface_reference_y
        {
            let mix = smooth_clamp(
                (distance - (self.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M))
                    / -BIG_GLOBE_LAKE_BANK_BLEND_M,
            );
            height += (self.surface_reference_y - height) * mix;
        }
        if distance < self.horizontal_radius {
            height += self.dip(distance, x, z);
        }
        height
    }

    /// Big Globe's raw lake piece fills only the circular basin, up to ceil(y) - 4.
    pub(super) fn water_depth(self, bed_height_m: f32, x: f64, z: f64) -> Option<f32> {
        if self.distance(x, z) >= self.horizontal_radius {
            return None;
        }
        let surface = self.water_surface_y() as f32;
        let depth = surface - bed_height_m;
        (depth > 0.0).then_some(depth)
    }

    fn dip(self, distance: f64, x: f64, z: f64) -> f64 {
        let distance_fraction = distance / self.horizontal_radius;
        let angle = (z - self.center_z).atan2(x - self.center_x) * 0.159_154_943_091_895_35 + 0.5;
        let noise_amplitude =
            16.0 * square(distance_fraction - distance_fraction * distance_fraction);
        (smooth(distance_fraction) - 1.0 + self.radial_mix(distance, angle) * noise_amplitude)
            * self.vertical_depth
    }

    fn radial_mix(self, distance: f64, angle: f64) -> f64 {
        let radius = distance * 0.0625;
        let floor_radius = radius.floor() as i32;
        let ceil_radius = floor_radius + 1;
        let smooth_radius = smooth(radius - f64::from(floor_radius));
        let mut sum = 0.0;
        for index in 1..=floor_radius {
            let seed = big_globe_permute_i32(self.radial_seed, index);
            sum += big_globe_radial_noise(seed, index << 3, angle) / f64::from(index + 1);
        }
        let seed = big_globe_permute_i32(self.radial_seed, ceil_radius);
        sum + big_globe_radial_noise(seed, ceil_radius << 3, angle) * smooth_radius
            / f64::from(ceil_radius + 1)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BigGlobePermuter {
    seed: u64,
}

impl BigGlobePermuter {
    pub(super) fn new(seed: u64) -> Self {
        Self { seed }
    }

    pub(super) fn next_long(&mut self) -> u64 {
        self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        big_globe_stafford(self.seed)
    }

    pub(super) fn next_double(&mut self) -> f64 {
        ((self.next_long() >> 11) as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// Big Globe's Permuter overrides RandomGenerator.nextInt() with the low 32 bits
    /// of its next Stafford value.
    pub(super) fn next_int(&mut self) -> i32 {
        self.next_long() as i32
    }

    /// Reproduce JDK 17 RandomGenerator.nextInt(bound), including its power-of-two mask.
    pub(super) fn next_int_bounded(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "random bound must be positive");
        let mask = bound - 1;
        let mut value = self.next_int();
        if bound & mask == 0 {
            return value & mask;
        }

        loop {
            let bits = (value as u32 >> 1) as i32;
            let result = bits % bound;
            if bits.wrapping_sub(result).wrapping_add(mask) >= 0 {
                return result;
            }
            value = self.next_int();
        }
    }

    /// RandomGenerator.nextBoolean() tests the sign bit of the next int.
    pub(super) fn next_boolean(&mut self) -> bool {
        self.next_int() < 0
    }

    pub(super) fn next_chanced_boolean(&mut self, chance: f64) -> bool {
        chance > 0.0 && (chance >= 1.0 || self.next_double() < chance)
    }
}

/// Evaluate Big Globe's outer occasional-waterfall script and nested rotated waterfall
/// feature on their shared per-feature Permuter. is_replaceable samples source block coordinates
/// in the target's continuous heightfield/water approximation.
#[cfg(test)]
pub(super) fn big_globe_waterfall_sources_for_column(
    feature_seed: u64,
    column_x: i32,
    column_z: i32,
    origin_y: i32,
    chunk_start: [i64; 2],
    is_air_above_origin: bool,
    is_replaceable: impl FnMut(i32, i32, i32) -> bool,
) -> Vec<WaterfallSourceCell> {
    big_globe_waterfall_sources_for_column_bounds(
        feature_seed,
        column_x,
        column_z,
        origin_y,
        chunk_start,
        [chunk_start[0] + CHUNK_CELLS, chunk_start[1] + CHUNK_CELLS],
        is_air_above_origin,
        is_replaceable,
    )
}

/// Evaluate one configured feature but retain only source cells inside an explicit absolute
/// XZ rectangle. This also supplies a one-cell render halo without changing chunk ownership.
pub(super) fn big_globe_waterfall_sources_for_column_bounds(
    feature_seed: u64,
    column_x: i32,
    column_z: i32,
    origin_y: i32,
    min_cell: [i64; 2],
    max_cell_exclusive: [i64; 2],
    is_air_above_origin: bool,
    mut is_replaceable: impl FnMut(i32, i32, i32) -> bool,
) -> Vec<WaterfallSourceCell> {
    let mut random = BigGlobePermuter::new(feature_seed);

    // The outer occasional_waterfall script consumes its 1/96 chanced boolean first,
    // then checks air above the origin. Only the nested waterfall feature is rotated.
    if !random.next_chanced_boolean(BIG_GLOBE_WATERFALL_CHANCE) || !is_air_above_origin {
        return Vec::new();
    }
    // ScriptedFeature.Config.rotate_randomly delegates to Symmetry.randomRotationAndFlip.
    let symmetry = random.next_int_bounded(8) as u8;

    // The script checks front=1..4, side=-2..2, up=-1..3 before placing anything.
    for front in 1_i32..=4 {
        for side in -2_i32..=2 {
            for up in -1_i32..=3 {
                let [dx, dz] = big_globe_waterfall_symmetry(symmetry, front, side);
                let (Some(block_x), Some(block_y), Some(block_z)) = (
                    column_x.checked_add(dx),
                    origin_y.checked_add(up),
                    column_z.checked_add(dz),
                ) else {
                    return Vec::new();
                };
                if !is_replaceable(block_x, block_y, block_z) {
                    return Vec::new();
                }
            }
        }
    }

    let body_id = WaterBodyId(if feature_seed == 0 { 1 } else { feature_seed });
    let flow_direction = big_globe_waterfall_symmetry(symmetry, 1, 0);
    let mut sources = Vec::with_capacity(9);

    // Preserve source loop and short-circuit order: four random booleans per front column
    // (sixteen total) are consumed for side=±1 at up=0 and up=2.
    for front in 0_i32..=3 {
        for side in -1_i32..=1 {
            for up in 0_i32..=2 {
                let selected = (side.abs() + (up - 1).abs() < 2) || random.next_boolean();
                if !selected || up != 0 || front == 0 {
                    continue;
                }

                let [dx, dz] = big_globe_waterfall_symmetry(symmetry, front, side);
                let (Some(source_x), Some(source_z)) =
                    (column_x.checked_add(dx), column_z.checked_add(dz))
                else {
                    continue;
                };
                let source_cell = [i64::from(source_x), i64::from(source_z)];
                if !(min_cell[0]..max_cell_exclusive[0]).contains(&source_cell[0])
                    || !(min_cell[1]..max_cell_exclusive[1]).contains(&source_cell[1])
                {
                    continue;
                }
                sources.push(WaterfallSourceCell {
                    cell: source_cell,
                    surface_height_m: origin_y as f32 + 1.0,
                    body_id,
                    flow_direction_xz: [flow_direction[0] as i8, flow_direction[1] as i8],
                    symmetry,
                });
            }
        }
    }

    sources
}

/// Run the nested Big Globe sugar-cane script after its lake-surface wrapper has passed
/// the `mud below` gate and 1/16 chance. `placeFeature` reuses this same Permuter stream.
pub(super) fn big_globe_lake_sugar_cane_height(feature_seed: u64) -> Option<u8> {
    let mut random = BigGlobePermuter::new(feature_seed);
    if !random.next_chanced_boolean(1.0 / 16.0) {
        return None;
    }
    Some((random.next_int_bounded(4) + 1) as u8)
}

/// The source ice script consumes no random value when snow_chance <= 1. For larger values,
/// it consumes exactly one Permuter.nextDouble() in [0, snow_chance - 1), then Java roundInt.
pub(super) fn big_globe_lake_ice_depth(feature_seed: u64, snow_chance: f64) -> Option<i32> {
    if !(snow_chance > 0.0) || !snow_chance.is_finite() {
        return None;
    }
    let mut random = BigGlobePermuter::new(feature_seed);
    let depth = if snow_chance > 1.0 {
        (random.next_double() * (snow_chance - 1.0) + 0.5).floor() + 1.0
    } else {
        (snow_chance + 0.5).floor()
    };
    Some(depth.clamp(0.0, f64::from(i32::MAX)) as i32)
}

/// Replace downward still-water blocks, terminating immediately at the first non-water
/// block. The callback receives 1 for the first block below the surface.
pub(super) fn big_globe_ice_replacement_depth(
    requested_depth: i32,
    mut is_still_water: impl FnMut(i32) -> bool,
) -> i32 {
    let mut replaced = 0;
    for depth in 1..=requested_depth.max(0) {
        if !is_still_water(depth) {
            break;
        }
        replaced += 1;
    }
    replaced
}

/// The lily-pad script short-circuits before consuming RNG if the post-ice block below is not
/// water. A passing gate consumes one source Permuter double for the 1/64 selector.
pub(super) fn big_globe_lake_lily_pad_selected(
    feature_seed: u64,
    water_below_after_ice: bool,
) -> bool {
    if !water_below_after_ice {
        return false;
    }
    BigGlobePermuter::new(feature_seed).next_chanced_boolean(1.0 / 64.0)
}

fn big_globe_waterfall_symmetry(symmetry: u8, front: i32, side: i32) -> [i32; 2] {
    match symmetry {
        0 => [front, side],   // IDENTITY
        1 => [-side, front],  // ROTATE_90
        2 => [-front, -side], // ROTATE_180
        3 => [side, -front],  // ROTATE_270
        4 => [-front, side],  // FLIP_0
        5 => [side, front],   // FLIP_45
        6 => [front, -side],  // FLIP_90
        7 => [-side, -front], // FLIP_135
        _ => unreachable!("Big Globe Symmetry has exactly eight values"),
    }
}

/// Reproduce Big Globe's per-column lake surface selection and secondary clay depth.
/// `final_height_m` is the lake-adjusted terrain height at the source integer column position.
pub(super) fn big_globe_lake_surface_clay_depth_m(
    parameters: &TerrainParameters<'_>,
    lake: BigGlobeLakePlacement,
    column_x: i64,
    column_z: i64,
    final_height_m: f32,
) -> Option<f32> {
    let x = i32::try_from(column_x).ok()?;
    let z = i32::try_from(column_z).ok()?;
    if lake.distance(f64::from(x), f64::from(z)) >= lake.horizontal_radius {
        return None;
    }

    // OverworldColumn.populateInLake(): unmixSmooth(pieceY, pieceY - 4, finalHeight).
    let in_lake = smooth_clamp((lake.surface_reference_y - f64::from(final_height_m)) / 4.0);
    let chance_seed = big_globe_permute_i32s(
        parameters.seed ^ BIG_GLOBE_LAKE_SURFACE_CHANCE_SALT,
        &[x, z],
    );
    if !big_globe_to_chanced_boolean(chance_seed, in_lake) {
        return None;
    }

    // The lake's primary depth is fixed at 1 m in the Big Globe Overworld preset and
    // consumes no random value. Its secondary clay depth is the next Permuter double.
    let depth_seed =
        big_globe_permute_i32s(parameters.seed ^ BIG_GLOBE_LAKE_SURFACE_DEPTH_SALT, &[x, z]);
    let mut permuter = BigGlobePermuter::new(depth_seed);
    Some(
        (BIG_GLOBE_LAKE_CLAY_DEPTH_MIN_M
            + (BIG_GLOBE_LAKE_CLAY_DEPTH_MAX_M - BIG_GLOBE_LAKE_CLAY_DEPTH_MIN_M)
                * permuter.next_double()) as f32,
    )
}

/// Java's 48-bit LegacyRandomSource, used by Minecraft random-spread structure placement.
#[derive(Clone, Copy, Debug)]
pub(super) struct JavaLegacyRandom {
    seed: u64,
}

impl JavaLegacyRandom {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            seed: (seed ^ 0x5DEECE66D) & ((1_u64 << 48) - 1),
        }
    }

    fn next(&mut self, bits: u32) -> u32 {
        self.seed = self.seed.wrapping_mul(0x5DEECE66D).wrapping_add(0xB) & ((1_u64 << 48) - 1);
        (self.seed >> (48 - bits)) as u32
    }

    pub(super) fn next_int(&mut self, bound: i32) -> i32 {
        assert!(bound > 0);
        if bound & (bound - 1) == 0 {
            return (((i64::from(bound)) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31) as i32;
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    pub(super) fn next_double(&mut self) -> f64 {
        let upper = u64::from(self.next(26));
        let lower = u64::from(self.next(27));
        (((upper << 27) + lower) as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    fn seed_state(self) -> u64 {
        self.seed
    }
}

fn big_globe_carver_seed(world_seed: u64, chunk_x: i64, chunk_z: i64) -> u64 {
    (world_seed as i64)
        .wrapping_add(chunk_x.wrapping_mul(BIG_GLOBE_LAKE_REGION_MULTIPLIER_X))
        .wrapping_add(chunk_z.wrapping_mul(BIG_GLOBE_LAKE_REGION_MULTIPLIER_Z))
        .wrapping_add(MINECRAFT_CHUNK_RANDOM_SALT) as u64
}

fn big_globe_stafford(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

pub(super) fn big_globe_permute_i32(seed: u64, salt: i32) -> u64 {
    big_globe_stafford(seed.wrapping_add((salt as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)))
}

pub(super) fn big_globe_permute_i32s(seed: u64, salts: &[i32]) -> u64 {
    salts.iter().copied().fold(seed, big_globe_permute_i32)
}

pub(super) fn big_globe_ocean_body_id(parameters: &TerrainParameters<'_>) -> WaterBodyId {
    let id = big_globe_permute_i32(
        parameters.seed ^ BIG_GLOBE_OCEAN_BODY_ID_SALT,
        BIG_GLOBE_OCEAN_ID_KEY_HASH,
    );
    WaterBodyId(if id == 0 { 1 } else { id })
}

fn big_globe_uniform_double(permuted_seed: u64) -> f64 {
    (((permuted_seed as i64) >> 10) as f64) * (1.0 / 9_007_199_254_740_992.0)
}

fn big_globe_to_chanced_boolean(permuted_seed: u64, chance: f64) -> bool {
    chance > 0.0
        && (chance >= 1.0
            || ((permuted_seed >> 11) as f64) * (1.0 / 9_007_199_254_740_992.0) < chance)
}

fn big_globe_radial_noise(seed: u64, scale: i32, angle: f64) -> f64 {
    let scaled_angle = angle * f64::from(scale);
    let original_floor = scaled_angle.floor() as i32;
    let mut floor_coord = original_floor;
    if floor_coord >= scale {
        floor_coord -= scale;
    }
    let mut ceil_coord = floor_coord + 1;
    if ceil_coord >= scale {
        ceil_coord -= scale;
    }
    let fraction = scaled_angle - f64::from(floor_coord);
    let smooth_fraction = smooth(fraction);
    let floor_value = big_globe_uniform_double(big_globe_permute_i32(seed, floor_coord));
    let ceil_value = big_globe_uniform_double(big_globe_permute_i32(seed, ceil_coord));
    floor_value + (ceil_value - floor_value) * smooth_fraction
}

fn smooth(value: f64) -> f64 {
    (-2.0 * value + 3.0) * value * value
}

fn smooth_clamp(value: f64) -> f64 {
    if value <= 0.0 {
        0.0
    } else if value >= 1.0 {
        1.0
    } else {
        smooth(value)
    }
}

fn square(value: f64) -> f64 {
    value * value
}

fn checked_floor_i64(value: f64) -> Option<i64> {
    const I64_MIN: f64 = -9_223_372_036_854_775_808.0;
    const I64_MAX_EXCLUSIVE: f64 = 9_223_372_036_854_775_808.0;
    if !value.is_finite() {
        return None;
    }
    let floored = value.floor();
    (floored >= I64_MIN && floored < I64_MAX_EXCLUSIVE).then_some(floored as i64)
}

pub(super) fn big_globe_lake_for_region(
    parameters: &TerrainParameters<'_>,
    region_x: i64,
    region_z: i64,
) -> Option<BigGlobeLakePlacement> {
    let region_seed = (parameters.seed as i64)
        .wrapping_add(region_x.wrapping_mul(BIG_GLOBE_LAKE_REGION_MULTIPLIER_X))
        .wrapping_add(region_z.wrapping_mul(BIG_GLOBE_LAKE_REGION_MULTIPLIER_Z))
        .wrapping_add(BIG_GLOBE_LAKE_REGION_SALT);
    let mut placement_random = JavaLegacyRandom::new(region_seed as u64);
    let spread = BIG_GLOBE_LAKE_REGION_CHUNKS as i32 - BIG_GLOBE_LAKE_SEPARATION_CHUNKS;
    let start_chunk_x = region_x
        .checked_mul(BIG_GLOBE_LAKE_REGION_CHUNKS)?
        .checked_add(i64::from(placement_random.next_int(spread)))?;
    let start_chunk_z = region_z
        .checked_mul(BIG_GLOBE_LAKE_REGION_CHUNKS)?
        .checked_add(i64::from(placement_random.next_int(spread)))?;

    let start_chunk_x_i32 = i32::try_from(start_chunk_x).ok()?;
    let start_chunk_z_i32 = i32::try_from(start_chunk_z).ok()?;
    let carver_seed = big_globe_carver_seed(parameters.seed, start_chunk_x, start_chunk_z);

    // BigGlobeChunkGenerator uses a carver-seeded ChunkRandom to choose a weighted
    // structure entry. The lakes structure set has water:lava weights of 2:1.
    let mut entry_random = JavaLegacyRandom::new(carver_seed);
    if entry_random.next_int(3) == 2 {
        return None;
    }

    // Structure.Context uses a fresh ChunkRandom with the same carver seed. The lake
    // samples its center position from that stream, then Permuter.from(context.random)
    // starts from the ChunkRandom's current internal seed.
    let mut context_random = JavaLegacyRandom::new(carver_seed);
    let center_x = f64::from(start_chunk_x_i32) * 16.0 + 16.0 * context_random.next_double();
    let center_z = f64::from(start_chunk_z_i32) * 16.0 + 16.0 * context_random.next_double();
    let mut random = BigGlobePermuter::new(context_random.seed_state());
    let center_height = f64::from(terrain_height(
        parameters,
        center_x.floor(),
        center_z.floor(),
    ));
    if !center_height.is_finite() {
        return None;
    }

    let horizontal_radius = BIG_GLOBE_LAKE_RADIUS_MIN_M
        + (BIG_GLOBE_LAKE_RADIUS_MAX_M - BIG_GLOBE_LAKE_RADIUS_MIN_M) * random.next_double();
    let radial_seed = random.next_long();

    // LakeStructure samples 16 equally-spaced points around the perimeter and places the
    // reference water level four blocks below the lowest sampled terrain height.
    let mut surface_reference_y = center_height;
    for index in 0..16 {
        let angle = f64::from(index) * std::f64::consts::TAU / 16.0;
        let sample_x = center_x + horizontal_radius * (angle + std::f64::consts::FRAC_PI_2).sin();
        let sample_z = center_z + horizontal_radius * angle.sin();
        let height = f64::from(terrain_height(
            parameters,
            sample_x.floor(),
            sample_z.floor(),
        ));
        surface_reference_y = surface_reference_y.min(height);
    }

    let vertical_factor = BIG_GLOBE_LAKE_DEPTH_FACTOR_MIN
        + (BIG_GLOBE_LAKE_DEPTH_FACTOR_MAX - BIG_GLOBE_LAKE_DEPTH_FACTOR_MIN)
            * random.next_double();
    let vertical_depth = center_height - surface_reference_y - BIG_GLOBE_LAKE_MUD_BLEND_HEIGHT_M
        + horizontal_radius * vertical_factor;
    let body_id = big_globe_permute_i32s(
        parameters.seed ^ BIG_GLOBE_LAKE_BODY_ID_SALT,
        &[start_chunk_x_i32, start_chunk_z_i32],
    );
    Some(BigGlobeLakePlacement {
        start_chunk: [start_chunk_x, start_chunk_z],
        center_x,
        center_z,
        surface_reference_y,
        horizontal_radius,
        vertical_depth,
        radial_seed,
        body_id: WaterBodyId(if body_id == 0 { 1 } else { body_id }),
    })
}

pub(super) fn big_globe_lakes_for_bounds(
    parameters: &TerrainParameters<'_>,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
) -> Vec<BigGlobeLakePlacement> {
    let reach = BIG_GLOBE_LAKE_RADIUS_MAX_M + BIG_GLOBE_LAKE_BANK_BLEND_M;
    let region_width = f64::from((BIG_GLOBE_LAKE_REGION_CHUNKS * 16) as i32);
    let Some(min_region_x) = checked_floor_i64((min_x - reach) / region_width) else {
        return Vec::new();
    };
    let Some(max_region_x) = checked_floor_i64((max_x + reach) / region_width) else {
        return Vec::new();
    };
    let Some(min_region_z) = checked_floor_i64((min_z - reach) / region_width) else {
        return Vec::new();
    };
    let Some(max_region_z) = checked_floor_i64((max_z + reach) / region_width) else {
        return Vec::new();
    };

    let mut lakes = Vec::new();
    for region_z in min_region_z..=max_region_z {
        for region_x in min_region_x..=max_region_x {
            let Some(lake) = big_globe_lake_for_region(parameters, region_x, region_z) else {
                continue;
            };
            let nearest_x = lake.center_x.clamp(min_x, max_x);
            let nearest_z = lake.center_z.clamp(min_z, max_z);
            if lake.distance(nearest_x, nearest_z)
                <= lake.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M
            {
                lakes.push(lake);
            }
        }
    }
    lakes.sort_by_key(|lake| lake.start_chunk);
    lakes
}

pub(super) fn terrain_height_with_lakes(
    parameters: &TerrainParameters<'_>,
    lakes: &[BigGlobeLakePlacement],
    x: f64,
    z: f64,
) -> f32 {
    let base_height = f64::from(terrain_height(parameters, x, z));
    let Some(lake) = lakes
        .iter()
        .find(|lake| lake.distance(x, z) < lake.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M)
    else {
        return base_height as f32;
    };
    lake.apply_height(base_height, x, z) as f32
}

pub(super) fn sample_terrain_height_with_lakes(
    parameters: &TerrainParameters<'_>,
    x: f64,
    z: f64,
) -> f32 {
    let lakes = big_globe_lakes_for_bounds(parameters, x, x, z, z);
    terrain_height_with_lakes(parameters, &lakes, x, z)
}
