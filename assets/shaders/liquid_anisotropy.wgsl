struct Sim {
    counts: vec4<u32>,
    dims: vec4<i32>,
    origin: vec4<i32>,
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    d: vec4<f32>,
    e: vec4<i32>,
    f: vec4<i32>,
    g: vec4<f32>,
}

struct Sim_block_0Compute {
    _group_0_binding_0_cs: Sim,
}

struct type_6_block_1Compute {
    _group_0_binding_1_cs: array<vec4<f32>>,
}

struct type_6_block_2Compute {
    _group_0_binding_2_cs: array<vec4<f32>>,
}

struct type_10_block_3Compute {
    _group_0_binding_8_cs: array<u32>,
}

struct type_6_block_4Compute {
    _group_0_binding_13_cs: array<vec4<f32>>,
}

struct type_10_block_5Compute {
    _group_0_binding_17_cs: array<u32>,
}

struct type_10_block_6Compute {
    _group_0_binding_18_cs: array<u32>,
}

const HIT: u32 = 1073741824u;
const NB: u32 = 48u;
const ROOM: u32 = 9u;
const SHAPE_SHIFT: u32 = 18u;
const LAVA_SET: f32 = 0.2f;
const LAVA_ASLEEP: u32 = 7u;

@group(0) @binding(0) var<uniform> global: Sim_block_0Compute;
@group(0) @binding(1) var<storage, read_write> global_1: type_6_block_1Compute;
@group(0) @binding(2) var<storage, read_write> global_2: type_6_block_2Compute;
@group(0) @binding(8) var<storage, read> global_3: type_10_block_3Compute;
@group(0) @binding(13) var<storage, read_write> global_4: type_6_block_4Compute;
@group(0) @binding(17) var<storage, read_write> global_5: type_10_block_5Compute;
@group(0) @binding(18) var<storage, read_write> global_6: type_10_block_6Compute;
var<private> shaped: bool = false;
var<private> gl_GlobalInvocationID_1: vec3<u32>;
fn fine_at(xz: vec2<f32>) -> i32 {
    var xz_1: vec2<f32>;
    var local_98_: bool = false;
    var n_4_: i32;
    var _e10_: vec4<i32>;
    var _e17_: i32;
    var c_1_: vec2<i32>;
    var _e33_: bool;

    xz_1 = xz;
    let _e25 = global._group_0_binding_0_cs;
    n_4_ = _e25.f.z;
    let _e29 = n_4_;
    if (_e29 <= 0i) {
        {
            return -1i;
        }
    }
    let _e34 = global._group_0_binding_0_cs;
    _e10_ = _e34.f;
    let _e37 = global._group_0_binding_0_cs;
    _e17_ = _e37.f.w;
    let _e41 = xz_1;
    let _e42 = _e10_;
    let _e46 = _e17_;
    c_1_ = vec2<i32>(floor(((_e41 - vec2<f32>(_e42.xy)) * f32(_e46))));
    let _e52 = c_1_;
    if !(any((_e52 < vec2(0i)))) {
        {
            let _e58 = c_1_;
            let _e59 = n_4_;
            local_98_ = any((_e58 >= vec2(_e59)));
        }
    } else {
        {
            local_98_ = true;
        }
    }
    let _e64 = local_98_;
    _e33_ = _e64;
    let _e66 = _e33_;
    if _e66 {
        {
            return -1i;
        }
    }
    let _e69 = c_1_;
    let _e71 = n_4_;
    let _e73 = c_1_;
    return ((_e69.y * _e71) + _e73.x);
}

fn voxel_index(p_1_: vec3<f32>) -> i32 {
    var p_1_1: vec3<f32>;
    var local_103_: bool = false;
    var _e5_: vec4<i32>;
    var v_9_: vec3<i32>;
    var _e17_1: vec4<i32>;
    var _e22_: bool;
    var _e28_: i32;
    var _e35_: i32;

    p_1_1 = p_1_;
    let _e25 = global._group_0_binding_0_cs;
    _e5_ = _e25.origin;
    let _e28 = p_1_1;
    let _e31 = _e5_;
    v_9_ = (vec3<i32>(floor(_e28)) - _e31.xyz);
    let _e35 = v_9_;
    if !(any((_e35 < vec3(0i)))) {
        {
            let _e41 = global._group_0_binding_0_cs;
            _e17_1 = _e41.dims;
            let _e44 = v_9_;
            let _e45 = _e17_1;
            local_103_ = any((_e44 >= _e45.xyz));
        }
    } else {
        {
            local_103_ = true;
        }
    }
    let _e50 = local_103_;
    _e22_ = _e50;
    let _e52 = _e22_;
    if _e52 {
        {
            return -1i;
        }
    }
    let _e55 = global._group_0_binding_0_cs;
    _e28_ = _e55.dims.z;
    let _e59 = global._group_0_binding_0_cs;
    _e35_ = _e59.dims.x;
    let _e63 = v_9_;
    let _e65 = _e28_;
    let _e67 = v_9_;
    let _e70 = _e35_;
    let _e72 = v_9_;
    return ((((_e63.y * _e65) + _e67.z) * _e70) + _e72.x);
}

fn in_region(p_2_: vec3<f32>) -> bool {
    var p_2_1: vec3<f32>;
    var _e1_: i32;

    p_2_1 = p_2_;
    let _e23 = p_2_1;
    let _e24 = voxel_index(_e23);
    _e1_ = _e24;
    let _e26 = _e1_;
    return (_e26 >= 0i);
}

fn voxel(p_3_: vec3<f32>) -> u32 {
    var p_3_1: vec3<f32>;
    var _e1_1: i32;
    var _e8_: u32;

    p_3_1 = p_3_;
    let _e23 = p_3_1;
    let _e24 = voxel_index(_e23);
    _e1_1 = _e24;
    let _e26 = _e1_1;
    if (_e26 < 0i) {
        {
            return 0u;
        }
    }
    let _e30 = _e1_1;
    let _e33 = global_3._group_0_binding_8_cs[u32(_e30)];
    _e8_ = _e33;
    let _e35 = _e8_;
    return _e35;
}

fn solid_top(v_4_: u32) -> f32 {
    var v_4_1: u32;
    var kind: u32;
    var h: u32;
    var local: f32;
    var h_1_: u32;
    var local_1: f32;

    v_4_1 = v_4_;
    let _e23 = v_4_1;
    kind = (_e23 & 255u);
    let _e27 = kind;
    if (_e27 == 1u) {
        {
            let _e30 = v_4_1;
            h = ((_e30 >> 8u) & 255u);
            let _e36 = h;
            if (_e36 == 0u) {
                local = 1f;
            } else {
                let _e40 = h;
                local = (f32(_e40) / 255f);
            }
            let _e45 = local;
            return _e45;
        }
    }
    let _e46 = kind;
    if (_e46 == 2u) {
        {
            return 0.89f;
        }
    }
    let _e50 = kind;
    if (_e50 == 3u) {
        {
            let _e53 = v_4_1;
            h_1_ = ((_e53 >> 8u) & 255u);
            let _e59 = h_1_;
            if (_e59 == 0u) {
                local_1 = 0.89f;
            } else {
                let _e63 = h_1_;
                local_1 = (f32(_e63) / 255f);
            }
            let _e68 = local_1;
            return _e68;
        }
    }
    return 0f;
}

fn shape_cell(v_5_: u32, p_4_: vec3<f32>) -> vec2<f32> {
    var v_5_1: u32;
    var p_4_1: vec3<f32>;
    var c_2_: vec2<u32>;
    var k_11_: u32;
    var _e18_: i32;
    var _e22_1: i32;
    var _e27_: i32;
    var at: u32;
    var _e42_: u32;
    var two: u32;

    v_5_1 = v_5_;
    p_4_1 = p_4_;
    let _e25 = p_4_1;
    c_2_ = min(vec2<u32>((fract(_e25.xz) * 16f)), vec2(15u));
    let _e35 = c_2_;
    let _e39 = c_2_;
    k_11_ = ((_e35.y * 16u) + _e39.x);
    let _e43 = global._group_0_binding_0_cs;
    _e18_ = _e43.dims.x;
    let _e47 = global._group_0_binding_0_cs;
    _e22_1 = _e47.dims.y;
    let _e51 = global._group_0_binding_0_cs;
    _e27_ = _e51.dims.z;
    let _e55 = _e18_;
    let _e56 = _e22_1;
    let _e58 = _e27_;
    let _e61 = v_5_1;
    let _e68 = k_11_;
    at = ((u32(((_e55 * _e56) * _e58)) + (((_e61 >> SHAPE_SHIFT) - 1u) * 128u)) + (_e68 >> 1u));
    let _e73 = at;
    let _e75 = global_3._group_0_binding_8_cs[_e73];
    _e42_ = _e75;
    let _e77 = _e42_;
    let _e78 = k_11_;
    two = ((_e77 >> ((_e78 & 1u) * 16u)) & 65535u);
    let _e87 = two;
    let _e91 = two;
    return vec2<f32>(f32((_e87 & 255u)), f32((_e91 >> 8u)));
}

fn shape_fills(v_6_: u32, p_5_: vec3<f32>) -> bool {
    var v_6_1: u32;
    var p_5_1: vec3<f32>;
    var local_104_: bool = false;
    var _e2_: vec2<f32>;
    var y: f32;
    var _e14_: bool;

    v_6_1 = v_6_;
    p_5_1 = p_5_;
    let _e27 = v_6_1;
    let _e28 = p_5_1;
    let _e29 = shape_cell(_e27, _e28);
    _e2_ = _e29;
    let _e31 = p_5_1;
    y = (fract(_e31.y) * 32f);
    let _e37 = y;
    let _e38 = _e2_;
    if (_e37 >= _e38.x) {
        {
            let _e41 = y;
            let _e42 = _e2_;
            local_104_ = (_e41 < _e42.y);
        }
    } else {
        {
            local_104_ = false;
        }
    }
    let _e46 = local_104_;
    _e14_ = _e46;
    let _e48 = _e14_;
    return _e48;
}

fn is_solid(p_6_: vec3<f32>) -> bool {
    var p_6_1: vec3<f32>;
    var local_105_: bool = false;
    var _e1_2: u32;
    var _e3_: bool;
    var _e11_: bool;
    var _e12_: bool;
    var _e15_: f32;

    p_6_1 = p_6_;
    let _e25 = p_6_1;
    let _e26 = voxel(_e25);
    _e1_2 = _e26;
    let _e28 = shaped;
    _e3_ = _e28;
    let _e30 = _e3_;
    if _e30 {
        {
            let _e31 = _e1_2;
            local_105_ = ((_e31 >> SHAPE_SHIFT) != 0u);
        }
    } else {
        {
            local_105_ = false;
        }
    }
    let _e36 = local_105_;
    _e11_ = _e36;
    let _e38 = _e11_;
    if _e38 {
        {
            let _e39 = _e1_2;
            let _e40 = p_6_1;
            let _e41 = shape_fills(_e39, _e40);
            _e12_ = _e41;
            let _e43 = _e12_;
            return _e43;
        }
    }
    let _e44 = _e1_2;
    let _e45 = solid_top(_e44);
    _e15_ = _e45;
    let _e47 = p_6_1;
    let _e50 = _e15_;
    return (fract(_e47.y) < _e50);
}

