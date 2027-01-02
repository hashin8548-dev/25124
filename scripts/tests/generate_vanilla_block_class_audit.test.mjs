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
  assert.equal(Object.hasOwn(initializer.bytecode_summary,"constant_loads"),false);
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
        const exceptionTableCount = method.exception_table_count ?? 0;
        if (!Number.isInteger(exceptionTableCount) || exceptionTableCount < 0 || exceptionTableCount > 65535) {
          throw new Error("invalid synthetic Code exception-table count");
        }
        const exceptionTableBytes = method.exception_table_bytes
          ? Buffer.from(method.exception_table_bytes)
          : Buffer.alloc(exceptionTableCount * 8);
        if (exceptionTableBytes.length !== exceptionTableCount * 8) {
          throw new Error("synthetic Code exception-table byte length mismatch");
        }
        const codeAttribute = code === null ? null : Buffer.concat([
          u2(method.max_stack ?? 2),
          u2(method.max_locals ?? 1),
          u4(code.length),
          code,
          u2(exceptionTableCount),
          exceptionTableBytes,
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
  const registrarIndex = builder.addMethodRef("cju", "a", "(Ljava/lang/String;Lcjt;)Lcjt;");
  for (const registration of registrations) {
    fields.push({ name: registration.field, descriptor: "Lcjt;", access_flags: 0x0009 });
    instructions.push(0x12, builder.addString(registration.id));
    for (const newClass of registration.newClasses ?? []) {
      const classIndex = builder.addClass(newClass);
      const constructorIndex = builder.addMethodRef(newClass, "<init>", "()V");
      if (registration.blockConstructorBeforeNew) {
        instructions.push(0xb7, (constructorIndex >>> 8) & 0xff, constructorIndex & 0xff);
      }
      instructions.push(0xbb, (classIndex >>> 8) & 0xff, classIndex & 0xff, 0x59);
      if (!registration.omitBlockConstructor) {
        instructions.push(0xb7, (constructorIndex >>> 8) & 0xff, constructorIndex & 0xff);
        if (registration.duplicateBlockConstructor) {
          instructions.push(0xb7, (constructorIndex >>> 8) & 0xff, constructorIndex & 0xff);
        }
      }
    }
    for (const factory of registration.factoryCalls ?? (registration.factory ? [registration.factory] : [])) {
      const methodIndex = builder.addMethodRef(factory.owner, factory.name, factory.descriptor);
      instructions.push(0xb8, (methodIndex >>> 8) & 0xff, methodIndex & 0xff);
    }
    instructions.push(0xb8, (registrarIndex >>> 8) & 0xff, registrarIndex & 0xff);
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
  sameJarHelperExceptionTable = false,
  externalInterface = false,
  externalSuperclass = false,
  registryShape = {},
} = {}) {
  const registryShapeConfig = registryShape ?? {};
  const cjtBuilder = createClassFileBuilder({ className: "cjt" });
  const objectConstructor = cjtBuilder.addMethodRef("java/lang/Object", "<init>", "()V");
  const cjt = cjtBuilder.build({
    methods: [{
      name: "<init>", descriptor: "()V", access_flags: 0x0001, max_stack: 1, max_locals: 1,
      code: Buffer.from([0x2a, 0xb7, (objectConstructor >>> 8) & 0xff, objectConstructor & 0xff, 0xb1]),
    }],
  });
  const buildLeaf = (className, superclass = "cjt", extraDescriptors = []) => {
    const builder = createClassFileBuilder({ className, superclass });
    const parentInit = builder.addMethodRef(superclass, "<init>", "()V");
    const methods = [{
      name: "<init>", descriptor: "()V", access_flags: 0x0001, max_stack: 1, max_locals: 1,
      code: Buffer.from([0x2a, 0xb7, (parentInit >>> 8) & 0xff, parentInit & 0xff, 0xb1]),
    }];
    for (const descriptor of extraDescriptors) {
      methods.push({
        name: "<init>", descriptor, access_flags: 0x0001, max_stack: 1, max_locals: 2,
        code: Buffer.from([0x2a, 0xb7, (parentInit >>> 8) & 0xff, parentInit & 0xff, 0xb1]),
      });
    }
    return builder.build({ methods });
  };
  const leaf = buildLeaf("example/LeafBlock", "cjt", mode === "fconst2" ? ["(F)V"] : []);
  const alternate = buildLeaf("example/AlternateBlock");
  const helperBuilder = createClassFileBuilder({
    className: "example/Builder",
    superclass: externalSuperclass ? "com/mojang/serialization/Codec" : "java/lang/Object",
    interfaces: externalInterface ? ["com/mojang/serialization/Keyable"] : [],
  });

  const nonBlockBuilder = createClassFileBuilder({ className: "example/NonBlock" });
  const nonBlockObjectConstructor = nonBlockBuilder.addMethodRef("java/lang/Object", "<init>", "()V");
  const nonBlock = nonBlockBuilder.build({
    methods: [{
      name: "<init>", descriptor: "()V", access_flags: 0x0001, max_stack: 1, max_locals: 1,
      code: Buffer.from([0x2a, 0xb7, (nonBlockObjectConstructor >>> 8) & 0xff,
        nonBlockObjectConstructor & 0xff, 0xb1]),
    }],
  });
  const registryBuilder = createClassFileBuilder({ className: "cju" });
  const nonBlockClass = registryBuilder.addClass("example/NonBlock");
  const nonBlockConstructor = registryBuilder.addMethodRef("example/NonBlock", "<init>", "()V");
  const rootDescriptor = "(Ldqa;)Lcjt;";
  const rootFactory = registryBuilder.addMethodRef("cju", "a", rootDescriptor);
  const registrar = registryBuilder.addMethodRef("cju", "a", "(Ljava/lang/String;Lcjt;)Lcjt;");
  const field = registryBuilder.addFieldRef("cju", "warpedStem", "Lcjt;");
  const wrongStringField = registryShapeConfig.wrongIdValue
    ? registryBuilder.addFieldRef("cju", "unrelatedId", "Ljava/lang/String;") : null;
  const wrongBlockField = (registryShapeConfig.wrongBlockValue || registryShapeConfig.wrongFactoryValue)
    ? registryBuilder.addFieldRef("cju", "unrelatedBlock", "Lcjt;") : null;
  const id = registryBuilder.addString("warped_stem");
  const idAgain = registryBuilder.addString("warped_stem");
  const leafClass = registryBuilder.addClass("example/LeafBlock");
  const leafConstructor = registryBuilder.addMethodRef(
    "example/LeafBlock", "<init>", mode === "fconst2" ? "(F)V" : "()V",
  );
  const alternateClass = registryBuilder.addClass("example/AlternateBlock");
  const alternateConstructor = registryBuilder.addMethodRef("example/AlternateBlock", "<init>", "()V");

  const helperCall = registryBuilder.addMethodRef("example/Builder", "prepare", "()V");
  const helperSelfCall = helperBuilder.addMethodRef("example/Builder", "prepare", "()V");
  const helperClass = (sameJarHelper || sameJarHelperCycle) ? helperBuilder.build({
    methods: [{
      name: "prepare", descriptor: "()V", access_flags: 0x0008, max_stack: 0, max_locals: 0,
      code: sameJarHelperCycle
        ? Buffer.from([0xb8, (helperSelfCall >>> 8) & 0xff, helperSelfCall & 0xff, 0xb1])
        : Buffer.from([0xb1]),
      exception_table_count: sameJarHelperExceptionTable ? 1 : 0,
    }],
  }) : null;

  let factoryCode;
  if (mode === "cycle") {
    factoryCode = Buffer.from([0x2a, 0xb8, (rootFactory >>> 8) & 0xff, rootFactory & 0xff, 0xb0]);
  } else if (mode === "multi-allocation") {
    factoryCode = Buffer.from([
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff,
      0xbb, (alternateClass >>> 8) & 0xff, alternateClass & 0xff, 0x59,
      0xb7, (alternateConstructor >>> 8) & 0xff, alternateConstructor & 0xff, 0xb0,
    ]);
  } else if (mode === "fconst2") {
    factoryCode = Buffer.from([
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59, 0x0d,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0xb0,
    ]);
  } else if (mode === "category2-getstatic") {
    const fieldRef = registryBuilder.addFieldRef("cju", "wideValue", "J");
    factoryCode = Buffer.from([0xb2, (fieldRef >>> 8) & 0xff, fieldRef & 0xff, 0xb0]);
  } else if (mode === "category2-return") {
    const methodRef = registryBuilder.addMethodRef("cju", "wideValue", "()J");
    factoryCode = Buffer.from([0xb8, (methodRef >>> 8) & 0xff, methodRef & 0xff, 0xb0]);
  } else if (mode === "category2-parameter") {
    const methodRef = registryBuilder.addMethodRef("cju", "wideParameter", "(J)V");
    factoryCode = Buffer.from([0xb8, (methodRef >>> 8) & 0xff, methodRef & 0xff, 0xb0]);
  } else if (mode === "extra-stack") {
    factoryCode = Buffer.from([
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0x0d, 0xb0,
    ]);
  } else if (mode === "trailing-after-areturn") {
    factoryCode = Buffer.from([
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0xb0, 0x0d,
    ]);
  } else if (mode === "dup2") {
    factoryCode = Buffer.from([0x5c, 0xb0]);
  } else if (mode === "pop2") {
    factoryCode = Buffer.from([0x58, 0xb0]);
  } else if (mode === "wide") {
    factoryCode = Buffer.from([0xc4, 0x15, 0x00, 0x01, 0xb0]);
  } else if (mode === "branch") {
    factoryCode = Buffer.from([0xa7, 0x00, 0x00, 0xb0]);
  } else if (mode === "other-return") {
    factoryCode = Buffer.from([0xb1]);
  } else if (mode === "unknown-return-token") {
    factoryCode = Buffer.from([0x2a, 0xb0]);
  } else {
    const helperPrefix = sameJarHelper || sameJarHelperCycle
      ? [0xb8, (helperCall >>> 8) & 0xff, helperCall & 0xff]
      : [];
    factoryCode = Buffer.from([
      ...helperPrefix,
      0xbb, (leafClass >>> 8) & 0xff, leafClass & 0xff, 0x59,
      0xb7, (leafConstructor >>> 8) & 0xff, leafConstructor & 0xff, 0xb0,
    ]);
  }

  const factoryMethod = {
    name: "a", descriptor: rootDescriptor, access_flags: 0x0008,
    max_stack: 3, max_locals: 1, code: factoryCode,
    exception_table_count: mode === "exception-table" ? 1 : 0,
  };
  const initializer = [];
  const appendFactoryCall = () => initializer.push(
    0x01, 0xb8, (rootFactory >>> 8) & 0xff, rootFactory & 0xff,
  );
  const appendDirectNew = (classIndex) => initializer.push(0xbb, (classIndex >>> 8) & 0xff, classIndex & 0xff);
  const leafConstructorNoArg = registryBuilder.addMethodRef("example/LeafBlock", "<init>", "()V");
  if (registryShapeConfig.constructionBeforeId) appendFactoryCall();
  initializer.push(0x12, id);
  if (registryShapeConfig.wrongIdValue) {
    initializer.push(0x57, 0xb2, (wrongStringField >>> 8) & 0xff, wrongStringField & 0xff);
  }
  if (registryShapeConfig.nonBlockNew) {
    const constructorBeforeNew = registryShapeConfig.nonBlockConstructorBeforeNew === true;
    if (constructorBeforeNew) {
      initializer.push(0xb7, (nonBlockConstructor >>> 8) & 0xff, nonBlockConstructor & 0xff);
    }
    appendDirectNew(nonBlockClass);
    if (!constructorBeforeNew && !registryShapeConfig.omitNonBlockConstructor) {
      initializer.push(0x59, 0xb7, (nonBlockConstructor >>> 8) & 0xff, nonBlockConstructor & 0xff);
      if (registryShapeConfig.duplicateNonBlockConstructor) {
        initializer.push(0xb7, (nonBlockConstructor >>> 8) & 0xff, nonBlockConstructor & 0xff);
      }
      initializer.push(0x57);
    }
  }
  if (registryShapeConfig.duplicateIdString) initializer.push(0x12, idAgain);
  if ((registryShapeConfig.directNewCount ?? (registryShapeConfig.mixedConstruction ? 1 : 0)) > 0) {
    const constructorBeforeNew = registryShapeConfig.blockConstructorBeforeNew === true;
    if (constructorBeforeNew) {
      initializer.push(0xb7, (leafConstructorNoArg >>> 8) & 0xff, leafConstructorNoArg & 0xff);
    }
    appendDirectNew(leafClass);
    if (!constructorBeforeNew && !registryShapeConfig.omitBlockConstructor) {
      initializer.push(0x59, 0xb7, (leafConstructorNoArg >>> 8) & 0xff, leafConstructorNoArg & 0xff);
      if (registryShapeConfig.duplicateBlockConstructor) {
        initializer.push(0xb7, (leafConstructorNoArg >>> 8) & 0xff, leafConstructorNoArg & 0xff);
      }
    }
  }
  if (registryShapeConfig.wrongBlockValue) {
    initializer.push(0x57, 0xb2, (wrongBlockField >>> 8) & 0xff, wrongBlockField & 0xff);
  }
  if ((registryShapeConfig.directNewCount ?? 0) > 1) appendDirectNew(alternateClass);
  if (registryShapeConfig.directOnly !== true && !registryShapeConfig.constructionBeforeId) appendFactoryCall();
  if (registryShapeConfig.wrongFactoryValue) {
    initializer.push(0x57, 0xb2, (wrongBlockField >>> 8) & 0xff, wrongBlockField & 0xff);
  }
  if (registryShapeConfig.unsupportedRegistryOpcode) initializer.push(0x00);
  if (registryShapeConfig.orphanedStackValue) initializer.push(0x01);
  if (secondFactory || registryShapeConfig.secondFactory) appendFactoryCall();
  if (!registryShapeConfig.omitRegistrar) {
    initializer.push(0xb8, (registrar >>> 8) & 0xff, registrar & 0xff);
  }
  if (registryShapeConfig.invocationAfterRegistrar) {
    const extra = registryBuilder.addMethodRef("cju", "extra", "()V");
    initializer.push(0xb8, (extra >>> 8) & 0xff, extra & 0xff);
  }
  if (registryShapeConfig.paddingBeforePutstatic) initializer.push(0x00);
  initializer.push(0xb3, (field >>> 8) & 0xff, field & 0xff, 0xb1);
  const registryMethods = [{
    name: "<clinit>", descriptor: "()V", access_flags: 0x0008,
    max_stack: 4, max_locals: 0, code: Buffer.from(initializer),
  }];
  if (!missingOwner) registryMethods.push(factoryMethod);
  const registry = {
    name: "cju.class",
    bytes: registryBuilder.build({
      fields: [
        { name: "warpedStem", descriptor: "Lcjt;", access_flags: 0x0009 },
        ...(wrongStringField ? [{ name: "unrelatedId", descriptor: "Ljava/lang/String;", access_flags: 0x0009 }] : []),
        ...(wrongBlockField ? [{ name: "unrelatedBlock", descriptor: "Lcjt;", access_flags: 0x0009 }] : []),
      ],
      methods: registryMethods,
    }),
  };
  const classEntries = [
    { name: "cjt.class", bytes: cjt },
    ...(registryShapeConfig.nonBlockNew ? [{ name: "example/NonBlock.class", bytes: nonBlock }] : []),
    { name: "example/LeafBlock.class", bytes: leaf },
    { name: "example/AlternateBlock.class", bytes: alternate },
    ...(helperClass ? [{ name: "example/Builder.class", bytes: helperClass }] : []),
    registry,
  ];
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
  assert.equal(extraction.registry_segment_structure.direct_construction_count, 2);
  assert.equal(extraction.registry_segment_structure.helper_return_count, 0);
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
    fixture.classEntries.find((entry) => entry.name === "cju.class").bytes,
    "cju.class",
    { includeRaw: true },
  );
  const helper = parsed.methods.find((entry) => entry.name === "a" && entry.descriptor === "(Ldqa;)Lcjt;");
  assert.equal(helper.has_code, true);
  assert.ok(Array.isArray(helper.bytecode_summary.constant_loads));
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
  assert.deepEqual(extraction.external_dependency_references, [
    {
      class_name: "com.mojang.serialization.Keyable",
      relation: "interface",
      referring_class: "example.Builder",
      reason: "not_packaged_in_pinned_client_jar",
    },
  ]);
  assert.ok(extraction.classes.find((entry) => entry.class_name === "example.Builder")
    .roles.includes("factory_helper"));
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
    [3, "b8", "cju", "a", "(Ldqa;)Lcjt;"],
  ]);
  assert.deepEqual(registration.factory_call_trace.registrar_call, {
    pc: 6, opcode: "b8", owner: "cju", name: "a", descriptor: "(Ljava/lang/String;Lcjt;)Lcjt;",
  });
  assert.equal(registration.registry_write_pc, 9);
  assert.deepEqual(extraction.registry_segment_structure, {
    expected_registry_segment_count: 1,
    segments_with_one_id_string: 1,
    segments_with_one_registrar: 1,
    segments_with_exclusive_construction_path: 1,
    direct_construction_count: 0,
    helper_return_count: 1,
    unrelated_new_instruction_count: 0,
    block_constructor_count: 0,
    registry_constructor_helper_count: 0,
    registrar_last_invocation_count: 1,
    putstatic_immediately_after_registrar_count: 1,
    segments_with_registrar_argument_provenance: 1,
  });
  assert.deepEqual(registration.factory_call_trace.terminal_allocations.map((entry) => [
    entry.class_name, entry.allocation_pc, entry.constructor_pc, entry.constructor_descriptor, entry.areturn_pc,
  ]), [["example.LeafBlock", 0, 4, "()V", 7]]);
  assert.ok(extraction.factory_helper_methods.length >= 3);
  const helper = extraction.factory_helper_methods.find((entry) =>
    entry.method_key === "cju.a(Ldqa;)Lcjt;");
  assert.ok(helper);
  assert.equal(helper.class_name, "cju");
  assert.equal(helper.descriptor, "(Ldqa;)Lcjt;");
  assert.equal(Buffer.from(helper.bytecode_base64, "base64").length, helper.code_length);
  assert.equal(crypto.createHash("sha256").update(Buffer.from(helper.bytecode_base64, "base64")).digest("hex"), helper.bytecode_sha256);
  assert.equal(extraction.classes.some((entry) => entry.class_name === "cju"), true);
});

