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

export function parseClassFile(buffer, entryName = "<class-file>") {
  if (!Buffer.isBuffer(buffer)) buffer = Buffer.from(buffer);
  const cursor = new ByteCursor(buffer, entryName);
  if (cursor.u4("class-file magic") !== 0xcafebabe) throw new Error(entryName + ": invalid class-file magic");
  const minor_version = cursor.u2("minor_version");
  const major_version = cursor.u2("major_version");
  if (major_version < 45 || major_version > 70) {
    throw new Error(entryName + ": unsupported class-file major version " + major_version);
  }
  const pool = readConstantPool(cursor);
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
    if (this_class === BLOCKS_REGISTRY_CLASS && name === "<clinit>" && descriptor === "()V") {
      if (!code) throw new Error(entryName + ": Blocks.<clinit> has no Code attribute");
      method.bytecode_summary = summarizeBytecode(code.code, pool, entryName + " cju.<clinit>");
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
  return {
    class_name: this_class,
    superclass,
    interfaces: interfaces.sort(),
    access_flags,
    minor_version,
    major_version,
    fields,
    methods,
  };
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

export function generateClassAuditFromJar(jarPath) {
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
    return { audit, manifest };
  } finally {
    fs.closeSync(zip.fd);
  }
}

export function runClassAuditCli(args) {
  const positional = args.filter((value) => value !== "--check");
  const check = args.includes("--check");
  if (positional.length !== 3) {
    throw new Error("usage: node scripts/generate_vanilla_block_class_audit.mjs <client.jar> <class-audit.json> <manifest.json> [--check]");
  }
  const [jarPath, auditPath, manifestPath] = positional;
  const { audit, manifest } = generateClassAuditFromJar(path.resolve(jarPath));
  writeOrCheck(path.resolve(auditPath), stableJson(audit), check);
  writeOrCheck(path.resolve(manifestPath), stableJson(manifest), check);
  return {
    class_file_count: audit.class_file_count,
    client_jar_sha256: audit.source.client_jar_sha256,
    initializer_field_accesses: manifest.summary.initializer_field_accesses,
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
