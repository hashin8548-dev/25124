const DISPOSITIONS = new Set(["unclassified", "static", "implemented", "blocked", "unsupported"]);
const HANDLER_KINDS = new Set([
  "unclassified",
  "static",
  "gravity",
  "spreadable_surface",
  "axis_oriented_placement",
  "leaf_distance_decay",
  "plant_support",
  "crop_growth",
  "composite",
  "blocked",
  "unsupported",
]);

function requireObject(value, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(label + " must be an object");
  }
  return value;
}

function requireNonEmptyString(value, label) {
  if (typeof value !== "string" || value.length === 0 || value.trim() !== value) {
    throw new Error(label + " must be a non-empty trimmed string");
  }
}

function requireIntegerRange(value, minimum, maximum, label) {
  if (!Number.isInteger(value) || value < minimum || value > maximum) {
    throw new Error(label + " must be an integer in " + minimum + "..=" + maximum);
  }
}

export function assertPinnedSourceHash(label, actual, expected) {
  if (typeof actual !== "string" || typeof expected !== "string" || actual !== expected) {
    throw new Error(label + " source SHA-256 mismatch: expected " + expected + ", got " + actual);
  }
  return true;
}

export function assertIdentityPartitions({
  catalogue,
  vanillaIds,
  bigglobeIds,
  incompatibleIds,
  vanillaRecords,
  bigglobeRecords,
}) {
  if (catalogue?.schema_version !== 4 || !Array.isArray(catalogue.entries)) {
    throw new Error("input catalogue must use schema v4 and contain an entries array");
  }
  const ids = (value, label) => {
    if (!Array.isArray(value)) throw new Error(label + " must be an identity array");
    const list = value;
    if (list.some((id) => typeof id !== "string" || id.length === 0)) {
      throw new Error(label + " contains an invalid identity");
    }
    if (new Set(list).size !== list.length) {
      throw new Error(label + " contains duplicate identities");
    }
    return new Set(list);
  };
  const vanilla = ids(vanillaIds, "vanilla identity partition");
  const bigglobe = ids(bigglobeIds, "Big Globe identity partition");
  const incompatible = ids(incompatibleIds, "incompatible identity partition");
  if (vanilla.size !== 933 || bigglobe.size !== 61 || incompatible.size !== 1 || catalogue.entries.length !== 995) {
    throw new Error("identity denominator must be 933 vanilla + 61 Big Globe + 1 incompatible = 995");
  }
  const union = new Set([...vanilla, ...bigglobe, ...incompatible]);
  const catalogueIds = catalogue.entries.map((entry) => entry?.block_id);
  if (union.size !== 995
    || catalogueIds.some((id) => !union.has(id))
    || new Set(catalogueIds).size !== catalogueIds.length) {
    throw new Error("catalogue identities contain overlap, duplicates, or an unpartitioned ID");
  }
  if ([...vanilla].some((id) => bigglobe.has(id) || incompatible.has(id))
    || [...bigglobe].some((id) => incompatible.has(id))) {
    throw new Error("source identity partitions overlap");
  }
  const recordIds = (records, label) => {
    if (!Array.isArray(records)) throw new Error(label + " records are missing");
    const values = records.map((record) => record?.block_id);
    if (values.some((id) => typeof id !== "string" || id.length === 0) || new Set(values).size !== values.length) {
      throw new Error(label + " records contain missing or duplicate references");
    }
    return new Set(values);
  };
  const vanillaReferences = recordIds(vanillaRecords, "vanilla");
  const bigglobeReferences = recordIds(bigglobeRecords, "Big Globe");
  if (vanilla.size !== vanillaReferences.size || [...vanilla].some((id) => !vanillaReferences.has(id))) {
    throw new Error("vanilla source behavior references do not exactly cover the identity partition");
  }
  if (bigglobe.size !== bigglobeReferences.size || [...bigglobe].some((id) => !bigglobeReferences.has(id))) {
    throw new Error("Big Globe source behavior references do not exactly cover the identity partition");
  }
  return true;
}

