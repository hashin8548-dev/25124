use std::collections::BTreeMap;

use super::{
    BlockPosition, BlockStateKey, BlockStateRegistry, CollisionShape, DimensionBounds,
    NamespacedId, VoxelAccessError, VoxelChunk, VoxelChunkRegion,
};

pub const VOXEL_COLLISION_SNAPSHOT_VERSION: u32 = 3;
pub const SOURCE_COLLISION_SHAPE_CAPACITY: usize = 4096;
const SOURCE_SHAPE_COLUMNS: usize = 16 * 16;
const EMPTY_INTERVAL: [u8; 2] = [0, 0];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceShapeColumn {
    pub lower_32nds: u8,
    pub upper_32nds: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCollisionShapeRecord {
    /// One-based source-compatible ID. Zero is reserved for no collision.
    pub shape_id: u16,
    /// Row-major [z * 16 + x]. [0, 0] means empty; non-empty bounds are in 1/32 units.
    pub columns: Vec<SourceShapeColumn>,
}

#[derive(Clone, Debug, Default)]
pub struct CollisionShapeTable {
    revision: u64,
    registry_fingerprint: u64,
    records: Vec<SourceCollisionShapeRecord>,
    block_shape_ids: BTreeMap<NamespacedId, u16>,
    shape_ids: BTreeMap<String, u16>,
}

impl CollisionShapeTable {
    pub fn from_registry(registry: &BlockStateRegistry) -> Result<Self, String> {
        let mut unique = BTreeMap::<String, CollisionShape>::new();
        for definition in registry.definitions() {
            let mut shapes = vec![&definition.capabilities.collision];
            shapes.extend(definition.capabilities.state_shape_variants.iter().map(|variant| &variant.collision));
            for shape in shapes {
                if *shape == CollisionShape::None {
                    continue;
                }
                let key = serde_json::to_string(shape)
                    .map_err(|error| format!("could not canonicalize collision shape: {error}"))?;
                unique.entry(key).or_insert_with(|| shape.clone());
            }
        }
        if unique.len() > SOURCE_COLLISION_SHAPE_CAPACITY {
            return Err(format!(
                "collision shape table contains {} shapes; source ABI supports at most {}",
                unique.len(),
                SOURCE_COLLISION_SHAPE_CAPACITY
            ));
        }

        let mut records = Vec::with_capacity(unique.len());
        let mut shape_ids = BTreeMap::new();
        let mut revision = 0xcbf2_9ce4_8422_2325_u64;
        for (index, (key, shape)) in unique.iter().enumerate() {
            let id = u16::try_from(index + 1)
                .map_err(|_| "collision shape ID exceeds u16".to_owned())?;
            let columns = pack_source_shape(shape).map_err(|error| {
                format!("collision shape {id} is not source-representable: {error}")
            })?;
            hash_bytes(&mut revision, key.as_bytes());
            for column in &columns {
                hash_bytes(&mut revision, &[column.lower_32nds, column.upper_32nds]);
            }
            shape_ids.insert(key.clone(), id);
            records.push(SourceCollisionShapeRecord {
                shape_id: id,
                columns,
            });
        }

        let mut block_shape_ids = BTreeMap::new();
        for definition in registry.definitions() {
            let shape = &definition.capabilities.collision;
            let id = if *shape == CollisionShape::None {
                0
            } else {
                let key = serde_json::to_string(shape)
                    .map_err(|error| format!("could not canonicalize collision shape: {error}"))?;
                *shape_ids.get(&key).ok_or_else(|| {
                    format!(
                        "{} references a collision shape absent from its table",
                        definition.block_id
                    )
                })?
            };
            block_shape_ids.insert(definition.block_id.clone(), id);
        }

        let registry_fingerprint = fingerprint_registry(registry)?;
        hash_bytes(&mut revision, &registry_fingerprint.to_le_bytes());
        Ok(Self {
            revision,
            registry_fingerprint,
            records,
            block_shape_ids,
            shape_ids,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn registry_fingerprint(&self) -> u64 {
        self.registry_fingerprint
    }

    pub fn records(&self) -> &[SourceCollisionShapeRecord] {
        &self.records
    }

    pub fn shape_id_for_block(&self, block_id: &NamespacedId) -> Option<u16> {
        self.block_shape_ids.get(block_id).copied()
    }

    /// Resolve the source collision shape for one canonical state. Zero is the stable
    /// no-collision sentinel; all non-zero values index records() exactly as before.
    pub fn shape_id_for_state(
        &self,
        state: &BlockStateKey,
        registry: &BlockStateRegistry,
    ) -> Result<Option<u16>, String> {
        let canonical = registry.canonicalize(state)?;
        let definition = registry.definition(&canonical.block_id)
            .expect("registry canonicalization guarantees a definition");
        let shape = definition.capabilities.collision_for_state(&canonical);
        if *shape == CollisionShape::None {
            return Ok(Some(0));
        }
        let key = serde_json::to_string(shape)
            .map_err(|error| format!("could not canonicalize collision shape: {error}"))?;
        self.shape_ids.get(&key).copied().map(Some).ok_or_else(|| {
            format!("{} state collision shape is absent from its table", canonical.block_id)
        })
    }
}

pub(crate) fn fingerprint_registry(registry: &BlockStateRegistry) -> Result<u64, String> {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for definition in registry.definitions() {
        let id = definition.block_id.to_string();
        hash_bytes(&mut hash, b"\\0block\\0");
        hash_bytes(&mut hash, id.as_bytes());
        let encoded = serde_json::to_vec(definition)
            .map_err(|error| format!("could not fingerprint block definition {id}: {error}"))?;
        hash_bytes(&mut hash, &encoded);
    }
    // Tag membership is part of registry identity. Replacing a source tag must invalidate
    // owner snapshots and every derived product whose behavior depends on membership.
    for (tag_id, members) in registry.block_tags() {
        hash_bytes(&mut hash, b"\\0tag\\0");
        hash_bytes(&mut hash, tag_id.to_string().as_bytes());
        for member in members {
            hash_bytes(&mut hash, b"\\0member\\0");
            hash_bytes(&mut hash, member.to_string().as_bytes());
        }
    }
    Ok(hash)
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn quantize(value: f32, divisions: u8, axis: &str) -> Result<u8, String> {
    if !value.is_finite() {
        return Err(format!("{axis} coordinate is not finite"));
    }
    let scaled = value * f32::from(divisions);
    let rounded = scaled.round();
    if (scaled - rounded).abs() > 1.0e-5 || !(0.0..=f32::from(divisions)).contains(&rounded) {
        return Err(format!(
            "{axis} coordinate {value} is not aligned to 1/{divisions}"
        ));
    }
    Ok(rounded as u8)
}

fn pack_source_shape(shape: &CollisionShape) -> Result<Vec<SourceShapeColumn>, String> {
    match shape {
        CollisionShape::None => Err("no-shape has no table record; use shape ID zero".to_owned()),
        CollisionShape::FullCube => Ok(vec![
            SourceShapeColumn {
                lower_32nds: 0,
                upper_32nds: 32,
            };
            SOURCE_SHAPE_COLUMNS
        ]),
        CollisionShape::Boxes { boxes } => {
            if boxes.is_empty() {
                return Err("box collision shape must contain at least one box".to_owned());
            }
            let mut intervals = vec![Vec::<(u8, u8)>::new(); SOURCE_SHAPE_COLUMNS];
            for bounds in boxes {
                bounds.validate()?;
                let x0 = usize::from(quantize(bounds.min[0], 16, "min X")?);
                let x1 = usize::from(quantize(bounds.max[0], 16, "max X")?);
                let z0 = usize::from(quantize(bounds.min[2], 16, "min Z")?);
                let z1 = usize::from(quantize(bounds.max[2], 16, "max Z")?);
                let y0 = quantize(bounds.min[1], 32, "min Y")?;
                let y1 = quantize(bounds.max[1], 32, "max Y")?;
                if x0 >= x1 || z0 >= z1 || y0 >= y1 {
                    return Err("box has an empty source-grid extent".to_owned());
                }
                for z in z0..z1 {
                    for x in x0..x1 {
                        intervals[z * 16 + x].push((y0, y1));
                    }
                }
            }

            let mut columns = Vec::with_capacity(SOURCE_SHAPE_COLUMNS);
            for (index, column) in intervals.iter_mut().enumerate() {
                column.sort_unstable();
                let Some((mut lower, mut upper)) = column.first().copied() else {
                    columns.push(SourceShapeColumn {
                        lower_32nds: EMPTY_INTERVAL[0],
                        upper_32nds: EMPTY_INTERVAL[1],
                    });
                    continue;
                };
                for &(next_lower, next_upper) in column.iter().skip(1) {
                    if next_lower > upper {
                        return Err(format!(
                            "horizontal source column {index} contains disconnected vertical intervals"
                        ));
                    }
                    upper = upper.max(next_upper);
                    lower = lower.min(next_lower);
                }
                columns.push(SourceShapeColumn {
                    lower_32nds: lower,
                    upper_32nds: upper,
                });
            }
            Ok(columns)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoxelSnapshotAvailability {
    Loaded,
    Unloaded,
    Missing,
    OutOfDimension,
}

#[derive(Clone, Copy, Debug)]
pub struct VoxelSnapshotSample<'a> {
    pub availability: VoxelSnapshotAvailability,
    /// None is canonical air. A non-air state is borrowed from owner storage.
    pub state: Option<&'a BlockStateKey>,
    /// Zero is no collision. Non-zero values index the pinned source-compatible shape table.
    pub collision_shape_id: u16,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: Option<u64>,
}

pub struct VoxelCollisionSnapshot<'a> {
    world_id: &'a str,
    world_revision: u64,
    origin: BlockPosition,
    dimensions: [u32; 3],
    dimension_bounds: DimensionBounds,
    region: &'a VoxelChunkRegion,
    registry: &'a BlockStateRegistry,
    shape_table: &'a CollisionShapeTable,
    unloaded_chunks: &'a std::collections::BTreeSet<[i64; 2]>,
    owner_epoch_sequence: Option<u64>,
    absolute_rebase_origin: Option<BlockPosition>,
    event_feed_sequence: Option<u64>,
}

impl<'a> VoxelCollisionSnapshot<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        world_id: &'a str,
        world_revision: u64,
        origin: BlockPosition,
        dimensions: [u32; 3],
        dimension_bounds: DimensionBounds,
        region: &'a VoxelChunkRegion,
        registry: &'a BlockStateRegistry,
        shape_table: &'a CollisionShapeTable,
        unloaded_chunks: &'a std::collections::BTreeSet<[i64; 2]>,
    ) -> Result<Self, String> {
        if world_id.trim().is_empty() {
            return Err("voxel collision snapshots require a non-empty world identity".to_owned());
        }
        if dimensions.contains(&0) {
            return Err("voxel collision snapshot dimensions must all be non-zero".to_owned());
        }
        if shape_table.registry_fingerprint() != fingerprint_registry(registry)? {
            return Err(
                "collision shape-table revision does not match the supplied block registry"
                    .to_owned(),
            );
        }
        let max_x = origin
            .x
            .checked_add(i64::from(dimensions[0]))
            .ok_or_else(|| "voxel collision snapshot X extent overflows".to_owned())?;
        let max_z = origin
            .z
            .checked_add(i64::from(dimensions[2]))
            .ok_or_else(|| "voxel collision snapshot Z extent overflows".to_owned())?;
        let max_y = origin
            .y
            .checked_add(
                i32::try_from(dimensions[1])
                    .map_err(|_| "voxel collision snapshot Y extent exceeds i32".to_owned())?,
            )
            .ok_or_else(|| "voxel collision snapshot Y extent overflows".to_owned())?;
        if origin.y < dimension_bounds.min_y || max_y > dimension_bounds.max_y_exclusive {
            return Err(format!(
                "snapshot vertical bounds [{}, {max_y}) escape dimension [{}, {})",
                origin.y, dimension_bounds.min_y, dimension_bounds.max_y_exclusive
            ));
        }
        if dimension_bounds != region.dimension_bounds {
            return Err(
                "snapshot dimension bounds do not match the loaded voxel region".to_owned(),
            );
        }
        region
            .validate()
            .map_err(|error| format!("invalid voxel region: {error}"))?;
        for chunk in region.source_chunks() {
            chunk.validate_with_registry(registry)?;
        }
        let _ = (max_x, max_z); // checked above so sampling cannot overflow.
        Ok(Self {
            world_id,
            world_revision,
            origin,
            dimensions,
            dimension_bounds,
            region,
            registry,
            shape_table,
            unloaded_chunks,
            owner_epoch_sequence: None,
            absolute_rebase_origin: None,
            event_feed_sequence: None,
        })
    }

    pub fn interface_version(&self) -> u32 {
        VOXEL_COLLISION_SNAPSHOT_VERSION
    }

    pub fn world_id(&self) -> &str {
        self.world_id
    }

    pub fn world_revision(&self) -> u64 {
        self.world_revision
    }

    pub fn origin(&self) -> BlockPosition {
        self.origin
    }

    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    pub fn dimension_bounds(&self) -> DimensionBounds {
        self.dimension_bounds
    }

    pub fn shape_table_revision(&self) -> u64 {
        self.shape_table.revision()
    }

    pub fn owner_epoch_sequence(&self) -> Option<u64> {
        self.owner_epoch_sequence
    }

    pub fn absolute_rebase_origin(&self) -> Option<BlockPosition> {
        self.absolute_rebase_origin
    }

    pub fn event_feed_sequence(&self) -> Option<u64> {
        self.event_feed_sequence
    }

    pub(crate) fn with_owner_epoch_metadata(
        mut self,
        owner_epoch_sequence: u64,
        absolute_rebase_origin: BlockPosition,
        event_feed_sequence: u64,
    ) -> Self {
        self.owner_epoch_sequence = Some(owner_epoch_sequence);
        self.absolute_rebase_origin = Some(absolute_rebase_origin);
        self.event_feed_sequence = Some(event_feed_sequence);
        self
    }

    pub fn shape_table(&self) -> &'a CollisionShapeTable {
        self.shape_table
    }

    pub fn matches_revision(
        &self,
        world_id: &str,
        world_revision: u64,
        shape_table_revision: u64,
    ) -> bool {
        self.world_id == world_id
            && self.world_revision == world_revision
            && self.shape_table.revision() == shape_table_revision
    }

    pub fn source_chunks(&self) -> impl Iterator<Item = &'a VoxelChunk> {
        self.region.source_chunks()
    }

    pub fn sample(
        &self,
        position: BlockPosition,
    ) -> Result<VoxelSnapshotSample<'a>, VoxelAccessError> {
        let address = super::block_chunk_address(position.x, position.z);
        let source_chunk_coord = [address.chunk_x, address.chunk_z];
        let empty = |availability| VoxelSnapshotSample {
            availability,
            state: None,
            collision_shape_id: 0,
            source_chunk_coord,
            chunk_revision: None,
        };

        if !self.dimension_bounds.contains(position.y) {
            return Ok(empty(VoxelSnapshotAvailability::OutOfDimension));
        }

        let max_x = self.origin.x + i64::from(self.dimensions[0]);
        let max_y = self.origin.y + self.dimensions[1] as i32;
        let max_z = self.origin.z + i64::from(self.dimensions[2]);
        if position.x < self.origin.x
            || position.x >= max_x
            || position.y < self.origin.y
            || position.y >= max_y
            || position.z < self.origin.z
            || position.z >= max_z
        {
            return Ok(empty(VoxelSnapshotAvailability::Missing));
        }

        if self.unloaded_chunks.contains(&source_chunk_coord) {
            return Ok(empty(VoxelSnapshotAvailability::Unloaded));
        }
        let Some(chunk) = self.region.source_chunk(source_chunk_coord) else {
            return Ok(empty(VoxelSnapshotAvailability::Missing));
        };
        let state = chunk
            .get_block_state_ref(position)?
            .filter(|state| !state.is_air());
        let shape_id = if let Some(state) = state {
            let definition = self.registry.definition(&state.block_id).ok_or_else(|| {
                VoxelAccessError::InvalidSection(format!(
                    "snapshot encountered unregistered canonical state {}",
                    state.block_id
                ))
            })?;
            self.shape_table
                .shape_id_for_block(&state.block_id)
                .ok_or_else(|| {
                    VoxelAccessError::InvalidSection(format!(
                        "snapshot has no shape-table entry for {}",
                        definition.block_id
                    ))
                })?
        } else {
            0
        };
        Ok(VoxelSnapshotSample {
            availability: VoxelSnapshotAvailability::Loaded,
            state,
            collision_shape_id: shape_id,
            source_chunk_coord,
            chunk_revision: Some(chunk.chunk_revision()),
        })
    }

    /// Traverses the bounded cuboid without allocating per-cell state objects or cloning block
    /// definitions. The callback receives borrowed states and the snapshot's pinned revisions.
    pub fn for_each_cell(
        &self,
        mut visit: impl FnMut(BlockPosition, VoxelSnapshotSample<'a>),
    ) -> Result<(), VoxelAccessError> {
        let max_x = self.origin.x + i64::from(self.dimensions[0]);
        let max_y = self.origin.y + self.dimensions[1] as i32;
        let max_z = self.origin.z + i64::from(self.dimensions[2]);
        for y in self.origin.y..max_y {
            for z in self.origin.z..max_z {
                for x in self.origin.x..max_x {
                    let position = BlockPosition { x, y, z };
                    visit(position, self.sample(position)?);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::{
        BlockCapabilities, BlockPositionOffset, BlockStateDefinition, BlockSupportFaces,
        DimensionBounds, FaceCullingRule, FaceOcclusion, SOURCE_CHUNKS_PER_TERRAIN_REGION,
        SelectionShape, VoxelChunk,
    };

    fn registry_with_stone() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        registry
    }

    fn region_with_stone(
        bounds: DimensionBounds,
        registry: &BlockStateRegistry,
    ) -> VoxelChunkRegion {
        let mut chunks = (0..SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .flat_map(|z| {
                (0..SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    .map(move |x| VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                registry,
            )
            .unwrap();
        VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
    }

    #[test]
    fn source_shape_table_is_deterministic_one_based_and_quantized() {
        let registry = registry_with_stone();
        let first = CollisionShapeTable::from_registry(&registry).unwrap();
        let second = CollisionShapeTable::from_registry(&registry).unwrap();
        assert_eq!(first.revision(), second.revision());
        assert_eq!(first.records(), second.records());
        assert_eq!(first.records().len(), 1);
        assert_eq!(first.records()[0].shape_id, 1);
        assert_eq!(first.records()[0].columns.len(), SOURCE_SHAPE_COLUMNS);
        assert!(
            first.records()[0]
                .columns
                .iter()
                .all(|column| { column.lower_32nds == 0 && column.upper_32nds == 32 })
        );
    }

    #[test]
    fn source_shape_packing_rejects_disconnected_and_unaligned_intervals() {
        let disconnected = CollisionShape::Boxes {
            boxes: vec![
                crate::voxel::UnitBox::new([0.0, 0.0, 0.0], [1.0, 0.25, 1.0]).unwrap(),
                crate::voxel::UnitBox::new([0.0, 0.5, 0.0], [1.0, 0.75, 1.0]).unwrap(),
            ],
        };
        assert!(
            pack_source_shape(&disconnected)
                .unwrap_err()
                .contains("disconnected")
        );
        let unaligned = CollisionShape::Boxes {
            boxes: vec![crate::voxel::UnitBox::new([0.0, 0.0, 0.0], [0.4, 1.0, 1.0]).unwrap()],
        };
        assert!(
            pack_source_shape(&unaligned)
                .unwrap_err()
                .contains("aligned")
        );
    }

    #[test]
    fn borrowed_snapshot_distinguishes_air_missing_unloaded_and_out_of_dimension() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let registry = registry_with_stone();
        let region = region_with_stone(bounds, &registry);
        let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
        let unloaded = std::collections::BTreeSet::from([[8, 0]]);
        let snapshot = VoxelCollisionSnapshot::new(
            "world-a",
            19,
            BlockPosition {
                x: -16,
                y: -64,
                z: -16,
            },
            [160, 384, 160],
            bounds,
            &region,
            &registry,
            &shapes,
            &unloaded,
        )
        .unwrap();

        let stone = snapshot.sample(BlockPosition { x: 0, y: 0, z: 0 }).unwrap();
        assert_eq!(stone.availability, VoxelSnapshotAvailability::Loaded);
        assert_eq!(stone.state.unwrap().block_id.to_string(), "minecraft:stone");
        assert_eq!(stone.collision_shape_id, 1);
        assert_eq!(stone.chunk_revision, Some(1));

        let air = snapshot.sample(BlockPosition { x: 1, y: 0, z: 0 }).unwrap();
        assert_eq!(air.availability, VoxelSnapshotAvailability::Loaded);
        assert!(air.state.is_none());
        assert_eq!(air.collision_shape_id, 0);

        let unloaded_sample = snapshot
            .sample(BlockPosition { x: 128, y: 0, z: 0 })
            .unwrap();
        assert_eq!(
            unloaded_sample.availability,
            VoxelSnapshotAvailability::Unloaded
        );
        let missing = snapshot
            .sample(BlockPosition {
                x: 128,
                y: 0,
                z: 128,
            })
            .unwrap();
        assert_eq!(missing.availability, VoxelSnapshotAvailability::Missing);
        let outside_dimension = snapshot
            .sample(BlockPosition { x: 0, y: 320, z: 0 })
            .unwrap();
        assert_eq!(
            outside_dimension.availability,
            VoxelSnapshotAvailability::OutOfDimension
        );

        assert!(snapshot.matches_revision("world-a", 19, shapes.revision()));
        assert!(!snapshot.matches_revision("world-a", 18, shapes.revision()));
        assert!(!snapshot.matches_revision("world-b", 19, shapes.revision()));
    }

    #[test]
    fn registry_fingerprint_includes_sorted_block_tag_membership() {
        let mut first = BlockStateRegistry::new();
        let mut second = BlockStateRegistry::new();
        first
            .register_block_tag(
                NamespacedId::parse("minecraft:dirt").unwrap(),
                ["minecraft:dirt", "minecraft:coarse_dirt"]
                    .into_iter()
                    .map(|id| NamespacedId::parse(id).unwrap()),
            )
            .unwrap();
        second
            .register_block_tag(
                NamespacedId::parse("minecraft:dirt").unwrap(),
                ["minecraft:dirt"]
                    .into_iter()
                    .map(|id| NamespacedId::parse(id).unwrap()),
            )
            .unwrap();

        assert_ne!(
            fingerprint_registry(&first).unwrap(),
            fingerprint_registry(&second).unwrap(),
            "different canonical tag membership must change registry identity"
        );
        let first_clone = first.clone();
        assert_eq!(
            fingerprint_registry(&first).unwrap(),
            fingerprint_registry(&first_clone).unwrap(),
            "BTree-backed tag iteration must remain deterministic"
        );
    }

    #[test]
    fn registry_fingerprint_includes_position_offset_capability() {
        let mut unshifted = BlockCapabilities::full_cube();
        unshifted.collision = CollisionShape::None;
        unshifted.selection = SelectionShape::None;
        unshifted.occlusion = FaceOcclusion::default();
        unshifted.support_faces = BlockSupportFaces::default();
        unshifted.model.culling = FaceCullingRule::Never;

        let mut shifted = unshifted.clone();
        shifted.position_offset = BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: 0.25,
        };

        let mut first = BlockStateRegistry::new();
        let mut second = BlockStateRegistry::new();
        let block_id = NamespacedId::parse("test:position_offset").unwrap();
        first
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities: unshifted,
            })
            .unwrap();
        second
            .register(BlockStateDefinition {
                block_id,
                properties: BTreeMap::new(),
                capabilities: shifted,
            })
            .unwrap();

        assert_ne!(
            fingerprint_registry(&first).unwrap(),
            fingerprint_registry(&second).unwrap(),
            "changing the position-offset capability must invalidate registry-derived products"
        );
        let clone = second.clone();
        assert_eq!(
            fingerprint_registry(&second).unwrap(),
            fingerprint_registry(&clone).unwrap(),
            "position-offset capability must retain deterministic registry identity"
        );
    }

    #[test]
    fn bounded_walk_visits_each_cell_without_cloning_states() {
        let bounds = DimensionBounds::new(0, 16).unwrap();
        let registry = registry_with_stone();
        let region = region_with_stone(bounds, &registry);
        let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
        let unloaded = std::collections::BTreeSet::new();
        let snapshot = VoxelCollisionSnapshot::new(
            "world",
            1,
            BlockPosition { x: 0, y: 0, z: 0 },
            [2, 2, 2],
            bounds,
            &region,
            &registry,
            &shapes,
            &unloaded,
        )
        .unwrap();
        let mut loaded = 0;
        let mut solid = 0;
        snapshot
            .for_each_cell(|_, sample| {
                if sample.availability == VoxelSnapshotAvailability::Loaded {
                    loaded += 1;
                }
                if sample.state.is_some() {
                    solid += 1;
                }
            })
            .unwrap();
        assert_eq!(loaded, 8);
        assert_eq!(solid, 1);
    }
}
