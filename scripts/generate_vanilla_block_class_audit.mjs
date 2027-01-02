#!/usr/bin/env node
/**
 * Deterministic, read-only class-file audit for the pinned Minecraft 1.19.2 client JAR.
 *
 * The output is source evidence only. It does not infer complete gameplay behavior,
 * admit catalogue identities, or replace the separate Yarn/Prismarine/source reconciliation.
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { pathToFileURL } from "node:url";
import { readZipDirectory, readZipEntry } from "./audit_voxel_source_catalogue.mjs";

export const PINNED_CLIENT_SHA1 = "055b30d860ead928cba3849ba920c88b6950b654";
export const PINNED_CLIENT_SHA256 = "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db";
export const BLOCKS_REGISTRY_CLASS = "cju";

class ByteCursor {
  constructor(buffer, label) {
    this.buffer = buffer;
    this.label = label;
    this.offset = 0;
  }

  get remaining() { return this.buffer.length - this.offset; }

  ensure(size, what) {
    if (!Number.isSafeInteger(size) || size < 0 || size > this.remaining) {
      throw new Error(this.label + ": truncated " + what + " at byte " + this.offset +
        " (need " + size + ", have " + this.remaining + ")");
    }
  }

  u1(what = "u1") {
    this.ensure(1, what);
    return this.buffer.readUInt8(this.offset++);
  }

  u2(what = "u2") {
    this.ensure(2, what);
    const value = this.buffer.readUInt16BE(this.offset);
    this.offset += 2;
    return value;
  }

  u4(what = "u4") {
    this.ensure(4, what);
    const value = this.buffer.readUInt32BE(this.offset);
    this.offset += 4;
    return value;
  }

  bytes(size, what = "byte array") {
    this.ensure(size, what);
    const value = this.buffer.subarray(this.offset, this.offset + size);
    this.offset += size;
    return value;
  }

  skip(size, what = "attribute") {
    this.ensure(size, what);
    this.offset += size;
  }

  done(what = "structure") {
    if (this.remaining !== 0) {
      throw new Error(this.label + ": unexpected " + this.remaining + " trailing bytes after " + what);
    }
  }
}

function decodeModifiedUtf8(bytes, label) {
  const units = [];
  for (let i = 0; i < bytes.length;) {
    const first = bytes[i++];
    if (first >= 0x01 && first <= 0x7f) {
      units.push(first);
      continue;
    }
    if ((first & 0xe0) === 0xc0) {
      if (i >= bytes.length) throw new Error(label + ": truncated modified UTF-8 two-byte sequence");
      const second = bytes[i++];
      if ((second & 0xc0) !== 0x80) throw new Error(label + ": malformed modified UTF-8 continuation");
      const value = ((first & 0x1f) << 6) | (second & 0x3f);
      if (value !== 0 && value < 0x80) throw new Error(label + ": overlong modified UTF-8 sequence");
      units.push(value);
      continue;
    }
    if ((first & 0xf0) === 0xe0) {
      if (i + 1 >= bytes.length) throw new Error(label + ": truncated modified UTF-8 three-byte sequence");
      const second = bytes[i++];
      const third = bytes[i++];
      if ((second & 0xc0) !== 0x80 || (third & 0xc0) !== 0x80) {
        throw new Error(label + ": malformed modified UTF-8 continuation");
      }
      const value = ((first & 0x0f) << 12) | ((second & 0x3f) << 6) | (third & 0x3f);
      if (value < 0x800) throw new Error(label + ": overlong modified UTF-8 sequence");
      units.push(value);
      continue;
    }
    throw new Error(label + ": invalid modified UTF-8 leading byte 0x" + first.toString(16));
  }
  let value = "";
  for (let i = 0; i < units.length; i += 8192) {
    value += String.fromCharCode(...units.slice(i, i + 8192));
  }
  return value;
}

function readConstantPool(cursor) {
  const count = cursor.u2("constant_pool_count");
  if (count < 1) throw new Error(cursor.label + ": constant_pool_count must be nonzero");
  const pool = new Array(count).fill(null);
  for (let index = 1; index < count; index++) {
    const tag = cursor.u1("constant-pool tag");
    let entry;
    switch (tag) {
      case 1: {
        const length = cursor.u2("CONSTANT_Utf8 length");
        entry = { tag, value: decodeModifiedUtf8(cursor.bytes(length, "CONSTANT_Utf8 bytes"), cursor.label) };
        break;
      }
      case 3:
      case 4:
        entry = { tag, bits: cursor.u4("numeric constant") };
        break;
      case 5:
      case 6:
        entry = { tag, high: cursor.u4("wide constant high bits"), low: cursor.u4("wide constant low bits") };
        pool[index] = entry;
        index++;
        if (index < count) pool[index] = { tag: "reserved" };
        continue;
      case 7:
      case 8:
      case 16:
      case 19:
      case 20:
        entry = { tag, index: cursor.u2("constant-pool index") };
        break;
      case 9:
      case 10:
      case 11:
      case 12:
      case 17:
      case 18:
        entry = { tag, first: cursor.u2("constant-pool first index"), second: cursor.u2("constant-pool second index") };
        break;
      case 15:
        entry = { tag, reference_kind: cursor.u1("method-handle reference kind"), index: cursor.u2("method-handle reference index") };
        break;
      default:
        throw new Error(cursor.label + ": unsupported constant-pool tag " + tag + " at index " + index);
    }
    pool[index] = entry;
  }
  return pool;
}

function cpEntry(pool, index, expectedTag, label) {
  const entry = pool[index];
  if (!entry || entry.tag === "reserved" || (expectedTag && ![].concat(expectedTag).includes(entry.tag))) {
    throw new Error(label + ": invalid constant-pool reference #" + index +
      (expectedTag ? " (expected tag " + [].concat(expectedTag).join("/") + ")" : ""));
  }
  return entry;
}

function cpUtf8(pool, index, label) {
  return cpEntry(pool, index, 1, label).value;
}

function cpClassName(pool, index, label) {
  const classEntry = cpEntry(pool, index, 7, label);
  return cpUtf8(pool, classEntry.index, label + " class name").replaceAll("/", ".");
}

function cpNameAndType(pool, index, label) {
  const entry = cpEntry(pool, index, 12, label);
  return {
    name: cpUtf8(pool, entry.first, label + " name"),
    descriptor: cpUtf8(pool, entry.second, label + " descriptor"),
  };
}

function cpMemberReference(pool, index, allowedTags, label) {
  const entry = cpEntry(pool, index, allowedTags, label);
  return {
    owner: cpClassName(pool, entry.first, label + " owner"),
    ...cpNameAndType(pool, entry.second, label + " name-and-type"),
  };
}

const NO_OPERAND = new Set([
  ...Array.from({ length: 0x10 }, (_, i) => i),
  ...Array.from({ length: 0x1c }, (_, i) => 0x1a + i),
  ...Array.from({ length: 0x49 }, (_, i) => 0x3b + i),
  ...Array.from({ length: 0x14 }, (_, i) => 0x85 + i),
  ...Array.from({ length: 0x06 }, (_, i) => 0xac + i),
  0xbe, 0xbf, 0xc2, 0xc3,
]);
const TWO_BYTE_OPERAND = new Set([
  0x11, 0x13, 0x14, 0x84,
  ...Array.from({ length: 0x10 }, (_, i) => 0x99 + i),
  0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8,
  0xbb, 0xbd, 0xc0, 0xc1, 0xc6, 0xc7,
]);
const ONE_BYTE_OPERAND = new Set([
  0x10, 0x12,
  ...Array.from({ length: 5 }, (_, i) => 0x15 + i),
  ...Array.from({ length: 5 }, (_, i) => 0x36 + i),
  0xa9, 0xbc,
]);
const FOUR_BYTE_OPERAND = new Set([0xb9, 0xba]);
const THREE_BYTE_OPERAND = new Set([0xc5]);
const FOUR_BYTE_BRANCH = new Set([0xc8, 0xc9]);

function checkedInstructionEnd(code, pc, label) {
  const opcode = code[pc];
  if (opcode === 0xaa || opcode === 0xab) {
    const aligned = pc + 1 + ((4 - ((pc + 1) & 3)) & 3);
    if (aligned + (opcode === 0xaa ? 12 : 8) > code.length) {
      throw new Error(label + ": truncated switch instruction at pc " + pc);
    }
    if (opcode === 0xaa) {
      const low = code.readInt32BE(aligned + 4);
      const high = code.readInt32BE(aligned + 8);
      const entries = high - low + 1;
      if (entries < 1 || entries > 65536) throw new Error(label + ": invalid tableswitch bounds at pc " + pc);
      const end = aligned + 12 + entries * 4;
      if (end > code.length) throw new Error(label + ": truncated tableswitch targets at pc " + pc);
      return end;
    }
    const pairs = code.readInt32BE(aligned + 4);
    if (pairs < 0 || pairs > 65536) throw new Error(label + ": invalid lookupswitch pair count at pc " + pc);
    const end = aligned + 8 + pairs * 8;
    if (end > code.length) throw new Error(label + ": truncated lookupswitch pairs at pc " + pc);
    let previous = -Infinity;
    for (let offset = aligned + 8; offset < end; offset += 8) {
      const key = code.readInt32BE(offset);
      if (key <= previous) throw new Error(label + ": lookupswitch keys are not strictly increasing at pc " + pc);
      previous = key;
    }
    return end;
  }
  if (opcode === 0xc4) {
    if (pc + 1 >= code.length) throw new Error(label + ": truncated wide instruction at pc " + pc);
    const widened = code[pc + 1];
    let wideEnd;
    if (widened === 0x84) wideEnd = pc + 6;
    else if ([0x15, 0x16, 0x17, 0x18, 0x19, 0x36, 0x37, 0x38, 0x39, 0x3a, 0xa9].includes(widened)) {
      wideEnd = pc + 4;
    } else {
      throw new Error(label + ": invalid wide opcode 0x" + widened.toString(16) + " at pc " + pc);
    }
    if (wideEnd > code.length) throw new Error(label + ": truncated wide instruction at pc " + pc);
    return wideEnd;
    throw new Error(label + ": invalid wide opcode 0x" + widened.toString(16) + " at pc " + pc);
  }
  let operands = 0;
  if (NO_OPERAND.has(opcode)) operands = 0;
  else if (ONE_BYTE_OPERAND.has(opcode)) operands = 1;
  else if (TWO_BYTE_OPERAND.has(opcode)) operands = 2;
  else if (FOUR_BYTE_OPERAND.has(opcode) || FOUR_BYTE_BRANCH.has(opcode)) operands = 4;
  else if (THREE_BYTE_OPERAND.has(opcode)) operands = 3;
  else throw new Error(label + ": reserved or unsupported JVM opcode 0x" + opcode.toString(16) + " at pc " + pc);
  const end = pc + 1 + operands;
  if (end > code.length) throw new Error(label + ": truncated JVM opcode operands at pc " + pc);
  if (opcode === 0xb9 && code[pc + 4] !== 0) {
    throw new Error(label + ": invokeinterface reserved byte is nonzero at pc " + pc);
  }
  if (opcode === 0xba && (code[pc + 3] !== 0 || code[pc + 4] !== 0)) {
    throw new Error(label + ": invokedynamic reserved bytes are nonzero at pc " + pc);
  }
  return end;
}

export function summarizeBytecode(code, pool, label = "method bytecode") {
  if (!Buffer.isBuffer(code)) code = Buffer.from(code);
  const field_accesses = [];
  const string_loads = [];
  const new_classes = [];
  const method_invocations = [];
  let instructions = 0;
  for (let pc = 0; pc < code.length;) {
    const opcode = code[pc];
    const end = checkedInstructionEnd(code, pc, label);
    instructions++;
    if (opcode === 0x12 || opcode === 0x13) {
      const index = opcode === 0x12 ? code[pc + 1] : code.readUInt16BE(pc + 1);
      const constant = cpEntry(pool, index, null, label + " ldc");
      if (constant.tag === 8) {
        string_loads.push({ pc, value: cpUtf8(pool, constant.index, label + " string constant") });
      }
    } else if (opcode === 0xbb) {
      new_classes.push({ pc, class_name: cpClassName(pool, code.readUInt16BE(pc + 1), label + " new") });
    } else if (opcode >= 0xb2 && opcode <= 0xb5) {
      const field = cpMemberReference(pool, code.readUInt16BE(pc + 1), 9, label + " field access");
      field_accesses.push({
        pc,
        opcode: opcode.toString(16).padStart(2, "0"),
        owner: field.owner,
        name: field.name,
        descriptor: field.descriptor,
      });
    } else if (opcode >= 0xb6 && opcode <= 0xb9) {
      const method = cpMemberReference(pool, code.readUInt16BE(pc + 1), [10, 11], label + " method invocation");
      method_invocations.push({ pc, opcode: opcode.toString(16).padStart(2, "0"), ...method });
    } else if (opcode === 0xba) {
      const dynamic = cpEntry(pool, code.readUInt16BE(pc + 1), 18, label + " invokedynamic");
      const nameAndType = cpNameAndType(pool, dynamic.second, label + " invokedynamic name-and-type");
      method_invocations.push({
        pc,
        opcode: "ba",
        owner: null,
        ...nameAndType,
        invocation_kind: "invokedynamic",
      });
    }
    pc = end;
  }
  return { code_length: code.length, instruction_count: instructions, field_accesses, string_loads, new_classes, method_invocations };
}

function parseCodeAttribute(bytes, pool, label) {
  const cursor = new ByteCursor(bytes, label + " Code");
  const max_stack = cursor.u2("Code max_stack");
  const max_locals = cursor.u2("Code max_locals");
  const code_length = cursor.u4("Code code_length");
  if (code_length > 65535) throw new Error(label + ": JVM Code code_length exceeds 65535");
  const code = cursor.bytes(code_length, "Code bytecode");
  const exception_count = cursor.u2("Code exception_table_length");
  cursor.skip(exception_count * 8, "Code exception table");
  const nestedAttributeCount = cursor.u2("Code attributes_count");
  for (let index = 0; index < nestedAttributeCount; index++) {
    cpUtf8(pool, cursor.u2("Code nested attribute name"), label + " nested attribute");
    const length = cursor.u4("Code nested attribute length");
    cursor.skip(length, "Code nested attribute body");
  }
  cursor.done("Code attribute");
  return { max_stack, max_locals, code };
}

export function parseClassFile(buffer, entryName = "<class-file>", options = {}) {
  const includeRaw = options?.includeRaw === true;
  if (!Buffer.isBuffer(buffer)) buffer = Buffer.from(buffer);
  const cursor = new ByteCursor(buffer, entryName);
  if (cursor.u4("class-file magic") !== 0xcafebabe) throw new Error(entryName + ": invalid class-file magic");
  const minor_version = cursor.u2("minor_version");
  const major_version = cursor.u2("major_version");
  if (major_version < 45 || major_version > 70) {
    throw new Error(entryName + ": unsupported class-file major version " + major_version);
  }
  const constantPoolStart = cursor.offset;
  const pool = readConstantPool(cursor);
  const constantPoolEnd = cursor.offset;
  const access_flags = cursor.u2("class access_flags");
  const this_class = cpClassName(pool, cursor.u2("this_class"), entryName);
  const superIndex = cursor.u2("super_class");
  const superclass = superIndex === 0 ? null : cpClassName(pool, superIndex, entryName);
  const interfaceCount = cursor.u2("interfaces_count");
  const interfaces = [];
  for (let index = 0; index < interfaceCount; index++) {
    interfaces.push(cpClassName(pool, cursor.u2("interface index"), entryName));
  }

  const fieldCount = cursor.u2("fields_count");
  const fields = [];
  for (let index = 0; index < fieldCount; index++) {
    const flags = cursor.u2("field access_flags");
    const name = cpUtf8(pool, cursor.u2("field name_index"), entryName);
    const descriptor = cpUtf8(pool, cursor.u2("field descriptor_index"), entryName);
    const attributes = cursor.u2("field attributes_count");
    for (let attribute = 0; attribute < attributes; attribute++) {
      cpUtf8(pool, cursor.u2("field attribute_name_index"), entryName);
      cursor.skip(cursor.u4("field attribute_length"), "field attribute body");
    }
    fields.push({ name, descriptor, access_flags: flags });
  }

  const methodCount = cursor.u2("methods_count");
  const methods = [];
  for (let index = 0; index < methodCount; index++) {
    const flags = cursor.u2("method access_flags");
    const name = cpUtf8(pool, cursor.u2("method name_index"), entryName);
    const descriptor = cpUtf8(pool, cursor.u2("method descriptor_index"), entryName);
    const attributes = cursor.u2("method attributes_count");
    let code = null;
    for (let attribute = 0; attribute < attributes; attribute++) {
      const attributeName = cpUtf8(pool, cursor.u2("method attribute_name_index"), entryName);
      const length = cursor.u4("method attribute_length");
      const body = cursor.bytes(length, "method attribute body");
      if (attributeName === "Code") {
        if (code !== null) throw new Error(entryName + ": duplicate Code attribute on " + name + descriptor);
        code = parseCodeAttribute(body, pool, name + descriptor);
      }
    }
    const method = {
      name,
      descriptor,
      kind: "method",
      access_flags: flags,
      code_length: code?.code.length ?? 0,
    };
    const completeBytecodeSummary = includeRaw && code
      ? summarizeBytecode(code.code, pool, entryName + " " + this_class + "." + name + descriptor)
      : null;
    if (includeRaw) {
      const bytecode = code?.code ?? null;
      method.has_code = bytecode !== null;
      method.bytecode_base64 = bytecode === null ? null : bytecode.toString("base64");
      method.bytecode_sha256 = bytecode === null ? null : crypto.createHash("sha256").update(bytecode).digest("hex");
      method.instruction_count = completeBytecodeSummary?.instruction_count ?? 0;
      if (completeBytecodeSummary) method.bytecode_summary = completeBytecodeSummary;
    }
    if (this_class === BLOCKS_REGISTRY_CLASS && name === "<clinit>" && descriptor === "()V") {
      if (!code) throw new Error(entryName + ": Blocks.<clinit> has no Code attribute");
      method.bytecode_summary = completeBytecodeSummary ??
        summarizeBytecode(code.code, pool, entryName + " cju.<clinit>");
    }
    methods.push(method);
  }

  const classAttributeCount = cursor.u2("class attributes_count");
  for (let index = 0; index < classAttributeCount; index++) {
    cpUtf8(pool, cursor.u2("class attribute_name_index"), entryName);
    cursor.skip(cursor.u4("class attribute_length"), "class attribute body");
  }
  cursor.done("class file");
  if (entryName.endsWith(".class")) {
    const expected = entryName.replaceAll("\\", "/").replace(/\.class$/, "").replaceAll("/", ".");
    if (!expected.startsWith("META-INF.versions.") && expected !== this_class) {
      throw new Error(entryName + ": path/internal-name mismatch (" + expected + " != " + this_class + ")");
    }
  }
  const parsed = {
    class_name: this_class,
    superclass,
    interfaces: interfaces.sort(),
    access_flags,
    minor_version,
    major_version,
    fields,
    methods,
  };
  if (includeRaw) {
    const constantPoolBytes = buffer.subarray(constantPoolStart, constantPoolEnd);
    parsed.constant_pool_bytes = {
      encoding: "base64",
      byte_length: constantPoolBytes.length,
      sha256: crypto.createHash("sha256").update(constantPoolBytes).digest("hex"),
      bytes_base64: constantPoolBytes.toString("base64"),
    };
  }
  return parsed;
}

function lexical(left, right) {
  return left < right ? -1 : left > right ? 1 : 0;
}

export function buildClassAudit(classEntries, source = {}) {
  if (!Array.isArray(classEntries) || classEntries.length === 0) {
    throw new Error("class audit requires at least one class entry");
  }
  const classes = [];
  const names = new Set();
  for (const entry of classEntries) {
    const parsed = parseClassFile(entry.bytes, entry.name);
    if (names.has(parsed.class_name)) throw new Error("duplicate class identity " + parsed.class_name);
    names.add(parsed.class_name);
    classes.push({
      ...parsed,
      class_file_entry: entry.name,
      class_file_sha256: crypto.createHash("sha256").update(entry.bytes).digest("hex"),
    });
  }
  classes.sort((a, b) => lexical(a.class_name, b.class_name));
  const registry = classes.find((entry) => entry.class_name === BLOCKS_REGISTRY_CLASS);
  if (!registry) throw new Error("pinned Blocks registry class cju is absent from the client JAR");
  const initializer = registry.methods.find((method) => method.name === "<clinit>" && method.descriptor === "()V");
  if (!initializer?.bytecode_summary) throw new Error("pinned Blocks registry cju.<clinit> was not parsed");
  if (initializer.bytecode_summary.field_accesses.length === 0) {
    throw new Error("pinned Blocks registry cju.<clinit> contains no parsed field accesses");
  }
  return {
    schema_version: 1,
    audit_kind: "minecraft_1_19_2_client_class_file_inventory",
    generated_by: "scripts/generate_vanilla_block_class_audit.mjs",
    source: {
      product: "Minecraft Java Edition",
      version: "1.19.2",
      client_jar_sha1: source.sha1 ?? null,
      client_jar_sha256: source.sha256 ?? null,
    },
    class_file_count: classes.length,
    classes,
  };
}


export const BLOCK_BASE_CLASS = "cjt";
export const EXPECTED_VANILLA_BLOCK_REGISTRATIONS = 933;
export const BLOCK_IMPLEMENTATION_EXTRACTOR_VERSION = "1.1.0";

function isExternalPlatformClass(className) {
  return /^(?:java|javax|jdk|sun|com\.sun)\./.test(className);
}

function descriptorObjectClass(descriptor) {
  if (typeof descriptor !== "string") return null;
  const match = descriptor.match(/\)L([^;]+);$/);
  return match ? match[1].replaceAll("/", ".") : null;
}

function sourceClassHash(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

function descriptorTypes(descriptor) {
  if (typeof descriptor !== "string" || !descriptor.startsWith("(")) {
    throw new Error("invalid JVM method descriptor " + descriptor);
  }
  const parameters = [];
  let index = 1;
  while (index < descriptor.length && descriptor[index] !== ")") {
    const start = index;
    while (descriptor[index] === "[") index++;
    if (descriptor[index] === "L") {
      const end = descriptor.indexOf(";", index);
      if (end < 0) throw new Error("invalid object descriptor " + descriptor);
      index = end + 1;
    } else if ("BCDFIJSZ".includes(descriptor[index] ?? "")) {
      index++;
    } else {
      throw new Error("invalid parameter descriptor " + descriptor);
    }
    parameters.push(descriptor.slice(start, index));
  }
  if (descriptor[index] !== ")" || index + 1 >= descriptor.length) {
    throw new Error("invalid return descriptor " + descriptor);
  }
  return { parameters, returnType: descriptor.slice(index + 1) };
}

function factoryMethodKey(owner, name, descriptor) {
  return owner + "." + name + descriptor;
}

function traceReturnedBlockAllocations(rootCall, getRawClass, classByName, extendsBlock, options = {}) {
  const maxDepth = options.maxFactoryDepth ?? 12;
  const maxMethods = options.maxFactoryMethods ?? 96;
  const activeMethods = new Set();
  const helperMethods = new Map();
  const callEdges = [];
  let methodVisitCount = 0;

  function pop(stack, label) {
    if (stack.length === 0) throw new Error("operand-stack underflow in " + label);
    return stack.pop();
  }

  function analyze(call, depth, callChain) {
    const key = factoryMethodKey(call.owner, call.name, call.descriptor);
    if (depth > maxDepth) throw new Error("factory helper depth limit exceeded at " + key);
    if (activeMethods.has(key)) throw new Error("cyclic factory helper call graph at " + key);
    if (!helperMethods.has(key)) {
      methodVisitCount++;
      if (methodVisitCount > maxMethods) throw new Error("factory helper method budget exceeded at " + key);
    }
    const rawClass = getRawClass(call.owner, "factory helper");
    const method = rawClass.parsed.methods.find((entry) =>
      entry.name === call.name && entry.descriptor === call.descriptor);
    if (!method) throw new Error("missing factory helper method " + key);
    if (!method.has_code || !method.bytecode_base64 || !method.bytecode_summary) {
      throw new Error("factory helper has no complete Code/bytecode summary: " + key);
    }
    helperMethods.set(key, {
      method_key: key,
      class_name: call.owner,
      class_file_entry: rawClass.auditEntry.class_file_entry,
      class_file_sha256: rawClass.class_file_sha256,
      constant_pool_sha256: rawClass.parsed.constant_pool_bytes.sha256,
      name: method.name,
      descriptor: method.descriptor,
      access_flags: method.access_flags,
      code_length: method.code_length,
      instruction_count: method.instruction_count,
      bytecode_sha256: method.bytecode_sha256,
      bytecode_base64: method.bytecode_base64,
      bytecode_summary: method.bytecode_summary,
    });
    activeMethods.add(key);
    try {
      const code = Buffer.from(method.bytecode_base64, "base64");
      const summaryByPc = new Map(method.bytecode_summary.method_invocations.map((entry) => [entry.pc, entry]));
      const allocationEvents = method.bytecode_summary.new_classes
        .filter((entry) => extendsBlock(entry.class_name));
      if (allocationEvents.length > 1) {
        throw new Error("multiple concrete block allocations in " + key + ": " +
          allocationEvents.map((entry) => entry.class_name + "@pc" + entry.pc).join(","));
      }

      const stack = [];
      const locals = [];
      const returnedAllocations = [];
      const label = key;
      for (let pc = 0; pc < code.length;) {
        const opcode = code[pc];
        const end = checkedInstructionEnd(code, pc, label);
        if ((opcode >= 0x99 && opcode <= 0xab) || opcode === 0xc6 || opcode === 0xc7 ||
            opcode === 0xc8 || opcode === 0xc9) {
          throw new Error("factory helper control flow is not statically unique in " + key +
            " at pc " + pc + " opcode " + opcode.toString(16).padStart(2, "0"));
        }

        if (opcode === 0x00) {
          // nop
        } else if (opcode >= 0x01 && opcode <= 0x14) {
          stack.push({ kind: "unknown" });
        } else if (opcode >= 0x15 && opcode <= 0x19) {
          stack.push(locals[code[pc + 1]] ?? { kind: "unknown" });
        } else if (opcode >= 0x1a && opcode <= 0x2d) {
          const group = Math.floor((opcode - 0x1a) / 4);
          const local = (opcode - 0x1a) % 4;
          stack.push(locals[local] ?? { kind: "unknown", load_group: group });
        } else if (opcode >= 0x2e && opcode <= 0x35) {
          pop(stack, label); pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode >= 0x36 && opcode <= 0x3a) {
          locals[code[pc + 1]] = pop(stack, label);
        } else if (opcode >= 0x3b && opcode <= 0x4e) {
          const local = (opcode - 0x3b) % 4;
          locals[local] = pop(stack, label);
        } else if (opcode >= 0x4f && opcode <= 0x56) {
          pop(stack, label); pop(stack, label); pop(stack, label);
        } else if (opcode === 0x57) {
          pop(stack, label);
        } else if (opcode === 0x58) {
          pop(stack, label); pop(stack, label);
        } else if (opcode === 0x59) {
          const value = pop(stack, label); stack.push(value, value);
        } else if (opcode === 0x5a) {
          const a = pop(stack, label), b = pop(stack, label); stack.push(a, b, a);
        } else if (opcode === 0x5b) {
          const a = pop(stack, label), b = pop(stack, label), c = pop(stack, label); stack.push(a, c, b, a);
        } else if (opcode === 0x5c) {
          const a = pop(stack, label), b = pop(stack, label); stack.push(b, a, b, a);
        } else if (opcode === 0x5d) {
          const a = pop(stack, label), b = pop(stack, label), c = pop(stack, label); stack.push(b, a, c, b, a);
        } else if (opcode === 0x5e) {
          const a = pop(stack, label), b = pop(stack, label), c = pop(stack, label), d = pop(stack, label);
          stack.push(b, a, d, c, b, a);
        } else if (opcode === 0x5f) {
          const a = pop(stack, label), b = pop(stack, label); stack.push(a, b);
        } else if (opcode >= 0x60 && opcode <= 0x73) {
          pop(stack, label); pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode >= 0x74 && opcode <= 0x77) {
          pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode >= 0x78 && opcode <= 0x83) {
          pop(stack, label); pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode === 0x84) {
          // iinc mutates an integer local without changing the operand stack.
        } else if (opcode >= 0x85 && opcode <= 0x93) {
          pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode >= 0x94 && opcode <= 0x98) {
          pop(stack, label); pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode >= 0xac && opcode <= 0xaf) {
          pop(stack, label);
        } else if (opcode === 0xb0) {
          const returned = pop(stack, label);
          if (returned?.kind === "allocation") {
            if (!returned.initialized || !returned.constructor_pc) {
              throw new Error("ARETURN does not reference a constructor-initialized NEW in " + key +
                " at pc " + pc);
            }
            returnedAllocations.push({
              class_name: returned.class_name,
              allocation_pc: returned.allocation_pc,
              constructor_pc: returned.constructor_pc,
              constructor_descriptor: returned.constructor_descriptor,
              areturn_pc: pc,
              allocating_method: key,
              call_chain: callChain,
            });
          } else if (returned?.kind === "call") {
            const nestedCall = returned.call;
            const edge = {
              caller_class: call.owner,
              caller_method: call.name,
              caller_descriptor: call.descriptor,
              call_pc: nestedCall.pc,
              opcode: nestedCall.opcode,
              target_class: nestedCall.owner,
              target_method: nestedCall.name,
              target_descriptor: nestedCall.descriptor,
            };
            callEdges.push(edge);
            const nested = analyze(nestedCall, depth + 1, [...callChain, edge]);
            returnedAllocations.push(...nested);
          }
        } else if (opcode === 0xb1) {
          // return
        } else if (opcode === 0xbb) {
          const cpIndex = code.readUInt16BE(pc + 1);
          const allocation = method.bytecode_summary.new_classes.find((entry) => entry.pc === pc);
          if (!allocation) throw new Error("NEW instruction is absent from parsed helper summary at " + key + " pc " + pc);
          stack.push({
            kind: "allocation",
            class_name: allocation.class_name,
            allocation_pc: pc,
            initialized: false,
            constructor_pc: null,
            constructor_descriptor: null,
            constant_pool_index: cpIndex,
          });
        } else if (opcode >= 0xb2 && opcode <= 0xb5) {
          if (opcode === 0xb2) stack.push({ kind: "unknown" });
          else if (opcode === 0xb3) pop(stack, label);
          else if (opcode === 0xb4) { pop(stack, label); stack.push({ kind: "unknown" }); }
          else { pop(stack, label); pop(stack, label); }
        } else if (opcode >= 0xb6 && opcode <= 0xba) {
          const invocation = summaryByPc.get(pc);
          if (!invocation) throw new Error("invocation is absent from parsed helper summary at " + key + " pc " + pc);
          const shape = descriptorTypes(invocation.descriptor);
          for (let index = shape.parameters.length - 1; index >= 0; index--) pop(stack, label);
          const receiver = opcode === 0xb8 || opcode === 0xba ? null : pop(stack, label);
          if (invocation.name === "<init>" && opcode === 0xb7 && receiver?.kind === "allocation") {
            if (receiver.class_name !== invocation.owner) {
              throw new Error("NEW/constructor owner mismatch in " + key + " at pc " + pc +
                ": allocated " + receiver.class_name + " but initialized " + invocation.owner);
            }
            receiver.initialized = true;
            receiver.constructor_pc = pc;
            receiver.constructor_descriptor = invocation.descriptor;
          }
          if (shape.returnType !== "V") {
            const returnClass = descriptorObjectClass(invocation.descriptor);
            if (returnClass && invocation.owner && extendsBlock(returnClass)) {
              stack.push({
                kind: "call",
                call: {
                  pc,
                  opcode: invocation.opcode,
                  owner: invocation.owner,
                  name: invocation.name,
                  descriptor: invocation.descriptor,
                },
              });
            } else {
              stack.push({ kind: "unknown" });
            }
          }
        } else if (opcode === 0xbc || opcode === 0xbd) {
          pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode === 0xbe) {
          pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode === 0xbf || opcode === 0xc2 || opcode === 0xc3) {
          pop(stack, label);
        } else if (opcode === 0xc0) {
          // checkcast preserves the exact reference token on the stack.
        } else if (opcode === 0xc1) {
          pop(stack, label); stack.push({ kind: "unknown" });
        } else if (opcode === 0xc4) {
          const wideOpcode = code[pc + 1];
          const local = code.readUInt16BE(pc + 2);
          if (wideOpcode >= 0x15 && wideOpcode <= 0x19) stack.push(locals[local] ?? { kind: "unknown" });
          else if (wideOpcode >= 0x36 && wideOpcode <= 0x3a) locals[local] = pop(stack, label);
          else if (wideOpcode === 0x84) { /* wide iinc */ }
          else throw new Error("unsupported wide opcode in factory helper " + key + " pc " + pc);
        } else if (opcode === 0xc5) {
          const dimensions = code[pc + 3];
          for (let index = 0; index < dimensions; index++) pop(stack, label);
          stack.push({ kind: "unknown" });
        } else {
          throw new Error("unsupported dataflow opcode in factory helper " + key + " pc " + pc +
            " opcode " + opcode.toString(16).padStart(2, "0"));
        }
        pc = end;
      }
      return returnedAllocations;
    } finally {
      activeMethods.delete(key);
    }
  }

  const callerEdge = {
    caller_class: "cju",
    caller_method: "<clinit>",
    caller_descriptor: "()V",
    call_pc: rootCall.pc,
    opcode: rootCall.opcode,
    target_class: rootCall.owner,
    target_method: rootCall.name,
    target_descriptor: rootCall.descriptor,
  };
  callEdges.push(callerEdge);
  const snapshot = () => ({
    helper_methods: [...helperMethods.values()].sort((left, right) => lexical(left.method_key, right.method_key)),
    call_edges: [...callEdges],
    limits: { max_depth: maxDepth, max_methods: maxMethods, visited_methods: methodVisitCount },
  });
  try {
    const returnedAllocations = analyze(rootCall, 1, [callerEdge]);
    return { returned_allocations: returnedAllocations, ...snapshot() };
  } catch (error) {
    if (error && typeof error === "object") error.factory_trace = snapshot();
    throw error;
  }
}

