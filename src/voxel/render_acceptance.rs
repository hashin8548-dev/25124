//! Candidate-bound offscreen voxel render acceptance artifacts.
//!
//! This receipt describes one exact candidate and its tested render inputs. It is
//! generated only by a successful GPU readback test; it does not itself promote a
//! catalogue entry or replace runtime receipt verification.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const VOXEL_RENDER_ACCEPTANCE_RECEIPT_SCHEMA_VERSION: u32 = 1;
pub const VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM: &str = "blake3-256";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceReceipt {
    pub schema_version: u32,
    pub result: String,
    pub candidate_block_id: String,
    /// Canonical states actually represented by the per-view candidate crops.
    pub canonical_state_keys: Vec<String>,
    pub fingerprints: VoxelRenderAcceptanceFingerprints,
    pub renderer: VoxelRenderAcceptanceRenderer,
    pub adapter: VoxelRenderAcceptanceAdapter,
    pub pipeline: VoxelRenderAcceptancePipeline,
    pub readbacks: Vec<VoxelRenderAcceptanceReadback>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceFingerprints {
    /// Canonical state domain and runtime definition from the current catalogue entry.
    pub catalogue_candidate_blake3_256: String,
    /// Pinned blockstate/model resource hashes, resolved parent chain and selected model.
    pub model_dependency_closure_blake3_256: String,
    /// Candidate material definition from data/blocks.json.
    pub material_definition_blake3_256: String,
    /// Raw compiled material manifest bytes.
    pub compiled_manifest_blake3_256: String,
    /// One digest per compiled texture output consumed by the tested material.
    pub compiled_outputs_blake3_256: BTreeMap<String, String>,
    /// Canonical renderer/test settings and acceptance thresholds.
    pub renderer_contract_blake3_256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceRenderer {
    pub contract_id: String,
    pub test_name: String,
    pub test_source_blake3_256: String,
    pub bevy_version: String,
    pub target_width: u32,
    pub target_height: u32,
    pub pixel_format: String,
    pub sample_count: u32,
    pub tonemapping: String,
    pub deband_dither: String,
    pub orthographic_world_span: f32,
    pub minimum_covered_pixels: u64,
    pub minimum_unique_colors: u64,
    pub views: Vec<VoxelRenderAcceptanceView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceView {
    pub view_id: String,
    pub camera_position: [f32; 3],
    pub look_at: [f32; 3],
    /// Candidate-specific rectangle [x, y, width, height] in the readback image.
    pub candidate_crop: [u32; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceAdapter {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
    pub backend: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptancePipeline {
    pub visible_material_instances: usize,
    pub visible_prepared_materials: usize,
    pub visible_material_bind_groups: usize,
    pub ready_pipelines: usize,
    pub failed_pipelines: usize,
    pub queued_pipelines: usize,
    pub creating_pipelines: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceReadback {
    pub view_id: String,
    /// Project-relative path. Consumers must reject absolute paths and traversal.
    pub relative_path: String,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub byte_length: u64,
    pub digest_algorithm: String,
    pub digest_hex: String,
    pub covered_pixels: u64,
    pub unique_colors: u64,
    pub minimum_covered_pixels: u64,
    pub minimum_unique_colors: u64,
}

/// A capture is not catalogue approval. The producer creates PendingReview records;
/// a separate explicit review step must change the status before admission can consume one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderAcceptanceEvidenceStatus {
    PendingReview,
    ReviewedForAdmission,
}

/// Schema for a stable, compact evidence summary created only after a full capture receipt
/// and every raw readback have passed verification. This record intentionally omits pixel
/// bytes and temporary artifact paths so it can be reviewed/promoted separately.
pub const VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceEvidenceRecord {
    pub schema_version: u32,
    pub status: VoxelRenderAcceptanceEvidenceStatus,
    pub candidate_block_id: String,
    pub canonical_state_keys: Vec<String>,
    pub fingerprints: VoxelRenderAcceptanceFingerprints,
    pub renderer: VoxelRenderAcceptanceRenderer,
    pub adapter: VoxelRenderAcceptanceAdapter,
    pub pipeline: VoxelRenderAcceptancePipeline,
    /// Digest of the exact verified capture receipt JSON bytes.
    pub capture_receipt_blake3_256: String,
    pub readbacks: Vec<VoxelRenderAcceptanceEvidenceReadback>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceEvidenceReadback {
    pub view_id: String,
    /// Every state in the candidate's admitted domain must be represented in each accepted view.
    pub canonical_state_keys: Vec<String>,
    pub candidate_crop: [u32; 4],
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub byte_length: u64,
    pub digest_algorithm: String,
    pub digest_hex: String,
    pub covered_pixels: u64,
    pub unique_colors: u64,
    pub minimum_covered_pixels: u64,
    pub minimum_unique_colors: u64,
}

/// Versioned lookup table for stable, independently reviewed render evidence.
/// Each catalogue candidate pins its own evidence digest in canonical_evidence.
pub const VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION: u32 = 1;
pub const VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH: &str =
    "voxel_render_acceptance/index.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceEvidenceIndex {
    pub schema_version: u32,
    pub records: Vec<VoxelRenderAcceptanceEvidenceIndexEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderAcceptanceEvidenceIndexEntry {
    pub candidate_block_id: String,
    pub record_relative_path: String,
    pub record_blake3_256: String,
}

/// Cryptographic content digest for receipt inputs and persisted readback bytes.
pub fn blake3_digest_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Fingerprint a serializable contract using deterministic JSON serialization.
pub fn fingerprint_serializable<T: Serialize>(value: &T) -> Result<String, String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| format!("could not serialize render acceptance fingerprint: {error}"))?;
    Ok(blake3_digest_hex(&bytes))
}

/// All current input identities needed to reproduce the Granite offscreen render receipt.
/// The producer and later consumers must derive this from live project files rather than
/// accepting arbitrary fingerprint values from the caller.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelRenderAcceptanceExpectation {
    pub candidate_block_id: String,
    pub canonical_state_keys: Vec<String>,
    pub fingerprints: VoxelRenderAcceptanceFingerprints,
    pub renderer: VoxelRenderAcceptanceRenderer,
}

/// Recompute the Granite candidate's current render-acceptance inputs from the project checkout.
///
/// This does not run a renderer or verify a GPU receipt. It binds the test producer/consumer
/// to the current candidate descriptor, pinned Minecraft model graph, configured material,
/// compiled material outputs, and exact offscreen test source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CandidateRenderProfileKind {
    Granite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CandidateRenderProfile {
    candidate_block_id: &'static str,
    kind: CandidateRenderProfileKind,
}

/// Explicit allowlist of candidates whose source-model closure and renderer contract have
/// been audited independently. A material manifest or family resemblance is not a profile.
const AUDITED_CANDIDATE_RENDER_PROFILES: &[CandidateRenderProfile] = &[CandidateRenderProfile {
    candidate_block_id: "minecraft:granite",
    kind: CandidateRenderProfileKind::Granite,
}];

/// Recompute one candidate's current render-acceptance expectation from live project inputs.
///
/// The profile registry is the authority for which identities have a complete, byte-pinned
/// model/material/renderer contract. Unknown candidates fail closed; no profile is inferred
/// from a material name, block family, model parent, or prior receipt.
pub fn candidate_render_acceptance_expectation(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    catalogue_source: &[u8],
    candidate_block_id: &str,
) -> Result<VoxelRenderAcceptanceExpectation, String> {
    let parsed_id = super::NamespacedId::parse(candidate_block_id)?;
    if parsed_id.to_string() != candidate_block_id {
        return Err(format!(
            "candidate render expectation ID '{candidate_block_id}' is not canonical"
        ));
    }

    // Establish the requested candidate's exact descriptor before profile selection. This
    // keeps shared validation independent of which audited renderer profiles are registered.
    let candidate_entry =
        load_candidate_render_descriptor(project_root, catalogue_source, &parsed_id)?;

    let mut matching_profiles = AUDITED_CANDIDATE_RENDER_PROFILES
        .iter()
        .filter(|profile| profile.candidate_block_id == candidate_block_id);
    let profile = matching_profiles.next().ok_or_else(|| {
        format!(
            "no audited source-model/renderer profile is registered for candidate '{candidate_block_id}'"
        )
    })?;
    if matching_profiles.next().is_some() {
        return Err(format!(
            "audited candidate render profile registry contains duplicate identity '{candidate_block_id}'"
        ));
    }

    match profile.kind {
        CandidateRenderProfileKind::Granite => {
            granite_profile_render_acceptance_expectation(
                project_root,
                assets_root,
                catalogue_source,
                &candidate_entry,
            )
        }
    }
}

/// Load and validate the exact candidate row shared by every render profile.
///
/// This performs no profile inference. It only proves that the live catalogue contains one
/// canonical row whose typed runtime definition and material descriptor agree with the request.
fn load_candidate_render_descriptor(
    project_root: &std::path::Path,
    catalogue_source: &[u8],
    candidate_block_id: &super::NamespacedId,
) -> Result<serde_json::Value, String> {
    let live_catalogue_path =
        resolve_safe_relative_artifact(project_root, "data/voxel_block_catalogue.json")?;
    let live_catalogue_source = std::fs::read(&live_catalogue_path)
        .map_err(|error| format!("could not read the live voxel block catalogue: {error}"))?;
    if live_catalogue_source.as_slice() != catalogue_source {
        return Err(
            "supplied voxel catalogue bytes differ from data/voxel_block_catalogue.json".to_owned(),
        );
    }

    let catalogue: serde_json::Value = serde_json::from_slice(catalogue_source)
        .map_err(|error| format!("voxel block catalogue is invalid for render acceptance: {error}"))?;
    if catalogue
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(u64::from(crate::voxel::VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION))
    {
        return Err(
            "render acceptance requires the current typed voxel catalogue schema".to_owned(),
        );
    }
    let entries = catalogue
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "voxel block catalogue has no entries array".to_owned())?;
    let requested_id = candidate_block_id.to_string();
    let mut matches = entries.iter().filter(|entry| {
        entry.get("block_id").and_then(serde_json::Value::as_str)
            == Some(requested_id.as_str())
    });
    let entry = matches.next().ok_or_else(|| {
        format!("voxel block catalogue has no candidate '{requested_id}'")
    })?;
    if matches.next().is_some() {
        return Err(format!(
            "voxel block catalogue contains duplicate candidate '{requested_id}'"
        ));
    }

    for field in [
        "block_id",
        "canonical_source",
        "definition",
        "canonical_state",
        "material_handle",
    ] {
        if entry.get(field).is_none() {
            return Err(format!(
                "candidate '{requested_id}' is missing descriptor field '{field}'"
            ));
        }
    }
    if entry.get("canonical_source").and_then(serde_json::Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(format!(
            "candidate '{requested_id}' has no canonical source descriptor"
        ));
    }
    if entry.get("material_handle").and_then(serde_json::Value::as_str)
        .is_none_or(|value| value.trim().is_empty())
    {
        return Err(format!(
            "candidate '{requested_id}' has no project material handle"
        ));
    }
    if entry
        .get("canonical_state")
        .and_then(serde_json::Value::as_object)
        .is_none()
    {
        return Err(format!(
            "candidate '{requested_id}' has no canonical state descriptor"
        ));
    }
    let definition = entry
        .get("definition")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("candidate '{requested_id}' has no runtime block-state definition"))?;
    let definition_block_id: super::NamespacedId = serde_json::from_value(
        definition
            .get("block_id")
            .cloned()
            .ok_or_else(|| format!("candidate '{requested_id}' definition has no block_id"))?,
    )
    .map_err(|error| {
        format!("candidate '{requested_id}' definition block_id is invalid: {error}")
    })?;
    if &definition_block_id != candidate_block_id {
        return Err(format!(
            "candidate '{requested_id}' definition identity '{}' does not match its catalogue row",
            definition_block_id
        ));
    }

    Ok(entry.clone())
}

/// Compatibility entry point retained for existing Granite receipt producers/consumers.
///
/// This function intentionally delegates to the candidate-keyed API so there is only one
/// public expectation-selection path.
pub fn granite_render_acceptance_expectation(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    catalogue_source: &[u8],
) -> Result<VoxelRenderAcceptanceExpectation, String> {
    candidate_render_acceptance_expectation(
        project_root,
        assets_root,
        catalogue_source,
        "minecraft:granite",
    )
}

fn granite_profile_render_acceptance_expectation(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    catalogue_source: &[u8],
    granite_entry: &serde_json::Value,
) -> Result<VoxelRenderAcceptanceExpectation, String> {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::{Component, Path},
    };

    let live_catalogue_path =
        resolve_safe_relative_artifact(project_root, "data/voxel_block_catalogue.json")?;
    let live_catalogue_source = fs::read(&live_catalogue_path)
        .map_err(|error| format!("could not read the live voxel block catalogue: {error}"))?;
    if live_catalogue_source.as_slice() != catalogue_source {
        return Err(
            "supplied voxel catalogue bytes differ from data/voxel_block_catalogue.json".to_owned(),
        );
    }
    let catalogue: serde_json::Value =
        serde_json::from_slice(catalogue_source).map_err(|error| {
            format!("voxel block catalogue is invalid for render acceptance: {error}")
        })?;
    if catalogue
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(u64::from(
            crate::voxel::VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION,
        ))
    {
        return Err(
            "render acceptance requires the current typed voxel catalogue schema".to_owned(),
        );
    }
    // Candidate identity, uniqueness and descriptor shape were validated by the
    // shared candidate-first preflight before this profile was selected.
    let canonical_state = granite_entry
        .get("canonical_state")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "Granite candidate has no canonical state descriptor".to_owned())?;
    let properties = canonical_state
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "Granite canonical state has no property map".to_owned())?;
    let default_properties = canonical_state
        .get("default_properties")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "Granite canonical state has no default property map".to_owned())?;
    if !properties.is_empty() || !default_properties.is_empty() {
        return Err(
            "Granite receipt fixture covers only the property-free minecraft:granite state"
                .to_owned(),
        );
    }
    let definition = granite_entry
        .get("definition")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "Granite candidate has no runtime block-state definition object".to_owned())?;
    let definition_block_id: super::NamespacedId = serde_json::from_value(
        definition
            .get("block_id")
            .cloned()
            .ok_or_else(|| "Granite candidate definition has no block_id".to_owned())?,
    )
    .map_err(|error| {
        format!("Granite candidate definition block_id is invalid: {error}")
    })?;
    if definition_block_id.to_string() != "minecraft:granite" {
        return Err(
            "Granite candidate definition identity does not match catalogue row 'minecraft:granite'"
                .to_owned(),
        );
    }
    if granite_entry
        .get("canonical_source")
        .and_then(serde_json::Value::as_str)
        != Some("pinned_minecraft_1_19_2_block_index")
        || granite_entry
            .get("material_handle")
            .and_then(serde_json::Value::as_str)
            != Some("granite")
        || !granite_entry["source_pack_override"].is_null()
        || !granite_entry["source_pack_state"].is_null()
    {
        return Err("Granite render fixture expects the vanilla model and the project granite material handle".to_owned());
    }
    let target = catalogue
        .get("target")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "voxel block catalogue has no pinned target reference".to_owned())?;
    for (field, expected) in [
        ("minecraft_version", "1.19.2"),
        (
            "client_jar_sha1",
            "055b30d860ead928cba3849ba920c88b6950b654",
        ),
        (
            "client_jar_sha256",
            "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db",
        ),
        (
            "prismarine_blocks_sha256",
            "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f",
        ),
    ] {
        if target.get(field).and_then(serde_json::Value::as_str) != Some(expected) {
            return Err(format!(
                "render acceptance catalogue target {field} does not match pinned Minecraft 1.19.2"
            ));
        }
    }
    if catalogue
        .get("source_archive_sha256")
        .and_then(serde_json::Value::as_str)
        != Some("c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119")
    {
        return Err(
            "render acceptance catalogue source archive hash is not the pinned source pack"
                .to_owned(),
        );
    }

    let candidate_block_id = "minecraft:granite".to_owned();
    let canonical_state_keys = vec![candidate_block_id.clone()];
    let candidate_descriptor = serde_json::json!({
        "block_id": granite_entry["block_id"],
        "canonical_source": granite_entry["canonical_source"],
        "definition": granite_entry["definition"],
        "canonical_state": granite_entry["canonical_state"],
        "material_handle": granite_entry["material_handle"],
        "source_pack_override": granite_entry["source_pack_override"],
        "source_pack_state": granite_entry["source_pack_state"]
    });
    let catalogue_candidate_blake3_256 = fingerprint_serializable(&candidate_descriptor)?;

    // These are the pinned Minecraft 1.19.2 resource digests and resolved parent chain
    // audited for the production Granite blockstate/model dependency closure.
    let model_dependency_closure_blake3_256 = fingerprint_serializable(&serde_json::json!({
        "target": "minecraft-1.19.2",
        "blockstate_sha256": "f0565cc44c3b15b560051ba668fa2738636ee3d936be4a95416ac1c3adfc24c4",
        "model_resource_sha256": [
            "f72ea815449f4bd7b0e87b7bc1cfdcf6f84e99534971df6cb612670adbd2735a",
            "be3205d629ffb9e03834c3d1d083f8a2c62e9f9ae80820755129408634e9144a",
            "3e4aacd02e816aeba38f83076596e18ded4cf49c01e17c62d1fce79850ffb84e",
            "3ef6c442f1ab55d2a57fa58e28bb831268159052659f12b453b637b31ded1da8"
        ],
        "parent_chain": [
            "minecraft:block/granite",
            "minecraft:block/cube_all",
            "minecraft:block/cube",
            "minecraft:block/block"
        ]
    }))?;

    let read_relative = |root: &Path, relative: &str, label: &str| -> Result<Vec<u8>, String> {
        let path = resolve_safe_relative_artifact(root, relative)
            .map_err(|error| format!("{label}: {error}"))?;
        fs::read(&path).map_err(|error| format!("could not read {label}: {error}"))
    };
    let material_config_bytes = read_relative(
        project_root,
        "data/blocks.json",
        "project material configuration",
    )?;
    let material_config: serde_json::Value = serde_json::from_slice(&material_config_bytes)
        .map_err(|error| format!("project material configuration is invalid: {error}"))?;
    let granite_material_definition = material_config
        .get("blocks")
        .and_then(|blocks| blocks.get("granite"))
        .filter(|material| material.is_object())
        .ok_or_else(|| {
            "project material configuration has no Granite material object".to_owned()
        })?;
    let material_definition_blake3_256 = fingerprint_serializable(granite_material_definition)?;

    let manifest_relative = "textures/compiled/granite/manifest.json";
    let material_manifest_bytes = read_relative(
        assets_root,
        manifest_relative,
        "compiled Granite material manifest",
    )?;
    let material_manifest: serde_json::Value = serde_json::from_slice(&material_manifest_bytes)
        .map_err(|error| format!("compiled Granite material manifest is invalid: {error}"))?;
    let outputs = material_manifest
        .get("outputs")
        .and_then(serde_json::Value::as_object)
        .filter(|outputs| !outputs.is_empty())
        .ok_or_else(|| "compiled Granite material manifest has no output files".to_owned())?;
    let mut compiled_outputs_blake3_256 = BTreeMap::new();
    let mut output_identities = BTreeSet::new();
    for output in outputs.values() {
        let filename = output
            .as_str()
            .ok_or_else(|| "compiled Granite output name must be a string".to_owned())?;
        let mut components = Path::new(filename).components();
        let is_simple_filename = matches!(components.next(), Some(Component::Normal(_)))
            && components.next().is_none()
            && Path::new(filename)
                .file_name()
                .and_then(|name| name.to_str())
                == Some(filename);
        if !is_simple_filename {
            return Err(format!(
                "compiled Granite output '{filename}' is not a simple file name"
            ));
        }
        if !output_identities.insert(filename.to_ascii_lowercase()) {
            return Err(format!(
                "compiled Granite manifest aliases output file '{filename}'"
            ));
        }
        let relative = format!("textures/compiled/granite/{filename}");
        let bytes = read_relative(
            assets_root,
            &relative,
            &format!("compiled Granite output '{filename}'"),
        )?;
        compiled_outputs_blake3_256.insert(filename.to_owned(), blake3_digest_hex(&bytes));
    }

    let renderer_source_bytes = read_relative(
        project_root,
        "src/terrain/voxel_mesh.rs",
        "offscreen render test source",
    )?;
    let renderer = VoxelRenderAcceptanceRenderer {
        contract_id: "physics_sandbox:granite_pbr_offscreen_v1".to_owned(),
        test_name: "candidate_production_pbr_materials_render_offscreen_with_compiled_textures"
            .to_owned(),
        test_source_blake3_256: blake3_digest_hex(&renderer_source_bytes),
        bevy_version: "0.20.1".to_owned(),
        target_width: 512,
        target_height: 512,
        pixel_format: "Rgba8UnormSrgb".to_owned(),
        sample_count: 1,
        tonemapping: "Linear".to_owned(),
        deband_dither: "Disabled".to_owned(),
        orthographic_world_span: 16.0,
        minimum_covered_pixels: 101,
        minimum_unique_colors: 9,
        views: vec![
            VoxelRenderAcceptanceView {
                view_id: "oblique".to_owned(),
                camera_position: [8.0, 7.0, 18.0],
                look_at: [8.0, 0.5, 4.5],
                candidate_crop: [324, 244, 24, 24],
            },
            VoxelRenderAcceptanceView {
                view_id: "grazing".to_owned(),
                camera_position: [8.0, 1.5, 18.0],
                look_at: [8.0, 0.5, 4.5],
                candidate_crop: [324, 244, 24, 24],
            },
        ],
    };
    let renderer_contract_blake3_256 = fingerprint_serializable(&renderer)?;

    Ok(VoxelRenderAcceptanceExpectation {
        candidate_block_id,
        canonical_state_keys,
        fingerprints: VoxelRenderAcceptanceFingerprints {
            catalogue_candidate_blake3_256,
            model_dependency_closure_blake3_256,
            material_definition_blake3_256,
            compiled_manifest_blake3_256: blake3_digest_hex(&material_manifest_bytes),
            compiled_outputs_blake3_256,
            renderer_contract_blake3_256,
        },
        renderer,
    })
}