function validateNamespacedId(value, label) {
  if (typeof value === "string") {
    if (!/^[a-z0-9_.-]+:[a-z0-9_./-]+$/.test(value)) throw new Error(label + " must be a canonical namespaced ID");
    return;
  }
  const components = requireObject(value, label);
  requireNonEmptyString(components.namespace, label + ".namespace");
  requireNonEmptyString(components.path, label + ".path");
}

function validateSupportRule(rule, state = { depth: 0, nodes: 0 }) {
  requireObject(rule, "block support rule");
  state.nodes += 1;
  if (state.nodes > 64) throw new Error("block support predicate exceeds maximum node count");
  const simple = new Set(["none", "any_block_below", "full_cube_below", "solid_face_below", "attached_face"]);
  if (simple.has(rule.kind)) return rule.kind;
  if (rule.kind === "block_ids") {
    if (!Array.isArray(rule.ids) || rule.ids.length === 0) throw new Error("block support ID rule must contain at least one ID");
    const ids = new Set();
    for (const id of rule.ids) {
      validateNamespacedId(id, "block support ID");
      const key = typeof id === "string" ? id : id.namespace + ":" + id.path;
      if (ids.has(key)) throw new Error("block support IDs must be unique");
      ids.add(key);
    }
    return rule.kind;
  }
  if (rule.kind === "block_tag") {
    validateNamespacedId(rule.tag, "block support tag");
    return rule.kind;
  }
  if (rule.kind === "any_of") {
    if (state.depth >= 8) throw new Error("block support any-of nesting exceeds maximum depth");
    if (!Array.isArray(rule.rules) || rule.rules.length === 0 || rule.rules.length > 16) throw new Error("block support any-of rule must contain 1..=16 alternatives");
    for (const child of rule.rules) {
      const childState = { depth: state.depth + 1, nodes: state.nodes };
      const kind = validateSupportRule(child, childState);
      state.nodes = childState.nodes;
      if (kind === "none") throw new Error("block support any-of cannot contain the none sentinel");
    }
    return rule.kind;
  }
  throw new Error("unsupported block support rule kind: " + String(rule.kind));
}
function validateHandlerShape(handler, allowComposite = true) {
  requireObject(handler, "behavior handler");
  if (!HANDLER_KINDS.has(handler.kind)) {
    throw new Error("unsupported typed behavior handler kind: " + String(handler.kind));
  }
  switch (handler.kind) {
    case "gravity":
      requireIntegerRange(handler.maximum_fall_distance, 1, 512, "gravity maximum_fall_distance");
      break;
    case "spreadable_surface": {
      const reversion = handler.reversion_block_id;
      if (typeof reversion === "string") {
        if (!/^[a-z0-9_.-]+:[a-z0-9_./-]+$/.test(reversion)) throw new Error("reversion_block_id must be a canonical namespaced ID");
      } else {
        const components = requireObject(reversion, "spreadable-surface reversion_block_id");
        requireNonEmptyString(components.namespace, "reversion_block_id.namespace");
        requireNonEmptyString(components.path, "reversion_block_id.path");
      }
      if (handler.snowy_property !== null) requireNonEmptyString(handler.snowy_property, "snowy_property");
      requireIntegerRange(handler.spread_light_threshold, 0, 15, "spread_light_threshold");
      requireIntegerRange(handler.revert_light_threshold, 0, 15, "revert_light_threshold");
      requireIntegerRange(handler.cover_opacity_threshold, 0, 15, "cover_opacity_threshold");
      requireIntegerRange(handler.attempts_per_tick, 1, 255, "attempts_per_tick");
      break;
    }
    case "axis_oriented_placement":
      requireNonEmptyString(handler.axis_property, "axis_property");
      if (!Array.isArray(handler.allowed_axes) || handler.allowed_axes.length === 0
        || handler.allowed_axes.some((axis) => !["x", "y", "z"].includes(axis))
        || new Set(handler.allowed_axes).size !== handler.allowed_axes.length) {
        throw new Error("axis allowed_axes must be a non-empty unique subset of x/y/z");
      }
      break;
    case "leaf_distance_decay":
      requireNonEmptyString(handler.distance_property, "distance_property");
      requireNonEmptyString(handler.persistent_property, "persistent_property");
      requireIntegerRange(handler.maximum_distance, 1, 7, "maximum_distance");
      break;
    case "plant_support":
      const supportKind = validateSupportRule(handler.support);
      if (supportKind === "none") throw new Error("plant support handler cannot use the none rule");
      break;
    case "crop_growth":
      requireNonEmptyString(handler.age_property, "age_property");
      requireIntegerRange(handler.maximum_age, 0, 255, "maximum_age");
      requireIntegerRange(handler.minimum_light, 0, 15, "minimum_light");
      const soilKind = validateSupportRule(handler.soil);
      if (soilKind === "none") throw new Error("crop soil support rule cannot use the none rule");
      break;
    case "composite":
      if (!allowComposite) throw new Error("nested composite behavior handlers are not supported");
      if (!Array.isArray(handler.handlers) || handler.handlers.length === 0) {
        throw new Error("composite behavior handler requires a non-empty handlers array");
      }
      for (const child of handler.handlers) validateHandlerShape(child, false);
      break;
    case "blocked": {
      if (!Array.isArray(handler.dependencies) || handler.dependencies.length === 0) {
        throw new Error("blocked behavior handler requires a non-empty dependencies array");
      }
      const seen = new Set();
      for (const dependency of handler.dependencies) {
        requireNonEmptyString(dependency, "blocked behavior dependency");
        if (seen.has(dependency)) throw new Error("blocked behavior dependencies must be unique");
        seen.add(dependency);
      }
      break;
    }
    case "unsupported":
      requireNonEmptyString(handler.reason, "unsupported behavior reason");
      break;
    case "unclassified":
    case "static":
      break;
  }
  return true;
}

