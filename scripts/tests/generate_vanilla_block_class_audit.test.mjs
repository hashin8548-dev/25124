import test from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import {
  buildClassAudit,
  extractRegisteredVanillaBlockImplementationSource,
  parseClassFile,
  PINNED_CLIENT_SHA1,
  PINNED_CLIENT_SHA256,
  resolveExtractedMethodBody,
  summarizeBytecode,
} from "../generate_vanilla_block_class_audit.mjs";

function u1(value) { return Buffer.from([value]); }
function u2(value) { const b=Buffer.alloc(2); b.writeUInt16BE(value); return b; }
function u4(value) { const b=Buffer.alloc(4); b.writeUInt32BE(value); return b; }
function utf8(value) {
  const bytes=Buffer.from(value,"utf8");
  return Buffer.concat([u1(1),u2(bytes.length),bytes]);
}
function classFixture({className="cju", code=Buffer.from([0x12,11,0xbb,21>>8,21&255,0xb3,0,15,0xb8,0,19,0xb1])}={}) {
  const cp=[
    utf8(className),                         // 1
    Buffer.concat([u1(7),u2(1)]),             // 2 Class this
    utf8("java/lang/Object"),                // 3
    Buffer.concat([u1(7),u2(3)]),             // 4 Class super
    utf8("example/Marker"),                  // 5
    Buffer.concat([u1(7),u2(5)]),             // 6 Interface
    utf8("<clinit>"),                        // 7
    utf8("()V"),                             // 8
    utf8("Code"),                            // 9
    utf8("minecraft:stone"),                 // 10
    Buffer.concat([u1(8),u2(10)]),            // 11 String
    utf8("stone"),                           // 12
    utf8("Lcjt;"),                           // 13
    Buffer.concat([u1(12),u2(12),u2(13)]),    // 14 NameAndType
    Buffer.concat([u1(9),u2(2),u2(14)]),      // 15 Fieldref cju.stone
    utf8("factory"),                         // 16
    utf8("()Lcjt;"),                         // 17
    Buffer.concat([u1(12),u2(16),u2(17)]),   // 18 NameAndType
    Buffer.concat([u1(10),u2(2),u2(18)]),    // 19 Methodref
    utf8("cjt"),                             // 20
    Buffer.concat([u1(7),u2(20)]),            // 21 Class cjt
  ];
  const codeAttribute=Buffer.concat([
    u2(2), u2(0), u4(code.length), code, u2(0), u2(0),
  ]);
  const method=Buffer.concat([
    u2(0x0008), u2(7), u2(8), u2(1),
    u2(9), u4(codeAttribute.length), codeAttribute,
  ]);
  return Buffer.concat([
    u4(0xcafebabe),u2(0),u2(61),
    u2(cp.length+1),...cp,
    u2(0x0021),u2(2),u2(4),
    u2(1),u2(6),
    u2(0),u2(1),method,u2(0),
  ]);
}

test("class-file parser extracts hierarchy, method descriptors and the Blocks initializer evidence", () => {
  const parsed=parseClassFile(classFixture(),"cju.class");
  assert.equal(parsed.class_name,"cju");
  assert.equal(parsed.superclass,"java.lang.Object");
  assert.deepEqual(parsed.interfaces,["example.Marker"]);
  const initializer=parsed.methods.find(method=>method.name==="<clinit>");
  assert.equal(initializer.code_length,12);
  assert.deepEqual(initializer.bytecode_summary.string_loads,[{pc:0,value:"minecraft:stone"}]);
  assert.deepEqual(initializer.bytecode_summary.new_classes,[{pc:2,class_name:"cjt"}]);
  assert.deepEqual(initializer.bytecode_summary.field_accesses,[
    {pc:5,opcode:"b3",owner:"cju",name:"stone",descriptor:"Lcjt;"},
  ]);
  assert.deepEqual(initializer.bytecode_summary.method_invocations,[
    {pc:8,opcode:"b8",owner:"cju",name:"factory",descriptor:"()Lcjt;"},
  ]);
});