test("factory resolver fails closed for helper cycles, missing helper bytes, multiple allocations and ambiguous root calls", () => {
  const cycle = buildFactoryMethodFixture({ mode: "cycle" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    cycle.classEntries, cycle.audit, cycle.source, { expectedRegistrationCount: 1 },
  ), /cyclic factory helper call graph/);

  const missing = buildFactoryMethodFixture({ missingOwner: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    missing.classEntries, missing.audit, missing.source, { expectedRegistrationCount: 1 },
  ), /missing factory helper method cju\.a\(Ldqa;\)Lcjt;/);

  const multiple = buildFactoryMethodFixture({ mode: "multi-allocation" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    multiple.classEntries, multiple.audit, multiple.source, { expectedRegistrationCount: 1 },
  ), /multiple concrete block NEW instructions/);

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
  ), /registry segment contains a non-pinned or ambiguous block-returning helper call/);
});

test("FCONST_2 is accepted as one category-1 float slot in an exact factory return", () => {
  const fixture = buildFactoryMethodFixture({ mode: "fconst2" });
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  );
  const registration = extraction.registrations[0];
  assert.equal(registration.implementation_class, "example.LeafBlock");
  const helper = extraction.factory_helper_methods.find((entry) => entry.method_key === "cju.a(Ldqa;)Lcjt;");
  assert.ok(helper);
  assert.ok(helper.accepted_opcodes.includes("0d"));
  assert.equal(helper.bytecode_summary.code_length, 9);
});