/// Verify a persisted receipt against current candidate inputs and the exact stored pixels.
///
/// `project_root` is the root against which receipt-relative paths are resolved. This
/// validates content/provenance consistency, not author identity or a digital signature.
pub fn verify_render_acceptance_receipt(
    receipt: &VoxelRenderAcceptanceReceipt,
    project_root: &std::path::Path,
    expected_candidate_block_id: &str,
    expected_canonical_state_keys: &[String],
    expected_fingerprints: &VoxelRenderAcceptanceFingerprints,
) -> Result<(), String> {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
    };

    if receipt.schema_version != VOXEL_RENDER_ACCEPTANCE_RECEIPT_SCHEMA_VERSION {
        return Err(format!(
            "unsupported render acceptance receipt schema {}; expected {}",
            receipt.schema_version, VOXEL_RENDER_ACCEPTANCE_RECEIPT_SCHEMA_VERSION
        ));
    }
    if receipt.result != "passed" {
        return Err("render acceptance receipt result is not passed".to_owned());
    }
    if receipt.candidate_block_id.trim().is_empty()
        || receipt.candidate_block_id != expected_candidate_block_id
        || receipt.canonical_state_keys.is_empty()
        || receipt.canonical_state_keys.as_slice() != expected_canonical_state_keys
        || receipt
            .canonical_state_keys
            .iter()
            .any(|state| state.trim().is_empty())
        || receipt
            .canonical_state_keys
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
    {
        return Err("render acceptance receipt candidate or canonical state coverage is stale, empty or non-canonical".to_owned());
    }
    if &receipt.fingerprints != expected_fingerprints {
        return Err("render acceptance receipt fingerprints do not match the current candidate/model/material/renderer inputs".to_owned());
    }

    let fingerprints = &receipt.fingerprints;
    for (name, value) in [
        (
            "catalogue_candidate_blake3_256",
            fingerprints.catalogue_candidate_blake3_256.as_str(),
        ),
        (
            "model_dependency_closure_blake3_256",
            fingerprints.model_dependency_closure_blake3_256.as_str(),
        ),
        (
            "material_definition_blake3_256",
            fingerprints.material_definition_blake3_256.as_str(),
        ),
        (
            "compiled_manifest_blake3_256",
            fingerprints.compiled_manifest_blake3_256.as_str(),
        ),
        (
            "renderer_contract_blake3_256",
            fingerprints.renderer_contract_blake3_256.as_str(),
        ),
    ] {
        validate_digest_hex(value, name)?;
    }
    if fingerprints.compiled_outputs_blake3_256.is_empty() {
        return Err(
            "render acceptance receipt has no compiled material output fingerprints".to_owned(),
        );
    }
    for (path, digest) in &fingerprints.compiled_outputs_blake3_256 {
        if path.is_empty()
            || path
                .chars()
                .any(|character| character == '/' || character == '\\')
        {
            return Err(format!(
                "render acceptance receipt has an unsafe compiled output key '{path}'"
            ));
        }
        validate_digest_hex(digest, &format!("compiled output {path}"))?;
    }

    let renderer = &receipt.renderer;
    for (name, value) in [
        ("renderer contract_id", renderer.contract_id.as_str()),
        ("renderer test_name", renderer.test_name.as_str()),
        ("renderer Bevy version", renderer.bevy_version.as_str()),
        ("renderer pixel format", renderer.pixel_format.as_str()),
        ("renderer tonemapping", renderer.tonemapping.as_str()),
        ("renderer deband_dither", renderer.deband_dither.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(format!("{name} must not be empty"));
        }
    }
    validate_digest_hex(&renderer.test_source_blake3_256, "renderer test source")?;
    if renderer.target_width == 0
        || renderer.target_height == 0
        || renderer.sample_count == 0
        || renderer.pixel_format != "Rgba8UnormSrgb"
        || !renderer.orthographic_world_span.is_finite()
        || renderer.orthographic_world_span <= 0.0
        || renderer.minimum_covered_pixels == 0
        || renderer.minimum_unique_colors == 0
        || renderer.views.is_empty()
    {
        return Err("render acceptance renderer contract contains invalid dimensions, sampling, span, thresholds or views".to_owned());
    }
    if fingerprint_serializable(renderer)? != fingerprints.renderer_contract_blake3_256 {
        return Err(
            "renderer contract fingerprint does not match the receipt renderer settings".to_owned(),
        );
    }

    if receipt.adapter.name.trim().is_empty() || receipt.adapter.backend.trim().is_empty() {
        return Err("render acceptance receipt is missing GPU adapter/backend identity".to_owned());
    }
    if receipt.pipeline.visible_material_instances < 4
        || receipt.pipeline.visible_prepared_materials < 4
        || receipt.pipeline.visible_material_bind_groups < 4
        || receipt.pipeline.ready_pipelines == 0
        || receipt.pipeline.failed_pipelines != 0
        || receipt.pipeline.queued_pipelines != 0
        || receipt.pipeline.creating_pipelines != 0
    {
        return Err("render acceptance receipt does not contain a fully prepared, failure-free candidate material pipeline".to_owned());
    }

    let mut views = BTreeMap::<&str, &VoxelRenderAcceptanceView>::new();
    for view in &renderer.views {
        if view.view_id.trim().is_empty()
            || view
                .camera_position
                .iter()
                .chain(view.look_at.iter())
                .any(|value| !value.is_finite())
            || view.candidate_crop[2] == 0
            || view.candidate_crop[3] == 0
        {
            return Err(format!(
                "render acceptance view '{}' has invalid identity, camera or crop geometry",
                view.view_id
            ));
        }
        let crop_right = view.candidate_crop[0]
            .checked_add(view.candidate_crop[2])
            .ok_or_else(|| format!("render acceptance view '{}' crop X overflows", view.view_id))?;
        let crop_bottom = view.candidate_crop[1]
            .checked_add(view.candidate_crop[3])
            .ok_or_else(|| format!("render acceptance view '{}' crop Y overflows", view.view_id))?;
        if crop_right > renderer.target_width || crop_bottom > renderer.target_height {
            return Err(format!(
                "render acceptance view '{}' crop extends outside the readback image",
                view.view_id
            ));
        }
        if views.insert(view.view_id.as_str(), view).is_some() {
            return Err(format!(
                "duplicate render acceptance view id '{}'",
                view.view_id
            ));
        }
    }
    if receipt.readbacks.len() != views.len() {
        return Err(
            "render acceptance receipt must contain exactly one readback per declared view"
                .to_owned(),
        );
    }

    let mut seen_artifact_paths = BTreeSet::new();
    let mut seen_readback_views = BTreeSet::new();
    for readback in &receipt.readbacks {
        let view = views.get(readback.view_id.as_str()).ok_or_else(|| {
            format!(
                "readback references undeclared render view '{}'",
                readback.view_id
            )
        })?;
        if !seen_readback_views.insert(readback.view_id.as_str()) {
            return Err(format!(
                "duplicate readback for render view '{}'",
                readback.view_id
            ));
        }
        if readback.digest_algorithm != VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM {
            return Err(format!(
                "readback '{}' uses unsupported digest algorithm '{}'",
                readback.relative_path, readback.digest_algorithm
            ));
        }
        validate_digest_hex(&readback.digest_hex, &readback.relative_path)?;
        if readback.width != renderer.target_width
            || readback.height != renderer.target_height
            || readback.pixel_format != renderer.pixel_format
            || readback.minimum_covered_pixels != renderer.minimum_covered_pixels
            || readback.minimum_unique_colors != renderer.minimum_unique_colors
        {
            return Err(format!(
                "readback '{}' metadata differs from its renderer contract",
                readback.relative_path
            ));
        }
        let expected_byte_length = u64::from(readback.width)
            .checked_mul(u64::from(readback.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| {
                format!(
                    "readback '{}' RGBA byte length overflows",
                    readback.relative_path
                )
            })?;
        if readback.byte_length != expected_byte_length {
            return Err(format!(
                "readback '{}' byte length is inconsistent with its RGBA dimensions",
                readback.relative_path
            ));
        }

        let canonical_artifact =
            resolve_safe_relative_artifact(project_root, &readback.relative_path)?;
        // Canonicalize identity case-insensitively for the Windows runtime filesystem.
        let artifact_identity = canonical_artifact.to_string_lossy().to_ascii_lowercase();
        if !seen_artifact_paths.insert(artifact_identity) {
            return Err(format!(
                "readbacks alias the same artifact file '{}'",
                readback.relative_path
            ));
        }
        let bytes = fs::read(&canonical_artifact).map_err(|error| {
            format!(
                "could not read render readback '{}': {error}",
                readback.relative_path
            )
        })?;
        if bytes.len() as u64 != readback.byte_length {
            return Err(format!(
                "readback '{}' persisted byte length does not match the receipt",
                readback.relative_path
            ));
        }
        if blake3_digest_hex(&bytes) != readback.digest_hex {
            return Err(format!(
                "readback '{}' BLAKE3-256 digest does not match its content",
                readback.relative_path
            ));
        }

        let background: [u8; 4] = bytes[..4]
            .try_into()
            .expect("validated non-zero RGBA image dimensions provide a background pixel");
        let [crop_x, crop_y, crop_width, crop_height] = view.candidate_crop;
        let mut unique_colors = BTreeSet::<[u8; 4]>::new();
        let mut covered_pixels = 0_u64;
        for y in crop_y..crop_y + crop_height {
            for x in crop_x..crop_x + crop_width {
                let offset = ((y as usize * readback.width as usize) + x as usize) * 4;
                let pixel: [u8; 4] = bytes[offset..offset + 4]
                    .try_into()
                    .expect("crop bounds and RGBA byte length were validated");
                unique_colors.insert(pixel);
                covered_pixels += if pixel != background && pixel[3] != 0 {
                    1
                } else {
                    0
                };
            }
        }
        if covered_pixels != readback.covered_pixels
            || unique_colors.len() as u64 != readback.unique_colors
        {
            return Err(format!(
                "readback '{}' pixel metrics do not match the stored crop",
                readback.relative_path
            ));
        }
        if covered_pixels < readback.minimum_covered_pixels
            || (unique_colors.len() as u64) < readback.minimum_unique_colors
        {
            return Err(format!(
                "readback '{}' does not meet its recorded candidate crop thresholds",
                readback.relative_path
            ));
        }
    }
    Ok(())
}