test("class audit sorts records deterministically and requires the pinned registry initializer", () => {
  const fixture=classFixture();
  const audit=buildClassAudit([{name:"cju.class",bytes:fixture}],{sha1:"a".repeat(40),sha256:"b".repeat(64)});
  assert.equal(audit.class_file_count,1);
  assert.equal(audit.classes[0].class_name,"cju");
  assert.equal(audit.source.client_jar_sha256,"b".repeat(64));
  assert.throws(()=>buildClassAudit([{name:"other.class",bytes:classFixture({className:"other"})}]),/Blocks registry class cju is absent/);
});

test("class parser rejects corrupt magic, truncated constant pools and malformed instruction streams", () => {
  assert.throws(()=>parseClassFile(Buffer.from([0,1,2,3]),"bad.class"),/invalid class-file magic/);
  assert.throws(()=>parseClassFile(classFixture().subarray(0,12),"truncated.class"),/truncated/);
  const malformed=classFixture({code:Buffer.from([0xff])});
  assert.throws(()=>parseClassFile(malformed,"bad-opcode.class"),/reserved or unsupported JVM opcode/);
});

test("bytecode walker rejects truncated and invalid switch instructions", () => {
  assert.throws(()=>summarizeBytecode(Buffer.from([0xaa,0,0]),[],"truncated-switch"),/truncated switch instruction/);
  assert.throws(()=>summarizeBytecode(Buffer.from([0xc4,0xff]),[],"bad-wide"),/invalid wide opcode/);
});


function createClassFileBuilder({
  className,
  superclass = "java/lang/Object",
  interfaces = [],
  classAccessFlags = 0x0021,
}) {
  const constantPool = [];
  const utf8Cache = new Map();
  const classCache = new Map();
  const stringCache = new Map();
  const nameAndTypeCache = new Map();
  const fieldReferenceCache = new Map();
  const addUtf8 = (value) => {
    if (utf8Cache.has(value)) return utf8Cache.get(value);
    const index = constantPool.length + 1;
    constantPool.push(utf8(value));
    utf8Cache.set(value, index);
    return index;
  };
  const addClass = (name) => {
    if (classCache.has(name)) return classCache.get(name);
    const nameIndex = addUtf8(name);
    const index = constantPool.length + 1;
    constantPool.push(Buffer.concat([u1(7), u2(nameIndex)]));
    classCache.set(name, index);
    return index;
  };
  const addString = (value) => {
    if (stringCache.has(value)) return stringCache.get(value);
    const utf8Index = addUtf8(value);
    const index = constantPool.length + 1;
    constantPool.push(Buffer.concat([u1(8), u2(utf8Index)]));
    stringCache.set(value, index);
    return index;
  };
  const addNameAndType = (name, descriptor) => {
    const key = name + "\u0000" + descriptor;
    if (nameAndTypeCache.has(key)) return nameAndTypeCache.get(key);
    const nameIndex = addUtf8(name);
    const descriptorIndex = addUtf8(descriptor);
    const index = constantPool.length + 1;
    constantPool.push(Buffer.concat([u1(12), u2(nameIndex), u2(descriptorIndex)]));
    nameAndTypeCache.set(key, index);
    return index;
  };
  const addFieldRef = (owner, name, descriptor) => {
    const key = owner + "\u0000" + name + "\u0000" + descriptor;
    if (fieldReferenceCache.has(key)) return fieldReferenceCache.get(key);
    const ownerIndex = addClass(owner);
    const nameAndTypeIndex = addNameAndType(name, descriptor);
    const index = constantPool.length + 1;
    constantPool.push(Buffer.concat([u1(9), u2(ownerIndex), u2(nameAndTypeIndex)]));
    fieldReferenceCache.set(key, index);
    return index;
  };
  const methodReferenceCache = new Map();
  const addMethodRef = (owner, name, descriptor) => {
    const key = owner + "\u0000" + name + "\u0000" + descriptor;
    if (methodReferenceCache.has(key)) return methodReferenceCache.get(key);
    const ownerIndex = addClass(owner);
    const nameAndTypeIndex = addNameAndType(name, descriptor);
    const index = constantPool.length + 1;
    constantPool.push(Buffer.concat([u1(10), u2(ownerIndex), u2(nameAndTypeIndex)]));
    methodReferenceCache.set(key, index);
    return index;
  };
  const thisClassIndex = addClass(className);
  const superClassIndex = superclass ? addClass(superclass) : 0;
  const interfaceIndexes = interfaces.map(addClass);
  return {
    addClass,
    addString,
    addFieldRef,
    addMethodRef,
    build({ fields = [], methods = [] } = {}) {
      const fieldRows = fields.map((field) => ({
        access: field.access_flags ?? 0x0001,
        name: addUtf8(field.name),
        descriptor: addUtf8(field.descriptor),
      }));
      const codeNameIndex = methods.some((method) => method.code !== null && method.code !== undefined)
        ? addUtf8("Code")
        : 0;
      const methodRows = methods.map((method) => {
        const code = method.code === null || method.code === undefined ? null : Buffer.from(method.code);
        const codeAttribute = code === null ? null : Buffer.concat([
          u2(method.max_stack ?? 2),
          u2(method.max_locals ?? 1),
          u4(code.length),
          code,
          u2(0),
          u2(0),
        ]);
        return {
          access: method.access_flags ?? 0x0001,
          name: addUtf8(method.name),
          descriptor: addUtf8(method.descriptor),
          codeAttribute,
        };
      });
      const classBytes = [
        u4(0xcafebabe), u2(0), u2(61),
        u2(constantPool.length + 1), ...constantPool,
        u2(classAccessFlags), u2(thisClassIndex), u2(superClassIndex),
        u2(interfaceIndexes.length), ...interfaceIndexes.map(u2),
        u2(fieldRows.length),
        ...fieldRows.flatMap((field) => [u2(field.access), u2(field.name), u2(field.descriptor), u2(0)]),
        u2(methodRows.length),
        ...methodRows.flatMap((method) => method.codeAttribute === null
          ? [u2(method.access), u2(method.name), u2(method.descriptor), u2(0)]
          : [
              u2(method.access), u2(method.name), u2(method.descriptor), u2(1),
              u2(codeNameIndex), u4(method.codeAttribute.length), method.codeAttribute,
            ]),
        u2(0),
      ];
      return Buffer.concat(classBytes);
    },
  };
}