test("factory interpreter rejects exception tables and category-2 values or descriptors", () => {
  const exception = buildFactoryMethodFixture({ mode: "exception-table" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    exception.classEntries, exception.audit, exception.source, { expectedRegistrationCount: 1 },
  ), /factory helper exception tables are unsupported/);
  const getstatic = buildFactoryMethodFixture({ mode: "category2-getstatic" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    getstatic.classEntries, getstatic.audit, getstatic.source, { expectedRegistrationCount: 1 },
  ), /category-2 GETSTATIC is unsupported/);
  const invocation = buildFactoryMethodFixture({ mode: "category2-return" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    invocation.classEntries, invocation.audit, invocation.source, { expectedRegistrationCount: 1 },
  ), /category-2 factory return is unsupported/);
  const parameter = buildFactoryMethodFixture({ mode: "category2-parameter" });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    parameter.classEntries, parameter.audit, parameter.source, { expectedRegistrationCount: 1 },
  ), /category-2 factory parameter is unsupported/);
});

test("factory interpreter rejects dup2/pop2, wide, branches, non-ARETURN and unreachable trailing instructions", () => {
  for (const [mode, pattern] of [
    ["dup2", /unsupported factory helper opcode 0x5c/],
    ["pop2", /unsupported factory helper opcode 0x58/],
    ["wide", /unsupported factory helper opcode 0xc4/],
    ["branch", /unsupported factory helper opcode 0xa7/],
    ["other-return", /unsupported factory helper opcode 0xb1/],
    ["unknown-return-token", /ARETURN has no statically known registered block result/],
    ["trailing-after-areturn", /factory helper must have one final ARETURN/],
    ["extra-stack", /ARETURN leaves extra operand-stack values/],
  ]) {
    const fixture = buildFactoryMethodFixture({ mode });
    assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
      fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
    ), pattern, mode);
  }
});

