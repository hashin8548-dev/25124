export function collectImplementedInterfaceOwners(className, classByName) {
  const interfaces = new Set();
  const visitedClasses = new Set();

  function visitInterface(name) {
    if (!name || interfaces.has(name)) return;
    interfaces.add(name);
    const entry = classByName.get(name);
    for (const parent of entry?.interfaces ?? []) visitInterface(parent);
  }

  function visitClass(name) {
    if (!name || visitedClasses.has(name)) return;
    visitedClasses.add(name);
    const entry = classByName.get(name);
    if (!entry) return;
    for (const iface of entry.interfaces ?? []) visitInterface(iface);
    visitClass(entry.superclass);
  }

  visitClass(className);
  return [...interfaces].sort();
}

export function resolveVanillaMethodMapping(methodMappings, owner, method, ancestorOwners = [], interfaceOwners = []) {
  const matching = (ownerName) => methodMappings.filter((mapping) =>
    mapping.owner === ownerName &&
    mapping.rawName === method.name &&
    mapping.descriptor === method.descriptor
  );
  const exact = matching(owner);
  const ancestors = exact.length > 0 ? [] : ancestorOwners.flatMap(matching);
  const interfaces = exact.length > 0 || ancestors.length > 0
    ? []
    : [...new Set(interfaceOwners)].flatMap(matching);
  const candidates = exact.length > 0 ? exact : ancestors.length > 0 ? ancestors : interfaces;
  const source = exact.length > 0 ? "declaring_class" : ancestors.length > 0 ? "superclass" : interfaces.length > 0 ? "implemented_interface" : null;
  const names = [...new Set(candidates.map((mapping) => mapping.named))];
  if (names.length === 1) {
    const mapping = candidates.find((candidate) => candidate.named === names[0]);
    const resolution = source === "declaring_class"
      ? "exact_declaring_class_mapping"
      : source === "superclass"
        ? "inherited_signature_mapping"
        : "implemented_interface_signature_mapping";
    return {
      named_name: names[0],
      mapped_by_owner: mapping.owner,
      mapping_source: source,
      resolution,
      candidates: candidates.length,
    };
  }
  return {
    named_name: null,
    mapped_by_owner: null,
    mapping_source: source,
    resolution: candidates.length > 0 ? "ambiguous_mapping" : "unmapped_method",
    candidates: candidates.length,
  };
}