function buildRegistryClass(registrations) {
  const builder = createClassFileBuilder({ className: "cju" });
  const fields = [];
  const instructions = [];
  for (const registration of registrations) {
    fields.push({ name: registration.field, descriptor: "Lcjt;", access_flags: 0x0009 });
    instructions.push(0x12, builder.addString(registration.id));
    for (const newClass of registration.newClasses ?? []) {
      const classIndex = builder.addClass(newClass);
      instructions.push(0xbb, (classIndex >>> 8) & 0xff, classIndex & 0xff);
    }
    for (const factory of registration.factoryCalls ?? (registration.factory ? [registration.factory] : [])) {
      const methodIndex = builder.addMethodRef(factory.owner, factory.name, factory.descriptor);
      instructions.push(0xb8, (methodIndex >>> 8) & 0xff, methodIndex & 0xff);
    }
    const fieldIndex = builder.addFieldRef("cju", registration.field, "Lcjt;");
    instructions.push(0xb3, (fieldIndex >>> 8) & 0xff, fieldIndex & 0xff);
  }
  instructions.push(0xb1);
  return {
    name: "cju.class",
    bytes: builder.build({
      fields,
      methods: [{ name: "<clinit>", descriptor: "()V", access_flags: 0x0008, max_stack: 2, max_locals: 0, code: Buffer.from(instructions) }],
    }),
  };
}