function collectBlockedDependencies(handler, output = new Set()) {
  validateHandlerShape(handler);
  if (handler.kind === "blocked") {
    for (const dependency of handler.dependencies) output.add(dependency);
  } else if (handler.kind === "composite") {
    for (const child of handler.handlers) collectBlockedDependencies(child, output);
  }
  return output;
}

function isRegisterableHandler(handler) {
  if (!handler || typeof handler !== "object") return false;
  if (["blocked", "unsupported", "unclassified"].includes(handler.kind)) return false;
  if (handler.kind === "composite") {
    return Array.isArray(handler.handlers)
      && handler.handlers.length > 0
      && handler.handlers.every(isRegisterableHandler);
  }
  return HANDLER_KINDS.has(handler.kind);
}

export function wrapBehaviorDefinition(handler) {
  validateHandlerShape(handler);
  const blockers = [...collectBlockedDependencies(handler)].sort();
  let disposition;
  if (handler.kind === "static") disposition = "static";
  else if (handler.kind === "unclassified") disposition = "unclassified";
  else if (handler.kind === "unsupported") disposition = "unsupported";
  else if (blockers.length > 0 || handler.kind === "blocked") disposition = "blocked";
  else {
    throw new Error("non-static behavior without a typed blocker cannot be admitted by semantic enrichment");
  }
  return { disposition, handler, blockers };
}

