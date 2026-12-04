// D3D11 port of crates/spoiler/src/spoiler.wgsl (minus the demo chat UI), plus
// a faster three-pass path for the veils (see gpu.rs): the per-pixel math
// (cloud, particles, ps_main) must stay in sync with the WGSL.
// Output is premultiplied alpha.

cbuffer U : register(b0) {
    float4 res_time;   // xy = resolution (px), z = time (s), w = dpi scale
    float4 reveal;     // x = progress 0..1 (0 = covered), y = unused, zw = origin (px)
    float4 c_base;     // darkest mist colour (linear)
    float4 c_cloud;    // lightest mist colour (linear)
    float4 c_particle; // dust colour (linear)
    float4 c_tint;     // rgb = accent tint, w = tint amount
    float4 world;      // xy = this window's top-left on screen (px), z = 1: sRGB-encode the
                   // output in the shader (UI previews on a plain UNORM target),
                   // w = mist zoom (0 = 1; previews zoom in so a thumbnail shows its shape)
    float4 grid;       // low-res mist texture: xy = its origin on screen (px), z = px per texel
                       // (0 = no texture, compute the mist per pixel), w unused
    float4 grid_inv;   // xy = 1 / (z * texture size), for sampling it
    float4 dust[3];    // dust sprites, per layer: xy = first cell, z = columns,
                       // w = instance count up to and including this layer
};

Texture2D<float4> t_cloud : register(t0); // low-res mist (ps_cloud)
Texture2D<float> t_dust : register(t1);   // summed dust sprites (vs_dust/ps_dust)
SamplerState s_lin : register(s0);

// The three dust layers: cell size, field scale + offset (px at 100%), time
// scale, hash seed, dot size and weight.
static const float L_CELL[3] = { 6.0, 9.0, 14.0 };
static const float L_SCALE[3] = { 1.0, 0.98, 0.95 };
static const float2 L_OFFSET[3] = { float2(0.0, 0.0), float2(37.0, 11.0), float2(-13.0, 53.0) };
static const float L_TIME[3] = { 1.0, 0.8, 0.6 };
static const float L_SEED[3] = { 0.0, 31.7, 71.3 };
static const float L_SIZE[3] = { 1.0, 1.15, 1.4 };
static const float L_WEIGHT[3] = { 0.9, 0.75, 0.55 };