function buildFactoryMethodFixture({
  mode = "leaf",
  missingOwner = false,
  secondFactory = false,
  sameJarHelper = false,
  sameJarHelperCycle = false,
  externalInterface = false,
} = {}) {
  const cjtBuilder = createClassFileBuilder({ className: "cjt" });
  const objectConstructor = cjtBuilder.addMethodRef("java/lang/Object", "<init>", "()V");
  const cjt = cjtBuilder.build({
    methods: [{
      name: "<init>", descriptor: "()V", access_flags: 0x0001, max_stack: 1, max_locals: 1,
      code: Buffer.from([0x2a, 0xb7, (objectConstructor >>> 8) & 0xff, objectConstructor & 0xff, 0xb1]),
    }],
  });
  const buildLeaf = (className, superclass = "cjt") => {
    const builder = createClassFileBuilder({ className, superclass });
    const parentInit = builder.addMethodRef(superclass, "<init>", "()V");
    return builder.build({
      methods: [{
        name: "<init>",
        descriptor: "()V",
        access_flags: 0x0001,
        max_stack: 1,
        max_locals: 1,
        code: Buffer.from([0x2a, 0xb7, (parentInit >>> 8) & 0xff, parentInit & 0xff, 0xb1]),
      }],
    });
  };
  const leaf = buildLeaf("example/LeafBlock");
  const alternate = buildLeaf("example/AlternateBlock");
  const factoryBuilder = createClassFileBuilder({ className: "example/Factory" });
  const leafClass = factoryBuilder.addClass("example/LeafBlock");
  const leafConstructor = factoryBuilder.addMethodRef("example/LeafBlock", "<init>", "()V");
  const traceBuilderHelper = sameJarHelper || sameJarHelperCycle;
  const helperBuilder = createClassFileBuilder({
    className: "example/Builder",
    interfaces: externalInterface ? ["com/mojang/serialization/Keyable"] : [],
  });
  const helperCall = factoryBuilder.addMethodRef("example/Builder", "prepare", "()V");
  const helperSelfCall = helperBuilder.addMethodRef("example/Builder", "prepare", "()V");
  const helperClass = traceBuilderHelper ? helperBuilder.build({
    methods: [{
      name: "prepare", descriptor: "()V", access_flags: 0x0008,
      max_stack: 0, max_locals: 0,
      code: sameJarHelperCycle
        ? Buffer.from([0xb8, (helperSelfCall >>> 8) & 0xff, helperSelfCall & 0xff, 0xb1])
        : Buffer.from([0xb1]),
    }],
  }) : null;
  let factoryCode;
  if (mode === "cycle") {
    const selfCall = factoryBuilder.addMethodRef("example/Factory", "build", "()Lcjt;");
    factoryCode = Buffer.from([0xb8, (selfCall >>> 8) & 0xff, selfCall & 0xff, 0xb0]);
  } else if (mode === "multi-allocation") {
    const alternateClass = factoryBuilder.addClass("example/AlternateBlock");
    const alternateConstructor = factoryBuilder.addMethodRef("example/AlternateBlock", "<init>", "()V");
    factoryCode = Buffer.from([
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0x57,
      0xbb, (alternateClass >>> 8) & 0xff, alternateClass & 0xff, 0x59,
      0xb7, (alternateConstructor >>> 8) & 0xff, alternateConstructor & 0xff, 0xb0,
    ]);
  } else {
    const helperPrefix = traceBuilderHelper
      ? [0xb8, (helperCall >>> 8) & 0xff, helperCall & 0xff]
      : [];
    factoryCode = Buffer.from([
      ...helperPrefix,
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0xb0,
    ]);
  }
  const factory = factoryBuilder.build({
    methods: [{
      name: "build",
      descriptor: "()Lcjt;",
      access_flags: 0x0008,
      max_stack: 2,
      max_locals: 0,
      code: factoryCode,
    }],
  });
  const registryBuilder = createClassFileBuilder({ className: "cju" });
  const field = registryBuilder.addFieldRef("cju", "warpedStem", "Lcjt;");
  const id = registryBuilder.addString("warped_stem");
  const rootFactory = registryBuilder.addMethodRef(
    missingOwner ? "example/MissingFactory" : "example/Factory", "build", "()Lcjt;",
  );
  const initializer = [0x12, id, 0xb8, (rootFactory >>> 8) & 0xff, rootFactory & 0xff];
  if (secondFactory) {
    const secondOwner = registryBuilder.addMethodRef("example/AlternateFactory", "build", "()Lcjt;");
    initializer.push(0xb8, (secondOwner >>> 8) & 0xff, secondOwner & 0xff);
  }
  initializer.push(0xb3, (field >>> 8) & 0xff, field & 0xff, 0xb1);
  const registry = {
    name: "cju.class",
    bytes: registryBuilder.build({
      fields: [{ name: "warpedStem", descriptor: "Lcjt;", access_flags: 0x0009 }],
      methods: [{
        name: "<clinit>", descriptor: "()V", access_flags: 0x0008,
        max_stack: 3, max_locals: 0, code: Buffer.from(initializer),
      }],
    }),
  };
  const classEntries = [
    { name: "cjt.class", bytes: cjt },
    { name: "example/LeafBlock.class", bytes: leaf },
    { name: "example/AlternateBlock.class", bytes: alternate },
    { name: "example/Factory.class", bytes: factory },
    ...(helperClass ? [{ name: "example/Builder.class", bytes: helperClass }] : []),
    registry,
  ].filter((entry) => !(missingOwner && entry.name === "example/Factory.class"));
  const source = { sha1: PINNED_CLIENT_SHA1, sha256: PINNED_CLIENT_SHA256 };
  const audit = buildClassAudit(classEntries, source);
  return { classEntries, audit, source };
}