fn lava_sunk(v_7_: u32, p_7_: vec3<f32>) -> bool {
    var v_7_1: u32;
    var p_7_1: vec3<f32>;
    var local_106_: bool = false;
    var h_2_: u32;
    var _e23_: bool;

    v_7_1 = v_7_;
    p_7_1 = p_7_;
    let _e27 = v_7_1;
    if ((_e27 & 255u) != 6u) {
        {
            return false;
        }
    }
    let _e33 = v_7_1;
    h_2_ = ((_e33 >> 8u) & 255u);
    let _e39 = h_2_;
    if !((_e39 == 0u)) {
        {
            let _e43 = p_7_1;
            let _e46 = h_2_;
            local_106_ = (fract(_e43.y) < (f32(_e46) / 255f));
        }
    } else {
        {
            local_106_ = true;
        }
    }
    let _e52 = local_106_;
    _e23_ = _e52;
    let _e54 = _e23_;
    return _e54;
}

fn in_block(p_8_: vec3<f32>) -> bool {
    var p_8_1: vec3<f32>;
    var local_107_: bool = false;
    var local_108_: bool = false;
    var _e1_3: u32;
    var _e3_1: bool;
    var _e11_1: bool;
    var _e12_1: bool;
    var _e21_: f32;
    var _e24_: bool;

    p_8_1 = p_8_;
    let _e27 = p_8_1;
    let _e28 = voxel(_e27);
    _e1_3 = _e28;
    let _e30 = shaped;
    _e3_1 = _e30;
    let _e32 = _e3_1;
    if _e32 {
        {
            let _e33 = _e1_3;
            local_107_ = ((_e33 >> SHAPE_SHIFT) != 0u);
        }
    } else {
        {
            local_107_ = false;
        }
    }
    let _e38 = local_107_;
    _e11_1 = _e38;
    let _e40 = _e11_1;
    if _e40 {
        {
            let _e41 = _e1_3;
            let _e42 = p_8_1;
            let _e43 = shape_fills(_e41, _e42);
            _e12_1 = _e43;
            let _e45 = _e12_1;
            return _e45;
        }
    }
    let _e46 = _e1_3;
    if ((_e46 & 255u) == 1u) {
        {
            let _e51 = _e1_3;
            let _e52 = solid_top(_e51);
            _e21_ = _e52;
            let _e54 = p_8_1;
            let _e57 = _e21_;
            local_108_ = (fract(_e54.y) < _e57);
        }
    } else {
        {
            local_108_ = false;
        }
    }
    let _e60 = local_108_;
    _e24_ = _e60;
    let _e62 = _e24_;
    return _e62;
}

