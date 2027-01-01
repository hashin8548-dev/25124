import test from "node:test";
import assert from "node:assert/strict";
import {
  collectImplementedInterfaceOwners,
  resolveVanillaMethodMapping,
} from "../vanilla_method_mapping.mjs";

const method = { name: "a", descriptor: "(I)V" };

test("exact declaring-class mapping takes precedence over superclass and interface signatures", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "child", rawName: "a", descriptor: "(I)V", named: "childOverride" },
    { owner: "parent", rawName: "a", descriptor: "(I)V", named: "parentDefault" },
    { owner: "iface", rawName: "a", descriptor: "(I)V", named: "interfaceDefault" },
  ], "child", method, ["parent"], ["iface"]);
  assert.equal(result.named_name, "childOverride");
  assert.equal(result.mapped_by_owner, "child");
  assert.equal(result.mapping_source, "declaring_class");
  assert.equal(result.resolution, "exact_declaring_class_mapping");
  assert.equal(result.candidates, 1);
});

test("an unmapped override resolves through one unambiguous superclass signature before interfaces", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "parent", rawName: "a", descriptor: "(I)V", named: "scheduledTick" },
    { owner: "iface", rawName: "a", descriptor: "(I)V", named: "interfaceDefault" },
  ], "child", method, ["parent"], ["iface"]);
  assert.equal(result.named_name, "scheduledTick");
  assert.equal(result.mapped_by_owner, "parent");
  assert.equal(result.mapping_source, "superclass");
  assert.equal(result.resolution, "inherited_signature_mapping");
});

test("conflicting superclass mappings stay unresolved and do not fall through to interfaces", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "parent", rawName: "a", descriptor: "(I)V", named: "scheduledTick" },
    { owner: "grandparent", rawName: "a", descriptor: "(I)V", named: "randomTick" },
    { owner: "iface", rawName: "a", descriptor: "(I)V", named: "interfaceDefault" },
  ], "child", method, ["parent", "grandparent"], ["iface"]);
  assert.equal(result.named_name, null);
  assert.equal(result.mapping_source, "superclass");
  assert.equal(result.resolution, "ambiguous_mapping");
  assert.equal(result.candidates, 2);
});

test("one exact implemented-interface signature resolves an otherwise unmapped override", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "interface", rawName: "a", descriptor: "(I)V", named: "isFertilizable" },
  ], "child", method, ["parent"], ["interface"]);
  assert.equal(result.named_name, "isFertilizable");
  assert.equal(result.mapped_by_owner, "interface");
  assert.equal(result.mapping_source, "implemented_interface");
  assert.equal(result.resolution, "implemented_interface_signature_mapping");
  assert.equal(result.candidates, 1);
});

test("conflicting implemented-interface signatures stay unresolved", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "interface_a", rawName: "a", descriptor: "(I)V", named: "isFertilizable" },
    { owner: "interface_b", rawName: "a", descriptor: "(I)V", named: "randomTick" },
  ], "child", method, [], ["interface_a", "interface_b"]);
  assert.equal(result.named_name, null);
  assert.equal(result.mapping_source, "implemented_interface");
  assert.equal(result.resolution, "ambiguous_mapping");
  assert.equal(result.candidates, 2);
});

test("missing class, superclass and interface signatures remain explicitly unresolved", () => {
  const result = resolveVanillaMethodMapping([], "child", method, ["parent"], ["interface"]);
  assert.equal(result.named_name, null);
  assert.equal(result.mapping_source, null);
  assert.equal(result.resolution, "unmapped_method");
  assert.equal(result.candidates, 0);
});

test("implemented interfaces include class and superclass interfaces plus transitive interface ancestry", () => {
  const classes = new Map([
    ["child", { superclass: "parent", interfaces: ["child_iface"] }],
    ["parent", { superclass: "java.lang.Object", interfaces: ["parent_iface"] }],
    ["child_iface", { interfaces: ["shared_iface"] }],
    ["parent_iface", { interfaces: ["shared_iface"] }],
    ["shared_iface", { interfaces: ["cycle_iface"] }],
    ["cycle_iface", { interfaces: ["shared_iface"] }],
  ]);
  assert.deepEqual(
    collectImplementedInterfaceOwners("child", classes),
    ["child_iface", "cycle_iface", "parent_iface", "shared_iface"],
  );
});

test("a different JVM descriptor never resolves by raw method name alone", () => {
  const result = resolveVanillaMethodMapping([
    { owner: "parent", rawName: "a", descriptor: "(J)V", named: "randomTick" },
  ], "child", method, ["parent"], []);
  assert.equal(result.named_name, null);
  assert.equal(result.mapping_source, null);
  assert.equal(result.resolution, "unmapped_method");
  assert.equal(result.candidates, 0);
});
