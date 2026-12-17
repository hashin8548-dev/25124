import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const [sourceRootArg, outputPathArg, classRootArg] = process.argv.slice(2);
if (!sourceRootArg || !outputPathArg) {
  throw new Error("usage: node audit_bigglobe_block_classes.mjs <source-root> <output.json> [class-root]");
}
const sourceRoot = path.resolve(sourceRootArg);
const outputPath = path.resolve(outputPathArg);

function readU1(buffer, state) {
  return buffer.readUInt8(state.offset++);
}
function readU2(buffer, state) {
  const value = buffer.readUInt16BE(state.offset);
  state.offset += 2;
  return value;
}
function readU4(buffer, state) {
  const value = buffer.readUInt32BE(state.offset);
  state.offset += 4;
  return value;
}
function skip(buffer, state, length) {
  state.offset += length;
  if (state.offset > buffer.length) throw new Error("class file truncated");
}
function parseClass(filePath) {
  const bytes = fs.readFileSync(filePath);
  const state = { offset: 0 };
  if (readU4(bytes, state) !== 0xcafebabe) throw new Error("invalid class magic");
  const minor = readU2(bytes, state);
  const major = readU2(bytes, state);
  const cpCount = readU2(bytes, state);
  const cp = new Array(cpCount);
  for (let index = 1; index < cpCount; index++) {
    const tag = readU1(bytes, state);
    switch (tag) {
      case 1: {
        const length = readU2(bytes, state);
        const value = bytes.toString("utf8", state.offset, state.offset + length);
        skip(bytes, state, length);
        cp[index] = { tag, value };
        break;
      }
      case 3:
      case 4:
        cp[index] = { tag, raw: bytes.subarray(state.offset, state.offset + 4).toString("hex") };
        skip(bytes, state, 4);
        break;
      case 5:
      case 6:
        cp[index] = { tag, raw: bytes.subarray(state.offset, state.offset + 8).toString("hex") };
        skip(bytes, state, 8);
        index++;
        break;
      case 7:
      case 8:
      case 16:
      case 19:
      case 20:
        cp[index] = { tag, index: readU2(bytes, state) };
        break;
      case 9:
      case 10:
      case 11:
      case 12:
      case 17:
      case 18:
        cp[index] = { tag, a: readU2(bytes, state), b: readU2(bytes, state) };
        break;
      case 15:
        cp[index] = { tag, kind: readU1(bytes, state), index: readU2(bytes, state) };
        break;
      default:
        throw new Error("unsupported constant-pool tag " + tag + " in " + filePath);
    }
  }
  const utf8 = (index) => cp[index]?.tag === 1 ? cp[index].value : null;
  const className = (index) => {
    const entry = cp[index];
    return entry?.tag === 7 ? utf8(entry.index)?.replaceAll("/", ".") ?? null : null;
  };
  const nameAndType = (index) => {
    const entry = cp[index];
    return entry?.tag === 12 ? { name: utf8(entry.a), descriptor: utf8(entry.b) } : null;
  };
  const memberRef = (index) => {
    const entry = cp[index];
    if (![9, 10, 11].includes(entry?.tag)) return null;
    const nt = nameAndType(entry.b);
    return { owner: className(entry.a), ...nt, ref_kind: entry.tag === 9 ? "field" : entry.tag === 10 ? "method" : "interface_method" };
  };
  const accessFlags = readU2(bytes, state);
  const thisClassIndex = readU2(bytes, state);
  const superClassIndex = readU2(bytes, state);
  const thisClass = className(thisClassIndex);
  const superClass = superClassIndex ? className(superClassIndex) : null;
  const interfaceCount = readU2(bytes, state);
  const interfaces = [];
  for (let i = 0; i < interfaceCount; i++) interfaces.push(className(readU2(bytes, state)));

  function parseBytecode(code) {
    const summary = {
      bytecode_length: code.length,
      instruction_count: 0,
      string_loads: [],
      new_classes: [],
      class_references: [],
      field_accesses: [],
      method_invocations: [],
    };
    let pc = 0;
    while (pc < code.length) {
      const opcode = code[pc];
      let length = 1;
      let cpIndex = null;
      if (opcode === 0x10 || opcode === 0xbc || (opcode >= 0x15 && opcode <= 0x19) ||
          (opcode >= 0x36 && opcode <= 0x3a) || opcode === 0xa9) length = 2;
      else if (opcode === 0x11 || opcode === 0x84 || (opcode >= 0x99 && opcode <= 0xa8) ||
               opcode === 0xc6 || opcode === 0xc7 || (opcode >= 0xb2 && opcode <= 0xb8) ||
               opcode === 0xbb || opcode === 0xbd || opcode === 0xc0 || opcode === 0xc1) length = 3;
      else if (opcode === 0x12) {
        length = 2;
        cpIndex = code[pc + 1];
      } else if (opcode === 0x13 || opcode === 0x14) {
        length = 3;
        cpIndex = code.readUInt16BE(pc + 1);
      } else if (opcode === 0xb9 || opcode === 0xba) length = 5;
      else if (opcode === 0xc5) length = 4;
      else if (opcode === 0xc8 || opcode === 0xc9) length = 5;
      else if (opcode === 0xaa) {
        const padding = (4 - ((pc + 1) % 4)) % 4;
        const base = pc + 1 + padding;
        const low = code.readInt32BE(base + 4);
        const high = code.readInt32BE(base + 8);
        length = 1 + padding + 12 + Math.max(0, high - low + 1) * 4;
      } else if (opcode === 0xab) {
        const padding = (4 - ((pc + 1) % 4)) % 4;
        const base = pc + 1 + padding;
        const pairs = code.readInt32BE(base + 4);
        length = 1 + padding + 8 + Math.max(0, pairs) * 8;
      } else if (opcode === 0xc4) {
        length = code[pc + 1] === 0x84 ? 6 : 4;
      }
      if (length < 1 || pc + length > code.length) {
        throw new Error("invalid bytecode instruction length at offset " + pc);
      }
      summary.instruction_count++;
      if (cpIndex !== null) {
        const entry = cp[cpIndex];
        if (entry?.tag === 8) summary.string_loads.push({ pc, value: utf8(entry.index) });
        else if (entry?.tag === 7) summary.class_references.push({ pc, class_name: className(cpIndex), opcode: opcode.toString(16) });
      }
      if (opcode === 0xbb) {
        summary.new_classes.push({ pc, class_name: className(code.readUInt16BE(pc + 1)) });
      } else if (opcode >= 0xb2 && opcode <= 0xb5) {
        summary.field_accesses.push({
          pc,
          opcode: opcode.toString(16),
          ...memberRef(code.readUInt16BE(pc + 1)),
        });
      } else if (opcode >= 0xb6 && opcode <= 0xb9) {
        summary.method_invocations.push({
          pc,
          opcode: opcode.toString(16),
          ...memberRef(code.readUInt16BE(pc + 1)),
        });
      } else if (opcode === 0xba) {
        const dynamic = cp[code.readUInt16BE(pc + 1)];
        const nt = dynamic?.tag === 18 ? nameAndType(dynamic.b) : null;
        summary.method_invocations.push({
          pc,
          opcode: opcode.toString(16),
          owner: null,
          name: nt?.name ?? null,
          descriptor: nt?.descriptor ?? null,
          ref_kind: "invokedynamic",
          bootstrap_method_index: dynamic?.a ?? null,
        });
      }
      pc += length;
    }
    return summary;
  }
  function readAttributes() {
    const count = readU2(bytes, state);
    const attributes = [];
    for (let i = 0; i < count; i++) {
      const name = utf8(readU2(bytes, state));
      const length = readU4(bytes, state);
      const start = state.offset;
      let codeData = null;
      if (name === "Code") {
        const codeState = { offset: start };
        const maxStack = readU2(bytes, codeState);
        const maxLocals = readU2(bytes, codeState);
        const codeLength = readU4(bytes, codeState);
        const code = bytes.subarray(codeState.offset, codeState.offset + codeLength);
        skip(bytes, codeState, codeLength);
        const exceptionCount = readU2(bytes, codeState);
        skip(bytes, codeState, exceptionCount * 8);
        const nestedCount = readU2(bytes, codeState);
        for (let nested = 0; nested < nestedCount; nested++) {
          readU2(bytes, codeState);
          const nestedLength = readU4(bytes, codeState);
          skip(bytes, codeState, nestedLength);
        }
        if (codeState.offset !== start + length) throw new Error("Code attribute length mismatch in " + filePath);
        codeData = { max_stack: maxStack, max_locals: maxLocals, code_length: codeLength, bytecode_summary: parseBytecode(code) };
      }
      state.offset = start + length;
      attributes.push({ name, length, ...codeData });
    }
    return attributes;
  }
  function readMembers(kind) {
    const count = readU2(bytes, state);
    const members = [];
    for (let i = 0; i < count; i++) {
      const access = readU2(bytes, state);
      const name = utf8(readU2(bytes, state));
      const descriptor = utf8(readU2(bytes, state));
      const attributes = readAttributes();
      const code = attributes.find((attribute) => attribute.name === "Code");
      members.push({ kind, access, name, descriptor, attributes: attributes.map((attribute) => ({ name: attribute.name, length: attribute.length })), bytecode_summary: code?.bytecode_summary ?? null, code_length: code?.code_length ?? 0 });
    }
    return members;
  }
  const fields = readMembers("field");
  const methods = readMembers("method");
  const classAttributes = readAttributes();
  const utf8Constants = [...new Set(cp.filter((entry) => entry?.tag === 1).map((entry) => entry.value))].sort();
  const stringConstants = [...new Set(cp.filter((entry) => entry?.tag === 8).map((entry) => utf8(entry.index)).filter(Boolean))].sort();
  const classRefs = [...new Set(cp.filter((entry) => entry?.tag === 7).map((entry) => utf8(entry.index)?.replaceAll("/", ".")).filter(Boolean))].sort();
  const memberRefs = [];
  for (let index = 1; index < cp.length; index++) {
    const ref = memberRef(index);
    if (ref) memberRefs.push(ref);
  }
  return {
    path: path.relative(sourceRoot, filePath).replaceAll("\\", "/"),
    sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
    class_version: { major, minor },
    class_name: thisClass,
    superclass: superClass,
    interfaces,
    access_flags: accessFlags,
    fields,
    methods,
    utf8_constants: utf8Constants,
    string_constants: stringConstants,
    class_references: classRefs,
    constant_pool_member_references: memberRefs,
    class_attribute_names: classAttributes.map((attribute) => attribute.name),
  };
}