fn shape_out(p_9_: vec3<f32>) -> vec3<f32> {
    var p_9_1: vec3<f32>;
    var out: vec3<f32> = vec3(0f);
    var best: f32 = 0f;
    var local_109_: bool = false;
    var local_110_: bool = false;
    var dirs: array<vec2<f32>, 4> = array<vec2<f32>, 4>(vec2<f32>(1f, 0f), vec2<f32>(-1f, 0f), vec2<f32>(0f, 1f), vec2<f32>(0f, -1f));
    var k_7_: i32 = 0i;
    var n_2_: i32 = 0i;
    var r_1_: f32;
    var _e5_1: u32;
    var _e6_: vec2<f32>;
    var top_1_: f32;
    var under: f32;
    var _e35_1: f32;
    var _e38_: bool;
    var _e44_: bool;
    var _e47_: bool;
    var cell: vec2<f32>;
    var loop_init: bool = true;
    var _e142_: i32;
    var _e73_: i32;
    var _e76_: i32;
    var d: vec2<f32>;
    var loop_init_1_: bool;
    var _e139_: i32;
    var _e81_: i32;
    var _e87_: i32;
    var mid_1_: vec2<f32>;
    var _e98_: bool;
    var _e102_: i32;
    var side: vec2<f32>;
    var to: vec3<f32>;
    var far: f32;
    var _e136_: f32;
    var _e144_: vec3<f32>;

    p_9_1 = p_9_;
    let _e52 = global._group_0_binding_0_cs;
    r_1_ = _e52.b.x;
    let _e56 = p_9_1;
    let _e57 = voxel(_e56);
    _e5_1 = _e57;
    let _e59 = _e5_1;
    let _e60 = p_9_1;
    let _e61 = shape_cell(_e59, _e60);
    _e6_ = _e61;
    let _e63 = p_9_1;
    let _e66 = _e6_;
    let _e71 = r_1_;
    top_1_ = ((floor(_e63.y) + (_e66.y / 32f)) + _e71);
    let _e74 = p_9_1;
    let _e76 = top_1_;
    let _e77 = p_9_1;
    out = vec3<f32>(_e74.x, _e76, _e77.z);
    let _e80 = top_1_;
    let _e81 = p_9_1;
    best = (_e80 - _e81.y);
    let _e84 = p_9_1;
    let _e87 = _e6_;
    let _e92 = r_1_;
    under = ((floor(_e84.y) + (_e87.x / 32f)) - _e92);
    let _e95 = _e6_;
    if (_e95.x > 0.5f) {
        {
            let _e99 = best;
            _e35_1 = _e99;
            let _e101 = p_9_1;
            let _e103 = under;
            let _e105 = _e35_1;
            local_109_ = ((_e101.y - _e103) < _e105);
        }
    } else {
        {
            local_109_ = false;
        }
    }
    let _e108 = local_109_;
    _e38_ = _e108;
    let _e110 = _e38_;
    if _e110 {
        {
            let _e111 = p_9_1;
            let _e113 = under;
            let _e114 = p_9_1;
            let _e117 = is_solid(vec3<f32>(_e111.x, _e113, _e114.z));
            _e44_ = _e117;
            let _e119 = _e44_;
            local_110_ = !(_e119);
        }
    } else {
        {
            local_110_ = false;
        }
    }
    let _e122 = local_110_;
    _e47_ = _e122;
    let _e124 = _e47_;
    if _e124 {
        {
            let _e125 = p_9_1;
            let _e127 = under;
            best = (_e125.y - _e127);
            let _e129 = p_9_1;
            let _e131 = under;
            let _e132 = p_9_1;
            out = vec3<f32>(_e129.x, _e131, _e132.z);
        }
    }
    let _e135 = p_9_1;
    cell = floor((_e135.xz * 16f));
    loop {
        if false {
            break;
        }
        {
            let _e145 = loop_init;
            if !(_e145) {
                {
                    let _e147 = k_7_;
                    _e142_ = _e147;
                    let _e149 = _e142_;
                    k_7_ = (_e149 + 1i);
                }
            }
            loop_init = false;
            let _e153 = k_7_;
            _e73_ = _e153;
            let _e155 = _e73_;
            if (_e155 < 4i) {
                {
                }
            } else {
                {
                    break;
                }
            }
            {
                let _e158 = k_7_;
                _e76_ = _e158;
                let _e160 = _e76_;
                let _e162 = dirs[_e160];
                d = _e162;
                n_2_ = 1i;
                loop_init_1_ = true;
                loop {
                    if false {
                        break;
                    }
                    {
                        let _e169 = loop_init_1_;
                        if !(_e169) {
                            {
                                let _e171 = n_2_;
                                _e139_ = _e171;
                                let _e173 = _e139_;
                                n_2_ = (_e173 + 1i);
                            }
                        }
                        loop_init_1_ = false;
                        let _e177 = n_2_;
                        _e81_ = _e177;
                        let _e179 = _e81_;
                        if (_e179 <= 4i) {
                            {
                            }
                        } else {
                            {
                                break;
                            }
                        }
                        {
                            let _e182 = n_2_;
                            _e87_ = _e182;
                            let _e184 = cell;
                            let _e188 = d;
                            let _e189 = _e87_;
                            mid_1_ = (((_e184 + vec2(0.5f)) + (_e188 * f32(_e189))) / vec2(16f));
                            let _e197 = mid_1_;
                            let _e199 = p_9_1;
                            let _e201 = mid_1_;
                            let _e204 = is_solid(vec3<f32>(_e197.x, _e199.y, _e201.y));
                            _e98_ = _e204;
                            let _e206 = _e98_;
                            if _e206 {
                                {
                                    continue;
                                }
                            }
                            let _e207 = n_2_;
                            _e102_ = _e207;
                            let _e209 = cell;
                            let _e213 = d;
                            let _e214 = _e102_;
                            let _e223 = d;
                            let _e224 = r_1_;
                            side = ((((_e209 + vec2(0.5f)) + (_e213 * (f32(_e214) - 0.5f))) / vec2(16f)) + (_e223 * (_e224 + 0.0005f)));
                            let _e230 = p_9_1;
                            let _e232 = side;
                            let _e234 = d;
                            let _e238 = p_9_1;
                            let _e240 = p_9_1;
                            let _e242 = side;
                            let _e244 = d;
                            to = vec3<f32>(mix(_e230.x, _e232.x, abs(_e234.x)), _e238.y, mix(_e240.z, _e242.y, abs(_e244.y)));
                            let _e250 = to;
                            let _e252 = p_9_1;
                            let _e256 = to;
                            let _e258 = p_9_1;
                            far = (abs((_e250.x - _e252.x)) + abs((_e256.z - _e258.z)));
                            let _e264 = best;
                            _e136_ = _e264;
                            let _e266 = far;
                            let _e267 = _e136_;
                            if (_e266 < _e267) {
                                {
                                    let _e269 = far;
                                    best = _e269;
                                    let _e270 = to;
                                    out = _e270;
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
    }
    let _e271 = out;
    _e144_ = _e271;
    let _e273 = _e144_;
    return _e273;
}

fn sweep(from_p: vec3<f32>, to_p: vec3<f32>) -> vec3<f32> {
    var from_p_1: vec3<f32>;
    var to_p_1: vec3<f32>;
    var p_10_: vec3<f32> = vec3(0f);
    var local_111_: bool = false;
    var axis: i32 = 0i;
    var q_1_: vec3<f32> = vec3(0f);
    var probe: vec3<f32> = vec3(0f);
    var local_112_: bool = false;
    var local_113_: bool = false;
    var n_3_: u32 = 0u;
    var mid: vec3<f32> = vec3(0f);
    var local_114_: bool = false;
    var r_2_: f32;
    var _e7_: vec3<f32>;
    var _e8_1: bool;
    var _e9_: vec3<f32>;
    var _e10_1: u32;
    var _e12_2: bool;
    var _e20_: bool;
    var _e21_1: vec3<f32>;
    var _e22_2: vec3<f32>;
    var _e25_: f32;
    var _e27_1: f32;
    var loop_init_2_: bool = true;
    var _e205_: i32;
    var _e32_: i32;
    var _e35_2: vec3<f32>;
    var _e37_: i32;
    var _e39_: i32;
    var _e41_: i32;
    var _e43_: i32;
    var _e45_: f32;
    var d_1_: f32;
    var _e49_: vec3<f32>;
    var _e51_: i32;
    var _e53_: i32;
    var _e55_: f32;
    var _e60_: bool;
    var _e67_: bool;
    var _e70_: vec3<f32>;
    var _e71_: u32;
    var _e72_: vec3<f32>;
    var _e73_1: u32;
    var _e80_: bool;
    var steps: u32;
    var loop_init_3_: bool;
    var _e112_: u32;
    var _e90_: u32;
    var _e92_: vec3<f32>;
    var _e94_: i32;
    var _e96_: i32;
    var _e98_1: f32;
    var _e102_1: u32;
    var _e108_: vec3<f32>;
    var _e109_: bool;
    var _e110_: vec3<f32>;
    var _e114_: vec3<f32>;
    var _e115_: bool;
    var _e116_: vec3<f32>;
    var _e117_: u32;
    var _e118_: i32;
    var _e120_: f32;
    var cell_1_: f32;
    var _e123_: bool;
    var _e131_: bool;
    var _e132_: i32;
    var _e135_: vec3<f32>;
    var _e136_1: vec2<f32>;
    var _e139_1: i32;
    var _e148_: i32;
    var _e157_: i32;
    var _e159_: f32;
    var sub: f32;
    var _e167_: i32;
    var _e172_: i32;
    var _e181_: i32;
    var _e186_: i32;
    var _e189_: i32;
    var _e191_: f32;
    var _e196_: i32;
    var _e203_: vec3<f32>;
    var _e207_: vec3<f32>;

    from_p_1 = from_p;
    to_p_1 = to_p;
    let _e49 = global._group_0_binding_0_cs;
    r_2_ = _e49.b.x;
    let _e53 = from_p_1;
    p_10_ = _e53;
    let _e54 = p_10_;
    _e7_ = _e54;
    let _e56 = _e7_;
    let _e57 = is_solid(_e56);
    _e8_1 = _e57;
    let _e59 = _e8_1;
    if _e59 {
        {
            let _e60 = p_10_;
            _e9_ = _e60;
            let _e62 = _e9_;
            let _e63 = voxel(_e62);
            _e10_1 = _e63;
            let _e65 = shaped;
            _e12_2 = _e65;
            let _e67 = _e12_2;
            if _e67 {
                {
                    let _e68 = _e10_1;
                    local_111_ = ((_e68 >> SHAPE_SHIFT) != 0u);
                }
            } else {
                {
                    local_111_ = false;
                }
            }
            let _e73 = local_111_;
            _e20_ = _e73;
            let _e75 = _e20_;
            if _e75 {
                {
                    let _e76 = p_10_;
                    _e21_1 = _e76;
                    let _e78 = _e21_1;
                    let _e79 = shape_out(_e78);
                    _e22_2 = _e79;
                    let _e81 = _e22_2;
                    p_10_ = _e81;
                }
            } else {
                {
                    let _e82 = p_10_;
                    _e25_ = _e82.y;
                    let _e85 = _e10_1;
                    let _e86 = solid_top(_e85);
                    _e27_1 = _e86;
                    let _e89 = _e25_;
                    let _e91 = _e27_1;
                    let _e93 = r_2_;
                    p_10_.y = ((floor(_e89) + _e91) + _e93);
                }
            }
        }
    }
    loop {
        if false {
            break;
        }
        {
            let _e99 = loop_init_2_;
            if !(_e99) {
                {
                    let _e101 = axis;
                    _e205_ = _e101;
                    let _e103 = _e205_;
                    axis = (_e103 + 1i);
                }
            }
            loop_init_2_ = false;
            let _e107 = axis;
            _e32_ = _e107;
            let _e109 = _e32_;
            if (_e109 < 3i) {
                {
                }
            } else {
                {
                    break;
                }
            }
            {
                let _e112 = p_10_;
                _e35_2 = _e112;
                let _e114 = _e35_2;
                q_1_ = _e114;
                let _e115 = axis;
                _e37_ = _e115;
                let _e117 = axis;
                _e39_ = _e117;
                let _e119 = _e37_;
                let _e121 = _e39_;
                let _e123 = to_p_1[_e121];
                q_1_[_e119] = _e123;
                let _e124 = axis;
                _e41_ = _e124;
                let _e126 = axis;
                _e43_ = _e126;
                let _e128 = _e43_;
                let _e130 = p_10_[_e128];
                _e45_ = _e130;
                let _e132 = _e41_;
                let _e134 = to_p_1[_e132];
                let _e135 = _e45_;
                d_1_ = (_e134 - _e135);
                let _e138 = d_1_;
                if (_e138 != 0f) {
                    {
                        let _e141 = q_1_;
                        _e49_ = _e141;
                        let _e143 = _e49_;
                        probe = _e143;
                        let _e144 = axis;
                        _e51_ = _e144;
                        let _e146 = axis;
                        _e53_ = _e146;
                        let _e148 = _e53_;
                        let _e150 = q_1_[_e148];
                        _e55_ = _e150;
                        let _e152 = _e51_;
                        let _e154 = _e55_;
                        let _e155 = d_1_;
                        let _e157 = r_2_;
                        probe[_e152] = (_e154 + (sign(_e155) * _e157));
                        let _e160 = shaped;
                        _e60_ = _e160;
                        let _e162 = _e60_;
                        if _e162 {
                            {
                                let _e163 = d_1_;
                                local_112_ = (abs(_e163) > 0.0625f);
                            }
                        } else {
                            {
                                local_112_ = false;
                            }
                        }
                        let _e168 = local_112_;
                        _e67_ = _e168;
                        let _e170 = _e67_;
                        if _e170 {
                            {
                                let _e171 = p_10_;
                                _e70_ = _e171;
                                let _e173 = _e70_;
                                let _e174 = voxel(_e173);
                                _e71_ = _e174;
                                let _e176 = probe;
                                _e72_ = _e176;
                                let _e178 = _e72_;
                                let _e179 = voxel(_e178);
                                _e73_1 = _e179;
                                let _e181 = _e71_;
                                let _e182 = _e73_1;
                                local_113_ = (((_e181 | _e182) >> SHAPE_SHIFT) != 0u);
                            }
                        } else {
                            {
                                local_113_ = false;
                            }
                        }
                        let _e188 = local_113_;
                        _e80_ = _e188;
                        let _e190 = _e80_;
                        if _e190 {
                            {
                                let _e191 = d_1_;
                                steps = min(u32(ceil((abs(_e191) * 16f))), 8u);
                                n_3_ = 1u;
                                loop_init_3_ = true;
                                loop {
                                    if false {
                                        break;
                                    }
                                    {
                                        let _e205 = loop_init_3_;
                                        if !(_e205) {
                                            {
                                                let _e207 = n_3_;
                                                _e112_ = _e207;
                                                let _e209 = _e112_;
                                                n_3_ = (_e209 + 1u);
                                            }
                                        }
                                        loop_init_3_ = false;
                                        let _e213 = n_3_;
                                        _e90_ = _e213;
                                        let _e215 = _e90_;
                                        let _e216 = steps;
                                        if (_e215 < _e216) {
                                            {
                                            }
                                        } else {
                                            {
                                                break;
                                            }
                                        }
                                        {
                                            let _e218 = p_10_;
                                            _e92_ = _e218;
                                            let _e220 = _e92_;
                                            mid = _e220;
                                            let _e221 = axis;
                                            _e94_ = _e221;
                                            let _e223 = axis;
                                            _e96_ = _e223;
                                            let _e225 = _e96_;
                                            let _e227 = p_10_[_e225];
                                            _e98_1 = _e227;
                                            let _e229 = n_3_;
                                            _e102_1 = _e229;
                                            let _e231 = _e94_;
                                            let _e233 = _e98_1;
                                            let _e234 = d_1_;
                                            let _e236 = r_2_;
                                            let _e239 = d_1_;
                                            let _e240 = _e102_1;
                                            let _e243 = steps;
                                            mid[_e231] = ((_e233 + (sign(_e234) * _e236)) + ((_e239 * f32(_e240)) / f32(_e243)));
                                            let _e247 = mid;
                                            _e108_ = _e247;
                                            let _e249 = _e108_;
                                            let _e250 = is_solid(_e249);
                                            _e109_ = _e250;
                                            let _e252 = _e109_;
                                            if _e252 {
                                                {
                                                    let _e253 = mid;
                                                    _e110_ = _e253;
                                                    let _e255 = _e110_;
                                                    probe = _e255;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let _e256 = probe;
                        _e114_ = _e256;
                        let _e258 = _e114_;
                        let _e259 = is_solid(_e258);
                        _e115_ = _e259;
                        let _e261 = _e115_;
                        if _e261 {
                            {
                                let _e262 = probe;
                                _e116_ = _e262;
                                let _e264 = _e116_;
                                let _e265 = voxel(_e264);
                                _e117_ = _e265;
                                let _e267 = axis;
                                _e118_ = _e267;
                                let _e269 = _e118_;
                                let _e271 = probe[_e269];
                                _e120_ = _e271;
                                let _e273 = _e120_;
                                cell_1_ = floor(_e273);
                                let _e276 = shaped;
                                _e123_ = _e276;
                                let _e278 = _e123_;
                                if _e278 {
                                    {
                                        let _e279 = _e117_;
                                        local_114_ = ((_e279 >> SHAPE_SHIFT) != 0u);
                                    }
                                } else {
                                    {
                                        local_114_ = false;
                                    }
                                }
                                let _e284 = local_114_;
                                _e131_ = _e284;
                                let _e286 = _e131_;
                                if _e286 {
                                    {
                                        let _e287 = axis;
                                        _e132_ = _e287;
                                        let _e289 = _e132_;
                                        if (_e289 == 1i) {
                                            {
                                                let _e292 = probe;
                                                _e135_ = _e292;
                                                let _e294 = _e117_;
                                                let _e295 = _e135_;
                                                let _e296 = shape_cell(_e294, _e295);
                                                _e136_1 = _e296;
                                                let _e298 = d_1_;
                                                if (_e298 > 0f) {
                                                    {
                                                        let _e301 = axis;
                                                        _e139_1 = _e301;
                                                        let _e303 = _e139_1;
                                                        let _e305 = cell_1_;
                                                        let _e306 = _e136_1;
                                                        let _e311 = r_2_;
                                                        q_1_[_e303] = (((_e305 + (_e306.x / 32f)) - _e311) - 0.0005f);
                                                    }
                                                } else {
                                                    {
                                                        let _e315 = axis;
                                                        _e148_ = _e315;
                                                        let _e317 = _e148_;
                                                        let _e319 = cell_1_;
                                                        let _e320 = _e136_1;
                                                        let _e325 = r_2_;
                                                        q_1_[_e317] = (((_e319 + (_e320.y / 32f)) + _e325) + 0.0005f);
                                                    }
                                                }
                                            }
                                        } else {
                                            {
                                                let _e329 = axis;
                                                _e157_ = _e329;
                                                let _e331 = _e157_;
                                                let _e333 = probe[_e331];
                                                _e159_ = _e333;
                                                let _e335 = _e159_;
                                                sub = (floor((_e335 * 16f)) / 16f);
                                                let _e342 = d_1_;
                                                if (_e342 > 0f) {
                                                    {
                                                        let _e345 = axis;
                                                        _e167_ = _e345;
                                                        let _e347 = _e167_;
                                                        let _e349 = sub;
                                                        let _e350 = r_2_;
                                                        q_1_[_e347] = ((_e349 - _e350) - 0.0005f);
                                                    }
                                                } else {
                                                    {
                                                        let _e354 = axis;
                                                        _e172_ = _e354;
                                                        let _e356 = _e172_;
                                                        let _e358 = sub;
                                                        let _e361 = r_2_;
                                                        q_1_[_e356] = (((_e358 + 0.0625f) + _e361) + 0.0005f);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    {
                                        let _e365 = d_1_;
                                        if (_e365 > 0f) {
                                            {
                                                let _e368 = axis;
                                                _e181_ = _e368;
                                                let _e370 = _e181_;
                                                let _e372 = cell_1_;
                                                let _e373 = r_2_;
                                                q_1_[_e370] = ((_e372 - _e373) - 0.0005f);
                                            }
                                        } else {
                                            {
                                                let _e377 = axis;
                                                _e186_ = _e377;
                                                let _e379 = _e186_;
                                                if (_e379 == 1i) {
                                                    {
                                                        let _e382 = axis;
                                                        _e189_ = _e382;
                                                        let _e384 = _e117_;
                                                        let _e385 = solid_top(_e384);
                                                        _e191_ = _e385;
                                                        let _e387 = _e189_;
                                                        let _e389 = cell_1_;
                                                        let _e390 = _e191_;
                                                        let _e392 = r_2_;
                                                        q_1_[_e387] = (((_e389 + _e390) + _e392) + 0.0005f);
                                                    }
                                                } else {
                                                    {
                                                        let _e396 = axis;
                                                        _e196_ = _e396;
                                                        let _e398 = _e196_;
                                                        let _e400 = cell_1_;
                                                        let _e403 = r_2_;
                                                        q_1_[_e398] = (((_e400 + 1f) + _e403) + 0.0005f);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let _e407 = q_1_;
                _e203_ = _e407;
                let _e409 = _e203_;
                p_10_ = _e409;
            }
        }
    }
    let _e410 = p_10_;
    _e207_ = _e410;
    let _e412 = _e207_;
    return _e412;
}

fn cell_of(p_12_: vec3<f32>) -> vec3<i32> {
    var p_12_1: vec3<f32>;
    var _e4_: f32;

    p_12_1 = p_12_;
    let _e23 = global._group_0_binding_0_cs;
    _e4_ = _e23.a.y;
    let _e27 = p_12_1;
    let _e28 = _e4_;
    return vec3<i32>(floor((_e27 / vec3(_e28))));
}

fn hash(c: vec3<i32>) -> u32 {
    var c_1: vec3<i32>;
    var u: vec3<u32>;
    var _e16_: u32;

    c_1 = c;
    let _e23 = c_1;
    u = vec3<u32>(_e23);
    let _e26 = global._group_0_binding_0_cs;
    _e16_ = _e26.counts.y;
    let _e30 = u;
    let _e34 = u;
    let _e39 = u;
    let _e44 = _e16_;
    return ((((_e30.x * 73856093u) ^ (_e34.y * 19349663u)) ^ (_e39.z * 83492791u)) & _e44);
}

fn w_poly6_(r2_: f32) -> f32 {
    var r2_1: f32;
    var _e4_1: f32;
    var _e8_2: f32;
    var h2_: f32;
    var d_2_: f32;
    var _e16_1: f32;

    r2_1 = r2_;
    let _e23 = global._group_0_binding_0_cs;
    _e4_1 = _e23.a.y;
    let _e27 = global._group_0_binding_0_cs;
    _e8_2 = _e27.a.y;
    let _e31 = _e4_1;
    let _e32 = _e8_2;
    h2_ = (_e31 * _e32);
    let _e35 = r2_1;
    let _e36 = h2_;
    if (_e35 >= _e36) {
        {
            return 0f;
        }
    }
    let _e39 = h2_;
    let _e40 = r2_1;
    d_2_ = (_e39 - _e40);
    let _e43 = global._group_0_binding_0_cs;
    _e16_1 = _e43.c.x;
    let _e47 = _e16_1;
    let _e48 = d_2_;
    let _e50 = d_2_;
    let _e52 = d_2_;
    return (((_e47 * _e48) * _e50) * _e52);
}

fn grad_spiky(r: vec3<f32>, len: f32) -> vec3<f32> {
    var r_1: vec3<f32>;
    var len_1: f32;
    var local_116_: bool = false;
    var h_3_: f32;
    var _e13_: bool;
    var d_3_: f32;
    var _e20_1: f32;

    r_1 = r;
    len_1 = len;
    let _e27 = global._group_0_binding_0_cs;
    h_3_ = _e27.a.y;
    let _e31 = len_1;
    let _e32 = h_3_;
    if !((_e31 >= _e32)) {
        {
            let _e35 = len_1;
            local_116_ = (_e35 < 0.000001f);
        }
    } else {
        {
            local_116_ = true;
        }
    }
    let _e39 = local_116_;
    _e13_ = _e39;
    let _e41 = _e13_;
    if _e41 {
        {
            return vec3(0f);
        }
    }
    let _e44 = h_3_;
    let _e45 = len_1;
    d_3_ = (_e44 - _e45);
    let _e48 = global._group_0_binding_0_cs;
    _e20_1 = _e48.c.y;
    let _e52 = _e20_1;
    let _e53 = d_3_;
    let _e55 = d_3_;
    let _e57 = r_1;
    let _e58 = len_1;
    return (((_e52 * _e53) * _e55) * (_e57 / vec3(_e58)));
}

fn rand3_(i: u32) -> vec3<f32> {
    var i_1: u32;
    var s: u32 = 0u;
    var _e6_1: u32;
    var _e13_1: u32;
    var _e14_1: u32;
    var _e18_1: u32;
    var _e21_2: u32;
    var _e22_3: u32;
    var _e26_: u32;
    var _e29_: u32;
    var _e30_: u32;
    var _e34_: u32;
    var b: u32;
    var c_3_: u32;
    var _e43_1: u32;

    i_1 = i;
    let _e25 = global._group_0_binding_0_cs;
    _e6_1 = _e25.counts.w;
    let _e29 = i_1;
    let _e32 = _e6_1;
    s = (((_e29 * 747796405u) + (_e32 * 2891336453u)) + 12345u);
    let _e38 = s;
    _e13_1 = _e38;
    let _e40 = s;
    _e14_1 = _e40;
    let _e42 = _e13_1;
    let _e43 = _e14_1;
    s = (_e42 ^ (_e43 >> 16u));
    let _e47 = s;
    _e18_1 = _e47;
    let _e49 = _e18_1;
    s = (_e49 * 2246822519u);
    let _e52 = s;
    _e21_2 = _e52;
    let _e54 = s;
    _e22_3 = _e54;
    let _e56 = _e21_2;
    let _e57 = _e22_3;
    s = (_e56 ^ (_e57 >> 13u));
    let _e61 = s;
    _e26_ = _e61;
    let _e63 = _e26_;
    s = (_e63 * 3266489917u);
    let _e66 = s;
    _e29_ = _e66;
    let _e68 = s;
    _e30_ = _e68;
    let _e70 = _e29_;
    let _e71 = _e30_;
    s = (_e70 ^ (_e71 >> 16u));
    let _e75 = s;
    _e34_ = _e75;
    let _e77 = _e34_;
    b = ((_e77 * 1664525u) + 1013904223u);
    let _e83 = b;
    c_3_ = ((_e83 * 1664525u) + 1013904223u);
    let _e89 = s;
    _e43_1 = _e89;
    let _e91 = _e43_1;
    let _e95 = b;
    let _e99 = c_3_;
    return (vec3<f32>(f32((_e91 >> 8u)), f32((_e95 >> 8u)), f32((_e99 >> 8u))) / vec3(16777216f));
}

fn sheet_water(w: f32) -> bool {
    var w_1: f32;

    w_1 = w;
    let _e23 = w_1;
    return (_e23 < 0f);
}

fn marked(w_1_: f32, was: f32) -> f32 {
    var w_1_1: f32;
    var was_1: f32;

    w_1_1 = w_1_;
    was_1 = was;
    let _e25 = was_1;
    if (_e25 < 0f) {
        {
            let _e28 = w_1_1;
            return -(max(_e28, 0.002f));
        }
    }
    let _e32 = w_1_1;
    return _e32;
}

fn is_lava(w_2_: f32) -> bool {
    var w_2_1: f32;

    w_2_1 = w_2_;
    let _e23 = w_2_1;
    return (_e23 >= 1.5f);
}

fn lava_bits(w_3_: f32) -> u32 {
    var w_3_1: f32;

    w_3_1 = w_3_;
    let _e23 = w_3_1;
    return u32(max(floor(((_e23 - 2f) * 0.5f)), 0f));
}

fn lava_plate(w_4_: f32) -> f32 {
    var w_4_1: f32;
    var _e1_4: u32;

    w_4_1 = w_4_;
    let _e23 = w_4_1;
    let _e24 = lava_bits(_e23);
    _e1_4 = _e24;
    let _e26 = _e1_4;
    return f32((_e26 & 31u));
}

fn lava_rest(w_5_: f32) -> u32 {
    var w_5_1: f32;
    var _e1_5: u32;

    w_5_1 = w_5_;
    let _e23 = w_5_1;
    let _e24 = lava_bits(_e23);
    _e1_5 = _e24;
    let _e26 = _e1_5;
    return ((_e26 >> 5u) & 7u);
}

fn lava_layer(w_6_: f32) -> u32 {
    var w_6_1: f32;
    var _e1_6: u32;

    w_6_1 = w_6_;
    let _e23 = w_6_1;
    let _e24 = lava_bits(_e23);
    _e1_6 = _e24;
    let _e26 = _e1_6;
    return ((_e26 >> 8u) & 3u);
}

fn lava_bare(w_7_: f32) -> f32 {
    var w_7_1: f32;
    var _e1_7: u32;

    w_7_1 = w_7_;
    let _e23 = w_7_1;
    let _e24 = lava_layer(_e23);
    _e1_7 = _e24;
    let _e26 = _e1_7;
    return select(0f, 1f, (_e26 == 3u));
}

fn lava_heat(w_8_: f32) -> f32 {
    var w_8_1: f32;
    var _e3_2: u32;

    w_8_1 = w_8_;
    let _e23 = w_8_1;
    let _e24 = lava_bits(_e23);
    _e3_2 = _e24;
    let _e26 = w_8_1;
    let _e29 = _e3_2;
    return ((_e26 - 2f) - (f32(_e29) * 2f));
}

fn lava_mark(plate: f32, rest_1_: u32, layer_1_: u32, heat_3_: f32) -> f32 {
    var plate_1: f32;
    var rest_1_1: u32;
    var layer_1_1: u32;
    var heat_3_1: f32;
    var bits: u32;

    plate_1 = plate;
    rest_1_1 = rest_1_;
    layer_1_1 = layer_1_;
    heat_3_1 = heat_3_;
    let _e29 = plate_1;
    let _e31 = rest_1_1;
    let _e36 = layer_1_1;
    bits = ((u32(_e29) | (min(_e31, LAVA_ASLEEP) << 5u)) | (min(_e36, 3u) << 8u));
    let _e44 = bits;
    let _e49 = heat_3_1;
    return ((2f + (f32(_e44) * 2f)) + clamp(_e49, 0f, 1f));
}

fn lava_kept(heat_4_: f32, i_1_: u32) -> f32 {
    var heat_4_1: f32;
    var i_1_1: u32;
    var _e4_2: vec3<f32>;

    heat_4_1 = heat_4_;
    i_1_1 = i_1_;
    let _e25 = i_1_1;
    let _e28 = rand3_((_e25 ^ 2654435769u));
    _e4_2 = _e28;
    let _e30 = heat_4_1;
    let _e31 = _e4_2;
    return (_e30 + ((_e31.x - 0.5f) * 0.00025f));
}

fn lava_asleep(w_9_: f32) -> bool {
    var w_9_1: f32;
    var local_117_: bool = false;
    var _e1_8: bool;
    var _e4_3: u32;
    var _e8_3: bool;

    w_9_1 = w_9_;
    let _e25 = w_9_1;
    let _e26 = is_lava(_e25);
    _e1_8 = _e26;
    let _e28 = _e1_8;
    if _e28 {
        {
            let _e29 = w_9_1;
            let _e30 = lava_rest(_e29);
            _e4_3 = _e30;
            let _e32 = _e4_3;
            local_117_ = (_e32 == LAVA_ASLEEP);
        }
    } else {
        {
            local_117_ = false;
        }
    }
    let _e35 = local_117_;
    _e8_3 = _e35;
    let _e37 = _e8_3;
    return _e37;
}

fn lava_woken(w_10_: f32) -> f32 {
    var w_10_1: f32;
    var _e1_9: f32;
    var _e3_3: u32;
    var _e4_4: f32;
    var _e5_2: f32;

    w_10_1 = w_10_;
    let _e23 = w_10_1;
    let _e24 = lava_plate(_e23);
    _e1_9 = _e24;
    let _e26 = w_10_1;
    let _e27 = lava_layer(_e26);
    _e3_3 = _e27;
    let _e29 = w_10_1;
    let _e30 = lava_heat(_e29);
    _e4_4 = _e30;
    let _e32 = _e1_9;
    let _e34 = _e3_3;
    let _e35 = _e4_4;
    let _e36 = lava_mark(_e32, 0u, _e34, _e35);
    _e5_2 = _e36;
    let _e38 = _e5_2;
    return _e38;
}

fn lava_cooled(heat_5_: f32, odd: f32, bare_1_: f32, stirred: f32) -> f32 {
    var heat_5_1: f32;
    var odd_1: f32;
    var bare_1_1: f32;
    var stirred_1: f32;
    var crust: f32;
    var cools: f32;
    var warms: f32;
    var _e39_1: f32;

    heat_5_1 = heat_5_;
    odd_1 = odd;
    bare_1_1 = bare_1_;
    stirred_1 = stirred;
    let _e31 = odd_1;
    crust = mix(0.26f, 1f, _e31);
    let _e34 = bare_1_1;
    let _e36 = stirred_1;
    let _e41 = odd_1;
    let _e48 = heat_5_1;
    let _e49 = crust;
    cools = (((_e34 * (1f - _e36)) * (0.3f + (0.5f * fract((_e41 * 7.31f))))) * max((_e48 - _e49), 0f));
    let _e58 = bare_1_1;
    let _e63 = stirred_1;
    let _e68 = heat_5_1;
    warms = ((((1f - smoothstep(0f, 0.5f, _e58)) * 0.5f) + (_e63 * 2.5f)) * (1f - _e68));
    let _e72 = global._group_0_binding_0_cs;
    _e39_1 = _e72.a.x;
    let _e76 = heat_5_1;
    let _e77 = warms;
    let _e78 = cools;
    let _e80 = _e39_1;
    return max((_e76 + ((_e77 - _e78) * _e80)), 0.22f);
}

fn jacobi_rotate(a_1_: ptr<function, array<array<f32, 3>, 3>>, v_8_: ptr<function, array<array<f32, 3>, 3>>, p_14_: i32, q_3_: i32) {
    var p_14_1: i32;
    var q_3_1: i32;
    var t: f32 = 0f;
    var k_10_: i32 = 0i;
    var apq: f32;
    var app: f32;
    var aqq: f32;
    var theta: f32;
    var _e31_: f32;
    var _e33_1: f32;
    var _e34_1: f32;
    var c_4_: f32;
    var _e41_1: f32;
    var s_1_: f32;
    var _e45_1: f32;
    var _e50_: f32;
    var r_3_: i32;
    var arp: f32;
    var arq: f32;
    var loop_init_4_: bool = true;
    var _e114_1: i32;
    var _e90_1: i32;
    var _e93_: i32;
    var vkp: f32;
    var _e97_: i32;
    var vkq: f32;
    var _e101_: i32;
    var _e107_: i32;

    p_14_1 = p_14_;
    q_3_1 = q_3_;
    let _e31 = q_3_1;
    let _e32 = p_14_1;
    let _e35 = (*a_1_)[_e32][_e31];
    apq = _e35;
    let _e37 = apq;
    if (abs(_e37) < 0.00000000000000000001f) {
        {
            return;
        }
    }
    let _e41 = p_14_1;
    let _e42 = p_14_1;
    let _e45 = (*a_1_)[_e42][_e41];
    app = _e45;
    let _e47 = q_3_1;
    let _e48 = q_3_1;
    let _e51 = (*a_1_)[_e48][_e47];
    aqq = _e51;
    let _e53 = aqq;
    let _e54 = app;
    let _e57 = apq;
    theta = ((_e53 - _e54) / (2f * _e57));
    let _e62 = theta;
    let _e64 = theta;
    let _e65 = theta;
    t = (1f / (abs(_e62) + sqrt(((_e64 * _e65) + 1f))));
    let _e72 = theta;
    if (_e72 < 0f) {
        {
            let _e75 = t;
            _e31_ = _e75;
            let _e77 = _e31_;
            t = -(_e77);
        }
    }
    let _e79 = t;
    _e33_1 = _e79;
    let _e81 = t;
    _e34_1 = _e81;
    let _e84 = _e33_1;
    let _e85 = _e34_1;
    c_4_ = (1f / sqrt(((_e84 * _e85) + 1f)));
    let _e92 = t;
    _e41_1 = _e92;
    let _e94 = _e41_1;
    let _e95 = c_4_;
    s_1_ = (_e94 * _e95);
    let _e98 = t;
    _e45_1 = _e98;
    let _e100 = p_14_1;
    let _e101 = p_14_1;
    let _e104 = app;
    let _e105 = _e45_1;
    let _e106 = apq;
    (*a_1_)[_e101][_e100] = (_e104 - (_e105 * _e106));
    let _e109 = t;
    _e50_ = _e109;
    let _e111 = q_3_1;
    let _e112 = q_3_1;
    let _e115 = aqq;
    let _e116 = _e50_;
    let _e117 = apq;
    (*a_1_)[_e112][_e111] = (_e115 + (_e116 * _e117));
    let _e120 = q_3_1;
    let _e121 = p_14_1;
    (*a_1_)[_e121][_e120] = 0f;
    let _e125 = p_14_1;
    let _e126 = q_3_1;
    (*a_1_)[_e126][_e125] = 0f;
    let _e131 = p_14_1;
    let _e133 = q_3_1;
    r_3_ = ((3i - _e131) - _e133);
    let _e136 = p_14_1;
    let _e137 = r_3_;
    let _e140 = (*a_1_)[_e137][_e136];
    arp = _e140;
    let _e142 = q_3_1;
    let _e143 = r_3_;
    let _e146 = (*a_1_)[_e143][_e142];
    arq = _e146;
    let _e148 = p_14_1;
    let _e149 = r_3_;
    let _e152 = c_4_;
    let _e153 = arp;
    let _e155 = s_1_;
    let _e156 = arq;
    (*a_1_)[_e149][_e148] = ((_e152 * _e153) - (_e155 * _e156));
    let _e159 = r_3_;
    let _e160 = p_14_1;
    let _e163 = c_4_;
    let _e164 = arp;
    let _e166 = s_1_;
    let _e167 = arq;
    (*a_1_)[_e160][_e159] = ((_e163 * _e164) - (_e166 * _e167));
    let _e170 = q_3_1;
    let _e171 = r_3_;
    let _e174 = s_1_;
    let _e175 = arp;
    let _e177 = c_4_;
    let _e178 = arq;
    (*a_1_)[_e171][_e170] = ((_e174 * _e175) + (_e177 * _e178));
    let _e181 = r_3_;
    let _e182 = q_3_1;
    let _e185 = s_1_;
    let _e186 = arp;
    let _e188 = c_4_;
    let _e189 = arq;
    (*a_1_)[_e182][_e181] = ((_e185 * _e186) + (_e188 * _e189));
    loop {
        if false {
            break;
        }
        {
            let _e196 = loop_init_4_;
            if !(_e196) {
                {
                    let _e198 = k_10_;
                    _e114_1 = _e198;
                    let _e200 = _e114_1;
                    k_10_ = (_e200 + 1i);
                }
            }
            loop_init_4_ = false;
            let _e204 = k_10_;
            _e90_1 = _e204;
            let _e206 = _e90_1;
            if (_e206 < 3i) {
                {
                }
            } else {
                {
                    break;
                }
            }
            {
                let _e209 = k_10_;
                _e93_ = _e209;
                let _e211 = p_14_1;
                let _e212 = _e93_;
                let _e215 = (*v_8_)[_e212][_e211];
                vkp = _e215;
                let _e217 = k_10_;
                _e97_ = _e217;
                let _e219 = q_3_1;
                let _e220 = _e97_;
                let _e223 = (*v_8_)[_e220][_e219];
                vkq = _e223;
                let _e225 = k_10_;
                _e101_ = _e225;
                let _e227 = p_14_1;
                let _e228 = _e101_;
                let _e231 = c_4_;
                let _e232 = vkp;
                let _e234 = s_1_;
                let _e235 = vkq;
                (*v_8_)[_e228][_e227] = ((_e231 * _e232) - (_e234 * _e235));
                let _e238 = k_10_;
                _e107_ = _e238;
                let _e240 = q_3_1;
                let _e241 = _e107_;
                let _e244 = s_1_;
                let _e245 = vkp;
                let _e247 = c_4_;
                let _e248 = vkq;
                (*v_8_)[_e241][_e240] = ((_e244 * _e245) + (_e247 * _e248));
            }
        }
    }
    return;
}

fn main_1() {
    var id_11_: vec3<u32>;
    var local_93_: bool = false;
    var bulk: f32 = 0f;
    var centre: vec3<f32> = vec3(0f);
    var e0_: vec3<f32> = vec3(0f);
    var e1_: vec3<f32> = vec3(0f);
    var e2_: vec3<f32> = vec3(0f);
    var reach: f32 = 0f;
    var film: f32 = 0f;
    var film_wide: f32 = 0f;
    var film_long: f32 = 0f;
    var local_94_: bool = false;
    var local_95_: bool = false;
    var wsum: f32 = 1f;
    var m1_: vec3<f32> = vec3(0f);
    var m2_: mat3x3<f32> = mat3x3<f32>(vec3<f32>(0f, 0f, 0f), vec3<f32>(0f, 0f, 0f), vec3<f32>(0f, 0f, 0f));
    var n_1_: u32 = 1u;
    var fullest: f32 = 0f;
    var k_6_: u32 = 0u;
    var whole: f32 = 0f;
    var a: array<array<f32, 3>, 3> = array<array<f32, 3>, 3>(array<f32, 3>(0f, 0f, 0f), array<f32, 3>(0f, 0f, 0f), array<f32, 3>(0f, 0f, 0f));
    var ev: array<array<f32, 3>, 3> = array<array<f32, 3>, 3>(array<f32, 3>(0f, 0f, 0f), array<f32, 3>(0f, 0f, 0f), array<f32, 3>(0f, 0f, 0f));
    var row: i32 = 0i;
    var col: i32 = 0i;
    var it: i32 = 0i;
    var stretch: f32 = 0f;
    var local_96_: bool = false;
    var local_97_: bool = false;
    var a0_: vec3<f32> = vec3<f32>(0f, 1f, 0f);
    var a1_: vec3<f32> = vec3(0f);
    var a0_1_: vec3<f32> = vec3<f32>(0f, -1f, 0f);
    var a1_1_: vec3<f32> = vec3(0f);
    var own: f32 = 0f;
    var i_3_: u32;
    var _e5_3: u32;
    var x: vec4<f32>;
    var o: u32;
    var _e23_1: i32;
    var _e33_2: f32;
    var _e34_2: bool;
    var _e36_: bool;
    var packed_1_: f32;
    var base: f32;
    var drop: f32;
    var _e67_1: f32;
    var _e68_: bool;
    var _e103_: bool;
    var _e106_: bool;
    var _e111_: vec4<f32>;
    var _e115_1: vec4<f32>;
    var _e121_: bool;
    var h_4_: f32;
    var nb_base: u32;
    var cnt: u32;
    var loop_init_5_: bool = true;
    var _e201_: u32;
    var _e154_: u32;
    var _e158_: u32;
    var _e161_: u32;
    var pj: vec4<f32>;
    var d_4_: vec3<f32>;
    var dist: f32;
    var _e172_1: f32;
    var q_4_: f32;
    var w_11_: f32;
    var _e182_: f32;
    var _e184_: vec3<f32>;
    var _e187_: mat3x3<f32>;
    var _e197_: u32;
    var _e203_1: f32;
    var _e211_: f32;
    var _e212_: bool;
    var _e214_: u32;
    var _e217_: vec3<f32>;
    var _e218_: f32;
    var mean: vec3<f32>;
    var _e221_: mat3x3<f32>;
    var _e222_: f32;
    var cov: mat3x3<f32>;
    var loop_init_6_: bool = true;
    var _e268_: i32;
    var _e238_: i32;
    var loop_init_7_: bool;
    var _e265_: i32;
    var _e243_: i32;
    var _e246_: i32;
    var _e248_: i32;
    var _e250_: i32;
    var _e252_: i32;
    var _e254_: i32;
    var _e256_: i32;
    var _e258_: i32;
    var _e259_: i32;
    var local_2: f32;
    var loop_init_8_: bool = true;
    var _e282_: i32;
    var _e272_: i32;
    var _e286_: f32;
    var _e289_: f32;
    var _e292_: f32;
    var sd: vec3<f32>;
    var most: f32;
    var _e306_: f32;
    var _e309_: f32;
    var sc: vec3<f32>;
    var gm: f32;
    var _e320_: f32;
    var rad: vec3<f32>;
    var _e327_: f32;
    var _e330_: f32;
    var _e333_: f32;
    var _e339_: f32;
    var _e342_: f32;
    var _e345_: f32;
    var _e351_: f32;
    var _e354_: f32;
    var _e357_: f32;
    var _e370_: f32;
    var _e375_: vec4<f32>;
    var v_10_: vec3<f32>;
    var _e384_: f32;
    var _e391_: bool;
    var _e394_: bool;
    var _e403_: bool;
    var _e406_: bool;
    var falling: f32;
    var _e418_: f32;
    var lump: f32;
    var _e420_: vec3<f32>;
    var _e422_: vec3<f32>;
    var _e424_: vec3<f32>;
    var _e426_: f32;
    var _e437_: f32;
    var _e445_: f32;
    var _e446_: f32;
    var _e452_: vec4<f32>;
    var v_11_: vec3<f32>;
    var speed: f32;
    var _e468_: vec3<f32>;
    var _e471_: vec3<f32>;
    var _e472_: vec3<f32>;
    var _e480_: vec3<f32>;
    var _e481_: vec3<f32>;
    var _e482_: vec3<f32>;
    var _e483_: vec3<f32>;
    var _e488_: vec3<f32>;
    var _e489_: vec3<f32>;
    var a2_: vec3<f32>;
    var wide: f32;
    var long: f32;
    var _e498_: vec3<f32>;
    var _e500_: vec3<f32>;
    var _e507_: f32;
    var _e514_: bool;
    var _e518_: vec4<f32>;
    var v_12_: vec3<f32>;
    var speed_1_: f32;
    var _e521_: f32;
    var close: f32;
    var among: f32;
    var rising: f32;
    var _e544_: vec3<f32>;
    var _e547_: vec3<f32>;
    var _e548_: vec3<f32>;
    var _e556_: vec3<f32>;
    var _e557_: vec3<f32>;
    var _e558_: vec3<f32>;
    var _e559_: vec3<f32>;
    var _e564_: vec3<f32>;
    var _e565_: vec3<f32>;
    var a2_1_: vec3<f32>;
    var _e567_: f32;
    var _e573_: f32;
    var _e574_: bool;
    var _e582_: f32;
    var wide_1_: f32;
    var long_1_: f32;
    var _e589_: vec3<f32>;
    var _e591_: vec3<f32>;
    var _e600_: f32;
    var _e612_: f32;
    var _e613_: f32;
    var _e621_: f32;
    var wide_2_: f32;
    var _e632_: f32;
    var _e650_: vec3<f32>;
    var _e651_: f32;
    var _e657_: vec3<f32>;
    var _e658_: f32;
    var _e664_: vec3<f32>;
    var _e665_: f32;
    var _e671_: vec3<f32>;
    var _e672_: f32;

    let _e22 = gl_GlobalInvocationID_1;
    id_11_ = _e22;
    let _e135 = id_11_;
    i_3_ = _e135.x;
    let _e138 = global._group_0_binding_0_cs;
    _e5_3 = _e138.counts.x;
    let _e142 = i_3_;
    let _e143 = _e5_3;
    if (_e142 >= _e143) {
        {
            return;
        }
    }
    let _e145 = i_3_;
    let _e147 = global_1._group_0_binding_1_cs[_e145];
    x = _e147;
    let _e149 = i_3_;
    o = (_e149 * 4u);
    let _e153 = x;
    if (_e153.w < 1f) {
        {
            let _e157 = o;
            let _e159 = x;
            let _e160 = _e159.xyz;
            global_4._group_0_binding_13_cs[_e157] = vec4<f32>(_e160.x, _e160.y, _e160.z, 0f);
            return;
        }
    }
    let _e166 = global._group_0_binding_0_cs;
    _e23_1 = _e166.e.w;
    let _e170 = _e23_1;
    if ((_e170 & 8i) == 0i) {
        {
            let _e175 = i_3_;
            let _e177 = global_2._group_0_binding_2_cs[_e175];
            _e33_2 = _e177.w;
            let _e180 = _e33_2;
            let _e181 = lava_asleep(_e180);
            _e34_2 = _e181;
            let _e183 = _e34_2;
            local_93_ = _e183;
        }
    } else {
        {
            local_93_ = false;
        }
    }
    let _e185 = local_93_;
    _e36_ = _e185;
    let _e187 = _e36_;
    if _e187 {
        {
            return;
        }
    }
    let _e188 = x;
    packed_1_ = clamp((_e188.w - 1f), 0f, 1f);
    let _e196 = global._group_0_binding_0_cs;
    base = _e196.d.x;
    let _e200 = base;
    let _e205 = packed_1_;
    drop = (_e200 * mix(0.45f, 1f, smoothstep(0.15f, 0.6f, _e205)));
    let _e211 = packed_1_;
    bulk = clamp((1.05f * pow(max(_e211, 0.03f), -0.33333334f)), 1f, 2.8f);
    let _e221 = i_3_;
    let _e223 = global_2._group_0_binding_2_cs[_e221];
    _e67_1 = _e223.w;
    let _e226 = _e67_1;
    let _e227 = is_lava(_e226);
    _e68_ = _e227;
    let _e229 = _e68_;
    if _e229 {
        {
            let _e231 = packed_1_;
            bulk = clamp((1.3f * pow(max(_e231, 0.08f), -0.33333334f)), 1.3f, 2.4f);
        }
    }
    let _e241 = x;
    centre = _e241.xyz;
    let _e243 = drop;
    e0_ = vec3<f32>(_e243, 0f, 0f);
    let _e248 = drop;
    e1_ = vec3<f32>(0f, _e248, 0f);
    let _e253 = drop;
    e2_ = vec3<f32>(0f, 0f, _e253);
    let _e255 = drop;
    reach = _e255;
    let _e256 = _e68_;
    if !(_e256) {
        {
            let _e258 = x;
            let _e260 = in_region(_e258.xyz);
            _e103_ = _e260;
            let _e262 = _e103_;
            local_94_ = !(_e262);
        }
    } else {
        {
            local_94_ = false;
        }
    }
    let _e265 = local_94_;
    _e106_ = _e265;
    let _e267 = _e106_;
    if _e267 {
        {
            let _e268 = i_3_;
            let _e270 = global_2._group_0_binding_2_cs[_e268];
            _e111_ = _e270;
            let _e272 = i_3_;
            let _e274 = global_2._group_0_binding_2_cs[_e272];
            _e115_1 = _e274;
            let _e276 = _e111_;
            let _e278 = _e115_1;
            local_95_ = (dot(_e276.xyz, _e278.xyz) < 0.09f);
        }
    } else {
        {
            local_95_ = false;
        }
    }
    let _e284 = local_95_;
    _e121_ = _e284;
    let _e286 = _e121_;
    if _e286 {
        {
            let _e287 = o;
            let _e289 = x;
            let _e290 = _e289.xyz;
            global_4._group_0_binding_13_cs[_e287] = vec4<f32>(_e290.x, _e290.y, _e290.z, 0f);
            return;
        }
    }
    {
        let _e296 = global._group_0_binding_0_cs;
        h_4_ = _e296.a.y;
        let _e300 = packed_1_;
        fullest = _e300;
        let _e301 = i_3_;
        nb_base = (_e301 * NB);
        let _e304 = i_3_;
        let _e306 = global_6._group_0_binding_18_cs[_e304];
        cnt = _e306;
        loop {
            if false {
                break;
            }
            {
                let _e312 = loop_init_5_;
                if !(_e312) {
                    {
                        let _e314 = k_6_;
                        _e201_ = _e314;
                        let _e316 = _e201_;
                        k_6_ = (_e316 + 1u);
                    }
                }
                loop_init_5_ = false;
                let _e320 = k_6_;
                _e154_ = _e320;
                let _e322 = _e154_;
                let _e323 = cnt;
                if (_e322 < _e323) {
                    {
                    }
                } else {
                    {
                        break;
                    }
                }
                {
                    let _e325 = k_6_;
                    _e158_ = _e325;
                    let _e327 = nb_base;
                    let _e328 = _e158_;
                    let _e331 = global_5._group_0_binding_17_cs[(_e327 + _e328)];
                    _e161_ = _e331;
                    let _e333 = _e161_;
                    let _e335 = global_1._group_0_binding_1_cs[_e333];
                    pj = _e335;
                    let _e337 = pj;
                    if (_e337.w < 0.5f) {
                        {
                            continue;
                        }
                    }
                    let _e341 = pj;
                    let _e343 = x;
                    d_4_ = (_e341.xyz - _e343.xyz);
                    let _e347 = d_4_;
                    dist = length(_e347);
                    let _e350 = dist;
                    let _e351 = h_4_;
                    if (_e350 >= _e351) {
                        {
                            continue;
                        }
                    }
                    let _e353 = fullest;
                    _e172_1 = _e353;
                    let _e355 = _e172_1;
                    let _e356 = pj;
                    fullest = max(_e355, (_e356.w - 1f));
                    let _e361 = dist;
                    let _e362 = h_4_;
                    q_4_ = (_e361 / _e362);
                    let _e366 = q_4_;
                    let _e367 = q_4_;
                    let _e369 = q_4_;
                    w_11_ = (1f - ((_e366 * _e367) * _e369));
                    let _e373 = wsum;
                    _e182_ = _e373;
                    let _e375 = _e182_;
                    let _e376 = w_11_;
                    wsum = (_e375 + _e376);
                    let _e378 = m1_;
                    _e184_ = _e378;
                    let _e380 = _e184_;
                    let _e381 = w_11_;
                    let _e382 = d_4_;
                    m1_ = (_e380 + (_e381 * _e382));
                    let _e385 = m2_;
                    _e187_ = _e385;
                    let _e387 = _e187_;
                    let _e388 = d_4_;
                    let _e389 = d_4_;
                    let _e391 = (_e388 * _e389.x);
                    let _e392 = d_4_;
                    let _e393 = d_4_;
                    let _e395 = (_e392 * _e393.y);
                    let _e396 = d_4_;
                    let _e397 = d_4_;
                    let _e399 = (_e396 * _e397.z);
                    let _e413 = w_11_;
                    m2_ = (_e387 + (mat3x3<f32>(vec3<f32>(_e391.x, _e391.y, _e391.z), vec3<f32>(_e395.x, _e395.y, _e395.z), vec3<f32>(_e399.x, _e399.y, _e399.z)) * _e413));
                    let _e416 = n_1_;
                    _e197_ = _e416;
                    let _e418 = _e197_;
                    n_1_ = (_e418 + 1u);
                }
            }
        }
        let _e421 = fullest;
        _e203_1 = _e421;
        let _e425 = _e203_1;
        whole = smoothstep(0.8f, 0.95f, _e425);
        let _e427 = i_3_;
        let _e429 = global_2._group_0_binding_2_cs[_e427];
        _e211_ = _e429.w;
        let _e432 = _e211_;
        let _e433 = sheet_water(_e432);
        _e212_ = _e433;
        let _e435 = _e212_;
        if _e435 {
            {
                whole = 0f;
            }
        }
        let _e437 = n_1_;
        _e214_ = _e437;
        let _e439 = _e214_;
        if (_e439 >= 10u) {
            {
                let _e442 = m1_;
                _e217_ = _e442;
                let _e444 = wsum;
                _e218_ = _e444;
                let _e446 = _e217_;
                let _e447 = _e218_;
                mean = (_e446 / vec3(_e447));
                let _e451 = m2_;
                _e221_ = _e451;
                let _e453 = wsum;
                _e222_ = _e453;
                let _e455 = _e221_;
                let _e457 = _e222_;
                let _e460 = mean;
                let _e461 = mean;
                let _e463 = (_e460 * _e461.x);
                let _e464 = mean;
                let _e465 = mean;
                let _e467 = (_e464 * _e465.y);
                let _e468 = mean;
                let _e469 = mean;
                let _e471 = (_e468 * _e469.z);
                cov = ((_e455 * (1f / _e457)) - mat3x3<f32>(vec3<f32>(_e463.x, _e463.y, _e463.z), vec3<f32>(_e467.x, _e467.y, _e467.z), vec3<f32>(_e471.x, _e471.y, _e471.z)));
                loop {
                    if false {
                        break;
                    }
                    {
                        let _e491 = loop_init_6_;
                        if !(_e491) {
                            {
                                let _e493 = row;
                                _e268_ = _e493;
                                let _e495 = _e268_;
                                row = (_e495 + 1i);
                            }
                        }
                        loop_init_6_ = false;
                        let _e499 = row;
                        _e238_ = _e499;
                        let _e501 = _e238_;
                        if (_e501 < 3i) {
                            {
                            }
                        } else {
                            {
                                break;
                            }
                        }
                        {
                            col = 0i;
                            loop_init_7_ = true;
                            loop {
                                if false {
                                    break;
                                }
                                {
                                    let _e509 = loop_init_7_;
                                    if !(_e509) {
                                        {
                                            let _e511 = col;
                                            _e265_ = _e511;
                                            let _e513 = _e265_;
                                            col = (_e513 + 1i);
                                        }
                                    }
                                    loop_init_7_ = false;
                                    let _e517 = col;
                                    _e243_ = _e517;
                                    let _e519 = _e243_;
                                    if (_e519 < 3i) {
                                        {
                                        }
                                    } else {
                                        {
                                            break;
                                        }
                                    }
                                    {
                                        let _e522 = row;
                                        _e246_ = _e522;
                                        let _e524 = col;
                                        _e248_ = _e524;
                                        let _e526 = col;
                                        _e250_ = _e526;
                                        let _e528 = row;
                                        _e252_ = _e528;
                                        let _e530 = _e248_;
                                        let _e531 = _e246_;
                                        let _e534 = _e252_;
                                        let _e535 = _e250_;
                                        let _e538 = cov[_e535][_e534];
                                        a[_e531][_e530] = _e538;
                                        let _e539 = row;
                                        _e254_ = _e539;
                                        let _e541 = col;
                                        _e256_ = _e541;
                                        let _e543 = row;
                                        _e258_ = _e543;
                                        let _e545 = col;
                                        _e259_ = _e545;
                                        let _e547 = _e256_;
                                        let _e548 = _e254_;
                                        let _e551 = _e258_;
                                        let _e552 = _e259_;
                                        if (_e551 == _e552) {
                                            local_2 = 1f;
                                        } else {
                                            local_2 = 0f;
                                        }
                                        let _e557 = local_2;
                                        ev[_e548][_e547] = _e557;
                                    }
                                }
                            }
                        }
                    }
                }
                loop {
                    if false {
                        break;
                    }
                    {
                        let _e562 = loop_init_8_;
                        if !(_e562) {
                            {
                                let _e564 = it;
                                _e282_ = _e564;
                                let _e566 = _e282_;
                                it = (_e566 + 1i);
                            }
                        }
                        loop_init_8_ = false;
                        let _e570 = it;
                        _e272_ = _e570;
                        let _e572 = _e272_;
                        if (_e572 < 5i) {
                            {
                            }
                        } else {
                            {
                                break;
                            }
                        }
                        {
                            jacobi_rotate((&a), (&ev), 0i, 1i);
                            jacobi_rotate((&a), (&ev), 0i, 2i);
                            jacobi_rotate((&a), (&ev), 1i, 2i);
                        }
                    }
                }
                let _e597 = a[0][0];
                _e286_ = _e597;
                let _e603 = a[1][1];
                _e289_ = _e603;
                let _e609 = a[2][2];
                _e292_ = _e609;
                let _e611 = _e286_;
                let _e612 = _e289_;
                let _e613 = _e292_;
                sd = sqrt(max(vec3<f32>(_e611, _e612, _e613), vec3(0.0000000001f)));
                let _e620 = sd;
                let _e622 = sd;
                let _e624 = sd;
                most = max(_e620.x, max(_e622.y, _e624.z));
                let _e629 = global._group_0_binding_0_cs;
                _e306_ = _e629.d.z;
                let _e633 = _e306_;
                stretch = _e633;
                let _e634 = _e68_;
                if _e634 {
                    {
                        stretch = 2f;
                    }
                }
                let _e636 = stretch;
                _e309_ = _e636;
                let _e638 = sd;
                let _e639 = most;
                let _e640 = _e309_;
                sc = max(_e638, vec3((_e639 / _e640)));
                let _e645 = sc;
                let _e647 = sc;
                let _e650 = sc;
                gm = pow(((_e645.x * _e647.y) * _e650.z), 0.33333334f);
                let _e656 = bulk;
                _e320_ = _e656;
                let _e658 = base;
                let _e659 = _e320_;
                let _e661 = sc;
                let _e663 = gm;
                rad = (((_e658 * _e659) * _e661) / vec3(_e663));
                let _e671 = ev[0][0];
                _e327_ = _e671;
                let _e677 = ev[1][0];
                _e330_ = _e677;
                let _e683 = ev[2][0];
                _e333_ = _e683;
                let _e685 = _e327_;
                let _e686 = _e330_;
                let _e687 = _e333_;
                let _e689 = rad;
                e0_ = (vec3<f32>(_e685, _e686, _e687) * _e689.x);
                let _e696 = ev[0][1];
                _e339_ = _e696;
                let _e702 = ev[1][1];
                _e342_ = _e702;
                let _e708 = ev[2][1];
                _e345_ = _e708;
                let _e710 = _e339_;
                let _e711 = _e342_;
                let _e712 = _e345_;
                let _e714 = rad;
                e1_ = (vec3<f32>(_e710, _e711, _e712) * _e714.y);
                let _e721 = ev[0][2];
                _e351_ = _e721;
                let _e727 = ev[1][2];
                _e354_ = _e727;
                let _e733 = ev[2][2];
                _e357_ = _e733;
                let _e735 = _e351_;
                let _e736 = _e354_;
                let _e737 = _e357_;
                let _e739 = rad;
                e2_ = (vec3<f32>(_e735, _e736, _e737) * _e739.z);
                let _e742 = rad;
                let _e744 = rad;
                let _e746 = rad;
                reach = max(_e742.x, max(_e744.y, _e746.z));
                let _e750 = global._group_0_binding_0_cs;
                _e370_ = _e750.d.y;
                let _e754 = x;
                let _e756 = mean;
                let _e757 = _e370_;
                centre = (_e754.xyz + (_e756 * _e757));
                let _e760 = i_3_;
                let _e762 = global_2._group_0_binding_2_cs[_e760];
                _e375_ = _e762;
                let _e764 = _e375_;
                v_10_ = _e764.xyz;
                let _e767 = _e68_;
                if !(_e767) {
                    {
                        let _e769 = global._group_0_binding_0_cs;
                        _e384_ = _e769.b.x;
                        let _e773 = x;
                        let _e776 = _e384_;
                        let _e782 = is_solid((_e773.xyz - vec3<f32>(0f, (_e776 + 0.03f), 0f)));
                        _e391_ = _e782;
                        let _e784 = _e391_;
                        local_96_ = !(_e784);
                    }
                } else {
                    {
                        local_96_ = false;
                    }
                }
                let _e787 = local_96_;
                _e394_ = _e787;
                let _e789 = _e394_;
                if _e789 {
                    {
                        let _e790 = x;
                        let _e797 = is_solid((_e790.xyz - vec3<f32>(0f, 0.35f, 0f)));
                        _e403_ = _e797;
                        let _e799 = _e403_;
                        local_97_ = !(_e799);
                    }
                } else {
                    {
                        local_97_ = false;
                    }
                }
                let _e802 = local_97_;
                _e406_ = _e802;
                let _e804 = _e406_;
                if _e804 {
                    {
                        let _e808 = v_10_;
                        falling = (1f - smoothstep(0f, 1.5f, _e808.y));
                        let _e813 = whole;
                        _e418_ = _e813;
                        let _e818 = packed_1_;
                        let _e820 = falling;
                        let _e822 = _e418_;
                        lump = max(mix(1f, smoothstep(0.3f, 0.5f, _e818), _e820), _e822);
                        let _e825 = e0_;
                        _e420_ = _e825;
                        let _e827 = _e420_;
                        let _e828 = lump;
                        e0_ = (_e827 * _e828);
                        let _e830 = e1_;
                        _e422_ = _e830;
                        let _e832 = _e422_;
                        let _e833 = lump;
                        e1_ = (_e832 * _e833);
                        let _e835 = e2_;
                        _e424_ = _e835;
                        let _e837 = _e424_;
                        let _e838 = lump;
                        e2_ = (_e837 * _e838);
                        let _e840 = reach;
                        _e426_ = _e840;
                        let _e842 = _e426_;
                        let _e843 = lump;
                        reach = (_e842 * _e843);
                        let _e845 = lump;
                        if (_e845 < 0.05f) {
                            {
                                reach = 0f;
                            }
                        }
                        let _e849 = whole;
                        _e437_ = _e849;
                        let _e851 = falling;
                        let _e855 = packed_1_;
                        let _e860 = _e437_;
                        film = ((_e851 * (1f - smoothstep(0.35f, 0.6f, _e855))) * (1f - _e860));
                        film_wide = 0.08f;
                        let _e864 = film_wide;
                        _e445_ = _e864;
                        let _e866 = film_wide;
                        _e446_ = _e866;
                        let _e868 = v_10_;
                        let _e872 = _e445_;
                        let _e873 = _e446_;
                        film_long = clamp((length(_e868) * 0.05f), _e872, (_e873 * 3.5f));
                    }
                }
            }
        } else {
            {
                let _e877 = _e68_;
                if _e877 {
                    {
                        let _e878 = i_3_;
                        let _e880 = global_2._group_0_binding_2_cs[_e878];
                        _e452_ = _e880;
                        let _e882 = _e452_;
                        v_11_ = _e882.xyz;
                        let _e885 = v_11_;
                        speed = length(_e885);
                        let _e888 = speed;
                        if (_e888 > 0.05f) {
                            {
                                let _e891 = v_11_;
                                let _e892 = speed;
                                a0_ = (_e891 / vec3(_e892));
                            }
                        }
                        let _e895 = a0_;
                        _e468_ = _e895;
                        let _e901 = _e468_;
                        a1_ = cross(vec3<f32>(0f, 1f, 0f), _e901);
                        let _e903 = a1_;
                        _e471_ = _e903;
                        let _e905 = a1_;
                        _e472_ = _e905;
                        let _e907 = _e471_;
                        let _e908 = _e472_;
                        if (dot(_e907, _e908) < 0.02f) {
                            {
                                a1_ = vec3<f32>(1f, 0f, 0f);
                            }
                        }
                        let _e916 = a1_;
                        _e480_ = _e916;
                        let _e918 = a0_;
                        _e481_ = _e918;
                        let _e920 = a1_;
                        _e482_ = _e920;
                        let _e922 = a0_;
                        _e483_ = _e922;
                        let _e924 = _e480_;
                        let _e925 = _e481_;
                        let _e926 = _e482_;
                        let _e927 = _e483_;
                        a1_ = normalize((_e924 - (_e925 * dot(_e926, _e927))));
                        let _e932 = a0_;
                        _e488_ = _e932;
                        let _e934 = a1_;
                        _e489_ = _e934;
                        let _e936 = _e488_;
                        let _e937 = _e489_;
                        a2_ = cross(_e936, _e937);
                        let _e940 = base;
                        wide = (_e940 * 1.1f);
                        let _e944 = speed;
                        let _e947 = wide;
                        let _e948 = wide;
                        long = clamp((_e944 * 0.02f), _e947, (_e948 * 1.8f));
                        let _e953 = a0_;
                        _e498_ = _e953;
                        let _e955 = _e498_;
                        let _e956 = long;
                        e0_ = (_e955 * _e956);
                        let _e958 = a1_;
                        _e500_ = _e958;
                        let _e960 = _e500_;
                        let _e961 = wide;
                        e1_ = (_e960 * _e961);
                        let _e963 = a2_;
                        let _e964 = wide;
                        e2_ = (_e963 * _e964);
                        let _e966 = long;
                        reach = _e966;
                    }
                } else {
                    {
                        let _e967 = global._group_0_binding_0_cs;
                        _e507_ = _e967.b.x;
                        let _e971 = x;
                        let _e974 = _e507_;
                        let _e980 = is_solid((_e971.xyz - vec3<f32>(0f, (_e974 + 0.03f), 0f)));
                        _e514_ = _e980;
                        let _e982 = _e514_;
                        if !(_e982) {
                            {
                                let _e984 = i_3_;
                                let _e986 = global_2._group_0_binding_2_cs[_e984];
                                _e518_ = _e986;
                                let _e988 = _e518_;
                                v_12_ = _e988.xyz;
                                let _e991 = v_12_;
                                speed_1_ = length(_e991);
                                let _e994 = wsum;
                                _e521_ = _e994;
                                let _e996 = _e521_;
                                close = (_e996 - 1f);
                                let _e1002 = close;
                                among = smoothstep(0.3f, 1.5f, _e1002);
                                let _e1007 = v_12_;
                                rising = smoothstep(0f, 1.5f, _e1007.y);
                                let _e1011 = speed_1_;
                                if (_e1011 > 0.05f) {
                                    {
                                        let _e1014 = v_12_;
                                        let _e1015 = speed_1_;
                                        a0_1_ = (_e1014 / vec3(_e1015));
                                    }
                                }
                                let _e1018 = a0_1_;
                                _e544_ = _e1018;
                                let _e1024 = _e544_;
                                a1_1_ = cross(vec3<f32>(0f, 1f, 0f), _e1024);
                                let _e1026 = a1_1_;
                                _e547_ = _e1026;
                                let _e1028 = a1_1_;
                                _e548_ = _e1028;
                                let _e1030 = _e547_;
                                let _e1031 = _e548_;
                                if (dot(_e1030, _e1031) < 0.02f) {
                                    {
                                        a1_1_ = vec3<f32>(1f, 0f, 0f);
                                    }
                                }
                                let _e1039 = a1_1_;
                                _e556_ = _e1039;
                                let _e1041 = a0_1_;
                                _e557_ = _e1041;
                                let _e1043 = a1_1_;
                                _e558_ = _e1043;
                                let _e1045 = a0_1_;
                                _e559_ = _e1045;
                                let _e1047 = _e556_;
                                let _e1048 = _e557_;
                                let _e1049 = _e558_;
                                let _e1050 = _e559_;
                                a1_1_ = normalize((_e1047 - (_e1048 * dot(_e1049, _e1050))));
                                let _e1055 = a0_1_;
                                _e564_ = _e1055;
                                let _e1057 = a1_1_;
                                _e565_ = _e1057;
                                let _e1059 = _e564_;
                                let _e1060 = _e565_;
                                a2_1_ = cross(_e1059, _e1060);
                                let _e1063 = whole;
                                _e567_ = _e1063;
                                let _e1065 = rising;
                                let _e1066 = _e567_;
                                own = max(_e1065, _e1066);
                                let _e1068 = i_3_;
                                let _e1070 = global_2._group_0_binding_2_cs[_e1068];
                                _e573_ = _e1070.w;
                                let _e1073 = _e573_;
                                let _e1074 = sheet_water(_e1073);
                                _e574_ = _e1074;
                                let _e1076 = _e574_;
                                if !(_e1076) {
                                    {
                                        own = 1f;
                                    }
                                }
                                let _e1079 = own;
                                _e582_ = _e1079;
                                let _e1081 = drop;
                                let _e1084 = base;
                                let _e1087 = among;
                                let _e1089 = _e582_;
                                wide_1_ = (mix((_e1081 * 0.75f), (_e1084 * 0.9f), _e1087) * _e1089);
                                let _e1092 = speed_1_;
                                let _e1095 = wide_1_;
                                let _e1096 = wide_1_;
                                long_1_ = clamp((_e1092 * 0.014f), _e1095, (_e1096 * 2f));
                                let _e1101 = a0_1_;
                                _e589_ = _e1101;
                                let _e1103 = _e589_;
                                let _e1104 = long_1_;
                                e0_ = (_e1103 * _e1104);
                                let _e1106 = a1_1_;
                                _e591_ = _e1106;
                                let _e1108 = _e591_;
                                let _e1109 = wide_1_;
                                e1_ = (_e1108 * _e1109);
                                let _e1111 = a2_1_;
                                let _e1112 = wide_1_;
                                e2_ = (_e1111 * _e1112);
                                let _e1114 = long_1_;
                                let _e1115 = wide_1_;
                                reach = max(_e1114, _e1115);
                                let _e1117 = wide_1_;
                                if (_e1117 < 0.004f) {
                                    {
                                        reach = 0f;
                                    }
                                }
                                let _e1121 = whole;
                                _e600_ = _e1121;
                                let _e1124 = rising;
                                let _e1127 = _e600_;
                                film = ((1f - _e1124) * (1f - _e1127));
                                let _e1134 = close;
                                film_wide = mix(0.16f, 0.08f, smoothstep(0.5f, 3f, _e1134));
                                let _e1137 = film_wide;
                                _e612_ = _e1137;
                                let _e1139 = film_wide;
                                _e613_ = _e1139;
                                let _e1141 = speed_1_;
                                let _e1144 = _e612_;
                                let _e1145 = _e613_;
                                film_long = clamp((_e1141 * 0.05f), _e1144, (_e1145 * 3.5f));
                            }
                        } else {
                            {
                                let _e1149 = global._group_0_binding_0_cs;
                                _e621_ = _e1149.d.w;
                                let _e1154 = _e621_;
                                wide_2_ = (0.2f * sqrt((_e1154 * 1000f)));
                                let _e1160 = global._group_0_binding_0_cs;
                                _e632_ = _e1160.b.x;
                                let _e1164 = x;
                                let _e1166 = x;
                                let _e1168 = _e632_;
                                let _e1174 = x;
                                centre = vec3<f32>(_e1164.x, (((_e1166.y - _e1168) + 0.006f) + 0.002f), _e1174.z);
                                let _e1177 = wide_2_;
                                e0_ = vec3<f32>(_e1177, 0f, 0f);
                                e1_ = vec3<f32>(0f, 0.006f, 0f);
                                let _e1187 = wide_2_;
                                e2_ = vec3<f32>(0f, 0f, _e1187);
                                let _e1189 = wide_2_;
                                reach = _e1189;
                            }
                        }
                    }
                }
            }
        }
    }
    let _e1190 = centre;
    _e650_ = _e1190;
    let _e1192 = reach;
    _e651_ = _e1192;
    let _e1194 = o;
    let _e1196 = _e650_;
    let _e1197 = _e651_;
    global_4._group_0_binding_13_cs[_e1194] = vec4<f32>(_e1196.x, _e1196.y, _e1196.z, _e1197);
    let _e1202 = e0_;
    _e657_ = _e1202;
    let _e1204 = film;
    _e658_ = _e1204;
    let _e1206 = o;
    let _e1210 = _e657_;
    let _e1211 = _e658_;
    global_4._group_0_binding_13_cs[(_e1206 + 1u)] = vec4<f32>(_e1210.x, _e1210.y, _e1210.z, _e1211);
    let _e1216 = e1_;
    _e664_ = _e1216;
    let _e1218 = film_wide;
    _e665_ = _e1218;
    let _e1220 = o;
    let _e1224 = _e664_;
    let _e1225 = _e665_;
    global_4._group_0_binding_13_cs[(_e1220 + 2u)] = vec4<f32>(_e1224.x, _e1224.y, _e1224.z, _e1225);
    let _e1230 = e2_;
    _e671_ = _e1230;
    let _e1232 = film_long;
    _e672_ = _e1232;
    let _e1234 = o;
    let _e1238 = _e671_;
    let _e1239 = _e672_;
    global_4._group_0_binding_13_cs[(_e1234 + 3u)] = vec4<f32>(_e1238.x, _e1238.y, _e1238.z, _e1239);
    return;
}

@compute @workgroup_size(128, 1, 1) 
fn liquid_anisotropy(@builtin(global_invocation_id) gl_GlobalInvocationID: vec3<u32>) {
    gl_GlobalInvocationID_1 = gl_GlobalInvocationID;
    main_1();
    return;
}
