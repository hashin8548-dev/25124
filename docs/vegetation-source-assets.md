# Private vegetation source assets

## Ownership and distribution boundary

The owner confirmed on 2026-12-03 that the MIEJOJO texture archive contains their original, unreleased works and authorized internal integration in 25124. The archive is kept read-only. Extraction and compilation are allowed for internal use; the source and all derivative artwork must remain private and unreleased.

The game repository is public. Do not commit, push, package or publish source images, imported model JSON or compiled derivatives. The exact flower model and texture destinations listed below are Git-ignored. The importer itself is ordinary public tooling and contains no embedded artwork.

## Last recorded source identity

The Orpheus project records the archive at:

C:/Users/sfesg/Downloads/NexusMods/miejojo1024 v1.16/assets.zip

Last recorded size: 718,340,234 bytes.

Last recorded SHA-256: C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119.

This is a historical locator/fingerprint, not a fresh filesystem check. The connected workstation must be online before the source archive or the pre-existing local owner texture directory can be revalidated. Do not invent or substitute a path for that local directory.

## Exact source files used by the first flower import

Models copied byte-for-byte from the source ZIP:

- assets/models/block/dandelion.json
- assets/models/block/poppy.json

The expected flower albedo dependency family, first searched in the supplied local texture directory, is:

- dandelion.png
- dandelion2.png
- dandelionstem.png
- dandelionleave1.png
- dandelionleave2.png
- grass.png
- poppy.png
- poppyleave.png

If an exact local texture copy and the exact archive member both exist, their SHA-256 digests must match. If the local file is absent, the importer may use the exact archive member. Missing files fail closed. No similarly named or mushroom-block substitutions are permitted.

The pinned audit expects Dandelion to contain 47 elements / 282 face entries and Poppy 26 elements / 156 face entries; every element has at least one zero-thickness axis. Poppy has 16 face entries referencing the unresolved #missing variable, each with a degenerate UV rectangle. The importer enforces these structural counts before it will produce an install plan. Its private manifest records each element's bounds, zero-thickness axes, rotation/rescale, each face's texture token, UV rectangle/rotation, cullface/tint index, and geometry/UV degeneracy. The model parent identifier is recorded but parent-model resolution is not performed by this tool. Poppy's unresolved references are preserved and reported, not silently substituted or removed. Importing these files does not make the current crossed-plane renderer source-faithful; a compatible model importer/mesher and separate admission review remain required.

## Dry-run-first import

Run from a Windows PowerShell or terminal in the 25124 checkout. Replace the texture-root placeholder with the already-existing local directory; do not create a new replacement directory.

    node scripts/install-private-vegetation-assets.mjs --archive "C:/Users/sfesg/Downloads/NexusMods/miejojo1024 v1.16/assets.zip" --source-texture-root "<EXISTING OWNER TEXTURE DIRECTORY>" --project-root "."

The default is dry-run only. It verifies the archive SHA-256, validates both source model JSON files against the audited element/face counts, validates the eight alpha-bearing PNG signature/IHDR/alpha metadata, checks local-vs-archive equality, and reports every planned source-to-destination mapping. It writes nothing.

After reviewing the planned mappings, install locally:

    node scripts/install-private-vegetation-assets.mjs --archive "C:/Users/sfesg/Downloads/NexusMods/miejojo1024 v1.16/assets.zip" --source-texture-root "<EXISTING OWNER TEXTURE DIRECTORY>" --project-root "." --apply

Only use --force after reviewing an existing destination conflict. The script validates every source and destination before writing any asset. It writes:
- models to assets/models/block/;
- textures to assets/textures/block/;
- a private provenance manifest to imported_assets/vegetation/source-asset-manifest.json.

The model and flower texture destinations are explicitly ignored in .gitignore; imported_assets/ is already ignored. Verify with git status --short --ignored that imported images and models remain ignored and untracked. Never stage them.

## Current limitations

- The importer has not been executed against the real archive in this session; ACER is offline.
- The script does not change the source archive and does not upload assets.
- The target now has a typed parser, bounded parent resolver, ordered resource-pack filesystem loader, CPU face-geometry expander and deterministic per-albedo material batches in `src/voxel/minecraft_model.rs` and `src/voxel/minecraft_model_geometry.rs`. The parser preserves model-space coordinates (including valid out-of-range values in [-16,32] and zero-thickness planes), element axis/angle/origin/rescale and shade, per-face texture token/UV/rotation/cullface/tint metadata, and the raw difference between an omitted `elements` field and `elements: []`; it rejects null element lists, out-of-range or inverted coordinates and non-finite values, while allowing face-less elements without inventing geometry. The resolver caps parent chains at 64, defaults unqualified parent IDs to `minecraft`, rejects missing models/cycles/depth overflow, and merges texture aliases parent-to-child. Geometry inheritance follows the model-baker fallback: an empty child element list inherits parent elements; a non-empty child list replaces them. CPU expansion emits four ordered vertices for each declared face, applies model element rotation/rescale and source UV rules, preserves coordinates without clamping, and retains unresolved texture-variable results with each face. Material batching groups all quads by canonical `NamespacedId` in deterministic order and rejects a model as a whole if any face has an unresolved or invalid texture resource.

`MinecraftResourcePackStack` accepts explicitly ordered standard `assets/<namespace>/...` roots or explicitly named namespace-content roots, maps model IDs to `models/<path>.json` and texture IDs to `textures/<path>.png`, resolves the first matching resource by configured priority, and rejects malformed high-priority models rather than falling through. It canonicalizes roots/resources, enforces namespace/path containment, rejects symlink escapes and non-regular model files, caps roots at 32 and model JSON at 4 MiB. Model reads now consume at most the configured limit plus one byte, so a file that grows after the metadata check cannot bypass the memory/read bound; invalid UTF-8 is rejected. Texture resolution is path-only: PNG decoding, color-space interpretation and GPU handles are not implemented. Resource-loader tests cover priority, parent loading, explicit namespace roots, namespace isolation, missing files, malformed-priority no-fallback, traversal, symlink escape, oversized documents, root count and texture path resolution. Bounded-reader tests cover exact-limit acceptance, over-limit rejection and invalid UTF-8. Exact-head Actions run for the current code commit is tracked separately; until it completes, these new regressions are not considered CI-validated.

This remains disconnected from texture/image handles, block-state orientation and production chunk-mesh generation. The owner's real models and textures remain uninspected because ACER is offline.
- The existing procedural flower readback is not source-art acceptance.
- Dandelion/Poppy remain unresolved and absent from the canonical runtime registry and generation path until model, material, visual, collision, selection, interaction and world-surface gates pass.