function traceSameJarHelperCallGraph(rootCall, getRawClass, classByName, options = {}) {
  const maxDepth = options.maxFactoryDepth ?? 12;
  const maxMethods = options.maxFactoryMethods ?? 96;
  const maxCallEdges = options.maxFactoryCallEdges ?? 512;
  const active = new Set();
  const visited = new Set();
  const helperMethods = new Map();
  const callEdges = [];
  let methodVisitCount = 0;

  function findDefinition(className, name, descriptor, lineage = []) {
    if (!className || isExternalPlatformClass(className) || !classByName.has(className)) return null;
    if (lineage.includes(className)) {
      throw new Error("cyclic helper method owner hierarchy: " + [...lineage, className].join(" -> "));
    }
    const rawClass = getRawClass(className, "same-JAR helper owner");
    const method = rawClass.parsed.methods.find((entry) =>
      entry.name === name && entry.descriptor === descriptor);
    if (method) return { class_name: className, rawClass, method };
    const next = [...lineage, className];
    const parents = [rawClass.parsed.superclass, ...rawClass.parsed.interfaces].filter(Boolean);
    for (const parent of parents) {
      const found = findDefinition(parent, name, descriptor, next);
      if (found) return found;
    }
    return null;
  }

  function snapshot() {
    return {
      helper_methods: [...helperMethods.values()].sort((left, right) => lexical(left.method_key, right.method_key)),
      call_edges: [...callEdges],
      limits: {
        max_depth: maxDepth, max_methods: maxMethods, max_call_edges: maxCallEdges,
        visited_methods: methodVisitCount, visited_call_edges: callEdges.length,
      },
    };
  }

  function pushCallEdge(edge) {
    if (callEdges.length >= maxCallEdges) {
      throw new Error("same-JAR helper call-edge budget exceeded (" + maxCallEdges + ")");
    }
    callEdges.push(edge);
  }

  function walk(call, depth, chain) {
    if (!call.owner || isExternalPlatformClass(call.owner) || !classByName.has(call.owner)) return;
    const definition = findDefinition(call.owner, call.name, call.descriptor);
    if (!definition) {
      throw new Error("missing same-JAR helper method " + factoryMethodKey(call.owner, call.name, call.descriptor));
    }
    const key = factoryMethodKey(definition.class_name, call.name, call.descriptor);
    if (depth > maxDepth) throw new Error("same-JAR helper depth limit exceeded at " + key);
    if (active.has(key)) throw new Error("cyclic same-JAR helper call graph at " + key);
    if (visited.has(key)) return;
    methodVisitCount++;
    if (methodVisitCount > maxMethods) throw new Error("same-JAR helper method budget exceeded at " + key);

    const { rawClass, method } = definition;
    const abstractOrNative = (method.access_flags & 0x0500) !== 0;
    if (!abstractOrNative && (!method.has_code || !method.bytecode_base64 || !method.bytecode_summary)) {
      throw new Error("same-JAR helper has no complete Code/bytecode summary: " + key);
    }
    visited.add(key);
    helperMethods.set(key, {
      method_key: key,
      class_name: definition.class_name,
      class_file_entry: rawClass.auditEntry.class_file_entry,
      class_file_sha256: rawClass.class_file_sha256,
      constant_pool_sha256: rawClass.parsed.constant_pool_bytes.sha256,
      name: method.name,
      descriptor: method.descriptor,
      access_flags: method.access_flags,
      has_code: method.has_code,
      code_length: method.code_length,
      instruction_count: method.instruction_count,
      bytecode_sha256: method.bytecode_sha256,
      bytecode_base64: method.bytecode_base64,
      bytecode_summary: method.bytecode_summary,
      call_chain: chain,
    });
    if (abstractOrNative) return;

    active.add(key);
    try {
      const calls = [...method.bytecode_summary.method_invocations].sort((left, right) => left.pc - right.pc);
      for (const invocation of calls) {
        const dynamic = invocation.invocation_kind === "invokedynamic" || !invocation.owner;
        const edge = {
          caller_method: key,
          call_pc: invocation.pc,
          opcode: invocation.opcode,
          target_class: invocation.owner,
          target_method: invocation.name,
          target_descriptor: invocation.descriptor,
          resolution: dynamic ? "invokedynamic_target_not_resolved" :
            isExternalPlatformClass(invocation.owner) ? "platform_reference" :
              !classByName.has(invocation.owner) ? "external_owner_not_in_client_jar" : "same_jar_method",
        };
        pushCallEdge(edge);
        if (edge.resolution === "same_jar_method") {
          const target = findDefinition(invocation.owner, invocation.name, invocation.descriptor);
          if (!target) {
            throw new Error("missing same-JAR helper method " +
              factoryMethodKey(invocation.owner, invocation.name, invocation.descriptor));
          }
          edge.target_declaring_class = target.class_name;
          walk({
            owner: target.class_name,
            name: invocation.name,
            descriptor: invocation.descriptor,
          }, depth + 1, [...chain, edge]);
        }
      }
    } finally {
      active.delete(key);
    }
  }

  const rootEdge = {
    caller_method: "cju.<clinit>()V",
    call_pc: rootCall.pc,
    opcode: rootCall.opcode,
    target_class: rootCall.owner,
    target_method: rootCall.name,
    target_descriptor: rootCall.descriptor,
    resolution: "registry_factory_call",
  };
  pushCallEdge(rootEdge);
  try {
    walk(rootCall, 1, [rootEdge]);
    return snapshot();
  } catch (error) {
    if (error && typeof error === "object") error.same_jar_factory_trace = snapshot();
    throw error;
  }
}