/// Load a receipt from a project-relative path and verify it against current candidate inputs.
pub fn load_verified_render_acceptance_receipt(
    project_root: &std::path::Path,
    receipt_relative_path: &str,
    expected_candidate_block_id: &str,
    expected_canonical_state_keys: &[String],
    expected_fingerprints: &VoxelRenderAcceptanceFingerprints,
) -> Result<VoxelRenderAcceptanceReceipt, String> {
    let path = resolve_safe_relative_artifact(project_root, receipt_relative_path)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        format!("could not read render acceptance receipt '{receipt_relative_path}': {error}")
    })?;
    let receipt: VoxelRenderAcceptanceReceipt =
        serde_json::from_slice(&bytes).map_err(|error| {
            format!("render acceptance receipt '{receipt_relative_path}' is invalid: {error}")
        })?;
    verify_render_acceptance_receipt(
        &receipt,
        project_root,
        expected_candidate_block_id,
        expected_canonical_state_keys,
        expected_fingerprints,
    )?;
    Ok(receipt)
}

/// Verify a Granite receipt using fingerprints freshly derived from the current checkout.
/// Callers cannot supply or override the expected candidate/model/material/renderer digests.
pub fn verify_granite_render_acceptance_receipt(
    receipt: &VoxelRenderAcceptanceReceipt,
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    catalogue_source: &[u8],
) -> Result<(), String> {
    let expectation =
        granite_render_acceptance_expectation(project_root, assets_root, catalogue_source)?;
    verify_render_acceptance_receipt(
        receipt,
        project_root,
        &expectation.candidate_block_id,
        &expectation.canonical_state_keys,
        &expectation.fingerprints,
    )
}

/// Load and verify the Granite receipt against live catalogue, material, compiled-output,
/// renderer-source and readback files. This is an explicit evidence consumer, not runtime
/// catalogue loading; projects that ship only promoted metadata need not ship test readbacks.
pub fn load_current_granite_render_acceptance_receipt(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    receipt_relative_path: &str,
    catalogue_source: &[u8],
) -> Result<VoxelRenderAcceptanceReceipt, String> {
    let path = resolve_safe_relative_artifact(project_root, receipt_relative_path)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        format!(
            "could not read Granite render acceptance receipt '{receipt_relative_path}': {error}"
        )
    })?;
    let receipt: VoxelRenderAcceptanceReceipt =
        serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "Granite render acceptance receipt '{receipt_relative_path}' is invalid: {error}"
            )
        })?;
    verify_granite_render_acceptance_receipt(
        &receipt,
        project_root,
        assets_root,
        catalogue_source,
    )?;
    Ok(receipt)
}

