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

The source models have 47/26 elements with arbitrary element rotations and per-face texture/UV references. Poppy's unresolved #missing references are preserved and reported, not silently substituted or removed. Importing these files does not make the current crossed-plane renderer source-faithful; a compatible model importer/mesher and separate admission review remain required.

## Dry-run-first import

Run from a Windows PowerShell or terminal in the 25124 checkout. Replace the texture-root placeholder with the already-existing local directory; do not create a new replacement directory.

    node scripts/install-private-vegetation-assets.mjs --archive "C:/Users/sfesg/Downloads/NexusMods/miejojo1024 v1.16/assets.zip" --source-texture-root "<EXISTING OWNER TEXTURE DIRECTORY>" --project-root "."

The default is dry-run only. It verifies the archive SHA-256, validates both source model JSON files and all eight alpha-bearing PNG dependencies, checks local-vs-archive equality, and reports every planned source-to-destination mapping. It writes nothing.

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
- The script does not yet parse Minecraft model JSON into VoxelTerrain runtime geometry. Source-faithful rendering still requires support for per-element transforms, element bounds, face UV rectangles/rotation, face-to-texture-variable binding and the Poppy unresolved references.
- The existing procedural flower readback is not source-art acceptance.
- Dandelion/Poppy remain unresolved and absent from the canonical runtime registry and generation path until model, material, visual, collision, selection, interaction and world-surface gates pass.
