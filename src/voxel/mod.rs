//! Minecraft-aligned 1 m³ block-state storage.
//!
//! Runtime palette indices are local compression details. Persistent and cross-system identity
//! is always a namespaced block ID plus canonical state properties.

mod behavior;
mod behavior_scheduler;
mod block;
pub(crate) use block::{minecraft_weighted_choice_index, minecraft_weighted_choice_random_after};
mod catalogue;
mod chunk;
mod edit_ledger;
mod fluid_ledger;
mod id;
mod interaction;
mod interface;
mod item;
mod loot;
mod minecraft_blockstate_assets;
mod minecraft_model;
mod minecraft_model_assets;
mod minecraft_model_geometry;
mod minecraft_model_library;
mod mining;
mod overlap;
mod owner_epoch;
mod projection;
mod region;
mod render_acceptance;
mod render_preview;
mod static_adapter;
mod source_geometry_adapter;
mod bigglobe_source_adapter;
mod state_adapters;
mod section;
mod snapshot;

pub use behavior::{
    BehaviorDisposition, BehaviorLifecycle, BlockBehaviorDefinition, BlockBehaviorHandler,
    BlockBehaviorInput, BlockBehaviorNeighbor, BlockBehaviorRegistry, BlockBehaviorTrigger,
    BlockBehaviorWrite, BlockLightBounds, BlockLightField, BlockLightProperties,
    BlockMiningProperties, BlockPersistenceProperties, BlockRandomTickPolicy,
    BlockPlacementFacing, BlockScheduledTickPolicy, BlockSupportRule, GrassSpreadTarget,
    evaluate_block_behavior, resolve_block_placement_state, resolve_glazed_terracotta_placement_state,
};
pub use behavior_scheduler::{
    BlockBehaviorNeighborhoodSample, BlockBehaviorNeighborhoodSnapshotSet,
    BlockBehaviorOwnerEventCursor, BlockBehaviorOwnerScope, BlockBehaviorScheduleRequest,
    BlockBehaviorScheduledEvent, BlockBehaviorScheduler, MAX_BLOCK_BEHAVIOR_EVENTS_PER_STEP,
    MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION, MAX_PENDING_BLOCK_BEHAVIOR_EVENTS,
    derive_neighbor_update_requests, derive_neighbor_update_requests_from_snapshots,
    derive_sponge_placement_requests_from_snapshots,
};
pub use block::{
    BlockCapabilities, BlockFace, BlockInteractions, BlockModel, BlockModelSelection,
    BlockModelTransform, BlockModelVariant, BlockPositionOffset, BlockStateDefinition,
    BlockStateShapeVariant,
    BlockStateRegistry, BlockSupportFaces, CollisionShape, FaceCullingRule, FaceOcclusion,
    FaceTextureMaps, FaceUvTransform, FluidCollisionPolicy, FluidKind, FluidProperties,
    ModelGeometry, PhysicalProperties, RenderClass, SelectionShape, StatePropertyDefinition,
    UnitBox, minecraft_block_rendering_seed,
};
pub use catalogue::{
    CatalogueEntry, CatalogueLoadContext, LoadedBlockCatalogue, MappingStatus, ShapeDefinition,
    SourceBehaviorClassification, SourceBehaviorEvidence, TargetBlockSemanticsEvidence,
    VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION, load_block_catalogue, load_placeable_block_catalogue,
};
pub use chunk::{
    BlockPosition, ChunkAddress, DimensionBounds, SECTION_EDGE, SOURCE_CHUNK_EDGE,
    VOXEL_CHUNK_SCHEMA_VERSION, VoxelAccessError, VoxelChunk, block_chunk_address, section_address,
};
pub use edit_ledger::{VoxelEditLedger, VoxelRegionEditSnapshot};
pub use fluid_ledger::{
    VoxelFluidCellWrite, VoxelFluidCommitReceipt, VoxelFluidCommittedCellWrite,
    VoxelFluidLedger, VoxelFluidRecord, VoxelFluidValue,
};
pub use id::{BlockStateKey, NamespacedId};
pub use interaction::{
    BlockRay, BlockRayHit, BlockRayUnavailableReason, BlockRaycastError, BlockRaycastResult,
    raycast_blocks,
};
pub use interface::{
    VOXEL_COLLISION_INTERFACE_VERSION, VoxelBlockSample, VoxelChunkEventFeed,
    VoxelChunkLifecycleKind, VoxelChunkLifecycleNotice, VoxelChunkNoticeBatch, VoxelChunkReadStore,
    VoxelChunkReadView,
};
pub use item::{
    DEFAULT_VOXEL_HOTBAR_SLOT_COUNT, DEFAULT_VOXEL_INVENTORY_SLOT_COUNT, ItemEnchantment,
    ItemStack, MAX_VOXEL_INVENTORY_SLOT_COUNT, PINNED_VOXEL_ENCHANTMENTS_GIT_BLOB_SHA1,
    PINNED_VOXEL_ITEMS_GIT_BLOB_SHA1, PINNED_VOXEL_MATERIALS_GIT_BLOB_SHA1,
    ResolvedBlockMiningProperties, VOXEL_ITEM_CATALOGUE_SCHEMA_VERSION,
    VOXEL_ITEM_CATALOGUE_TARGET_VERSION, VoxelEnchantmentDefinition, VoxelInventory,
    VoxelItemDefinition, VoxelItemRegistry,
};
pub use loot::{
    PINNED_MINECRAFT_1_19_2_BLOCK_LOOT_TABLE_COUNT,
    PINNED_MINECRAFT_1_19_2_BLOCKED_LOOT_TABLE_COUNT, PINNED_MINECRAFT_1_19_2_CLIENT_SHA1,
    PINNED_MINECRAFT_1_19_2_CLIENT_SHA256, PINNED_MINECRAFT_1_19_2_SUPPORTED_LOOT_TABLE_COUNT,
    PINNED_VOXEL_LOOT_CATALOGUE_FNV1A64, VOXEL_LOOT_CATALOGUE_SCHEMA_VERSION, VoxelLootDrop,
    VoxelLootRegistry,
};
pub use minecraft_blockstate_assets::{
    MinecraftBlockStateAssetCatalog, SourceBlockStateDefinition, SourceBlockStateVariant,
};
pub use minecraft_model::{
    MAX_MINECRAFT_BLOCKSTATE_JSON_BYTES, MAX_MINECRAFT_MODEL_JSON_BYTES,
    MAX_MINECRAFT_MODEL_PARENT_DEPTH, MAX_MINECRAFT_RESOURCE_ROOTS, MinecraftBlockModel,
    MinecraftElementRotation, MinecraftElementRotationAxis, MinecraftModelElement,
    MinecraftModelFace, MinecraftModelFaceData, MinecraftModelSet, MinecraftResourcePackStack,
    ResolvedMinecraftBlockModel, TextureReferenceFailure, TextureReferenceResolution,
    parse_minecraft_resource_identifier,
};
pub use minecraft_model_assets::{
    CachedMinecraftModel, CachedMinecraftModelMaterialBatch, MinecraftModelAssetCatalog,
    minecraft_model_material_key,
};
pub use minecraft_model_geometry::{
    MinecraftModelMaterialBatch, MinecraftModelQuad, MinecraftModelVertex,
};
pub use minecraft_model_library::{
    MAX_MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_BYTES, MINECRAFT_1_19_2_BLOCKSTATE_COUNT,
    MINECRAFT_1_19_2_MODEL_COUNT, MINECRAFT_1_19_2_TEXTURE_COUNT,
    MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_FORMAT,
    MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_VERSION, MINECRAFT_MODEL_LIBRARY_SCHEMA,
    MinecraftBlockModelLibrary, MinecraftSourceBlockModelApplication,
    MinecraftSourceBlockstate, MinecraftSourceBlockstateSelector, MinecraftSourceResolvedModel,
    MinecraftSourceModelPin, MinecraftSourceModelPredicate, MinecraftSourceTexturePin,
};
pub use mining::{VoxelMiningSession, VoxelMiningTargetKey};
pub use overlap::{CapsuleOverlapError, capsule_overlaps_collision_shape};
pub use owner_epoch::{
    VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT, VoxelBehaviorCommitResult,
    VoxelBehaviorWriteCommitResult, VoxelEditCommitResult, VoxelOwnerEpochChangeKind,
    VoxelOwnerEpochEditedCell, VoxelOwnerEpochEvent, VoxelTargetStateChange,
    VoxelWorldEpoch, VoxelWorldOwner,
};
pub use projection::{ColumnMaterialRun, VoxelColumnProjection};
pub use region::{
    SOURCE_CHUNKS_PER_TERRAIN_REGION, SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA, VoxelChunkRegion,
};
pub use render_acceptance::{
    VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM, VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH,
    VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
    VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION,
    VOXEL_RENDER_ACCEPTANCE_RECEIPT_SCHEMA_VERSION, VoxelRenderAcceptanceAdapter,
    candidate_render_acceptance_expectation,
    VoxelRenderAcceptanceEvidenceIndex, VoxelRenderAcceptanceEvidenceIndexEntry,
    VoxelRenderAcceptanceEvidenceReadback, VoxelRenderAcceptanceEvidenceRecord,
    VoxelRenderAcceptanceEvidenceStatus, VoxelRenderAcceptanceExpectation,
    VoxelRenderAcceptanceFingerprints, VoxelRenderAcceptancePipeline,
    VoxelRenderAcceptanceReadback, VoxelRenderAcceptanceReceipt, VoxelRenderAcceptanceRenderer,
    VoxelRenderAcceptanceView, blake3_digest_hex,
    build_current_granite_render_acceptance_evidence_record, fingerprint_serializable,
    granite_render_acceptance_expectation, load_current_granite_render_acceptance_evidence_record,
    load_current_granite_render_acceptance_receipt,
    load_current_indexed_render_acceptance_evidence_record,
    load_verified_render_acceptance_receipt,
    verify_current_granite_render_acceptance_evidence_record,
    verify_current_render_acceptance_evidence_record, verify_granite_render_acceptance_receipt,
    verify_render_acceptance_receipt,
};
pub use static_adapter::{
    StaticBlockAdapter, StaticBlockAdapterCoverage, StaticBlockLightProfile,
    StaticBlockMiningProfile, StaticBlockModelSourceStatus, StaticBlockRuntimeDescriptor,
};
pub use state_adapters::{
    BooleanStateInteractionAdapter, BooleanStateInteractionCoverage, SourceBlockUseAdapter,
    SourceBlockUseAdapterCoverage, SourceTickBehaviorAdapter, SourceTickBehaviorAdapterCoverage,
    SourceTickBehaviorDescriptor, WaterloggedBlockAdapter, WaterloggedBlockAdapterCoverage,
};
pub use source_geometry_adapter::{
    SourceBlockstateGeometryAdapter, SourceBlockstateGeometryCoverage,
    SourceBlockstateGeometryDescriptor,
};
pub use bigglobe_source_adapter::{
    BigGlobeBlockstateAssetPin, BigGlobeSourceAdapter, BigGlobeSourceAdapterCoverage,
    BigGlobeSourceIdentityDescriptor,
};
pub use section::{SECTION_VOLUME, VoxelSection};
pub use snapshot::{
    CollisionShapeTable, SOURCE_COLLISION_SHAPE_CAPACITY, SourceCollisionShapeRecord,
    SourceShapeColumn, VOXEL_COLLISION_SNAPSHOT_VERSION, VoxelCollisionSnapshot,
    VoxelSnapshotAvailability, VoxelSnapshotSample,
};
pub use render_preview::{
    VOXEL_RENDER_PREVIEW_CATALOGUE_RELATIVE_PATH,
    VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION, VoxelRenderPreviewAdmissionEffect,
    VoxelRenderPreviewCatalogue, VoxelRenderPreviewContext, VoxelRenderPreviewElement,
    VoxelRenderPreviewElementRotation, VoxelRenderPreviewEntry, VoxelRenderPreviewFace,
    VoxelRenderPreviewFaceDirection, VoxelRenderPreviewModel, VoxelRenderPreviewModelResource,
    VoxelRenderPreviewOwnerMap, VoxelRenderPreviewOwnerMaterial, VoxelRenderPreviewPolicy,
    VoxelRenderPreviewRenderClass, VoxelRenderPreviewResource, VoxelRenderPreviewRotationAxis,
    VoxelRenderPreviewStatus, VoxelRenderPreviewTarget, VoxelRenderPreviewTextureRole,
    VoxelRenderPreviewTransform, VoxelRenderPreviewVariant, load_voxel_render_previews,
    load_voxel_render_preview_catalogue,
};
