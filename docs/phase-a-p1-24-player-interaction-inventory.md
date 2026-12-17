# Phase A P1-24 — Player item/tool inventory substrate

## 1. Scope and current disposition

This continuation adds the canonical item-identity/inventory substrate, a pinned deterministic loot subset and a held-button mining path to the production interaction handler. It does not claim full Minecraft survival semantics: catalogue admission remains zero, so the handler refuses all unadmitted candidates; Fortune/Unbreaking effects, random/bonus loot, NBT/container/contextual tables, world-item overflow entities, item-backed placement/consumption and a full inventory UI remain open.

The voxel item inventory is deliberately independent from the existing legacy `BlockWorld` material-mass ledger. The old `block_inventory: BTreeMap<String, f64>` remains unmodified and is still preserved by the existing fail-closed legacy save path.

## 2. Pinned item source and generated catalogue

`data/voxel_item_catalogue.json` contains 1,152 Minecraft 1.19.2 item definitions. It was generated from the versioned PrismarineJS minecraft-data 1.19.2 records:

| Source | Git blob SHA-1 |
|---|---|
| `data/pc/1.19.2/items.json` | `6a535ac8736674d0d132d5042dd0ab8408bb491a` |
| `data/pc/1.19.2/materials.json` | `409d30e4cdeafb0d995b8cc0b396ef0de62239b2` |
| `data/pc/1.19.2/enchantments.json` | `478207bcedc17282e557355a715180974678bdb8` |

`scripts/build_voxel_item_catalogue.mjs` regenerates the manifest from the ignored `target/voxel-catalogue-reference/prismarine/data/pc/1.19.2/` source cache, verifies each Git blob SHA-1 and supports `--check` byte comparison. The runtime loader pins all three blob fingerprints, the repository and source paths, the target version and the generated manifest's exact raw-byte FNV fingerprint. The generated manifest has 1,152 unique numeric evidence IDs and 1,152 unique namespaced identities, 121 material-specific mining-speed entries across 31 item records, and 39 pinned enchantment definitions with numeric reconciliation ID, max level, category and exclusion metadata. Both source blob hashes are validated at runtime. Numeric IDs remain source-reconciliation keys only; inventory and mining code use `NamespacedId` values.

The data parser bridges the JSON's string IDs (`minecraft:stone`) through an explicit wire type to the shared `NamespacedId` object. It does not change the shared block-state serialization contract. A mismatched source blob, target version, duplicate identity, missing repair item, invalid stack size, invalid durability or invalid speed fails registry construction.

## 3. Mining semantic crosswalk

`VoxelItemRegistry::resolve_block_mining_properties` validates the source `BlockMiningProperties` and resolves:

- numeric harvest-tool keys to namespaced item IDs, retaining only source entries marked `true` as harvest-eligible while verifying every key exists;
- numeric drop-item IDs to namespaced item IDs, refusing unknown IDs and the AIR sentinel;
- mining speed from the exact source material key, with the neutral 1.0 fallback when that source material has no speed override.

The adapter preserves source values and does not assume that any pickaxe is suitable or that a block drops itself. It distinguishes `None` harvest-tool metadata from an explicit empty tool set. A separate official-client loot catalogue now contains all 869 block loot tables from the pinned Minecraft 1.19.2 client JAR. The deterministic supported subset is 745 tables; 124 tables are explicitly blocked because they require unsupported randomness, Fortune, unsupported conditions, NBT/container or other evaluation context. The evaluator handles the admitted subset only, resolves output IDs through the namespaced item registry and refuses a blocked/unknown table. For example, stone without Silk Touch resolves to cobblestone, granite/dirt resolve to their specified single item, and glass without Silk Touch produces no item. Numeric drop IDs remain a whitelist cross-check, not a substitute for loot tables.

## 4. Runtime inventory contract

`VoxelInventory` is a separate Bevy resource with 36 slots by default and a 9-slot hotbar. It validates:

- canonical namespaced IDs and item existence;
- non-zero stack counts within each item's maximum stack size;
- durable item damage strictly below its maximum;
- zero damage for non-durable items;
- a bounded slot array and in-range hotbar selection.

Insertion fills matching stacks in deterministic slot order, then empty slots, and returns any remainder. Removal preflights total available count before mutating, so an insufficient removal cannot partially consume stacks. Selected durable-item damage clears a stack when maximum durability is reached. AIR is not an item stack and cannot be inserted. Unknown or malformed item records fail closed.

