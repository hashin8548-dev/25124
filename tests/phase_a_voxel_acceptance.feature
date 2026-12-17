


Feature: Phase A canonical editable voxel world acceptance
  The source-compatible world unit is one metre cubed at absolute integer XYZ.
  This is a Gherkin acceptance specification only; no runner/dependency is configured.
  Tags classify proposed source/manual acceptance, not execution. No scenario has run.
  Private Bevy/F5 paths require the named manual gate or a later approved public harness.
  All save scenarios use copied temporary fixtures and never the user's original world.

  Background:
    Given a test world has explicit dimension bounds [-64, 192)
    And the candidate Granite definition has passed catalogue admission and official-model render acceptance (future prerequisite; currently unresolved) (future prerequisite; currently unresolved)
    And all fixture world IDs and save paths are unique to this test run

  @source_contract @not_executed
  Scenario: Canonical occupancy is a full three-dimensional block grid
    Given one registered Granite state and AIR
    When I write block states at distinct absolute XYZ cells including different vertical sections
    Then each state round-trips at exactly its own XYZ coordinate
    And every unmodified position reads as AIR
    And no heightfield or palette index is used as semantic identity

  @source_contract @not_executed
  Scenario: The source-chunk seam at X=15/16 is owned exactly once on each side
    Given one 128 metre region containing 64 owned 16 metre source chunks
    When I address the cells at X=15 and X=16 with the same Y and Z
    Then X=15 resolves to local X=15 in source chunk 0
    And X=16 resolves to local X=0 in source chunk 1
    And both chunks belong to the same owning region

  @source_contract @not_executed
  Scenario: The region seam at X=127/128 has one owning region per chunk
    Given adjacent 128 metre regions with aligned source-chunk origins 0 and 8
    When I address the cells at X=127 and X=128
    Then X=127 belongs to the western region's final source chunk
    And X=128 belongs to the eastern region's first source chunk
    And the western region's cardinal halo is read-only and never becomes a second owner

  @source_contract @not_executed
  Scenario: Negative chunk and section addresses use floor division
    Given absolute block coordinates immediately below zero and on negative chunk boundaries
    When I resolve their source chunk, local cell and vertical section addresses
    Then local coordinates remain in the range 0 through 15
    And adjacent negative regions have no gaps, mirrors or duplicate owners

  @source_contract @not_executed
  Scenario: Dimension lower and exclusive upper bounds are enforced
    Given dimension bounds [-64, 192)
    When I read or write Y=-64 and Y=191
    Then both positions are valid
    When I read or write Y=-65 or Y=192
    Then the operation fails with an explicit out-of-dimension result

  @source_contract @not_executed
  Scenario: DDA targeting respects registered selection shapes
    Given a target block with a registered non-default selection shape
    When a player ray crosses the shape at a face, edge, corner and tie direction
    Then DDA returns the exact absolute cell and unambiguous hit face
    And an ambiguous edge or corner hit cannot invent a placement face
    And an unloaded or unpublished source chunk returns unavailable rather than AIR

  @source_contract @not_executed
  Scenario: Placement is adjacent to the exact hit face and rejects illegal destinations
    Given a current owner-epoch hit with an unambiguous face
    When I request placement using the selected canonical state
    Then the destination is the adjacent absolute XYZ cell
    And non-replaceable occupancy, out-of-bounds, unloaded chunks, stale hits and player overlap reject without mutation

  @source_contract @not_executed
  Scenario: Owner break publishes AIR and rejects a replayed stale hit
    Given a current revisioned hit on a breakable Granite cell
    When the owner commits a break
    Then the canonical cell becomes AIR
    And owner epoch, chunk revision and ordered lifecycle event advance
    And replaying the original hit is rejected

  @partial-source @not_executed @cross-system
  Scenario: Owner mutation and in-memory overlay form one logical transaction
    Given the owner test fixture can force the per-world ledger revision to u64::MAX
    When a valid owner edit reaches the commit boundary
    Then a ledger-revision overflow rejects the staged owner change before publication
    And owner epoch, event cursor, ledger revision and ledger entries remain unchanged
    And explicit AIR edits remain valid overlay values
    And general arbitrary ledger-record fault injection remains a separate open test

  @partial-source @not_executed @manual-race-fixture @cross-system
  Scenario: Owner and event revisions remain ordered under concurrent edit attempts
    Given two edits target the same source chunk and one request carries an older owner epoch
    When the requests are interleaved around the write boundary
    Then only valid current requests commit
    And event-feed sequence and owner/chunk revisions are monotonic
    And event consumers can detect a missed history window and resynchronize from an immutable epoch

  @partial-source @not_executed @manual-private-terrain @cross-system
  Scenario: A stale asynchronous worker completion never installs
    Given build A captures the owner/overlay snapshot and target/cardinal-neighbour dependencies
    When an owner edit advances one of those revisions before A completes
    Then A is rejected before installation
    And no stale render or collider product becomes visible or active
    And the shared P1-23 full owner/build identity must be passed through each builder and compared at installation

  @partial-source @not_executed @manual-private-terrain @cross-system
  Scenario: A previously installed render/collider pair becomes explicitly stale after an owner edit
    Given render and collider products are installed at identity I
    When an owner mutation advances the current owner/build identity to I+1
    And mesh or collider rebuilding fails
    Then installed identity I is reported separately from owner identity I+1
    And the retained render may remain only as explicitly stale visual fallback
    And the stale collider is removed before physics continues, per P1-25 source report
    And interaction is gated until coherent products return
    And an explicit degraded state schedules bounded retry/backoff and exposes terminal failure
    And the P1-23 complete builder identity must be reconciled with this install identity

  @partial-source @not_executed @manual-fault-injection @failure-injection
  Scenario Outline: Mesh and collider rebuild failures cannot produce mixed installed products
    Given one authoritative owner snapshot and its target/cardinal-neighbour revisions
    When the <product> build fails after a valid edit
    Then the system reports the failing product and the current installed-versus-owner identity
    And the coherent prior pair may be retained only as stale/degraded
    And neither half of a mixed revision pair is treated as a current coherent installation
    And bounded retry either installs a matching pair or reports terminal degradation
    Examples:
      | product |
      | mesh |
      | collider |
      | mesh material preflight |
      | collision shape validation |

  @partial-source @not_executed @manual-private-terrain @cross-system
  Scenario: Single-cell edits invalidate only required source chunks and cardinal neighbours
    Given face-only mesh culling across a source-chunk boundary
    When a single cell on each cardinal chunk edge is changed
    Then the target and affected cardinal-neighbour products are revised
    And diagonal and unrelated source chunks are not rebuilt without a dependency
    And the work queue remains within its configured capacity

  @manual @not_executed @private-bevy-streaming @cross-system
  Scenario: Streamed region unload and reload replays the in-memory overlay
    Given an edited region and its world-scoped in-memory overlay in one running process
    When the region unloads and is regenerated later in the same process
    Then generated base states are overlaid before the first render/collider build
    And explicit AIR and placed block states return at the same absolute XYZ
    And halo edits are applied only to available cardinal context
    And no duplicate source-chunk ownership is introduced

  @manual @not_executed @private-bevy-f5 @save-write-approval
  Scenario: Only a successful F5 save crosses the disk-persistence boundary
    Given session edits exist in the in-memory ledger
    When F5 is pressed and the save reports success
    Then the active world's absolute XYZ edits are serialized into the versioned save
    When F5 fails
    Then the application does not report those edits as disk-persistent

  @manual @not_executed @private-startup @process-restart-approval
  Scenario: A genuine process restart restores the last successfully saved edit snapshot
    Given a successful F5 save to a unique copied fixture path
    When the application process exits and a new process loads the same world ID and save path
    Then saved placed states and explicit AIR edits restore before the first mesh/collider build
    And unsaved edits are not promised to survive process loss
    And the original user world/save remains untouched

  @source_contract @not_executed
  Scenario: Format-7 migration preserves legacy surface and object data without inventing voxel edits
    Given a format-7 fixture containing parcels, inventory, excavation, bodies and provenance
    When it is loaded and migrated through the current save loader
    Then all legacy records and material totals are preserved
    And no arbitrary 3D voxel edit is inferred from legacy XZ data
    And absent voxel_edits defaults to an empty list

  @source_contract @not_executed
  Scenario: The current save format stores canonical absolute XYZ states and explicit AIR
    Given an isolated fixture written using the current declared world-state and overlay schema versions
    When the save is serialized and loaded by the normal state loader
    Then absolute coordinates, canonical states and explicit AIR round-trip unchanged
    And palette indices and transient mesh/collider data are absent from the edit payload

  @source-test @not_executed @manual-copy-only @save-recovery
  Scenario: Corrupt primary save recovers from validated previous or backup data
    Given a primary save and valid .prev or .bak recovery record
    When the primary record is corrupt or interrupted
    Then the loader selects a validated recovery record for the same world ID
    And the recovered saved edit set and legacy records remain intact
    And the invalid primary and original user save are not destructively overwritten by the test

  @partial-source @not_executed @manual-private-world-selection @cross-system
  Scenario: World switching preserves unsaved in-memory edits without cross-world leakage
    Given two world IDs with independent session overlays
    When the active save target switches and each world is restored later
    Then unsaved session edits remain associated with their original world ID
    And a save serializes only the active world's overlay
    And an older disk snapshot cannot overwrite a newer retained in-memory overlay

  @manual @not_executed @gpu-approval
  Scenario: Official Granite model and state render through the production GPU path
    Given Granite has met all source/model/material/capability admission predicates
    When its official blockstate/model graph is rendered by the production VoxelTerrain path
    Then the readback matches the pinned source-state/face expectations for every required predicate
    And the test does not substitute test-only cube geometry for the official model graph

  @manual @not_executed @foreground-gameplay-approval
  Scenario: Real player break/place, collision, streaming and save/restart are accepted together
    Given the admitted Granite plus AIR vertical slice in the real target world
    When a player targets, breaks and places blocks across X=15/16
    And observes matching render, selection and collision state
    And unloads/reloads the edited region in-process
    And saves with F5 and restarts the application
    Then the exact same canonical edits and coherent derived products are observed at the same XYZ
    And existing user save/recovery data is preserved

  @manual @cross-region-closure @not_executed
  Scenario: Cross-region halo and owner transitions are coherent at X=127/128
    Given two adjacent 128 metre region owners
    When edits and loads occur on both sides of X=127/128
    Then each source chunk has one owner
    And both affected products use the current cardinal-neighbour state
    And no stale boundary face, collider or duplicate edit is observed

  @benchmark @blocked-performance-baseline @not_executed
  Scenario: Phase A performance budgets are accepted on a measured hardware baseline
    Given fixed source revision, build profile, GPU/CPU and warm/cold-cache conditions
    When region generation, mesh/collider rebuild, install, queue depth and memory are measured
    Then p50/p95 timings and bytes-per-region are recorded
    And structural bounds (64 owned chunks, bounded neighbour fan-out, zero per-block entities) hold
    And timing budgets are approved from measured baseline rather than guessed thresholds


  @source-wired @not_executed @manual-private-bevy-input @cross-system
  Scenario: Production interaction delegates to the atomic owner-plus-overlay API
    Given the current player target references a valid owner epoch
    When the player requests break or place through the production input system
    Then the source-wired handler calls the owner-plus-ledger transaction and consumes its commit result
    And it never calls a test-only owner wrapper followed by a separate ledger record
    And user-visible success is emitted only after the owner and in-memory overlay commit
    And foreground input/feedback must still be manually observed because this private Bevy system is not imported by the Agent 6 harness

  @partial-source @not_executed @cross-system
  Scenario: Registered behavior proposals are deterministic and owner-committed
    Given a block definition has a registered static or dynamic behavior handler
    When its scheduled/random trigger is evaluated against a pinned world snapshot
    Then the evaluator emits bounded data-driven mutation proposals without writing the world
    And every accepted mutation is validated and committed through the canonical owner
    And render, collision and selection remain derived from the resulting canonical states
    And unsupported/custom handlers fail closed with explicit diagnostics


  @source-test @not_executed @cross-owner-transaction @cross-system
  Scenario: Cross-region placement commits its destination owner and session overlay atomically
    Given adjacent loaded region owners with the same world, registry, shape-table and ledger revisions
    And the source block at X=127 has an unambiguous East placement face
    And the destination source chunk at X=128 has a current render/collider product pair
    When placement is prepared against both owner publication locks in stable address order
    Then the source owner epoch and source block remain unchanged
    And the destination owner publishes exactly one revised source chunk at X=128
    And the per-world overlay and destination owner cursor advance to the same revision
    And one destination lifecycle notice carries the committed owner and overlay cursors
    And a destination in an unloaded owner or stale product state fails closed

  @source-test @not_executed @cross-owner-transaction @failure-injection
  Scenario: Cross-owner placement rejection leaves both owner epochs and the overlay unchanged
    Given adjacent loaded region owners with matching world and overlay cursors
    And a current source hit at X=127 and a loaded destination chunk at X=128
    When the player-volume guard rejects placement
    Then neither owner epoch, either event cursor nor the session overlay changes
    When both owner cursors match a per-world ledger revision of u64::MAX
    And a valid placement reaches the overlay revision reservation
    Then the overflow rejects before owner or overlay publication
    When the source and destination owner cursors differ from the shared session overlay
    Then the placement is rejected before the player-volume guard or any publication
    When the source and destination owners carry different absolute rebase origins
    Then the placement is rejected before the player-volume guard or any publication
    When the source owner address sorts after the destination owner address
    And a face-adjacent placement is requested across either cardinal boundary direction
    Then the destination-first lock branch commits with the same stable two-lock order
    And the source owner remains unchanged

  @source-test @not_executed @item-registry
  Scenario: Pinned item source identities resolve before mining or drops consume them
    Given the Minecraft 1.19.2 item and material manifests match their pinned source blob hashes
    And each source numeric item ID maps to exactly one namespaced runtime identity
    When a block mining definition resolves harvest tools and candidate drop IDs
    Then every source ID resolves or the definition is rejected
    And only source-true harvest tool entries are eligible
    And mining speed is selected by the exact source material key
    And no numeric item ID is stored in runtime inventory

  @source-test @not_executed @item-inventory
  Scenario: Item inventory respects stack limits, durability and all-or-nothing removal
    Given a 36-slot voxel inventory with a 9-slot hotbar
    When items are inserted into existing matching stacks and then empty slots
    Then stacks never exceed the item-specific maximum
    And the uninserted remainder is returned
    When an insufficient removal is requested
    Then no stack count changes
    When a selected durable tool reaches maximum damage
    Then that item stack is removed from its selected slot

  @source-test @not_executed @inventory-persistence
  Scenario: F5 persists namespaced voxel items without reinterpreting legacy terrain inventory
    Given a world state with voxel edits, a voxel item inventory and legacy XZ mass records
    When the active world F5 snapshot is serialized under voxel inventory schema 1
    Then namespaced item IDs, counts and durability round-trip
    And the XYZ edit overlay and legacy XZ block inventory remain independent
    When an older save has no voxel inventory fields
    Then it loads with an empty voxel inventory and preserves all legacy records
    When a schema-1 inventory contains a durable item stack without an enchantment field
    Then it loads under schema 2 with the same item/count/damage and an empty enchantment list
    And an unknown item ID or unsupported inventory schema fails closed

  @source-test @not_executed @loot-tables
  Scenario: Block loot uses only the pinned deterministic 1.19.2 subset
    Given the official Minecraft 1.19.2 client JAR matches its pinned SHA-256 and SHA-1
    And all 869 block loot tables have one supported or blocked disposition
    When a stone block is evaluated without Silk Touch
    Then the result is exactly one cobblestone
    When granite or dirt is evaluated in the same player-mining context
    Then the result is exactly one corresponding block item
    When glass is evaluated without Silk Touch
    Then no item is fabricated
    When a pinned diamond pickaxe carries a valid Silk Touch enchantment
    And the glass or stone block is evaluated
    Then the corresponding Silk Touch alternative is returned exactly once
    When iron ore requires a Fortune-dependent result or any table is marked blocked
    Then survival mining rejects the break rather than approximating the drop

  @source-test @not_executed @held-mining
  Scenario: Held mining pins target, tool, owner epoch and stages inventory before breaking
    Given an admitted block definition, current owner epoch and a supported loot table
    And a selected namespaced item with pinned material speed and durability
    When the player holds the mining input on the same target
    Then hardness and harvest eligibility accumulate bounded frame progress
    And incomplete progress does not change the owner or edit ledger
    When the target, selected tool, world, owner epoch or chunk revision changes
    Then accumulated progress is cancelled
    When the player-volume-independent loot/inventory preflight rejects an unsupported table or full inventory
    Then the block, overlay, tool durability and inventory remain unchanged
    When the prepared drops and tool damage fit and the owner break transaction commits
    Then the inventory publishes with the successful owner edit
    And unsupported or unresolved catalogue candidates remain unbreakable through survival mining

  @source-test @not_executed @item-enchantments
  Scenario: Item enchantments persist and drive only supported deterministic loot predicates
    Given the pinned Minecraft 1.19.2 item catalogue contains 1,152 namespaced items and 39 enchantments
    And an item stack contains a diamond pickaxe with Silk Touch level 1
    When the stack is validated and serialized through the schema-2 voxel inventory
    Then its namespaced enchantment ID and level are preserved
    And its enchantment level, item category and exclusion rules are enforced
    When that stack mines glass or stone
    Then the pinned Silk Touch loot alternative is selected
    When an incompatible Fortune enchantment is added to the same stack
    Then the stack mutation is rejected without changing the original stack
    And Fortune-dependent loot remains blocked until its bonus/RNG context is implemented