test("registry segments enforce one ID, exact registrar, one exclusive construction and byte adjacency", () => {
  const cases = [
    [{ duplicateIdString: true }, /exactly one block ID string/],
    [{ omitRegistrar: true }, /exactly one pinned cju registrar invocation/],
    [{ directNewCount: 1 }, /exactly one direct NEW XOR one factory helper call/],
    [{ directOnly: true, directNewCount: 2 }, /multiple direct block NEW instructions/],
    [{ directOnly: true, directNewCount: 0 }, /exactly one direct NEW XOR one factory helper call/],
    [{ invocationAfterRegistrar: true }, /registrar invocation is not the last invocation/],
    [{ paddingBeforePutstatic: true }, /PUTSTATIC must immediately follow the registrar by three bytes/],
    [{ constructionBeforeId: true }, /ID\/construction\/registrar\/PUTSTATIC order is invalid/],
    [{ secondFactory: true }, /non-pinned or ambiguous block-returning helper call/],
  ];
  for (const [registryShape, pattern] of cases) {
    const fixture = buildFactoryMethodFixture({ registryShape });
    assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
      fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
    ), pattern, JSON.stringify(registryShape));
  }
});

test("registry registrar arguments must retain exact ID-literal and construction-value provenance", () => {
  const cases = [
    [{ wrongIdValue: true }, /registrar String argument does not originate from the unique registry ID literal/],
    [{
      wrongBlockValue: true, directNewCount: 1, directOnly: true,
    }, /registrar Block argument does not originate from the uniquely constructed direct NEW allocation/],
    [{ wrongFactoryValue: true }, /registrar Block argument does not originate from the approved factory call/],
  ];
  for (const [registryShape, pattern] of cases) {
    const fixture = buildFactoryMethodFixture({ registryShape });
    assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
      fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
    ), pattern, JSON.stringify(registryShape));
  }
});