function extractRegistryRegistrations(classAudit, classByName, expectedCount, getRawClass, options = {}) {
  const registry = classByName.get(BLOCKS_REGISTRY_CLASS);
  if (!registry) throw new Error("missing class bytes for registry class " + BLOCKS_REGISTRY_CLASS);
  const initializer = registry.methods.find((method) => method.name === "<clinit>" && method.descriptor === "()V");
  if (!initializer?.bytecode_summary) throw new Error("missing parsed registry initializer cju.<clinit>");
  const writes = initializer.bytecode_summary.field_accesses
    .filter((field) => field.opcode === "b3" && field.owner === BLOCKS_REGISTRY_CLASS &&
      typeof field.descriptor === "string" && /^L[^;]+;$/.test(field.descriptor))
    .sort((left, right) => left.pc - right.pc);
  if (writes.length !== expectedCount) {
    throw new Error("registry mapping coverage mismatch: expected " + expectedCount +
      " object-field writes, found " + writes.length);
  }

  function extendsBlock(className, active = []) {
    if (className === BLOCK_BASE_CLASS) return true;
    if (!className || isExternalPlatformClass(className)) return false;
    if (active.includes(className)) {
      throw new Error("cyclic superclass resolution for " + [...active, className].join(" -> "));
    }
    const entry = classByName.get(className);
    if (!entry) throw new Error("missing class bytes for superclass " + className);
    if (!entry.superclass) return false;
    return extendsBlock(entry.superclass, [...active, className]);
  }

  const registrations = [];
  const helperEvidence = new Map();
  const seenIds = new Set();
  const seenFields = new Set();
  let previousPc = -1;
  for (const field of writes) {
    if (seenFields.has(field.name)) throw new Error("duplicate registry static field mapping " + field.name);
    seenFields.add(field.name);
    const strings = initializer.bytecode_summary.string_loads
      .filter((entry) => entry.pc > previousPc && entry.pc < field.pc);
    const selectedString = strings.at(-1);
    if (!selectedString || typeof selectedString.value !== "string" || selectedString.value.length === 0) {
      throw new Error("missing registry block ID string before cju." + field.name + " at pc " + field.pc);
    }
    const blockId = selectedString.value.includes(":") ? selectedString.value : "minecraft:" + selectedString.value;
    if (!/^minecraft:[a-z0-9_.-]+$/.test(blockId)) {
      throw new Error("unsupported or ambiguous vanilla registry ID string " + JSON.stringify(selectedString.value));
    }
    if (seenIds.has(blockId)) throw new Error("duplicate registry block ID " + blockId);
    seenIds.add(blockId);

    const segmentInvocations = initializer.bytecode_summary.method_invocations
      .filter((entry) => entry.pc > previousPc && entry.pc < field.pc);
    const registrarCall = segmentInvocations.filter((entry) =>
      entry.owner === BLOCKS_REGISTRY_CLASS &&
      entry.descriptor.startsWith("(Ljava/lang/String;Lcjt;)Lcjt;"))
      .at(-1) ?? null;
    const factoryCalls = segmentInvocations
      .filter((entry) => entry !== registrarCall)
      .filter((entry) => {
        const returnClass = descriptorObjectClass(entry.descriptor);
        return returnClass !== null && extendsBlock(returnClass);
      })
      .sort((left, right) => left.pc - right.pc);

    const directAllocations = initializer.bytecode_summary.new_classes
      .filter((entry) => entry.pc > previousPc && entry.pc < field.pc)
      .filter((entry) => extendsBlock(entry.class_name));
    const directClasses = [...new Set(directAllocations.map((entry) => entry.class_name))];
    const tracedAllocations = [];
    const traceMethods = new Map();
    const callEdges = [];
    const sameJarCallEdges = [];
    const traceLimits = [];
    let traceFailure = null;
    for (const call of factoryCalls) {
      try {
        const trace = traceReturnedBlockAllocations(call, getRawClass, classByName, extendsBlock, options);
        tracedAllocations.push(...trace.returned_allocations);
        for (const method of trace.helper_methods) traceMethods.set(method.method_key, method);
        callEdges.push(...trace.call_edges);
        traceLimits.push(trace.limits);
        const callGraph = traceSameJarHelperCallGraph(call, getRawClass, classByName, options);
        for (const method of callGraph.helper_methods) traceMethods.set(method.method_key, method);
        sameJarCallEdges.push(...callGraph.call_edges);
        traceLimits.push(callGraph.limits);
      } catch (error) {
        traceFailure = String(error?.message ?? error);
        for (const method of error?.factory_trace?.helper_methods ?? []) {
          traceMethods.set(method.method_key, method);
        }
        for (const method of error?.same_jar_factory_trace?.helper_methods ?? []) {
          traceMethods.set(method.method_key, method);
        }
        callEdges.push(...(error?.factory_trace?.call_edges ?? []));
        sameJarCallEdges.push(...(error?.same_jar_factory_trace?.call_edges ?? []));
        if (error?.factory_trace?.limits) traceLimits.push(error.factory_trace.limits);
        if (error?.same_jar_factory_trace?.limits) traceLimits.push(error.same_jar_factory_trace.limits);
        break;
      }
    }
    const helperClasses = [...new Set([...traceMethods.values()].map((entry) => entry.class_name))];
    const helperMethodKeys = [...traceMethods.keys()].sort(lexical);
    const terminalClasses = [...new Set(tracedAllocations.map((entry) => entry.class_name))];
    const candidateClasses = [...new Set([...directClasses, ...terminalClasses])];
    const traceSummary = {
      registry_class: BLOCKS_REGISTRY_CLASS,
      initializer: "<clinit>()V",
      segment_start_pc_exclusive: previousPc,
      segment_end_pc_exclusive: field.pc,
      root_factory_calls: factoryCalls.map((entry) => ({
        pc: entry.pc, opcode: entry.opcode, owner: entry.owner, name: entry.name, descriptor: entry.descriptor,
      })),
      registrar_call: registrarCall ? {
        pc: registrarCall.pc, opcode: registrarCall.opcode, owner: registrarCall.owner,
        name: registrarCall.name, descriptor: registrarCall.descriptor,
      } : null,
      helper_method_keys: helperMethodKeys,
      call_edges: callEdges.slice(0, 48),
      same_jar_helper_call_edges: sameJarCallEdges,
      same_jar_helper_method_keys: [...traceMethods.keys()].sort(lexical),
      terminal_allocations: tracedAllocations,
      helper_classes: helperClasses,
      helper_trace_limits: traceLimits,
    };
    if (traceFailure || candidateClasses.length !== 1 || (tracedAllocations.length > 1)) {
      const diagnostic = {
        block_id: blockId,
        reason: traceFailure ?? (candidateClasses.length === 0 ? "no returned concrete block allocation" :
          tracedAllocations.length > 1 ? "multiple returned block allocation paths" : "multiple concrete implementation classes"),
        registry_segment: traceSummary,
        helper_method_diagnostics: [...traceMethods.values()].slice(0, 16).map((entry) => ({
          method_key: entry.method_key, code_length: entry.code_length, bytecode_sha256: entry.bytecode_sha256,
          bytecode_base64: entry.bytecode_base64, bytecode_summary: entry.bytecode_summary,
        })),
      };
      process.stderr.write("[vanilla-block-class-audit] FACTORY_TRACE " + JSON.stringify(diagnostic) + "\n");
      throw new Error("ambiguous block implementation mapping for " + blockId + ": " + diagnostic.reason +
        " (new=" + directClasses.join(",") + "; factory_calls=" + factoryCalls.map((entry) =>
          entry.owner + "." + entry.name + entry.descriptor + "@pc" + entry.pc).join(",") +
        "; terminal=" + terminalClasses.join(",") + ")");
    }

    const implementationClass = candidateClasses[0];
    for (const method of traceMethods.values()) helperEvidence.set(method.method_key, method);
    registrations.push({
      block_id: blockId,
      registry_static_field: field.name,
      registry_field_descriptor: field.descriptor,
      registry_write_pc: field.pc,
      registry_id_string_pc: selectedString.pc,
      registry_id_literal: selectedString.value,
      implementation_class: implementationClass,
      implementation_class_resolution: terminalClasses.includes(implementationClass)
        ? "helper_returned_new_block_allocation"
        : "new_block_subclass_instruction",
      direct_new_class_candidates: directClasses,
      factory_return_class_candidates: terminalClasses,
      factory_call_trace: traceSummary,
      resolution_evidence: {
        registry_class: BLOCKS_REGISTRY_CLASS,
        initializer: "<clinit>()V",
        registry_write_opcode: field.opcode,
        registry_write_owner: field.owner,
        registry_write_descriptor: field.descriptor,
        registry_write_pc: field.pc,
        id_string_pc: selectedString.pc,
        segment_start_pc_exclusive: previousPc,
        root_factory_call_pcs: factoryCalls.map((entry) => entry.pc),
        registrar_call_pc: registrarCall?.pc ?? null,
      },
    });
    previousPc = field.pc;
  }
  if (seenIds.size !== expectedCount || registrations.length !== expectedCount) {
    throw new Error("incomplete registry pairing: " + registrations.length + " writes, " + seenIds.size + " unique IDs");
  }
  return {
    registrations: registrations.sort((left, right) =>
      left.block_id < right.block_id ? -1 : left.block_id > right.block_id ? 1 : 0),
    factory_helper_methods: [...helperEvidence.values()].sort((left, right) =>
      lexical(left.method_key, right.method_key)),
  };
}