function buildImplementationFixture({ ambiguous = false, baseCode = Buffer.from([0x04, 0xac]) } = {}) {
  const cjt = createClassFileBuilder({ className: "cjt" }).build();
  const base = createClassFileBuilder({ className: "example/BaseBlock", superclass: "cjt" }).build({
    methods: [{ name: "sample", descriptor: "()I", access_flags: 0x0001, code: baseCode }],
  });
  const marker = createClassFileBuilder({
    className: "example/Marker",
    classAccessFlags: 0x0601,
  }).build();
  const leaf = createClassFileBuilder({
    className: "example/LeafBlock",
    superclass: "example/BaseBlock",
    interfaces: ["example/Marker"],
  }).build();
  const override = createClassFileBuilder({ className: "example/OverrideBlock", superclass: "example/BaseBlock" }).build({
    methods: [{ name: "sample", descriptor: "()I", access_flags: 0x0001, code: Buffer.from([0x05, 0xac]) }],
  });
  const registry = buildRegistryClass([
    { id: "stone", field: "stone", newClasses: ambiguous
      ? ["example/LeafBlock", "example/OverrideBlock"]
      : ["example/LeafBlock"] },
    { id: "dirt", field: "dirt", newClasses: ["example/OverrideBlock"] },
  ]);
  const classEntries = [
    { name: "cjt.class", bytes: cjt },
    { name: "example/BaseBlock.class", bytes: base },
    { name: "example/Marker.class", bytes: marker },
    { name: "example/LeafBlock.class", bytes: leaf },
    { name: "example/OverrideBlock.class", bytes: override },
    registry,
  ];
  const source = { sha1: PINNED_CLIENT_SHA1, sha256: PINNED_CLIENT_SHA256 };
  const audit = buildClassAudit(classEntries, source);
  return { classEntries, audit, source };
}