test("registry registrar provenance rejects unallowlisted opcodes and unconsumed stack values", () => {
  for (const [registryShape, pattern] of [
    [{ unsupportedRegistryOpcode: true }, /unsupported straight-line registry opcode 0x00/],
    [{ orphanedStackValue: true }, /unexpected operand-stack values remain below registrar arguments/],
  ]) {
    const fixture = buildFactoryMethodFixture({ registryShape });
    assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
      fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
    ), pattern, JSON.stringify(registryShape));
  }
});

test("non-block NEW instructions in a registry segment do not replace its unique block construction path", () => {
  const fixture = buildFactoryMethodFixture({ registryShape: { nonBlockNew: true } });
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  );
  assert.equal(extraction.registrations[0].implementation_class, "example.LeafBlock");
  assert.equal(extraction.registry_segment_structure.helper_return_count, 1);
  assert.equal(extraction.registry_segment_structure.direct_construction_count, 0);
  assert.equal(extraction.registry_segment_structure.unrelated_new_instruction_count, 1);
  assert.equal(extraction.registry_segment_structure.registry_constructor_helper_count, 1);
  assert.equal(extraction.coverage.unrelated_registry_new_instruction_count, 1);
  assert.equal(extraction.coverage.registry_constructor_helper_count, 1);
  const constructorHelper = extraction.registrations[0].registry_constructor_helpers[0];
  const helperClass = extraction.classes.find((entry) => entry.class_name === "example.NonBlock");
  assert.ok(helperClass);
  assert.equal(helperClass.class_file_sha256, constructorHelper.class_file_sha256);
  assert.ok(helperClass.roles.includes("registry_constructor_helper"));
  const constructorMethod = helperClass.methods.find((entry) =>
    entry.name === "<init>" && entry.descriptor === "()V");
  assert.ok(constructorMethod);
  assert.equal(crypto.createHash("sha256")
    .update(Buffer.from(constructorMethod.bytecode_base64, "base64")).digest("hex"),
    constructorMethod.bytecode_sha256);
});