export function extractRegisteredVanillaBlockImplementationSource(classEntries,classAudit,source={},options={}) {
  const expectedRegistrationCount = options.expectedRegistrationCount ?? EXPECTED_VANILLA_BLOCK_REGISTRATIONS;
  if (!Array.isArray(classEntries) || !classAudit || !Array.isArray(classAudit.classes)) {
    throw new Error("registered block extraction requires class entries and a parsed class audit");
  }
  const classByName = new Map(classAudit.classes.map((entry) => [entry.class_name, entry]));
  if (classByName.size !== classAudit.classes.length) throw new Error("duplicate class names in class audit");
  const rawEntryByPath = new Map(classEntries.map((entry) => [entry.name,entry.bytes]));
  const rawClassByName = new Map();
  function getRawClass(className, relation = "source") {
    if (rawClassByName.has(className)) return rawClassByName.get(className);
    const auditEntry = classByName.get(className);
    if (!auditEntry) throw new Error("missing class bytes for " + relation + " " + className);
    if (typeof auditEntry.class_file_entry !== "string") {
      throw new Error("missing class-file entry for source class " + className);
    }
    const classBytes = rawEntryByPath.get(auditEntry.class_file_entry);
    if (!classBytes) throw new Error("missing class bytes for " + relation + " " + className);
    const actualHash = sourceClassHash(classBytes);
    if (actualHash !== auditEntry.class_file_sha256) {
      throw new Error("class hash mismatch for " + className + ": audit=" + auditEntry.class_file_sha256 +
        " extracted=" + actualHash);
    }
    const parsed = parseClassFile(classBytes, auditEntry.class_file_entry, { includeRaw: true });
    if (parsed.class_name !== className || parsed.superclass !== auditEntry.superclass ||
        JSON.stringify(parsed.interfaces) !== JSON.stringify(auditEntry.interfaces)) {
      throw new Error("class metadata mismatch between audit and raw bytes for " + className);
    }
    const rawClass = { auditEntry, bytes: classBytes, class_file_sha256: actualHash, parsed };
    rawClassByName.set(className, rawClass);
    return rawClass;
  }
  const registrationResult = extractRegistryRegistrations(
    classAudit, classByName, expectedRegistrationCount, getRawClass, options,
  );
  const registrations = registrationResult.registrations;
  const factoryHelperMethods = registrationResult.factory_helper_methods;
  const extractedClasses = new Map();
  const activeClasses = new Set();
  const roles = new Map();
  const externalReferences = new Map();
  const externalDependencyReferences = new Map();
  function addRole(className,role) {
    if(!roles.has(className)) roles.set(className,new Set());
    roles.get(className).add(role);
  }
  function includeClass(className,relation,referringClass) {
    if(isExternalPlatformClass(className)) {
      if(!externalReferences.has(className)) externalReferences.set(className,[]);
      externalReferences.get(className).push({relation,referring_class:referringClass});
      return;
    }
    const referencedClass=classByName.get(className);
    if(relation==="interface" &&
       (!referencedClass?.class_file_entry || !rawEntryByPath.has(referencedClass.class_file_entry))) {
      if(!externalDependencyReferences.has(className)) externalDependencyReferences.set(className,[]);
      externalDependencyReferences.get(className).push({relation,referring_class:referringClass});
      return;
    }
    if(activeClasses.has(className)) throw new Error("cyclic superclass/interface resolution involving "+className);
    if(extractedClasses.has(className)) return;
    const rawClass=getRawClass(className,relation);
    const auditEntry=rawClass.auditEntry;
    const classBytes=rawClass.bytes;
    const actualHash=rawClass.class_file_sha256;
    const parsed=rawClass.parsed;
    activeClasses.add(className);
    const rawRecord={
      class_name:parsed.class_name,
      class_file_entry:auditEntry.class_file_entry,
      class_file_byte_length:classBytes.length,
      class_file_sha256:actualHash,
      class_bytes_encoding:"base64",
      class_bytes_base64:classBytes.toString("base64"),
      constant_pool_bytes:parsed.constant_pool_bytes,
      access_flags:parsed.access_flags,
      major_version:parsed.major_version,
      minor_version:parsed.minor_version,
      superclass:parsed.superclass,
      interfaces:parsed.interfaces,
      fields:parsed.fields,
      methods:parsed.methods,
    };
    extractedClasses.set(className,rawRecord);
    if(relation==="implementation") addRole(className,"registered_block_implementation");
    else if(relation==="registry") addRole(className,"registry_and_factory_evidence");
    else addRole(className,"superclass_or_interface_closure");
    if(parsed.superclass) includeClass(parsed.superclass,"superclass",className);
    for(const interfaceName of parsed.interfaces) includeClass(interfaceName,"interface",className);
    activeClasses.delete(className);
  }
  for(const registration of registrations) includeClass(registration.implementation_class,"implementation",registration.block_id);
  for(const helper of factoryHelperMethods) includeClass(helper.class_name,"factory_helper",helper.method_key);
  includeClass(BLOCKS_REGISTRY_CLASS,"registry","registry_static_initializers");

  const classes=[...extractedClasses.values()]
    .map((entry)=>({...entry,roles:[...(roles.get(entry.class_name)??[])].sort()}))
    .sort((left,right)=>left.class_name<right.class_name?-1:left.class_name>right.class_name?1:0);
  const extractedByName=new Map(classes.map((entry)=>[entry.class_name,entry]));
  function superclassChain(startClass) {
    const chain=[],seen=new Set(); let current=startClass;
    while(current) {
      if(seen.has(current)) throw new Error("cyclic superclass chain for "+startClass);
      seen.add(current); chain.push(current);
      if(isExternalPlatformClass(current)) break;
      const entry=extractedByName.get(current);
      if(!entry) throw new Error("incomplete superclass resolution for "+startClass+": "+current);
      current=entry.superclass;
    }
    return chain;
  }
  function interfaceClosure(startClass) {
    const result=new Set(),visited=new Set();
    const visit=(name)=>{
      if(isExternalPlatformClass(name) || externalDependencyReferences.has(name)) { result.add(name); return; }
      if(visited.has(name)) return;
      visited.add(name);
      const entry=extractedByName.get(name);
      if(!entry) throw new Error("incomplete interface resolution for "+startClass+": "+name);
      if((entry.access_flags&0x0200)===0) throw new Error("interface lineage references non-interface class "+name+" from "+startClass);
      result.add(name);
      for(const parent of entry.interfaces) visit(parent);
    };
    for(const owner of superclassChain(startClass).filter((name)=>!isExternalPlatformClass(name))) {
      for(const iface of extractedByName.get(owner).interfaces) visit(iface);
    }
    return [...result].sort();
  }
  const implementationClasses=[...new Set(registrations.map((entry)=>entry.implementation_class))].sort().map((className)=>{
    const chain=superclassChain(className),declaredMethods=new Map();
    for(const declaringClass of chain.filter((name)=>!isExternalPlatformClass(name))) {
      for(const method of extractedByName.get(declaringClass).methods) {
        const key=method.name+"\u0000"+method.descriptor;
        if(!declaredMethods.has(key)) declaredMethods.set(key,{
          name:method.name,descriptor:method.descriptor,declaring_class:declaringClass,
          resolution:declaringClass===className?"declared":"inherited",access_flags:method.access_flags,
          has_code:method.has_code,code_length:method.code_length,instruction_count:method.instruction_count,
          bytecode_sha256:method.bytecode_sha256,
        });
      }
    }
    const interfaces=interfaceClosure(className),classMethodKeys=new Set(declaredMethods.keys()),defaults=[];
    for(const interfaceName of interfaces.filter((name)=>!isExternalPlatformClass(name))) {
      for(const method of extractedByName.get(interfaceName).methods) {
        const key=method.name+"\u0000"+method.descriptor;
        const abstract=(method.access_flags&0x0400)!==0,staticMethod=(method.access_flags&0x0008)!==0,privateMethod=(method.access_flags&0x0002)!==0;
        if(!classMethodKeys.has(key)&&method.has_code&&!abstract&&!staticMethod&&!privateMethod) defaults.push({
          name:method.name,descriptor:method.descriptor,declaring_interface:interfaceName,
          access_flags:method.access_flags,code_length:method.code_length,instruction_count:method.instruction_count,
          bytecode_sha256:method.bytecode_sha256,
        });
      }
    }
    const sortMethods=(a,b)=>a.name<b.name?-1:a.name>b.name?1:a.descriptor<b.descriptor?-1:a.descriptor>b.descriptor?1:0;
    return {
      class_name:className,
      class_file_sha256:extractedByName.get(className).class_file_sha256,
      registered_block_ids:registrations.filter((entry)=>entry.implementation_class===className).map((entry)=>entry.block_id),
      superclass_chain:chain,
      interface_closure:interfaces,
      resolved_methods:[...declaredMethods.values()].sort(sortMethods),
      default_interface_method_candidates:defaults.sort(sortMethods),
    };
  });
  const sortExternalReferences=(map)=>[...map.entries()]
    .map(([className,references])=>({class_name:className,references:references.sort((a,b)=>
      a.referring_class<b.referring_class?-1:a.referring_class>b.referring_class?1:
      a.relation<b.relation?-1:a.relation>b.relation?1:0)}))
    .sort((a,b)=>a.class_name<b.class_name?-1:a.class_name>b.class_name?1:0);
  const externalPlatformReferences=sortExternalReferences(externalReferences);
  const externalNonPlatformReferences=sortExternalReferences(externalDependencyReferences);
  const methodDeclarations=classes.reduce((n,entry)=>n+entry.methods.length,0);
  const methodBodies=classes.reduce((n,entry)=>n+entry.methods.filter((method)=>method.has_code).length,0);
  const methodBodyBytes=classes.reduce((n,entry)=>n+entry.methods.reduce((m,method)=>m+(method.code_length??0),0),0);
  const instructionCount=classes.reduce((n,entry)=>n+entry.methods.reduce((m,method)=>m+(method.instruction_count??0),0),0);
  const superclassEdges=classes.filter((entry)=>entry.superclass&&extractedByName.has(entry.superclass)).length;
  const interfaceEdges=classes.reduce((n,entry)=>n+entry.interfaces.filter((name)=>extractedByName.has(name)).length,0);
  if(registrations.some((entry)=>!extractedByName.has(entry.implementation_class))) throw new Error("incomplete implementation class byte coverage");
  if(classes.some((entry)=>entry.constant_pool_bytes.byte_length<2||!entry.class_bytes_base64||
    entry.methods.some((method)=>method.has_code&&(!method.bytecode_base64||!method.bytecode_sha256)))) {
    throw new Error("incomplete raw class/constant-pool/method-body evidence");
  }
  const coverage={
    status:"complete",complete:true,expected_registry_id_count:expectedRegistrationCount,registry_id_count:registrations.length,
    registrations_with_implementation_class_count:registrations.filter((entry)=>entry.implementation_class).length,
    unique_implementation_class_count:implementationClasses.length,source_closure_class_count:classes.length,
    class_bytes_and_hashes_verified_count:classes.length,superclass_edges_resolved_count:superclassEdges,
    interface_edges_resolved_count:interfaceEdges,external_platform_reference_count:externalPlatformReferences.length,
    external_non_platform_reference_count:externalNonPlatformReferences.length,
    method_declaration_count:methodDeclarations,method_body_count:methodBodies,method_without_code_count:methodDeclarations-methodBodies,
    method_body_bytes:methodBodyBytes,method_instruction_count:instructionCount,
    class_file_bytes:classes.reduce((n,entry)=>n+entry.class_file_byte_length,0),
  };
  const sourceJar={
    product:"Minecraft Java Edition",version:"1.19.2",
    client_jar_sha1:source.sha1??classAudit.source?.client_jar_sha1??null,
    client_jar_sha256:source.sha256??classAudit.source?.client_jar_sha256??null,
  };
  if(sourceJar.client_jar_sha1!==PINNED_CLIENT_SHA1||sourceJar.client_jar_sha256!==PINNED_CLIENT_SHA256) {
    throw new Error("registered block extraction source JAR does not match the pinned 1.19.2 client");
  }
  const manifestClasses=classes.map((entry)=>({
    class_name:entry.class_name,class_file_entry:entry.class_file_entry,class_file_byte_length:entry.class_file_byte_length,
    class_file_sha256:entry.class_file_sha256,constant_pool_sha256:entry.constant_pool_bytes.sha256,
    methods:entry.methods.map((method)=>({name:method.name,descriptor:method.descriptor,access_flags:method.access_flags,
      code_length:method.code_length,has_code:method.has_code,bytecode_sha256:method.bytecode_sha256})),
  }));
  const manifest={
    schema_version:1,artifact_kind:"minecraft_1_19_2_registered_vanilla_block_implementation_source_manifest",
    extractor_version:BLOCK_IMPLEMENTATION_EXTRACTOR_VERSION,source_jar:sourceJar,coverage,
    source_classes:manifestClasses,
    registrations:registrations.map((entry)=>({block_id:entry.block_id,implementation_class:entry.implementation_class,
      registry_static_field:entry.registry_static_field,registry_write_pc:entry.registry_write_pc})),
  };
  return {
    schema_version:1,artifact_kind:"minecraft_1_19_2_registered_vanilla_block_implementation_source",
    generated_by:"scripts/generate_vanilla_block_class_audit.mjs",extractor_version:BLOCK_IMPLEMENTATION_EXTRACTOR_VERSION,
    evidence_boundary:"lossless pinned class-file, constant-pool and method bytecode evidence; no gameplay semantics are inferred",
    source_jar:sourceJar,coverage,registrations,implementation_classes:implementationClasses,
    external_platform_references:externalPlatformReferences,
    external_dependency_references:externalNonPlatformReferences,
    factory_helper_methods:factoryHelperMethods,classes,manifest,
  };
}

