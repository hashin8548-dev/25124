import test from "node:test";
import assert from "node:assert/strict";
import {
  buildClassAudit,
  parseClassFile,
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