/// Build a stable evidence summary from a raw receipt only after verifying its complete
/// candidate inputs and persisted RGBA readbacks against the current checkout.
pub fn build_current_granite_render_acceptance_evidence_record(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    receipt_relative_path: &str,
    catalogue_source: &[u8],
) -> Result<VoxelRenderAcceptanceEvidenceRecord, String> {
    let receipt_path = resolve_safe_relative_artifact(project_root, receipt_relative_path)?;
    let receipt_bytes = std::fs::read(&receipt_path).map_err(|error| {
        format!("could not read Granite capture receipt '{receipt_relative_path}': {error}")
    })?;
    let receipt: VoxelRenderAcceptanceReceipt =
        serde_json::from_slice(&receipt_bytes).map_err(|error| {
            format!("Granite capture receipt '{receipt_relative_path}' is invalid: {error}")
        })?;
    verify_granite_render_acceptance_receipt(
        &receipt,
        project_root,
        assets_root,
        catalogue_source,
    )?;

    let readbacks = receipt
        .readbacks
        .iter()
        .map(|readback| {
            let view = receipt
                .renderer
                .views
                .iter()
                .find(|view| view.view_id == readback.view_id)
                .ok_or_else(|| {
                    format!(
                        "capture receipt readback '{}' has no declared view",
                        readback.view_id
                    )
                })?;
            Ok(VoxelRenderAcceptanceEvidenceReadback {
                view_id: readback.view_id.clone(),
                canonical_state_keys: receipt.canonical_state_keys.clone(),
                candidate_crop: view.candidate_crop,
                width: readback.width,
                height: readback.height,
                pixel_format: readback.pixel_format.clone(),
                byte_length: readback.byte_length,
                digest_algorithm: readback.digest_algorithm.clone(),
                digest_hex: readback.digest_hex.clone(),
                covered_pixels: readback.covered_pixels,
                unique_colors: readback.unique_colors,
                minimum_covered_pixels: readback.minimum_covered_pixels,
                minimum_unique_colors: readback.minimum_unique_colors,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(VoxelRenderAcceptanceEvidenceRecord {
        schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION,
        status: VoxelRenderAcceptanceEvidenceStatus::PendingReview,
        candidate_block_id: receipt.candidate_block_id,
        canonical_state_keys: receipt.canonical_state_keys,
        fingerprints: receipt.fingerprints,
        renderer: receipt.renderer,
        adapter: receipt.adapter,
        pipeline: receipt.pipeline,
        capture_receipt_blake3_256: blake3_digest_hex(&receipt_bytes),
        readbacks,
    })
}

/// Check a stable evidence summary against current catalogue/material/compiled-output and
/// renderer-source inputs. Raw GPU pixels are deliberately not required at runtime: their
/// byte digests and crop measurements were verified when this summary was built. This is
/// provenance consistency, not an author signature; promotion remains an explicit review step.
pub fn verify_current_granite_render_acceptance_evidence_record(
    record: &VoxelRenderAcceptanceEvidenceRecord,
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    catalogue_source: &[u8],
) -> Result<(), String> {
    let expectation =
        granite_render_acceptance_expectation(project_root, assets_root, catalogue_source)?;
    if record.schema_version != VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION {
        return Err(format!(
            "unsupported Granite render evidence record schema {}; expected {}",
            record.schema_version, VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION
        ));
    }
    if record.status != VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission {
        return Err("Granite render evidence record is pending independent review".to_owned());
    }
    if record.candidate_block_id != expectation.candidate_block_id
        || record.canonical_state_keys != expectation.canonical_state_keys
        || record.fingerprints != expectation.fingerprints
        || record.renderer != expectation.renderer
    {
        return Err(
            "Granite render evidence record fingerprints or renderer contract are stale".to_owned(),
        );
    }
    validate_digest_hex(
        &record.capture_receipt_blake3_256,
        "capture receipt BLAKE3-256",
    )?;
    if record.adapter.name.trim().is_empty() || record.adapter.backend.trim().is_empty() {
        return Err(
            "Granite render evidence record has no GPU adapter/backend identity".to_owned(),
        );
    }
    if record.pipeline.visible_material_instances < 4
        || record.pipeline.visible_prepared_materials < 4
        || record.pipeline.visible_material_bind_groups < 4
        || record.pipeline.ready_pipelines == 0
        || record.pipeline.failed_pipelines != 0
        || record.pipeline.queued_pipelines != 0
        || record.pipeline.creating_pipelines != 0
    {
        return Err(
            "Granite render evidence record has incomplete or failed material pipeline diagnostics"
                .to_owned(),
        );
    }
    if record.readbacks.len() != expectation.renderer.views.len() {
        return Err("Granite render evidence record must contain exactly one summary for every required view".to_owned());
    }

    let mut seen_views = std::collections::BTreeSet::new();
    for readback in &record.readbacks {
        if !seen_views.insert(readback.view_id.as_str()) {
            return Err(format!(
                "duplicate Granite render evidence view '{}'",
                readback.view_id
            ));
        }
        let view = expectation
            .renderer
            .views
            .iter()
            .find(|view| view.view_id == readback.view_id)
            .ok_or_else(|| {
                format!(
                    "Granite render evidence contains unexpected view '{}'",
                    readback.view_id
                )
            })?;
        if readback.candidate_crop != view.candidate_crop
            || readback.width != expectation.renderer.target_width
            || readback.height != expectation.renderer.target_height
            || readback.pixel_format != expectation.renderer.pixel_format
            || readback.digest_algorithm != VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM
            || readback.minimum_covered_pixels != expectation.renderer.minimum_covered_pixels
            || readback.minimum_unique_colors != expectation.renderer.minimum_unique_colors
        {
            return Err(format!(
                "Granite render evidence view '{}' differs from the current renderer contract",
                readback.view_id
            ));
        }
        validate_digest_hex(
            &readback.digest_hex,
            &format!("Granite {} readback digest", readback.view_id),
        )?;
        let expected_byte_length = u64::from(readback.width)
            .checked_mul(u64::from(readback.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| format!("Granite '{}' RGBA byte length overflows", readback.view_id))?;
        if readback.byte_length != expected_byte_length {
            return Err(format!(
                "Granite '{}' readback byte length differs from its RGBA dimensions",
                readback.view_id
            ));
        }
        if readback.covered_pixels < readback.minimum_covered_pixels
            || readback.unique_colors < readback.minimum_unique_colors
        {
            return Err(format!(
                "Granite '{}' crop metrics are below the verified thresholds",
                readback.view_id
            ));
        }
    }
    Ok(())
}

/// Load a promoted Granite evidence summary. Unlike the original capture receipt, this
/// compact record does not require raw readback files to be present in a game installation.
pub fn load_current_granite_render_acceptance_evidence_record(
    project_root: &std::path::Path,
    assets_root: &std::path::Path,
    record_relative_path: &str,
    catalogue_source: &[u8],
) -> Result<VoxelRenderAcceptanceEvidenceRecord, String> {
    let path = resolve_safe_relative_artifact(project_root, record_relative_path)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        format!("could not read Granite render evidence record '{record_relative_path}': {error}")
    })?;
    let record: VoxelRenderAcceptanceEvidenceRecord =
        serde_json::from_slice(&bytes).map_err(|error| {
            format!("Granite render evidence record '{record_relative_path}' is invalid: {error}")
        })?;
    verify_current_granite_render_acceptance_evidence_record(
        &record,
        project_root,
        assets_root,
        catalogue_source,
    )?;
    Ok(record)
}

/// Revalidate a reviewed evidence summary against generic candidate-owned inputs.
pub fn verify_current_render_acceptance_evidence_record(
    record: &VoxelRenderAcceptanceEvidenceRecord,
    project_root: &std::path::Path,
    data_root: &std::path::Path,
    assets_root: &std::path::Path,
    candidate_block_id: &str,
    candidate_descriptor: &serde_json::Value,
    material_handle: &str,
    expected_model_dependency_closure_blake3_256: &str,
    canonical_state_descriptor: &serde_json::Value,
) -> Result<(), String> {
    if record.schema_version != VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION {
        return Err(format!(
            "unsupported render evidence record schema {}; expected {}",
            record.schema_version, VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION
        ));
    }
    if record.status != VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission {
        return Err(format!(
            "render evidence record for {candidate_block_id} is pending independent review"
        ));
    }
    if record.candidate_block_id != candidate_block_id {
        return Err(format!(
            "render evidence candidate '{}' does not match catalogue candidate '{candidate_block_id}'",
            record.candidate_block_id
        ));
    }
    let state_range = canonical_state_descriptor
        .get("state_id_range")
        .and_then(serde_json::Value::as_array)
        .filter(|range| range.len() == 2)
        .ok_or_else(|| format!("{candidate_block_id} canonical state range is missing"))?;
    let minimum_state = state_range[0]
        .as_u64()
        .ok_or_else(|| format!("{candidate_block_id} canonical minimum state ID is invalid"))?;
    let maximum_state = state_range[1]
        .as_u64()
        .ok_or_else(|| format!("{candidate_block_id} canonical maximum state ID is invalid"))?;
    let expected_state_count = maximum_state
        .checked_sub(minimum_state)
        .and_then(|span| span.checked_add(1))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(|| format!("{candidate_block_id} canonical state count is invalid"))?;
    let property_domains = canonical_state_descriptor
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("{candidate_block_id} canonical property domains are missing"))?;
    let mut allowed_values = BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for (name, property) in property_domains {
        let values = property
            .get("allowed_values")
            .and_then(serde_json::Value::as_array)
            .filter(|values| !values.is_empty())
            .ok_or_else(|| {
                format!("{candidate_block_id} canonical property '{name}' has no values")
            })?;
        let values = values
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    format!(
                        "{candidate_block_id} canonical property '{name}' has a non-string value"
                    )
                })
            })
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        if values.len() != property["allowed_values"].as_array().map_or(0, Vec::len) {
            return Err(format!(
                "{candidate_block_id} canonical property '{name}' repeats an allowed value"
            ));
        }
        allowed_values.insert(name.clone(), values);
    }
    let domain_cardinality = allowed_values
        .values()
        .try_fold(1_u64, |count, values| {
            count.checked_mul(values.len() as u64)
        })
        .ok_or_else(|| format!("{candidate_block_id} canonical state cardinality overflows"))?;
    if expected_state_count == 0
        || domain_cardinality != expected_state_count as u64
        || record.canonical_state_keys.len() != expected_state_count
    {
        return Err(format!(
            "render evidence state count for {candidate_block_id} does not cover its canonical state domain"
        ));
    }
    let mut seen_combinations = std::collections::BTreeSet::new();
    for key in &record.canonical_state_keys {
        let values = if allowed_values.is_empty() {
            if key != candidate_block_id {
                return Err(format!(
                    "render evidence contains non-canonical property-free state '{key}'"
                ));
            }
            BTreeMap::new()
        } else {
            let properties_text = key
                .strip_prefix(candidate_block_id)
                .and_then(|suffix| suffix.strip_prefix('['))
                .and_then(|suffix| suffix.strip_suffix(']'))
                .ok_or_else(|| {
                    format!("render evidence state key '{key}' has an invalid block/state identity")
                })?;
            let mut properties = BTreeMap::new();
            let mut previous_name: Option<&str> = None;
            for property in properties_text.split(',') {
                let (name, value) = property.split_once('=').ok_or_else(|| {
                    format!("render evidence state key '{key}' has a malformed property")
                })?;
                if name.is_empty()
                    || value.is_empty()
                    || previous_name.is_some_and(|previous| previous >= name)
                    || properties
                        .insert(name.to_owned(), value.to_owned())
                        .is_some()
                {
                    return Err(format!(
                        "render evidence state key '{key}' has duplicate or non-canonical properties"
                    ));
                }
                previous_name = Some(name);
            }
            if properties.len() != allowed_values.len()
                || properties.iter().any(|(name, value)| {
                    !allowed_values
                        .get(name)
                        .is_some_and(|values| values.contains(value))
                })
            {
                return Err(format!(
                    "render evidence state key '{key}' is outside the canonical property domain"
                ));
            }
            properties
        };
        let combination = values.into_iter().collect::<Vec<_>>();
        if !seen_combinations.insert(combination) {
            return Err(format!(
                "render evidence repeats a canonical state combination for {candidate_block_id}"
            ));
        }
    }

    let expected_candidate_fingerprint = fingerprint_serializable(candidate_descriptor)?;
    if record.fingerprints.catalogue_candidate_blake3_256 != expected_candidate_fingerprint {
        return Err(format!(
            "render evidence candidate fingerprint for {candidate_block_id} is stale"
        ));
    }
    validate_digest_hex(
        expected_model_dependency_closure_blake3_256,
        "catalogue model dependency closure BLAKE3-256",
    )?;
    if record.fingerprints.model_dependency_closure_blake3_256
        != expected_model_dependency_closure_blake3_256
    {
        return Err(format!(
            "render evidence model dependency closure for {candidate_block_id} differs from catalogue evidence"
        ));
    }

    if material_handle.trim().is_empty()
        || material_handle
            != std::path::Path::new(material_handle)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
        || material_handle.contains('/')
        || material_handle.contains('\\')
        || matches!(material_handle, "." | "..")
    {
        return Err(format!(
            "render evidence candidate {candidate_block_id} has an unsafe material handle"
        ));
    }
    let material_config_path = resolve_safe_relative_artifact(data_root, "blocks.json")?;
    let material_config_bytes = std::fs::read(&material_config_path)
        .map_err(|error| format!("could not read project material configuration: {error}"))?;
    let material_config: serde_json::Value = serde_json::from_slice(&material_config_bytes)
        .map_err(|error| format!("project material configuration is invalid: {error}"))?;
    let material = material_config
        .get("blocks")
        .and_then(|blocks| blocks.get(material_handle))
        .filter(|value| value.is_object())
        .ok_or_else(|| {
            format!(
                "render evidence candidate {candidate_block_id} has no material '{material_handle}'"
            )
        })?;
    if fingerprint_serializable(material)? != record.fingerprints.material_definition_blake3_256 {
        return Err(format!(
            "render evidence material definition for {candidate_block_id} is stale"
        ));
    }

    let manifest_relative = format!("textures/compiled/{material_handle}/manifest.json");
    let manifest_path = resolve_safe_relative_artifact(assets_root, &manifest_relative)?;
    let manifest_bytes = std::fs::read(&manifest_path).map_err(|error| {
        format!("could not read compiled material manifest '{manifest_relative}': {error}")
    })?;
    if blake3_digest_hex(&manifest_bytes) != record.fingerprints.compiled_manifest_blake3_256 {
        return Err(format!(
            "render evidence compiled manifest for {candidate_block_id} is stale"
        ));
    }
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        format!("compiled material manifest '{manifest_relative}' is invalid: {error}")
    })?;
    let outputs = manifest
        .get("outputs")
        .and_then(serde_json::Value::as_object)
        .filter(|outputs| !outputs.is_empty())
        .ok_or_else(|| {
            format!("compiled material manifest '{manifest_relative}' has no outputs")
        })?;
    let mut current_outputs = BTreeMap::new();
    let mut seen_output_names = std::collections::BTreeSet::new();
    for output in outputs.values() {
        let filename = output.as_str().ok_or_else(|| {
            format!("compiled material '{material_handle}' has a non-string output path")
        })?;
        let mut components = std::path::Path::new(filename).components();
        if !matches!(components.next(), Some(std::path::Component::Normal(_)))
            || components.next().is_some()
            || std::path::Path::new(filename)
                .file_name()
                .and_then(|name| name.to_str())
                != Some(filename)
            || !seen_output_names.insert(filename.to_ascii_lowercase())
        {
            return Err(format!(
                "compiled material '{material_handle}' has an unsafe or duplicate output '{filename}'"
            ));
        }
        let relative = format!("textures/compiled/{material_handle}/{filename}");
        let output_path = resolve_safe_relative_artifact(assets_root, &relative)?;
        let bytes = std::fs::read(&output_path).map_err(|error| {
            format!("could not read compiled material output '{relative}': {error}")
        })?;
        current_outputs.insert(filename.to_owned(), blake3_digest_hex(&bytes));
    }
    if current_outputs != record.fingerprints.compiled_outputs_blake3_256 {
        return Err(format!(
            "render evidence compiled outputs for {candidate_block_id} are stale"
        ));
    }

    let renderer_source_path =
        resolve_safe_relative_artifact(project_root, "src/terrain/voxel_mesh.rs")?;
    let renderer_source = std::fs::read(&renderer_source_path)
        .map_err(|error| format!("could not read voxel renderer source: {error}"))?;
    if blake3_digest_hex(&renderer_source) != record.renderer.test_source_blake3_256 {
        return Err(format!(
            "render evidence renderer test source for {candidate_block_id} is stale"
        ));
    }
    let renderer_source_text = std::str::from_utf8(&renderer_source)
        .map_err(|error| format!("voxel renderer source is not UTF-8: {error}"))?;
    if record.renderer.test_name.trim().is_empty()
        || !renderer_source_text.contains(&format!("fn {}", record.renderer.test_name))
        || record.renderer.contract_id.trim().is_empty()
        || record.renderer.bevy_version.trim().is_empty()
        || record.renderer.target_width == 0
        || record.renderer.target_height == 0
        || record.renderer.pixel_format != "Rgba8UnormSrgb"
        || record.renderer.sample_count == 0
        || !record.renderer.orthographic_world_span.is_finite()
        || record.renderer.orthographic_world_span <= 0.0
        || record.renderer.views.is_empty()
    {
        return Err(format!(
            "render evidence renderer contract for {candidate_block_id} is incomplete or unsupported"
        ));
    }
    if fingerprint_serializable(&record.renderer)?
        != record.fingerprints.renderer_contract_blake3_256
    {
        return Err(format!(
            "render evidence renderer contract fingerprint for {candidate_block_id} is invalid"
        ));
    }

    validate_digest_hex(
        &record.capture_receipt_blake3_256,
        "capture receipt BLAKE3-256",
    )?;
    if record.adapter.name.trim().is_empty() || record.adapter.backend.trim().is_empty() {
        return Err(format!(
            "render evidence record for {candidate_block_id} has no GPU adapter/backend identity"
        ));
    }
    if record.pipeline.visible_material_instances == 0
        || record.pipeline.visible_prepared_materials == 0
        || record.pipeline.visible_material_bind_groups == 0
        || record.pipeline.ready_pipelines == 0
        || record.pipeline.failed_pipelines != 0
        || record.pipeline.queued_pipelines != 0
        || record.pipeline.creating_pipelines != 0
    {
        return Err(format!(
            "render evidence record for {candidate_block_id} has incomplete or failed material pipeline diagnostics"
        ));
    }
    if record.readbacks.len() != record.renderer.views.len() {
        return Err(format!(
            "render evidence record for {candidate_block_id} must contain exactly one readback per renderer view"
        ));
    }
    let mut seen_views = std::collections::BTreeSet::new();
    for readback in &record.readbacks {
        if !seen_views.insert(readback.view_id.as_str()) {
            return Err(format!(
                "render evidence record for {candidate_block_id} has duplicate view '{}'",
                readback.view_id
            ));
        }
        let view = record
            .renderer
            .views
            .iter()
            .find(|view| view.view_id == readback.view_id)
            .ok_or_else(|| {
                format!(
                    "render evidence record for {candidate_block_id} has unexpected view '{}'",
                    readback.view_id
                )
            })?;
        let [crop_x, crop_y, crop_width, crop_height] = view.candidate_crop;
        let crop_right = crop_x
            .checked_add(crop_width)
            .ok_or_else(|| format!("render evidence view '{}' crop overflows", readback.view_id))?;
        let crop_bottom = crop_y
            .checked_add(crop_height)
            .ok_or_else(|| format!("render evidence view '{}' crop overflows", readback.view_id))?;
        let crop_area = u64::from(crop_width) * u64::from(crop_height);
        if readback.canonical_state_keys != record.canonical_state_keys
            || view.view_id.trim().is_empty()
            || crop_width == 0
            || crop_height == 0
            || crop_right > record.renderer.target_width
            || crop_bottom > record.renderer.target_height
            || readback.width != record.renderer.target_width
            || readback.height != record.renderer.target_height
            || readback.pixel_format != record.renderer.pixel_format
            || readback.digest_algorithm != VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM
            || readback.minimum_covered_pixels != record.renderer.minimum_covered_pixels
            || readback.minimum_unique_colors != record.renderer.minimum_unique_colors
            || readback.covered_pixels < readback.minimum_covered_pixels
            || readback.covered_pixels > crop_area
            || readback.unique_colors < readback.minimum_unique_colors
            || readback.unique_colors > crop_area
        {
            return Err(format!(
                "render evidence readback '{}' differs from the current crop/renderer contract",
                readback.view_id
            ));
        }
        validate_digest_hex(
            &readback.digest_hex,
            &format!("{} readback BLAKE3-256", readback.view_id),
        )?;
        let expected_byte_length = u64::from(readback.width)
            .checked_mul(u64::from(readback.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| {
                format!(
                    "render evidence view '{}' byte length overflows",
                    readback.view_id
                )
            })?;
        if readback.byte_length != expected_byte_length {
            return Err(format!(
                "render evidence readback '{}' byte length differs from RGBA dimensions",
                readback.view_id
            ));
        }
    }
    Ok(())
}

