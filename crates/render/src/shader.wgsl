// One instanced quad per sprite. No vertex buffer: the four corners come from the vertex index,
// which keeps the per-sprite data down to three vec4s and works the same on WebGL2.

struct Globals {
    // Logical viewport in pixels. Positions arrive in pixels and are mapped to clip space here,
    // so nothing upstream has to know about NDC.
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Inst {
    // x, y, w, h in logical pixels.
    @location(0) dst: vec4<f32>,
    // u0, v0, u1, v1 in atlas texture coordinates.
    @location(1) uv: vec4<f32>,
    // Straight-alpha multiplier. This is the client's own per-vertex diffuse: it is how a sprite
    // fades in or out without touching its texture.
    @location(2) color: vec4<f32>,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VOut {
    // 0 -> (0,0), 1 -> (1,0), 2 -> (0,1), 3 -> (1,1): a triangle strip over the unit square.
    let corner = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    let p = inst.dst.xy + corner * inst.dst.zw;
    var out: VOut;
    // y is flipped: sprites are placed from the top-left, clip space counts up from the bottom.
    out.pos = vec4<f32>(p.x / g.screen.x * 2.0 - 1.0, 1.0 - p.y / g.screen.y * 2.0, 0.0, 1.0);
    out.uv = inst.uv.xy + corner * (inst.uv.zw - inst.uv.xy);
    out.color = inst.color;
    return out;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(atlas, samp, in.uv) * in.color;
}