const blockRoot = classRootArg ? path.resolve(classRootArg) : path.join(sourceRoot, "builderb0y", "bigglobe", "blocks");
const classFiles = [];
function walk(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) walk(full);
    else if (entry.isFile() && entry.name.endsWith(".class")) classFiles.push(full);
  }
}
walk(blockRoot);
classFiles.sort();
const classes = classFiles.map(parseClass);
const registry = classes.find((entry) => entry.class_name === "builderb0y.bigglobe.blocks.BigGlobeBlocks");
const stateClass = classes.find((entry) => entry.class_name === "builderb0y.bigglobe.blocks.BlockStates");
const output = {
  schema_version: 1,
  source_root: sourceRoot,
  block_class_root: path.relative(sourceRoot, blockRoot).replaceAll("\\", "/"),
  class_file_count: classes.length,
  registered_block_registry_class: registry ?? null,
  block_state_property_class: stateClass ?? null,
  classes,
};
fs.mkdirSync(path.dirname(outputPath), { recursive: true });
fs.writeFileSync(outputPath, JSON.stringify(output, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify({
  class_file_count: classes.length,
  classes_with_custom_methods: classes.filter((entry) => entry.methods.some((method) => !["<init>", "<clinit>"].includes(method.name))).length,
  block_registry_utf8_namespaced_ids: (registry?.utf8_constants ?? []).filter((value) => value.includes(":")).length,
  state_class_fields: stateClass?.fields.length ?? 0,
}, null, 2) + "\n");