/// Load the versioned evidence index and the exact content-addressed record pinned by a
/// candidate's canonical evidence. This is the generic admission entry point.
pub fn load_current_indexed_render_acceptance_evidence_record(
    project_root: &std::path::Path,
    data_root: &std::path::Path,
    assets_root: &std::path::Path,
    candidate_block_id: &str,
    expected_record_blake3_256: &str,
    candidate_descriptor: &serde_json::Value,
    material_handle: &str,
    expected_model_dependency_closure_blake3_256: &str,
    canonical_state_descriptor: &serde_json::Value,
) -> Result<VoxelRenderAcceptanceEvidenceRecord, String> {
    validate_digest_hex(
        expected_record_blake3_256,
        "catalogue render acceptance evidence BLAKE3-256",
    )?;
    let index_path = resolve_safe_relative_artifact(
        data_root,
        VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH,
    )?;
    let index_bytes = std::fs::read(&index_path)
        .map_err(|error| format!("could not read render acceptance evidence index: {error}"))?;
    let index: VoxelRenderAcceptanceEvidenceIndex = serde_json::from_slice(&index_bytes)
        .map_err(|error| format!("render acceptance evidence index is invalid: {error}"))?;
    if index.schema_version != VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION {
        return Err(format!(
            "unsupported render acceptance evidence index schema {}; expected {}",
            index.schema_version, VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION
        ));
    }

    let mut seen_candidates = std::collections::BTreeSet::new();
    let mut seen_paths = std::collections::BTreeSet::new();
    let mut selected = None;
    for entry in &index.records {
        let candidate_id =
            super::id::NamespacedId::parse(&entry.candidate_block_id).map_err(|error| {
                format!("render acceptance evidence index has an invalid candidate ID: {error}")
            })?;
        if candidate_id.to_string() != entry.candidate_block_id {
            return Err(format!(
                "render acceptance evidence index candidate ID '{}' is not canonical",
                entry.candidate_block_id
            ));
        }
        let normalized_path = entry.record_relative_path.to_ascii_lowercase();
        if !seen_candidates.insert(entry.candidate_block_id.as_str())
            || !seen_paths.insert(normalized_path)
        {
            return Err(
                "render acceptance evidence index contains duplicate identities/paths".to_owned(),
            );
        }
        if std::path::Path::new(&entry.record_relative_path)
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(format!(
                "render acceptance evidence index path '{}' contains a non-normal component",
                entry.record_relative_path
            ));
        }
        validate_digest_hex(
            &entry.record_blake3_256,
            "render acceptance evidence index record BLAKE3-256",
        )?;
        if !entry
            .record_relative_path
            .starts_with("voxel_render_acceptance/")
            || entry.record_relative_path == VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH
        {
            return Err(format!(
                "render acceptance evidence index path '{}' is outside its records directory",
                entry.record_relative_path
            ));
        }
        if entry.candidate_block_id == candidate_block_id {
            selected = Some(entry);
        }
    }
    let selected = selected.ok_or_else(|| {
        format!(
            "no reviewed render acceptance evidence index entry exists for {candidate_block_id}"
        )
    })?;
    if !selected
        .record_blake3_256
        .eq_ignore_ascii_case(expected_record_blake3_256)
    {
        return Err(format!(
            "render acceptance evidence index digest for {candidate_block_id} differs from catalogue-pinned digest"
        ));
    }
    let record_path = resolve_safe_relative_artifact(data_root, &selected.record_relative_path)?;
    let record_bytes = std::fs::read(&record_path)
        .map_err(|error| format!("could not read indexed render evidence record: {error}"))?;
    if !blake3_digest_hex(&record_bytes).eq_ignore_ascii_case(expected_record_blake3_256) {
        return Err(format!(
            "indexed render evidence record bytes for {candidate_block_id} differ from catalogue-pinned digest"
        ));
    }
    let record: VoxelRenderAcceptanceEvidenceRecord = serde_json::from_slice(&record_bytes)
        .map_err(|error| {
            format!("indexed render evidence record for {candidate_block_id} is invalid: {error}")
        })?;
    verify_current_render_acceptance_evidence_record(
        &record,
        project_root,
        data_root,
        assets_root,
        candidate_block_id,
        candidate_descriptor,
        material_handle,
        expected_model_dependency_closure_blake3_256,
        canonical_state_descriptor,
    )?;
    Ok(record)
}