test("same-JAR helper call graph rejects exception tables independently of allocation tracing", () => {
  const fixture = buildFactoryMethodFixture({
    sameJarHelper: true, sameJarHelperExceptionTable: true,
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  ), /same-JAR helper exception tables are unsupported in example\.Builder\.prepare\(\)V/);
});

test("registry constructor helpers require one ordered same-owner constructor and exact pinned bytes", () => {
  const accepted = buildFactoryMethodFixture({ registryShape: { nonBlockNew: true } });
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    accepted.classEntries, accepted.audit, accepted.source, { expectedRegistrationCount: 1 },
  );
  const registration = extraction.registrations[0];
  assert.equal(registration.implementation_class, "example.LeafBlock");
  assert.deepEqual(registration.registry_constructor_helpers.map((entry) => [
    entry.class_name, entry.allocation_pc, entry.constructor_pc,
    entry.constructor_owner, entry.constructor_opcode, entry.constructor_name, entry.constructor_descriptor,
  ]), [["example.NonBlock", 2, 6, "example.NonBlock", "b7", "<init>", "()V"]]);
  const helperClass = extraction.classes.find((entry) => entry.class_name === "example.NonBlock");
  assert.ok(helperClass);
  assert.ok(helperClass.roles.includes("registry_constructor_helper"));
  assert.equal(helperClass.class_file_sha256, registration.registry_constructor_helpers[0].class_file_sha256);
  assert.ok(helperClass.methods.some((entry) => entry.name === "<init>" && entry.descriptor === "()V" &&
    entry.bytecode_sha256 && entry.bytecode_base64));
  assert.equal(extraction.coverage.registry_constructor_helper_count, 1);
  assert.equal(extraction.coverage.unique_registry_constructor_helper_class_count, 1);

  const missingConstructor = buildFactoryMethodFixture({
    registryShape: { nonBlockNew: true, omitNonBlockConstructor: true },
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    missingConstructor.classEntries, missingConstructor.audit, missingConstructor.source,
    { expectedRegistrationCount: 1 },
  ), /exactly one same-owner INVOKESPECIAL <init>/);

  const duplicateConstructor = buildFactoryMethodFixture({
    registryShape: { nonBlockNew: true, duplicateNonBlockConstructor: true },
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    duplicateConstructor.classEntries, duplicateConstructor.audit, duplicateConstructor.source,
    { expectedRegistrationCount: 1 },
  ), /exactly one same-owner INVOKESPECIAL <init>/);

  const beforeNew = buildFactoryMethodFixture({
    registryShape: { nonBlockNew: true, nonBlockConstructorBeforeNew: true },
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    beforeNew.classEntries, beforeNew.audit, beforeNew.source, { expectedRegistrationCount: 1 },
  ), /constructor must follow its NEW and precede the registrar/);

  const withoutClass = accepted.classEntries.filter((entry) => entry.name !== "example/NonBlock.class");
  const withoutClassAudit = buildClassAudit(withoutClass, accepted.source);
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    withoutClass, withoutClassAudit, accepted.source, { expectedRegistrationCount: 1 },
  ), /missing class bytes for registry NEW allocation example\.NonBlock/);

  const tampered = accepted.classEntries.map((entry) => {
    if (entry.name !== "example/NonBlock.class") return entry;
    const bytes = Buffer.from(entry.bytes);
    bytes[bytes.length - 1] ^= 0x01;
    return { ...entry, bytes };
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    tampered, accepted.audit, accepted.source, { expectedRegistrationCount: 1 },
  ), /class hash mismatch for example\.NonBlock/);
});