function validateBehaviorDefinition(definition, entry) {
  requireObject(definition, "behavior_definition for " + entry.block_id);
  if (!DISPOSITIONS.has(definition.disposition)) {
    throw new Error("unknown behavior disposition for " + entry.block_id);
  }
  validateHandlerShape(definition.handler);
  if (!Array.isArray(definition.blockers)) throw new Error("behavior blockers must be an array for " + entry.block_id);
  const blockerSet = new Set();
  for (const blocker of definition.blockers) {
    requireNonEmptyString(blocker, "behavior wrapper blocker");
    if (blockerSet.has(blocker)) throw new Error("behavior wrapper blockers must be unique for " + entry.block_id);
    blockerSet.add(blocker);
  }
  const nestedBlockers = [...collectBlockedDependencies(definition.handler)].sort();
  const declaredBlockers = [...blockerSet].sort();
  if (definition.disposition === "blocked") {
    if (nestedBlockers.length === 0
      || JSON.stringify(nestedBlockers) !== JSON.stringify(declaredBlockers)) {
      throw new Error("blocked behavior wrapper does not exactly match nested dependencies for " + entry.block_id);
    }
  } else if (declaredBlockers.length > 0 || nestedBlockers.length > 0) {
    throw new Error("non-blocked behavior wrapper contains blocked dependencies for " + entry.block_id);
  }
  if (definition.disposition === "static" && definition.handler.kind !== "static") {
    throw new Error("static disposition requires static handler for " + entry.block_id);
  }
  if (definition.disposition === "unclassified" && definition.handler.kind !== "unclassified") {
    throw new Error("unclassified disposition requires unclassified handler for " + entry.block_id);
  }
  if (definition.disposition === "unsupported" && definition.handler.kind !== "unsupported") {
    throw new Error("unsupported disposition requires unsupported handler for " + entry.block_id);
  }
  if (definition.disposition === "implemented" && !isRegisterableHandler(definition.handler)) {
    throw new Error("implemented disposition requires registerable handler for " + entry.block_id);
  }
  const capabilities = entry.definition?.capabilities;
  if (capabilities?.behavior !== undefined && JSON.stringify(capabilities.behavior) !== JSON.stringify(definition.handler)) throw new Error("runtime capability behavior differs from canonical handler for " + entry.block_id);
  if (definition.handler.kind === "plant_support" && capabilities?.support !== undefined && JSON.stringify(capabilities.support) !== JSON.stringify(definition.handler.support)) throw new Error("plant support handler differs from runtime support capability for " + entry.block_id);
  if (entry.source_behavior?.classification === "dynamic" && definition.disposition !== "blocked") {
    throw new Error("dynamic source behavior must remain blocked for " + entry.block_id);
  }
  if (entry.source_behavior?.classification === "static" && definition.disposition !== "static") {
    throw new Error("static source behavior must use static disposition for " + entry.block_id);
  }
  if (entry.source_behavior?.classification === "incompatible" && definition.disposition !== "unsupported") {
    throw new Error("incompatible source identity must use unsupported disposition for " + entry.block_id);
  }
  if (entry.source_behavior?.classification === "unresolved" && definition.disposition !== "blocked") {
    throw new Error("unresolved custom source behavior must remain blocked for " + entry.block_id);
  }
  return true;
}

export function isFailClosedDynamic(entry) {
  if (entry?.source_behavior?.classification !== "dynamic") return true;
  try {
    validateBehaviorDefinition(entry.behavior_definition, entry);
    return entry.behavior_definition.disposition === "blocked";
  } catch {
    return false;
  }
}

export function assertV4CatalogueInvariants(before, after) {
  for (const [label, catalogue] of [["input", before], ["output", after]]) {
    if (catalogue?.schema_version !== 4 || !Array.isArray(catalogue.entries)) {
      throw new Error(label + " catalogue must use schema v4 and contain an entries array");
    }
    const ids = catalogue.entries.map((entry) => entry?.block_id);
    if (ids.some((id) => typeof id !== "string" || id.length === 0) || new Set(ids).size !== ids.length) {
      throw new Error(label + " catalogue contains missing or duplicate block identities");
    }
  }
  const idsBefore = before.entries.map((entry) => entry.block_id);
  const idsAfter = after.entries.map((entry) => entry.block_id);
  if (JSON.stringify(idsBefore) !== JSON.stringify(idsAfter)) throw new Error("catalogue identity order changed");
  const statuses = (catalogue) => catalogue.entries.map((entry) => [entry.block_id, entry.status]);
  if (JSON.stringify(statuses(before)) !== JSON.stringify(statuses(after))) throw new Error("catalogue mapping statuses changed");
  if (after.entries.some((entry) => entry.status === "available" || entry.status === "local_only")) {
    throw new Error("semantic enrichment must not admit or promote a catalogue entry");
  }
  for (const entry of before.entries) {
    if (entry.behavior_definition !== undefined) validateBehaviorDefinition(entry.behavior_definition, entry);
  }
  for (const entry of after.entries) {
    if (!entry?.behavior_definition) throw new Error("output catalogue row lacks behavior_definition: " + entry?.block_id);
    validateBehaviorDefinition(entry.behavior_definition, entry);
  }
  return true;
}