The terrain Update handler reads the selected namespaced item stack from the 9-slot inventory hotbar, uses the exact source material speed and harvest-tool eligibility, and pins a mining session to world/revision/owner epoch/chunk revision/block state/selected stack, including damage and enchantments. Number keys select both the current creative block slot and the matching item hotbar slot. The current creative-style block hotbar remains separate because item-to-placeable-block mappings and item consumption transactions have not yet been reconciled. The item stack save payload now carries a default-empty enchantment list. Enchantments are applied through a staged inventory-slot operation that requires a single-item stack and validates source category/level/exclusions; deterministic Silk Touch can participate in loot predicates and select the official glass/stone alternatives. Fortune bonus-roll RNG and Unbreaking durability probability remain unsupported.

## 5. Persistence and world switching

World state remains format 9. A separately versioned `voxel_inventory_schema_version=2` field and `voxel_inventory` payload were added to `WorldStateFile`; schema-1 inventory payloads remain readable, and absent fields deserialize to the default empty 36-slot inventory. The item payload contains namespaced item IDs, counts, durability and namespaced enchantment IDs/levels; it does not contain Prismarine numeric IDs.

The startup save loader validates the inventory against the pinned item catalogue. The terrain runtime loads the project item catalogue, restores inventory from the active `WorldStateFile`, validates it, and refreshes it when the world-state resource changes. If source/registry validation fails, saved inventory contents are copied but marked unavailable for gameplay rather than discarded.

F5 takes a separate `VoxelInventory` resource snapshot, writes schema 2 and preserves the existing XYZ edit overlay and legacy XZ mass inventory independently. The F5 path performs an item registry/inventory preflight before the atomic save. Schema-1 inventory payloads are accepted; old schema-1 stacks missing the new `enchantments` field deserialize to an empty list. The original legacy preservation rules were not weakened.

## 6. Regression source added

Inline tests in `src/voxel/item.rs` cover pinned source ID resolution, blob-fingerprint rejection, exact material speed tags, false/true harvest-tool handling, `None` versus explicit-empty harvest requirements, numeric block mining crosswalk, deterministic insertion/remainder, all-or-nothing removal, durability breakage and malformed item/inventory rejection. `src/voxel/loot.rs` covers raw-manifest drift, fixed block drops, stone alternatives, Silk-Touch-only glass, and fail-closed blocked/unknown tables. `src/voxel/mining.rs` covers hardness/tool/harvest progress, target/tool identity reset, bounded hitches, invalid/unbreakable inputs, zero hardness and cancellation.

`src/persistence/state.rs` adds a legacy-save case where the new inventory fields are absent; it asserts that inventory defaults empty and legacy mass inventory/XYZ edits remain intact. `src/persistence/mod.rs` extends the F5 source test to round-trip a namespaced stone stack and asserts the independent schema version. The F5 item persistence fixture now includes a Silk Touch diamond pickaxe and asserts its enchantment ID/level survives the save snapshot; a separate schema-1 migration fixture asserts missing stack enchantments default empty. These cases remain authored in source; Gherkin and matrix rows VOXEL-038 through VOXEL-041 cover item mapping, inventory persistence, the pinned loot subset and held mining.

**No Rust test, build, rustfmt, benchmark, GPU/render, app startup, physics, save, restore or restart operation was executed.** All new tests remain authored/unexecuted.

## 7. Remaining P1-24 work

1. The held-button mining session is now source-wired with target/tool/world/owner/chunk identity, cancellation, hardness/tool/harvest progress and bounded deltas. Compile/test and foreground gameplay acceptance remain open; survival mining intentionally remains disabled for catalogue entries not admitted.
2. Selected item hotbar use, source tool eligibility, exact material speed and durable-tool damage staging are source-wired. Persisted enchantment IDs/levels and item-category/exclusion validation are source-wired; deterministic Silk Touch predicates are supported. Fortune bonus-roll RNG and Unbreaking durability probability remain blocked.
3. The pinned loot generator/evaluator now handles the deterministic 745-table subset and blocks 124 unsupported tables. Deterministic Silk Touch match-tool predicates are now supported from persisted item enchantments. Extend only with source-verified RNG, Fortune, contextual predicates and function semantics; never reinterpret blocked tables approximately.
4. Drops and tool damage are staged in a copied inventory before owner break; insufficient capacity rejects the break without changing the block. Real world item entities or another accepted overflow policy remain necessary for a playable full-inventory scenario.
5. Establish item-to-block placement mappings from pinned source evidence. Keep the current block creative hotbar as a separate path until mapping and consumption transactions are implemented.
6. Add production HUD/inventory UI and cross-system tests for current target, owner/ledger transaction, inventory change, drop overflow, world switch and F5 persistence.
7. Item/loot/mining tests, compilation and foreground acceptance remain unexecuted under the current protected-validation restriction.

Phase A remains open; Phase B stays deferred.