test("registry block NEW itself requires exactly one ordered same-owner constructor", () => {
  const validDirect = buildFactoryMethodFixture({
    registryShape: { directNewCount: 1, directOnly: true },
  });
  const directExtraction = extractRegisteredVanillaBlockImplementationSource(
    validDirect.classEntries, validDirect.audit, validDirect.source, { expectedRegistrationCount: 1 },
  );
  assert.deepEqual(directExtraction.registrations[0].block_constructor, {
    class_name: "example.LeafBlock",
    allocation_pc: 2,
    constructor_pc: 6,
    constructor_owner: "example.LeafBlock",
    constructor_opcode: "b7",
    constructor_name: "<init>",
    constructor_descriptor: "()V",
  });
  for (const [shape, pattern] of [
    [{ directNewCount: 1, directOnly: true, omitBlockConstructor: true },
      /registered block NEW must have exactly one same-owner INVOKESPECIAL <init>/],
    [{ directNewCount: 1, directOnly: true, duplicateBlockConstructor: true },
      /registered block NEW must have exactly one same-owner INVOKESPECIAL <init>/],
    [{ directNewCount: 1, directOnly: true, blockConstructorBeforeNew: true },
      /registered block constructor must follow its NEW and precede the registrar/],
  ]) {
    const fixture = buildFactoryMethodFixture({ registryShape: shape });
    assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
      fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
    ), pattern);
  }
});