/// Resolve an existing regular file without allowing path traversal or symbolic links.
fn resolve_safe_relative_artifact(
    project_root: &std::path::Path,
    relative_path: &str,
) -> Result<std::path::PathBuf, String> {
    use std::path::Component;

    let relative = std::path::Path::new(relative_path);
    if relative.as_os_str().is_empty() || relative.is_absolute() {
        return Err(format!(
            "evidence path '{relative_path}' must be a non-empty relative path"
        ));
    }
    let canonical_root = std::fs::canonicalize(project_root)
        .map_err(|error| format!("could not resolve evidence root: {error}"))?;
    let mut candidate = canonical_root.clone();
    for component in relative.components() {
        match component {
            Component::Normal(part) => candidate.push(part),
            _ => {
                return Err(format!(
                    "evidence path '{relative_path}' contains a non-normal path component"
                ));
            }
        }
        let metadata = std::fs::symlink_metadata(&candidate).map_err(|error| {
            format!("could not inspect evidence path '{relative_path}': {error}")
        })?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "evidence path '{relative_path}' traverses a symbolic link"
            ));
        }
    }
    let canonical_candidate = std::fs::canonicalize(&candidate)
        .map_err(|error| format!("could not resolve evidence file '{relative_path}': {error}"))?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(format!(
            "evidence file '{relative_path}' resolves outside the project root"
        ));
    }
    if !canonical_candidate.is_file() {
        return Err(format!(
            "evidence path '{relative_path}' is not a regular file"
        ));
    }
    Ok(canonical_candidate)
}