test("lossless source extraction pairs registry IDs to exact classes and round-trips class, constant-pool and method bytes", () => {
  const fixture = buildImplementationFixture();
  const originalAudit = JSON.stringify(fixture.audit);
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 2 },
  );
  assert.equal(extraction.coverage.status, "complete");
  assert.equal(extraction.coverage.registry_id_count, 2);
  assert.equal(extraction.coverage.registrations_with_implementation_class_count, 2);
  assert.deepEqual(extraction.registrations.map((entry) => [entry.block_id, entry.implementation_class]), [
    ["minecraft:dirt", "example.OverrideBlock"],
    ["minecraft:stone", "example.LeafBlock"],
  ]);
  assert.equal(extraction.classes.some((entry) => entry.class_name === "cju"), true);
  assert.equal(extraction.classes.some((entry) => entry.class_name === "example.Marker"), true);

  const classByName = new Map(extraction.classes.map((entry) => [entry.class_name, entry]));
  for (const row of extraction.classes) {
    const exactBytes = Buffer.from(row.class_bytes_base64, "base64");
    assert.deepEqual(exactBytes, fixture.classEntries.find((entry) => entry.name === row.class_file_entry).bytes);
    assert.equal(crypto.createHash("sha256").update(exactBytes).digest("hex"), row.class_file_sha256);
    const poolBytes = Buffer.from(row.constant_pool_bytes.bytes_base64, "base64");
    assert.equal(poolBytes.length, row.constant_pool_bytes.byte_length);
    assert.equal(crypto.createHash("sha256").update(poolBytes).digest("hex"), row.constant_pool_bytes.sha256);
    for (const method of row.methods.filter((entry) => entry.has_code)) {
      const body = Buffer.from(method.bytecode_base64, "base64");
      assert.equal(body.length, method.code_length);
      assert.equal(crypto.createHash("sha256").update(body).digest("hex"), method.bytecode_sha256);
    }
  }
  const baseMethod = classByName.get("example.BaseBlock").methods.find((entry) => entry.name === "sample");
  assert.deepEqual(Buffer.from(baseMethod.bytecode_base64, "base64"), Buffer.from([0x04, 0xac]));
  assert.equal(JSON.stringify(fixture.audit), originalAudit, "the C94 class audit must remain unchanged");
  assert.equal(Object.hasOwn(extraction, "canonical_status"), false);
  assert.equal(extraction.manifest.coverage.complete, true);
});

test("includeRaw retains the structured bytecode summary and exact body hash for every helper method", () => {
  const fixture = buildFactoryMethodFixture();
  const parsed = parseClassFile(
    fixture.classEntries.find((entry) => entry.name === "example/Factory.class").bytes,
    "example/Factory.class",
    { includeRaw: true },
  );
  const helper = parsed.methods.find((entry) => entry.name === "build" && entry.descriptor === "()Lcjt;");
  assert.equal(helper.has_code, true);
  assert.equal(helper.bytecode_summary.new_classes.length, 1);
  assert.deepEqual(helper.bytecode_summary.new_classes[0], { pc: 0, class_name: "example.LeafBlock" });
  assert.deepEqual(helper.bytecode_summary.method_invocations.map((entry) => [entry.pc, entry.opcode, entry.owner, entry.name, entry.descriptor]), [
    [4, "b7", "example.LeafBlock", "<init>", "()V"],
  ]);
  const bytes = Buffer.from(helper.bytecode_base64, "base64");
  assert.equal(crypto.createHash("sha256").update(bytes).digest("hex"), helper.bytecode_sha256);
});

test("same-JAR non-platform helper bodies and their exact call sites are retained", () => {
  const fixture = buildFactoryMethodFixture({ sameJarHelper: true, externalInterface: true });
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  );
  const registration = extraction.registrations.find((entry) => entry.block_id === "minecraft:warped_stem");
  const helper = extraction.factory_helper_methods.find((entry) =>
    entry.method_key === "example.Builder.prepare()V");
  assert.ok(helper);
  assert.equal(helper.class_name, "example.Builder");
  assert.equal(helper.code_length, 1);
  assert.equal(helper.bytecode_sha256, crypto.createHash("sha256")
    .update(Buffer.from(helper.bytecode_base64, "base64")).digest("hex"));
  assert.ok(registration.factory_call_trace.same_jar_helper_call_edges.some((edge) =>
    edge.target_class === "example.Builder" && edge.target_method === "prepare" &&
    edge.target_descriptor === "()V" && edge.call_pc === 0 && edge.resolution === "same_jar_method"));
  assert.equal(extraction.classes.some((entry) => entry.class_name === "example.Builder"), true);
  assert.equal(extraction.external_dependency_references.some((entry) =>
    entry.class_name === "com.mojang.serialization.Keyable" &&
    entry.references.some((reference) => reference.relation === "interface" &&
      reference.referring_class === "example.Builder")), true);
  assert.equal(extraction.classes.some((entry) =>
    entry.class_name === "com.mojang.serialization.Keyable"), false);
});