export function resolveExtractedMethodBody(extraction,implementationClass,methodName,descriptor) {
  if(!extraction||!Array.isArray(extraction.implementation_classes)||!Array.isArray(extraction.classes)) {
    throw new Error("invalid registered block implementation source");
  }
  const implementation=extraction.implementation_classes.find((entry)=>entry.class_name===implementationClass);
  if(!implementation) throw new Error("implementation class is not present in the extraction: "+implementationClass);
  const classByName=new Map(extraction.classes.map((entry)=>[entry.class_name,entry]));
  for(const declaringClass of implementation.superclass_chain) {
    if(isExternalPlatformClass(declaringClass)) continue;
    const classEntry=classByName.get(declaringClass);
    if(!classEntry) throw new Error("incomplete superclass resolution for method lookup: "+declaringClass);
    const method=classEntry.methods.find((entry)=>entry.name===methodName&&entry.descriptor===descriptor);
    if(method) return {declaring_class:declaringClass,resolution:declaringClass===implementationClass?"declared":"inherited",method};
  }
  const defaults=implementation.default_interface_method_candidates.filter((entry)=>entry.name===methodName&&entry.descriptor===descriptor);
  if(defaults.length>1) throw new Error("ambiguous default interface method body for "+implementationClass+"."+methodName+descriptor);
  if(defaults.length===1) {
    const method=classByName.get(defaults[0].declaring_interface)?.methods.find((entry)=>entry.name===methodName&&entry.descriptor===descriptor);
    if(!method) throw new Error("missing default interface method body for "+methodName+descriptor);
    return {declaring_class:defaults[0].declaring_interface,resolution:"interface_default",method};
  }
  return null;
}