float4 vs_main(uint vi : SV_VertexID) : SV_Position {
    // One oversized triangle covering the whole viewport.
    float x = (float)((vi << 1) & 2);
    float y = (float)(vi & 2);
    return float4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// ------------------------------------------------------------------ noise --

float hash12(float2 p) {
    float3 p3 = frac(float3(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return frac((p3.x + p3.y) * p3.z);
}

float2 hash22(float2 p) {
    float3 p3 = frac(float3(p.x, p.y, p.x) * float3(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return frac((p3.xx + p3.yz) * p3.zy);
}

float vnoise(float2 p) {
    float2 i = floor(p);
    float2 f = frac(p);
    float2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    float a = hash12(i);
    float b = hash12(i + float2(1.0, 0.0));
    float c = hash12(i + float2(0.0, 1.0));
    float d = hash12(i + float2(1.0, 1.0));
    return lerp(lerp(a, b, u.x), lerp(c, d, u.x), u.y);
}

float fbm(float2 p, int octaves) {
    float v = 0.0;
    float a = 0.5;
    for (int i = 0; i < octaves; i++) {
        v += a * vnoise(p);
        // rot = mat2(0.8, 0.6, -0.6, 0.8) (column-major, as in WGSL)
        p = float2(0.8 * p.x - 0.6 * p.y, 0.6 * p.x + 0.8 * p.y) * 2.03 + float2(11.7, 3.1);
        a *= 0.5;
    }
    return v;
}

// Churning mist. Returns (density, tint mask, flow.x, flow.y).
float4 cloud(float2 uv, float t) {
    float2 orbit1 = float2(cos(t * 0.71), sin(t * 0.93)) * 0.55;
    float2 orbit2 = float2(sin(t * 0.57 + 1.3), cos(t * 0.83 + 0.4)) * 0.6;
    float2 q = float2(
        fbm(uv + float2(0.0, t * 0.5) + orbit1, 3),
        fbm(uv + float2(5.2, 1.3) - float2(t * 0.35, 0.0) - orbit1.yx, 3));
    float2 r = float2(
        fbm(uv + 1.6 * q + float2(1.7, 9.2) + orbit2, 3),
        fbm(uv + 1.6 * q + float2(8.3, 2.8) - orbit2.yx + float2(0.0, t * 0.3), 3));
    float n = fbm(uv + 1.4 * r, 4);
    return float4(n, q.x * 0.6 + r.y * 0.4, r.x - 0.47, r.y - 0.47);
}

// -------------------------------------------------------------- particles --

// Per pixel: the dots of layer L near dust-field point q. Only the thumbnails
// use this; veils draw each dot as a sprite (vs_dust), the same dots.
float particles(float2 q, uint L, float t, float s) {
    float cell = L_CELL[L] * s;
    float seed = L_SEED[L];
    float2 g = (q * L_SCALE[L] + L_OFFSET[L] * s) / cell;
    t *= L_TIME[L];
    s *= L_SIZE[L];
    // A particle strays at most 0.3 (jitter) + 0.42 (wander) + 0.25 (radius)
    // < 1 cell from its cell's centre, so it can only reach the nearer half
    // of a neighbour: the 2x2 cells around the pixel's quadrant cover it.
    float2 id = floor(g) - (float2)(frac(g) < 0.5);
    float acc = 0.0;
    [unroll] for (int y = 0; y <= 1; y++) {
        [unroll] for (int x = 0; x <= 1; x++) {
            float2 c = id + float2(x, y);
            float2 h = hash22(c + seed);
            float2 h2 = hash22(c + seed + 17.31);
            float2 home = c + 0.5 + (h - 0.5) * 0.6;
            float rad = (0.55 + h2.x * 0.95) * s;
            // Most pixels are out of reach of most particles: skip the
            // trigonometry unless the wander (+-0.42 per axis) can bring
            // this one's dot over the pixel. Exact: it adds 0 otherwise.
            float2 off = abs(g - home);
            [branch] if (max(off.x, off.y) < 0.42 + rad / cell) {
                float2 ph = h * 6.2831853;
                float2 w = 0.35 + h2 * 0.9;
                float2 wander = float2(sin(t * w.x + ph.x), cos(t * w.y + ph.y)) * 0.42;
                float d = length(g - (home + wander)) * cell;
                [branch] if (d < rad) {
                    float blink = 0.5 + 0.5 * sin(t * (1.1 + h2.y * 2.6) + ph.y * 3.0);
                    acc += (1.0 - smoothstep(rad * 0.15, rad, d)) * blink * blink;
                }
            }
        }
    }
    return acc * L_WEIGHT[L];
}

// ------------------------------------------------------------------- main --

float2 mist_uv(float2 pw) {
    float zoom = world.w > 0.0 ? world.w : 1.0;
    return pw / (360.0 * res_time.w * zoom);
}

float4 sample_cloud(float2 pw) {
    return t_cloud.SampleLevel(s_lin, (pw - grid.xy) * grid_inv.xy, 0);
}

// How far the reveal has eaten into window px p (pw: the same on screen):
// 0 = covered .. 1 = clear. dir = away from the reveal origin.
float reveal_k(float2 p, float2 pw, out float2 dir) {
    float s = res_time.w;
    float t = res_time.z;
    float2 o = reveal.zw;
    float2 res = res_time.xy;
    float edge = 170.0 * s;
    float2 dv = p - o;
    float dist = length(dv);
    dir = dv / max(dist, 0.001);
    float maxd = max(max(length(o), length(o - float2(res.x, 0.0))),
                     max(length(o - float2(0.0, res.y)), length(o - res)));
    float radius = lerp(-edge * 1.3, maxd + edge * 1.7, reveal.x);
    // wob is within (-0.57, 0.49) * edge: until the front gets that far,
    // nothing is revealed yet (the steady, fully covered state).
    float k = 0.0;
    [branch] if (radius > -0.6 * edge) {
        float wob = (fbm(pw / (85.0 * s) + float2(t * 0.35, -t * 0.22), 3) - 0.47) * edge * 1.2;
        k = saturate((radius - (dist + wob)) / edge);
    }
    return k;
}

// Screen px -> the dust-field point shown there: dust drifts with the mist's
// flow and is pushed out ahead of the reveal.
float2 dust_warp(float2 pw, float2 flow, float k, float2 dir) {
    return pw - dir * (170.0 * res_time.w * 0.9 * smoothstep(0.0, 1.0, k)) + flow * 90.0 * res_time.w;
}

// The warp where the reveal has not reached (k = 0): the flow alone.
float2 flow_warp(float2 pw) {
    return pw + sample_cloud(pw).zw * 90.0 * res_time.w;
}

// --------------------------------------------------------- dust sprites --
// Each dot is one instanced quad. Its centre is found in dust-field space and
// mapped back to the screen through the (locally linear) flow warp, so it
// lands and stretches as the per-pixel version draws it; the pixel shader
// then measures distance in dust-field space as that does. Summed additively.
// Only for pixels the reveal has not reached: its push piles the dust up and
// folds the field, so there ps_main draws the dots per pixel instead.

struct DustV {
    float4 pos : SV_Position;
    float2 qoff : TEXCOORD0;                 // offset from the dot centre, dust-field px
    nointerpolation float3 prm : TEXCOORD1;  // field scale, radius (px), brightness
};

DustV vs_dust(uint vi : SV_VertexID, uint ii : SV_InstanceID) {
    DustV o;
    o.pos = float4(-2.0, -2.0, 0.0, 1.0); // culled unless placed below
    o.qoff = 0.0;
    o.prm = 0.0;
    float s = res_time.w;
    uint L = ii < (uint)dust[0].w ? 0 : (ii < (uint)dust[1].w ? 1 : 2);
    uint first = L == 0 ? 0 : (uint)dust[L - 1].w;
    uint i = ii - first;
    uint cols = (uint)dust[L].z;
    float2 c = dust[L].xy + float2(i % cols, i / cols);

    float t = res_time.z * 1.6 * L_TIME[L];
    float seed = L_SEED[L];
    float2 h = hash22(c + seed);
    float2 h2 = hash22(c + seed + 17.31);
    float2 ph = h * 6.2831853;
    float blink = 0.5 + 0.5 * sin(t * (1.1 + h2.y * 2.6) + ph.y * 3.0);
    float amp = blink * blink * L_WEIGHT[L];
    [branch] if (amp < 1e-3) {
        return o;
    }
    float2 w = 0.35 + h2 * 0.9;
    float2 wander = float2(sin(t * w.x + ph.x), cos(t * w.y + ph.y)) * 0.42;
    float2 home = c + 0.5 + (h - 0.5) * 0.6;
    float cell = L_CELL[L] * s;
    float a = L_SCALE[L];
    float rad = (0.55 + h2.x * 0.95) * s * L_SIZE[L];
    // Dot centre in dust-field space (the per-pixel version's q).
    float2 qc = ((home + wander) * cell - L_OFFSET[L] * s) / a;

    // Screen point x with warp(x) = qc: Newton with one Jacobian (the warp
    // is smooth; two steps land well within a pixel).
    float2 x = 2.0 * qc - flow_warp(qc);
    float e = grid.z;
    float2 f0 = flow_warp(x);
    float2 jx = (flow_warp(x + float2(e, 0.0)) - f0) / e;
    float2 jy = (flow_warp(x + float2(0.0, e)) - f0) / e;
    float det = jx.x * jy.y - jy.x * jx.y;
    [branch] if (det < 0.2) {
        return o; // folded or crushed flow: no clean spot to put it
    }
    float2x2 inv = float2x2(jy.y, -jy.x, -jx.y, jx.x) / det; // J^-1, J = [jx jy]
    x -= mul(inv, f0 - qc);
    x -= mul(inv, flow_warp(x) - qc);

    float2 p = x - world.xy;
    float rq = rad / a;
    float reach = rq * 4.0 + 2.0;
    [branch] if (any(p < -reach) || any(p > res_time.xy + reach)) {
        return o;
    }
    float2 corner = float2((vi & 1) ? rq : -rq, (vi & 2) ? rq : -rq);
    float2 sp = p + mul(inv, corner);
    o.pos = float4(sp.x / res_time.x * 2.0 - 1.0, 1.0 - sp.y / res_time.y * 2.0, 0.0, 1.0);
    o.qoff = corner;
    o.prm = float3(a, rad, amp);
    return o;
}

float4 ps_dust(DustV v) : SV_Target {
    float d = length(v.qoff) * v.prm.x;
    float rad = v.prm.y;
    return (1.0 - smoothstep(rad * 0.15, rad, d)) * v.prm.z;
}

// Low-res pass: the mist field alone, a few px per texel. It is smooth, so the
// full-size pass just samples it bilinearly; this is the bulk of the shader's
// cost cut by px-per-texel squared.
float4 ps_cloud(float4 pos : SV_Position) : SV_Target {
    float2 pw = grid.xy + pos.xy * grid.z;
    return cloud(mist_uv(pw), res_time.z * 0.3);
}

float4 ps_main(float4 pos : SV_Position) : SV_Target {
    float2 p = pos.xy;
    float t = res_time.z;
    float s = res_time.w;
    // Mist and dust live in screen space: every veil shows the same fog, so
    // overlapping veils (a menu over its window) join without a seam. The
    // reveal (o, dist, dir) stays in window space.
    float2 pw = p + world.xy;

    float zoom = world.w > 0.0 ? world.w : 1.0;
    bool sprites = grid.z > 0.0;
    float4 cl;
    [branch] if (sprites) {
        cl = sample_cloud(pw);
    } else {
        cl = cloud(mist_uv(pw), t * 0.3);
    }
    float n = cl.x;
    float sheen = clamp((ddx(n) - ddy(n)) * 110.0 * s * zoom, -1.0, 1.0);

    float2 dir;
    float k = reveal_k(p, pw, dir);
    float rim = k * (1.0 - k) * 4.0;

    float dens = smoothstep(0.22, 0.86, n);
    float3 cc = lerp(c_base.rgb, c_cloud.rgb, dens * dens * (3.0 - 2.0 * dens));
    cc += c_particle.rgb * max(sheen, 0.0) * 0.035 - max(-sheen, 0.0) * 0.012;
    float tmask = smoothstep(0.32, 0.78, cl.y);
    cc = lerp(cc, c_tint.rgb * (0.55 + 0.7 * dens), tmask * c_tint.w);
    cc *= 0.94 + 0.06 * sin(t * 0.9 + n * 7.0);

    float diss = k * 1.25 + (n - 0.47) * 0.9 - 0.12;
    float cloud_a = 1.0 - smoothstep(0.30, 0.62, diss);

    float pa = 0.0;
    [branch] if (sprites && k <= 0.0) {
        pa = t_dust.Load(int3(p, 0));
    } else if (k < 0.95) { // beyond, pfade below is 0
        float2 q = dust_warp(pw, cl.zw, k, dir);
        float tp = t * 1.6;
        pa = particles(q, 0, tp, s) + particles(q, 1, tp, s) + particles(q, 2, tp, s);
    }
    float pfade = 1.0 - smoothstep(0.35, 0.95, k);
    pa = saturate(pa * pfade * (1.0 + rim * 2.6) * (0.7 + 0.5 * dens));
    float haze = rim * 0.10 * (1.0 - k);

    float3 pc = c_particle.rgb;
    float3 rgb = cc * cloud_a;
    float a = cloud_a;
    rgb = pc * pa + rgb * (1.0 - pa);
    a = pa + a * (1.0 - pa);
    rgb += pc * haze;
    a = saturate(a + haze);
    if (world.z > 0.5) {
        // Same colour the sRGB render target view gives the veils, but kept
        // a valid premultiplied pixel for Direct2D.
        float3 c = saturate(rgb / max(a, 1e-4));
        c = lerp(c * 12.92, 1.055 * pow(c, 1.0 / 2.4) - 0.055, step(0.0031308, c));
        rgb = c * a;
    }
    return float4(rgb, a);
}