test("same-JAR helper call-edge budget fails closed instead of silently truncating evidence", () => {
  const fixture = buildFactoryMethodFixture({ sameJarHelper: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries,
    fixture.audit,
    fixture.source,
    { expectedRegistrationCount: 1, maxFactoryCallEdges: 2 },
  ), /same-JAR helper call-edge budget exceeded/);
});

test("same-JAR non-platform helper call cycles fail closed", () => {
  const fixture = buildFactoryMethodFixture({ sameJarHelperCycle: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  ), /cyclic same-JAR helper call graph/);
});

test("registry helper-returned subclass resolves through NEW, matching constructor and ARETURN dataflow", () => {
  const fixture = buildFactoryMethodFixture();
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  );
  const registration = extraction.registrations.find((entry) => entry.block_id === "minecraft:warped_stem");
  assert.equal(registration.implementation_class, "example.LeafBlock");
  assert.equal(registration.implementation_class_resolution, "helper_returned_new_block_allocation");
  assert.deepEqual(registration.factory_call_trace.root_factory_calls.map((entry) => [entry.pc, entry.opcode, entry.owner, entry.name, entry.descriptor]), [
    [2, "b8", "example.Factory", "build", "()Lcjt;"],
  ]);
  assert.deepEqual(registration.factory_call_trace.terminal_allocations.map((entry) => [
    entry.class_name, entry.allocation_pc, entry.constructor_pc, entry.constructor_descriptor, entry.areturn_pc,
  ]), [["example.LeafBlock", 0, 4, "()V", 7]]);
  assert.equal(extraction.factory_helper_methods.length, 3);
  const helper = extraction.factory_helper_methods.find((entry) =>
    entry.method_key === "example.Factory.build()Lcjt;");
  assert.ok(helper);
  assert.equal(helper.class_name, "example.Factory");
  assert.equal(helper.descriptor, "()Lcjt;");
  assert.equal(Buffer.from(helper.bytecode_base64, "base64").length, helper.code_length);
  assert.equal(crypto.createHash("sha256").update(Buffer.from(helper.bytecode_base64, "base64")).digest("hex"), helper.bytecode_sha256);
  assert.equal(extraction.classes.some((entry) => entry.class_name === "example.Factory"), true);
});

test("factory resolver fails closed for helper cycles, missing helper bytes, multiple allocations and ambiguous root calls", () => {
  const cycle = buildFactoryMethodFixture({ mode: "cycle" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    cycle.classEntries, cycle.audit, cycle.source, { expectedRegistrationCount: 1 },
  ), /cyclic factory helper call graph/);

  const missing = buildFactoryMethodFixture({ missingOwner: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    missing.classEntries, missing.audit, missing.source, { expectedRegistrationCount: 1 },
  ), /missing class bytes for factory helper example\.MissingFactory/);

  const multiple = buildFactoryMethodFixture({ mode: "multi-allocation" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    multiple.classEntries, multiple.audit, multiple.source, { expectedRegistrationCount: 1 },
  ), /multiple concrete block allocations/);

  const ambiguous = buildFactoryMethodFixture({ secondFactory: true });
  const alternateBuilder = createClassFileBuilder({ className: "example/AlternateFactory" });
  const alternateLeaf = alternateBuilder.addClass("example/AlternateBlock");
  const alternateConstructor = alternateBuilder.addMethodRef("example/AlternateBlock", "<init>", "()V");
  const alternateFactory = alternateBuilder.build({
    methods: [{
      name: "build", descriptor: "()Lcjt;", access_flags: 0x0008, max_stack: 2, max_locals: 0,
      code: Buffer.from([
        0xbb, (alternateLeaf >>> 8) & 0xff, alternateLeaf & 0xff, 0x59,
        0xb7, (alternateConstructor >>> 8) & 0xff, alternateConstructor & 0xff, 0xb0,
      ]),
    }],
  });
  const entries = [...ambiguous.classEntries, { name: "example/AlternateFactory.class", bytes: alternateFactory }];
  const audit = buildClassAudit(entries, ambiguous.source);
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    entries, audit, ambiguous.source, { expectedRegistrationCount: 1 },
  ), /ambiguous block implementation mapping for minecraft:warped_stem/);
});