function stableJson(value) {
  return JSON.stringify(value, null, 2) + "\n";
}

function writeOrCheck(outputPath, text, check) {
  if (check) {
    if (!fs.existsSync(outputPath)) throw new Error("expected generated output is missing: " + outputPath);
    const existing = fs.readFileSync(outputPath, "utf8");
    if (existing !== text) throw new Error("generated output differs from the deterministic class audit: " + outputPath);
    return;
  }
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const temporary = outputPath + ".tmp";
  fs.writeFileSync(temporary, text, "utf8");
  fs.renameSync(temporary, outputPath);
}

export function generateClassAuditFromJar(jarPath, options = {}) {
  const jarSha1 = crypto.createHash("sha1").update(fs.readFileSync(jarPath)).digest("hex");
  const jarSha256 = crypto.createHash("sha256").update(fs.readFileSync(jarPath)).digest("hex");
  if (jarSha1 !== PINNED_CLIENT_SHA1 || jarSha256 !== PINNED_CLIENT_SHA256) {
    throw new Error("Minecraft client JAR hash does not match the pinned 1.19.2 client");
  }
  const zip = readZipDirectory(jarPath);
  try {
    const entries = zip.entries
      .filter((entry) => !entry.isDirectory && entry.name.endsWith(".class") &&
        !entry.name.startsWith("META-INF/versions/"))
      .sort((a, b) => lexical(a.name, b.name));
    if (entries.length === 0) throw new Error("pinned Minecraft client JAR contains no class files");
    const classEntries = entries.map((entry) => ({ name: entry.name, bytes: readZipEntry(zip, entry) }));
    const audit = buildClassAudit(classEntries, { sha1: jarSha1, sha256: jarSha256 });
    const manifest = {
      schema_version: 1,
      manifest_kind: "minecraft_1_19_2_class_audit_source_manifest",
      generated_by: "scripts/generate_vanilla_block_class_audit.mjs",
      minecraft_client_jar_sha256: jarSha256,
      seed_registry_class: BLOCKS_REGISTRY_CLASS,
      entries: [],
      summary: {
        class_file_count: audit.class_file_count,
        parsed_blocks_registry_initializer: true,
        initializer_field_accesses: audit.classes.find((entry) => entry.class_name === BLOCKS_REGISTRY_CLASS)
          .methods.find((method) => method.name === "<clinit>" && method.descriptor === "()V")
          .bytecode_summary.field_accesses.length,
      },
    };
    const implementationSource = options.includeBlockImplementationSource
      ? extractRegisteredVanillaBlockImplementationSource(classEntries, audit,
          { sha1: jarSha1, sha256: jarSha256 }, options.implementationSourceOptions)
      : null;
    return implementationSource ? { audit, manifest, implementationSource } : { audit, manifest };
  } finally {
    fs.closeSync(zip.fd);
  }
}