test("external superclass and interface edges are recorded, excluded from source closure and terminate traversal", () => {
  const fixture = buildFactoryMethodFixture({
    sameJarHelper: true, externalInterface: true, externalSuperclass: true,
  });
  const extraction = extractRegisteredVanillaBlockImplementationSource(
    fixture.classEntries, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  );
  assert.deepEqual(extraction.external_dependency_references, [
    {
      class_name: "com.mojang.serialization.Codec",
      relation: "superclass",
      referring_class: "example.Builder",
      reason: "not_packaged_in_pinned_client_jar",
    },
    {
      class_name: "com.mojang.serialization.Keyable",
      relation: "interface",
      referring_class: "example.Builder",
      reason: "not_packaged_in_pinned_client_jar",
    },
  ]);
  assert.equal(extraction.classes.some((entry) =>
    entry.class_name === "com.mojang.serialization.Codec" ||
    entry.class_name === "com.mojang.serialization.Keyable"), false);
  const helper = extraction.classes.find((entry) => entry.class_name === "example.Builder");
  assert.ok(helper.roles.includes("factory_helper"));
  assert.deepEqual(extraction.coverage.external_non_platform_class_count, 2);
});

test("registered implementation, registry and factory helper roots cannot be downgraded to external dependencies", () => {
  const missingFactory = buildFactoryMethodFixture({ missingOwner: true });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    missingFactory.classEntries, missingFactory.audit, missingFactory.source, { expectedRegistrationCount: 1 },
  ), /missing factory helper method cju\.a\(Ldqa;\)Lcjt;/);

  const fixture = buildFactoryMethodFixture();
  const withoutImplementation = fixture.classEntries.filter((entry) => entry.name !== "example/LeafBlock.class");
  const implementationAudit = buildClassAudit(withoutImplementation, fixture.source);
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    withoutImplementation, implementationAudit, fixture.source, { expectedRegistrationCount: 1 },
  ), /missing class bytes for superclass example\.LeafBlock/);

  const withoutRegistry = fixture.classEntries.filter((entry) => entry.name !== "cju.class");
  assert.throws(() => buildClassAudit(withoutRegistry, fixture.source),
    /Blocks registry class cju is absent/);
});

test("factory helper classes require the exact pinned class hash even when ancestry is optional", () => {
  const fixture = buildFactoryMethodFixture({ sameJarHelper: true, externalInterface: true });
  const tampered = fixture.classEntries.map((entry) => {
    if (entry.name !== "example/Builder.class") return entry;
    const bytes = Buffer.from(entry.bytes);
    bytes[bytes.length - 1] ^= 0x01;
    return { ...entry, bytes };
  });
  assert.throws(() => extractRegisteredVanillaBlockImplementationSource(
    tampered, fixture.audit, fixture.source, { expectedRegistrationCount: 1 },
  ), /class hash mismatch for example\.Builder/);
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
  ), /registry segment contains multiple direct block NEW instructions for minecraft:stone/);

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