test("inherited and overridden source method bodies resolve to the nearest pinned class declaration", () => {
  const fixture = buildImplementationFixture();
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 2 },
  );
  const inherited = resolveExtractedMethodBody(extraction, "example.LeafBlock", "sample", "()I");
  assert.equal(inherited.declaring_class, "example.BaseBlock");
  assert.equal(inherited.resolution, "inherited");
  assert.deepEqual(Buffer.from(inherited.method.bytecode_base64, "base64"), Buffer.from([0x04, 0xac]));
  const overridden = resolveExtractedMethodBody(extraction, "example.OverrideBlock", "sample", "()I");
  assert.equal(overridden.declaring_class, "example.OverrideBlock");
  assert.equal(overridden.resolution, "declared");
  assert.deepEqual(Buffer.from(overridden.method.bytecode_base64, "base64"), Buffer.from([0x05, 0xac]));
  assert.deepEqual(extraction.implementation_classes.find((entry) => entry.class_name === "example.LeafBlock").interface_closure,
    ["example.Marker"]);
});

test("lossless implementation extraction is deterministic regardless of source entry enumeration order", () => {
  const fixture = buildImplementationFixture();
  const first = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 2 },
  );
  const second = extractRegisteredVanillaBlockImplementationSource(
    [...fixture.classEntries].reverse(), fixture.audit, fixture.source, { expectedRegistrationCount: 2 },
  );
  assert.equal(JSON.stringify(first), JSON.stringify(second));
});

test("implementation extraction fails closed for ambiguous mappings, missing ancestors, unsupported tags and truncated methods", () => {
  const ambiguous = buildImplementationFixture({ ambiguous: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    ambiguous.classEntries, ambiguous.audit, ambiguous.source, { expectedRegistrationCount: 2 },
  ), /ambiguous block implementation mapping for minecraft:stone/);

  const missing = buildImplementationFixture();
  const missingEntries = missing.classEntries.filter((entry) => entry.name !== "example/BaseBlock.class");
  const missingAudit = buildClassAudit(missingEntries, missing.source);
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    missingEntries, missingAudit, missing.source, { expectedRegistrationCount: 2 },
  ), /missing class bytes for superclass example\.BaseBlock/);

  const unsupported = Buffer.from(missing.classEntries.find((entry) => entry.name === "cjt.class").bytes);
  unsupported[10] = 0x7f;
  assert.throws(() => parseClassFile(unsupported, "cjt.class"), /unsupported constant-pool tag 127/);

  const truncated = buildImplementationFixture({ baseCode: Buffer.from([0x10]) });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    truncated.classEntries, truncated.audit, truncated.source, { expectedRegistrationCount: 2 },
  ), /truncated JVM opcode operands/);
});

test("implementation extraction verifies each extracted class against the C94 per-class hash", () => {
  const fixture = buildImplementationFixture();
  const tampered = fixture.classEntries.map((entry) => {
    if (entry.name !== "example/BaseBlock.class") return entry;
    const bytes = Buffer.from(entry.bytes);
    const index = bytes.indexOf(Buffer.from([0x04, 0xac]));
    assert.notEqual(index, -1);
    bytes[index] = 0x05;
    return { ...entry, bytes };
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    tampered, fixture.audit, fixture.source, { expectedRegistrationCount: 2 },
  ), /class hash mismatch for example\.BaseBlock/);
});