export function runClassAuditCli(args) {
  const positional = args.filter((value) => value !== "--check");
  const check = args.includes("--check");
  if (positional.length !== 3 && positional.length !== 4) {
    throw new Error("usage: node scripts/generate_vanilla_block_class_audit.mjs <client.jar> <class-audit.json> <manifest.json> [implementation-source.json] [--check]");
  }
  const [jarPath, auditPath, manifestPath, implementationSourcePath] = positional;
  const generated = generateClassAuditFromJar(path.resolve(jarPath), {
    includeBlockImplementationSource: Boolean(implementationSourcePath),
  });
  writeOrCheck(path.resolve(auditPath), stableJson(generated.audit), check);
  writeOrCheck(path.resolve(manifestPath), stableJson(generated.manifest), check);
  if (implementationSourcePath) {
    writeOrCheck(path.resolve(implementationSourcePath), stableJson(generated.implementationSource), check);
  }
  return {
    class_file_count: generated.audit.class_file_count,
    client_jar_sha256: generated.audit.source.client_jar_sha256,
    initializer_field_accesses: generated.manifest.summary.initializer_field_accesses,
    implementation_source_coverage: generated.implementationSource?.coverage ?? null,
    check,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  try {
    process.stdout.write(JSON.stringify(runClassAuditCli(process.argv.slice(2)), null, 2) + "\n");
  } catch (error) {
    process.stderr.write(String(error?.stack ?? error) + "\n");
    process.exitCode = 1;
  }
}