/// Validate a 64-character hexadecimal BLAKE3-256 digest.
fn validate_digest_hex(value: &str, field: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{field} must be a 256-bit hexadecimal digest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRANITE_RENDERER_FIXTURE_SOURCE: &[u8] =
        b"fn candidate_production_pbr_materials_render_offscreen_with_compiled_textures() {}";

    fn write_granite_expectation_fixture() -> (std::path::PathBuf, std::path::PathBuf, Vec<u8>) {
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
        };

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "voxel-granite-expectation-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let assets_root = root.join("assets");
        fs::create_dir_all(root.join("data")).unwrap();
        fs::create_dir_all(root.join("src/terrain")).unwrap();
        fs::create_dir_all(assets_root.join("textures/compiled/granite")).unwrap();

        let catalogue = serde_json::json!({
            "schema_version": 4,
            "source_archive_sha256": "c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119",
            "target": {
                "minecraft_version": "1.19.2",
                "client_jar_sha1": "055b30d860ead928cba3849ba920c88b6950b654",
                "client_jar_sha256": "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db",
                "prismarine_blocks_sha256": "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f"
            },
            "entries": [{
                "block_id": "minecraft:granite",
                "canonical_source": "pinned_minecraft_1_19_2_block_index",
                "definition": {
                    "block_id": {"namespace": "minecraft", "path": "granite"},
                    "capabilities": {}
                },
                "canonical_state": {
                    "numeric_id": 1,
                    "default_state_id": 1,
                    "state_id_range": [1, 1],
                    "properties": {},
                    "default_properties": {},
                    "defaults_status": "decoded"
                },
                "material_handle": "granite",
                "source_pack_override": null,
                "source_pack_state": null
            }]
        });
        let catalogue_source = serde_json::to_vec(&catalogue).unwrap();
        fs::write(
            root.join("data/voxel_block_catalogue.json"),
            &catalogue_source,
        )
        .unwrap();
        fs::write(
            root.join("data/blocks.json"),
            br#"{"blocks":{"granite":{"albedo":"granite.png"}}}"#,
        )
        .unwrap();
        fs::write(
            assets_root.join("textures/compiled/granite/manifest.json"),
            br#"{"outputs":{"albedo":"granite.ktx2"}}"#,
        )
        .unwrap();
        fs::write(
            assets_root.join("textures/compiled/granite/granite.ktx2"),
            b"compiled-granite-fixture",
        )
        .unwrap();
        fs::write(
            root.join("src/terrain/voxel_mesh.rs"),
            GRANITE_RENDERER_FIXTURE_SOURCE,
        )
        .unwrap();

        (root, assets_root, catalogue_source)
    }

    #[test]
    fn indexed_reviewed_evidence_enforces_candidate_inputs_and_index_integrity() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let expectation =
            granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
                .expect("fixture inputs should produce current expectations");
        let catalogue: serde_json::Value = serde_json::from_slice(&catalogue_source).unwrap();
        let entry = &catalogue["entries"][0];
        let candidate_descriptor = serde_json::json!({
            "block_id": entry["block_id"],
            "canonical_source": entry["canonical_source"],
            "definition": entry["definition"],
            "canonical_state": entry["canonical_state"],
            "material_handle": entry["material_handle"],
            "source_pack_override": entry["source_pack_override"],
            "source_pack_state": entry["source_pack_state"]
        });
        let canonical_state_descriptor = entry["canonical_state"].clone();

        // Keep project, --data, and --assets roots deliberately independent. Runtime admission
        // must never infer one root from another.
        let fixture_name = root.file_name().unwrap().to_string_lossy();
        let data_root = root.with_file_name(format!("{fixture_name}-runtime-data"));
        let assets_root = root.with_file_name(format!("{fixture_name}-runtime-assets"));
        let evidence_directory = data_root.join("voxel_render_acceptance");
        let compiled_material_directory = assets_root.join("textures/compiled/granite");
        fs::create_dir_all(&evidence_directory).unwrap();
        fs::create_dir_all(&compiled_material_directory).unwrap();
        fs::copy(root.join("data/blocks.json"), data_root.join("blocks.json")).unwrap();
        fs::copy(
            root.join("assets/textures/compiled/granite/manifest.json"),
            compiled_material_directory.join("manifest.json"),
        )
        .unwrap();
        fs::copy(
            root.join("assets/textures/compiled/granite/granite.ktx2"),
            compiled_material_directory.join("granite.ktx2"),
        )
        .unwrap();
        let record_relative_path = "voxel_render_acceptance/minecraft_granite.json";

        let mut record = VoxelRenderAcceptanceEvidenceRecord {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_RECORD_SCHEMA_VERSION,
            status: VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission,
            candidate_block_id: expectation.candidate_block_id.clone(),
            canonical_state_keys: expectation.canonical_state_keys.clone(),
            fingerprints: expectation.fingerprints.clone(),
            renderer: expectation.renderer.clone(),
            adapter: VoxelRenderAcceptanceAdapter {
                name: "fixture-adapter".to_owned(),
                vendor: 1,
                device: 2,
                device_type: "DiscreteGpu".to_owned(),
                driver: "fixture".to_owned(),
                driver_info: "fixture".to_owned(),
                backend: "Vulkan".to_owned(),
            },
            pipeline: VoxelRenderAcceptancePipeline {
                visible_material_instances: 4,
                visible_prepared_materials: 4,
                visible_material_bind_groups: 4,
                ready_pipelines: 1,
                failed_pipelines: 0,
                queued_pipelines: 0,
                creating_pipelines: 0,
            },
            capture_receipt_blake3_256: "b".repeat(64),
            readbacks: expectation
                .renderer
                .views
                .iter()
                .map(|view| VoxelRenderAcceptanceEvidenceReadback {
                    view_id: view.view_id.clone(),
                    canonical_state_keys: expectation.canonical_state_keys.clone(),
                    candidate_crop: view.candidate_crop,
                    width: expectation.renderer.target_width,
                    height: expectation.renderer.target_height,
                    pixel_format: expectation.renderer.pixel_format.clone(),
                    byte_length: u64::from(expectation.renderer.target_width)
                        * u64::from(expectation.renderer.target_height)
                        * 4,
                    digest_algorithm: VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM.to_owned(),
                    digest_hex: "a".repeat(64),
                    covered_pixels: 576,
                    unique_colors: 9,
                    minimum_covered_pixels: expectation.renderer.minimum_covered_pixels,
                    minimum_unique_colors: expectation.renderer.minimum_unique_colors,
                })
                .collect(),
        };

        let persist = |record: &VoxelRenderAcceptanceEvidenceRecord| -> String {
            let bytes = serde_json::to_vec_pretty(record).unwrap();
            fs::write(data_root.join(record_relative_path), &bytes).unwrap();
            let digest = blake3_digest_hex(&bytes);
            let index = VoxelRenderAcceptanceEvidenceIndex {
                schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
                records: vec![VoxelRenderAcceptanceEvidenceIndexEntry {
                    candidate_block_id: record.candidate_block_id.clone(),
                    record_relative_path: record_relative_path.to_owned(),
                    record_blake3_256: digest.clone(),
                }],
            };
            fs::write(
                data_root.join(VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH),
                serde_json::to_vec_pretty(&index).unwrap(),
            )
            .unwrap();
            digest
        };

        let pinned_digest = persist(&record);
        let loaded = load_current_indexed_render_acceptance_evidence_record(
            &root,
            &data_root,
            &assets_root,
            "minecraft:granite",
            &pinned_digest,
            &candidate_descriptor,
            "granite",
            &expectation.fingerprints.model_dependency_closure_blake3_256,
            &canonical_state_descriptor,
        )
        .expect("reviewed indexed evidence should verify against current fixture inputs");
        assert_eq!(
            loaded.status,
            VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission
        );

        let mut property_record = record.clone();
        let mut property_descriptor = candidate_descriptor.clone();
        let property_state = serde_json::json!({
            "numeric_id": 1,
            "default_state_id": 1,
            "state_id_range": [1, 2],
            "properties": {
                "axis": {
                    "allowed_values": ["x", "y"]
                }
            },
            "default_properties": {
                "axis": "x"
            },
            "defaults_status": "decoded"
        });
        property_descriptor["canonical_state"] = property_state.clone();
        property_record.canonical_state_keys = vec![
            "minecraft:granite[axis=x]".to_owned(),
            "minecraft:granite[axis=y]".to_owned(),
        ];
        for readback in &mut property_record.readbacks {
            readback.canonical_state_keys = property_record.canonical_state_keys.clone();
        }
        property_record.fingerprints.catalogue_candidate_blake3_256 =
            fingerprint_serializable(&property_descriptor).unwrap();
        verify_current_render_acceptance_evidence_record(
            &property_record,
            &root,
            &data_root,
            &assets_root,
            "minecraft:granite",
            &property_descriptor,
            "granite",
            &expectation.fingerprints.model_dependency_closure_blake3_256,
            &property_state,
        )
        .expect("all unique axis states should satisfy the fixture's two-state domain");
        property_record.readbacks[0].canonical_state_keys.pop();
        let incomplete_view = verify_current_render_acceptance_evidence_record(
            &property_record,
            &root,
            &data_root,
            &assets_root,
            "minecraft:granite",
            &property_descriptor,
            "granite",
            &expectation.fingerprints.model_dependency_closure_blake3_256,
            &property_state,
        )
        .unwrap_err();
        assert!(incomplete_view.contains("differs from the current crop/renderer contract"));

        record.status = VoxelRenderAcceptanceEvidenceStatus::PendingReview;
        let pending_digest = persist(&record);
        let pending_error = load_current_indexed_render_acceptance_evidence_record(
            &root,
            &data_root,
            &assets_root,
            "minecraft:granite",
            &pending_digest,
            &candidate_descriptor,
            "granite",
            &expectation.fingerprints.model_dependency_closure_blake3_256,
            &canonical_state_descriptor,
        )
        .unwrap_err();
        assert!(pending_error.contains("pending independent review"));

        record.status = VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission;
        let reviewed_digest = persist(&record);
        fs::write(
            data_root.join("blocks.json"),
            br#"{"blocks":{"granite":{"albedo":"changed.png"}}}"#,
        )
        .unwrap();
        let stale_error = load_current_indexed_render_acceptance_evidence_record(
            &root,
            &data_root,
            &assets_root,
            "minecraft:granite",
            &reviewed_digest,
            &candidate_descriptor,
            "granite",
            &expectation.fingerprints.model_dependency_closure_blake3_256,
            &canonical_state_descriptor,
        )
        .unwrap_err();
        assert!(stale_error.contains("material definition"));

        let index_path = data_root.join(VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_RELATIVE_PATH);
        let read_index = || -> VoxelRenderAcceptanceEvidenceIndex {
            serde_json::from_slice(&fs::read(&index_path).unwrap()).unwrap()
        };
        let write_index = |index: &VoxelRenderAcceptanceEvidenceIndex| {
            fs::write(&index_path, serde_json::to_vec_pretty(index).unwrap()).unwrap();
        };
        let load_error = || {
            load_current_indexed_render_acceptance_evidence_record(
                &root,
                &data_root,
                &assets_root,
                "minecraft:granite",
                &reviewed_digest,
                &candidate_descriptor,
                "granite",
                &expectation.fingerprints.model_dependency_closure_blake3_256,
                &canonical_state_descriptor,
            )
            .unwrap_err()
        };

        let valid_entry = read_index().records[0].clone();

        let mut duplicate_index = read_index();
        duplicate_index.records.push(valid_entry.clone());
        write_index(&duplicate_index);
        assert!(load_error().contains("duplicate identities/paths"));

        let aliased_path_index = VoxelRenderAcceptanceEvidenceIndex {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
            records: vec![
                valid_entry.clone(),
                VoxelRenderAcceptanceEvidenceIndexEntry {
                    candidate_block_id: "minecraft:diorite".to_owned(),
                    ..valid_entry.clone()
                },
            ],
        };
        write_index(&aliased_path_index);
        assert!(load_error().contains("duplicate identities/paths"));

        let unsafe_index = VoxelRenderAcceptanceEvidenceIndex {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
            records: vec![VoxelRenderAcceptanceEvidenceIndexEntry {
                candidate_block_id: "minecraft:granite".to_owned(),
                record_relative_path: "voxel_render_acceptance/../outside.json".to_owned(),
                record_blake3_256: reviewed_digest.clone(),
            }],
        };
        write_index(&unsafe_index);
        assert!(load_error().contains("non-normal component"));

        let wrong_candidate_index = VoxelRenderAcceptanceEvidenceIndex {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
            records: vec![VoxelRenderAcceptanceEvidenceIndexEntry {
                candidate_block_id: "minecraft:diorite".to_owned(),
                record_relative_path: record_relative_path.to_owned(),
                record_blake3_256: reviewed_digest.clone(),
            }],
        };
        write_index(&wrong_candidate_index);
        assert!(load_error().contains("no reviewed render acceptance evidence index entry"));

        let wrong_digest_index = VoxelRenderAcceptanceEvidenceIndex {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION,
            records: vec![VoxelRenderAcceptanceEvidenceIndexEntry {
                record_blake3_256: "c".repeat(64),
                ..valid_entry.clone()
            }],
        };
        write_index(&wrong_digest_index);
        assert!(load_error().contains("differs from catalogue-pinned digest"));

        let unsupported_schema_index = VoxelRenderAcceptanceEvidenceIndex {
            schema_version: VOXEL_RENDER_ACCEPTANCE_EVIDENCE_INDEX_SCHEMA_VERSION + 1,
            records: Vec::new(),
        };
        write_index(&unsupported_schema_index);
        assert!(load_error().contains("unsupported render acceptance evidence index schema"));

        let restored_digest = persist(&record);
        assert_eq!(restored_digest, reviewed_digest);
        let record_path = data_root.join(record_relative_path);
        let mut tampered_record_bytes = fs::read(&record_path).unwrap();
        tampered_record_bytes.push(b' ');
        fs::write(&record_path, tampered_record_bytes).unwrap();
        assert!(load_error().contains("differ from catalogue-pinned digest"));
    }

    #[test]
    fn blake3_receipt_digest_uses_the_standard_256_bit_empty_vector() {
        assert_eq!(
            blake3_digest_hex(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn serializable_fingerprints_are_deterministic_for_ordered_maps() {
        let first = BTreeMap::from([("albedo", "a"), ("normal", "n"), ("specular", "s")]);
        let second = BTreeMap::from([("specular", "s"), ("normal", "n"), ("albedo", "a")]);
        assert_eq!(
            fingerprint_serializable(&first).unwrap(),
            fingerprint_serializable(&second).unwrap()
        );
    }

    #[test]
    fn render_evidence_paths_reject_traversal_absolute_and_dot_components() {
        let root = std::env::temp_dir();
        assert!(resolve_safe_relative_artifact(&root, "../outside.rgba").is_err());
        assert!(resolve_safe_relative_artifact(&root, "./receipt.json").is_err());
        assert!(resolve_safe_relative_artifact(&root, root.to_string_lossy().as_ref()).is_err());
    }

    #[test]
    fn render_evidence_paths_resolve_only_existing_regular_files_under_root() {
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
        };

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "voxel-render-evidence-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("readbacks")).unwrap();
        let artifact = root.join("readbacks").join("oblique.rgba");
        fs::write(&artifact, [1_u8, 2, 3, 4]).unwrap();

        let resolved = resolve_safe_relative_artifact(&root, "readbacks/oblique.rgba").unwrap();
        assert_eq!(resolved, fs::canonicalize(&artifact).unwrap());
        assert!(resolve_safe_relative_artifact(&root, "readbacks/missing.rgba").is_err());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn current_granite_receipt_loader_recomputes_live_fingerprints_and_readback_metrics() {
        use std::{collections::BTreeSet, fs};

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let expectation =
            granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
                .expect("fixture inputs should produce current expectations");
        let evidence_root = root.join("target/voxel-render-acceptance/minecraft_granite");
        fs::create_dir_all(&evidence_root).unwrap();
        let mut readbacks = Vec::new();

        for view in &expectation.renderer.views {
            let mut pixels = vec![0_u8; (512 * 512 * 4) as usize];
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.copy_from_slice(&[0, 0, 0, 255]);
            }
            let [crop_x, crop_y, crop_width, crop_height] = view.candidate_crop;
            let mut colors = BTreeSet::new();
            let mut covered_pixels = 0_u64;
            for y in crop_y..crop_y + crop_height {
                for x in crop_x..crop_x + crop_width {
                    let color = ((x - crop_x + y - crop_y) % 9) as u8 + 1;
                    let pixel = [color, 20, 30, 255];
                    let offset = ((y as usize * 512) + x as usize) * 4;
                    pixels[offset..offset + 4].copy_from_slice(&pixel);
                    colors.insert(pixel);
                    covered_pixels += 1;
                }
            }
            let filename = format!("{}.rgba", view.view_id);
            let relative_path =
                format!("target/voxel-render-acceptance/minecraft_granite/{filename}");
            fs::write(evidence_root.join(&filename), &pixels).unwrap();
            readbacks.push(VoxelRenderAcceptanceReadback {
                view_id: view.view_id.clone(),
                relative_path,
                width: 512,
                height: 512,
                pixel_format: "Rgba8UnormSrgb".to_owned(),
                byte_length: pixels.len() as u64,
                digest_algorithm: VOXEL_RENDER_ACCEPTANCE_DIGEST_ALGORITHM.to_owned(),
                digest_hex: blake3_digest_hex(&pixels),
                covered_pixels,
                unique_colors: colors.len() as u64,
                minimum_covered_pixels: 101,
                minimum_unique_colors: 9,
            });
        }

        let receipt = VoxelRenderAcceptanceReceipt {
            schema_version: VOXEL_RENDER_ACCEPTANCE_RECEIPT_SCHEMA_VERSION,
            result: "passed".to_owned(),
            candidate_block_id: expectation.candidate_block_id.clone(),
            canonical_state_keys: expectation.canonical_state_keys.clone(),
            fingerprints: expectation.fingerprints.clone(),
            renderer: expectation.renderer.clone(),
            adapter: VoxelRenderAcceptanceAdapter {
                name: "test-adapter".to_owned(),
                vendor: 0,
                device: 0,
                device_type: "Cpu".to_owned(),
                driver: "fixture".to_owned(),
                driver_info: "fixture".to_owned(),
                backend: "Vulkan".to_owned(),
            },
            pipeline: VoxelRenderAcceptancePipeline {
                visible_material_instances: 4,
                visible_prepared_materials: 4,
                visible_material_bind_groups: 4,
                ready_pipelines: 1,
                failed_pipelines: 0,
                queued_pipelines: 0,
                creating_pipelines: 0,
            },
            readbacks,
        };
        fs::write(
            evidence_root.join("receipt.json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();

        let receipt_relative_path = "target/voxel-render-acceptance/minecraft_granite/receipt.json";
        let loaded = load_current_granite_render_acceptance_receipt(
            &root,
            &assets_root,
            receipt_relative_path,
            &catalogue_source,
        )
        .expect("a matching receipt and measured crop bytes should verify");
        assert_eq!(loaded, receipt);

        let mut evidence_record = build_current_granite_render_acceptance_evidence_record(
            &root,
            &assets_root,
            receipt_relative_path,
            &catalogue_source,
        )
        .expect("a stable evidence summary should build only from a verified capture receipt");
        assert_eq!(
            evidence_record.status,
            VoxelRenderAcceptanceEvidenceStatus::PendingReview
        );
        assert!(
            verify_current_granite_render_acceptance_evidence_record(
                &evidence_record,
                &root,
                &assets_root,
                &catalogue_source,
            )
            .unwrap_err()
            .contains("pending independent review")
        );
        evidence_record.status = VoxelRenderAcceptanceEvidenceStatus::ReviewedForAdmission;
        verify_current_granite_render_acceptance_evidence_record(
            &evidence_record,
            &root,
            &assets_root,
            &catalogue_source,
        )
        .expect("reviewed evidence summary should match current project inputs");
        let promoted_record_relative_path = "data/voxel_render_acceptance/minecraft_granite.json";
        let promoted_record_path = root.join(promoted_record_relative_path);
        fs::create_dir_all(promoted_record_path.parent().unwrap()).unwrap();
        fs::write(
            &promoted_record_path,
            serde_json::to_vec_pretty(&evidence_record).unwrap(),
        )
        .unwrap();

        // The stable summary must remain loadable without shipping temporary GPU pixel dumps.
        for readback in &receipt.readbacks {
            fs::remove_file(root.join(&readback.relative_path)).unwrap();
        }
        fs::remove_file(root.join(receipt_relative_path)).unwrap();
        let promoted = load_current_granite_render_acceptance_evidence_record(
            &root,
            &assets_root,
            promoted_record_relative_path,
            &catalogue_source,
        )
        .expect("promoted evidence should validate current inputs without raw readback files");
        assert_eq!(promoted, evidence_record);

        fs::write(
            root.join("data/blocks.json"),
            br#"{"blocks":{"granite":{"albedo":"changed-after-capture.png"}}}"#,
        )
        .unwrap();
        assert!(
            load_current_granite_render_acceptance_evidence_record(
                &root,
                &assets_root,
                promoted_record_relative_path,
                &catalogue_source,
            )
            .unwrap_err()
            .contains("fingerprints or renderer contract are stale")
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_expectation_granite_matches_the_legacy_compatibility_api() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let generic = candidate_render_acceptance_expectation(
            &root,
            &assets_root,
            &catalogue_source,
            "minecraft:granite",
        )
        .expect("the audited Granite profile must resolve through the generic API");
        let legacy = granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
            .expect("the Granite compatibility API must delegate successfully");
        assert_eq!(generic, legacy);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_expectation_rejects_unprofiled_coarse_dirt_and_noncanonical_ids() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let mut catalogue: serde_json::Value =
            serde_json::from_slice(&catalogue_source).unwrap();
        let mut coarse_dirt_row = catalogue["entries"][0].clone();
        coarse_dirt_row["block_id"] = serde_json::json!("minecraft:coarse_dirt");
        coarse_dirt_row["definition"]["block_id"] =
            serde_json::json!({"namespace": "minecraft", "path": "coarse_dirt"});
        coarse_dirt_row["material_handle"] = serde_json::json!("coarse_dirt");
        catalogue["entries"].as_array_mut().unwrap().push(coarse_dirt_row);
        let catalogue_source = serde_json::to_vec(&catalogue).unwrap();
        fs::write(root.join("data/voxel_block_catalogue.json"), &catalogue_source).unwrap();

        let coarse_dirt = candidate_render_acceptance_expectation(
            &root,
            &assets_root,
            &catalogue_source,
            "minecraft:coarse_dirt",
        )
        .unwrap_err();
        assert!(coarse_dirt.contains("no audited source-model/renderer profile"));
        assert!(
            candidate_render_acceptance_expectation(
                &root,
                &assets_root,
                &catalogue_source,
                "Minecraft:Granite",
            )
            .unwrap_err()
            .contains("not canonical")
        );
        assert!(candidate_render_acceptance_expectation(
            &root,
            &assets_root,
            &catalogue_source,
            "minecraft:../granite",
        )
        .is_err());

        let mismatched_bytes = [catalogue_source.as_slice(), b" "].concat();
        assert!(
            candidate_render_acceptance_expectation(
                &root,
                &assets_root,
                &mismatched_bytes,
                "minecraft:granite",
            )
            .unwrap_err()
            .contains("supplied voxel catalogue bytes differ")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_expectation_rejects_definition_identity_mismatch_and_missing_material() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let mut wrong_definition: serde_json::Value =
            serde_json::from_slice(&catalogue_source).unwrap();
        wrong_definition["entries"][0]["definition"]["block_id"] =
            serde_json::json!({"namespace": "minecraft", "path": "dirt"});
        let wrong_definition = serde_json::to_vec(&wrong_definition).unwrap();
        fs::write(root.join("data/voxel_block_catalogue.json"), &wrong_definition).unwrap();
        assert!(
            candidate_render_acceptance_expectation(
                &root,
                &assets_root,
                &wrong_definition,
                "minecraft:granite",
            )
            .unwrap_err()
            .contains("definition identity does not match")
        );

        let mut missing_material: serde_json::Value =
            serde_json::from_slice(&catalogue_source).unwrap();
        missing_material["entries"][0]["material_handle"] = serde_json::Value::Null;
        let missing_material = serde_json::to_vec(&missing_material).unwrap();
        fs::write(root.join("data/voxel_block_catalogue.json"), &missing_material).unwrap();
        assert!(
            candidate_render_acceptance_expectation(
                &root,
                &assets_root,
                &missing_material,
                "minecraft:granite",
            )
            .unwrap_err()
            .contains("project granite material handle")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_expectation_rejects_duplicate_profiled_candidate_rows() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let mut duplicate_catalogue: serde_json::Value =
            serde_json::from_slice(&catalogue_source).unwrap();
        let duplicate_entry = duplicate_catalogue["entries"][0].clone();
        duplicate_catalogue["entries"]
            .as_array_mut()
            .unwrap()
            .push(duplicate_entry);
        let duplicate_catalogue = serde_json::to_vec(&duplicate_catalogue).unwrap();
        fs::write(
            root.join("data/voxel_block_catalogue.json"),
            &duplicate_catalogue,
        )
        .unwrap();
        assert!(
            candidate_render_acceptance_expectation(
                &root,
                &assets_root,
                &duplicate_catalogue,
                "minecraft:granite",
            )
            .unwrap_err()
            .contains("duplicate minecraft:granite")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_expectation_rejects_non_null_source_pack_override_and_state() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        for (field, value) in [
            (
                "source_pack_override",
                serde_json::json!({"source": "owner-pack", "resource": "test:block/granite"}),
            ),
            (
                "source_pack_state",
                serde_json::json!({"properties": {"axis": "x"}}),
            ),
        ] {
            let mut catalogue: serde_json::Value =
                serde_json::from_slice(&catalogue_source).unwrap();
            catalogue["entries"][0][field] = value;
            let changed = serde_json::to_vec(&catalogue).unwrap();
            fs::write(root.join("data/voxel_block_catalogue.json"), &changed).unwrap();
            assert!(
                candidate_render_acceptance_expectation(
                    &root,
                    &assets_root,
                    &changed,
                    "minecraft:granite",
                )
                .unwrap_err()
                .contains("expects the vanilla model"),
                "non-null {field} must block the Granite-only profile"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn granite_expectation_uses_current_catalogue_material_outputs_and_test_source() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let first = granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
            .expect("complete Granite inputs should produce an expectation");
        assert_eq!(first.candidate_block_id, "minecraft:granite");
        assert_eq!(
            first.canonical_state_keys,
            vec!["minecraft:granite".to_owned()]
        );
        assert_eq!(first.renderer.views.len(), 2);
        assert_eq!(first.renderer.views[0].candidate_crop, [324, 244, 24, 24]);
        assert_eq!(
            first.fingerprints.compiled_outputs_blake3_256["granite.ktx2"],
            blake3_digest_hex(b"compiled-granite-fixture")
        );
        assert_eq!(
            first.renderer.test_source_blake3_256,
            blake3_digest_hex(GRANITE_RENDERER_FIXTURE_SOURCE)
        );

        fs::write(
            root.join("data/blocks.json"),
            br#"{"blocks":{"granite":{"albedo":"updated-granite.png"}}}"#,
        )
        .unwrap();
        let changed = granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
            .expect("updated live material input should still produce an expectation");
        assert_ne!(
            first.fingerprints.material_definition_blake3_256,
            changed.fingerprints.material_definition_blake3_256
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn granite_expectation_normalizes_omitted_optional_source_fields_to_null() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let explicit =
            granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
                .expect("explicit null source overrides must produce an expectation");

        let mut catalogue: serde_json::Value = serde_json::from_slice(&catalogue_source).unwrap();
        let entry = catalogue["entries"][0]
            .as_object_mut()
            .expect("Granite fixture entry must be an object");
        entry.remove("source_pack_override");
        entry.remove("source_pack_state");
        let omitted_source_fields = serde_json::to_vec(&catalogue).unwrap();
        fs::write(
            root.join("data/voxel_block_catalogue.json"),
            &omitted_source_fields,
        )
        .unwrap();

        let omitted =
            granite_render_acceptance_expectation(&root, &assets_root, &omitted_source_fields)
                .expect(
                    "omitted Option fields must retain the same None semantics as explicit null",
                );
        assert_eq!(
            explicit.fingerprints.catalogue_candidate_blake3_256,
            omitted.fingerprints.catalogue_candidate_blake3_256,
            "candidate fingerprints must normalize both forms to null"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn granite_expectation_rejects_unsupported_states_and_duplicate_candidates() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        let mut catalogue: serde_json::Value = serde_json::from_slice(&catalogue_source).unwrap();
        catalogue["entries"][0]["canonical_state"]["properties"]["axis"] =
            serde_json::json!({"allowed_values": ["x", "y", "z"]});
        let stateful_catalogue = serde_json::to_vec(&catalogue).unwrap();
        fs::write(
            root.join("data/voxel_block_catalogue.json"),
            &stateful_catalogue,
        )
        .unwrap();
        assert!(
            granite_render_acceptance_expectation(&root, &assets_root, &stateful_catalogue)
                .unwrap_err()
                .contains("property-free")
        );

        let mut duplicate_catalogue: serde_json::Value =
            serde_json::from_slice(&catalogue_source).unwrap();
        let duplicate_entry = duplicate_catalogue["entries"][0].clone();
        duplicate_catalogue["entries"]
            .as_array_mut()
            .unwrap()
            .push(duplicate_entry);
        let duplicate_catalogue = serde_json::to_vec(&duplicate_catalogue).unwrap();
        fs::write(
            root.join("data/voxel_block_catalogue.json"),
            &duplicate_catalogue,
        )
        .unwrap();
        assert!(
            granite_render_acceptance_expectation(&root, &assets_root, &duplicate_catalogue)
                .unwrap_err()
                .contains("duplicate minecraft:granite")
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn granite_expectation_rejects_traversing_compiled_output_paths() {
        use std::fs;

        let (root, assets_root, catalogue_source) = write_granite_expectation_fixture();
        fs::write(
            assets_root.join("textures/compiled/granite/manifest.json"),
            br#"{"outputs":{"albedo":"../granite.ktx2"}}"#,
        )
        .unwrap();
        assert!(
            granite_render_acceptance_expectation(&root, &assets_root, &catalogue_source)
                .unwrap_err()
                .contains("not a simple file name")
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn receipt_digest_validation_rejects_non_256_bit_values() {
        assert!(validate_digest_hex("abc", "fixture").is_err());
        assert!(
            validate_digest_hex(
                "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
                "fixture"
            )
            .is_ok()
        );
    }
}
