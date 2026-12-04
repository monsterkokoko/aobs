// Spoiler cloud: domain-warped "slime" mist + shimmering dust particles,
// with a radial reveal that blows the dust outward and evaporates the mist.
//
// Output is premultiplied alpha. Everything is stateless (a function of
// pixel, time and reveal progress), so resizing costs nothing.

struct Uniforms {
    res_time: vec4<f32>, // xy = resolution (px), z = time (s), w = dpi scale
    reveal:   vec4<f32>, // x = progress 0..1 (0 = covered), y = demo content flag, zw = origin (px)
    base:     vec4<f32>, // darkest mist colour (linear)
    cloud:    vec4<f32>, // lightest mist colour (linear)
    particle: vec4<f32>, // dust colour (linear)
    tint:     vec4<f32>, // rgb = accent tint, w = tint amount
};

@group(0) @binding(0) var<uniform> U: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    // One oversized triangle covering the whole viewport.
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    var o: VsOut;
    o.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return o;
}

// ---------------------------------------------------------------- noise ----

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.xx + p3.yz) * p3.zy);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p_in: vec2<f32>, octaves: i32) -> f32 {
    let rot = mat2x2<f32>(0.8, 0.6, -0.6, 0.8);
    var p = p_in;
    var v = 0.0;
    var a = 0.5;
    for (var i = 0; i < octaves; i = i + 1) {
        v = v + a * vnoise(p);
        p = rot * p * 2.03 + vec2<f32>(11.7, 3.1);
        a = a * 0.5;
    }
    return v;
}

// Churning mist. Returns (density, tint mask, flow.x, flow.y).
// Two warp layers drift in different directions and orbit on cycles, so the
// mass keeps folding into itself, like it is being kneaded.
fn cloud(uv: vec2<f32>, t: f32) -> vec4<f32> {
    let orbit1 = vec2<f32>(cos(t * 0.71), sin(t * 0.93)) * 0.55;
    let orbit2 = vec2<f32>(sin(t * 0.57 + 1.3), cos(t * 0.83 + 0.4)) * 0.6;
    let q = vec2<f32>(
        fbm(uv + vec2<f32>(0.0, t * 0.5) + orbit1, 3),
        fbm(uv + vec2<f32>(5.2, 1.3) - vec2<f32>(t * 0.35, 0.0) - orbit1.yx, 3),
    );
    let r = vec2<f32>(
        fbm(uv + 1.6 * q + vec2<f32>(1.7, 9.2) + orbit2, 3),
        fbm(uv + 1.6 * q + vec2<f32>(8.3, 2.8) - orbit2.yx + vec2<f32>(0.0, t * 0.3), 3),
    );
    // Moderate warp keeps it billowy (cloud / slime), not folded silk.
    let n = fbm(uv + 1.4 * r, 4);
    return vec4<f32>(n, q.x * 0.6 + r.y * 0.4, r.x - 0.47, r.y - 0.47);
}

// ------------------------------------------------------------ particles ----

// One layer of dust: a jittered grid where every cell owns a particle that
// wanders around (up to ~0.75 cell away, so a 3x3 neighbourhood is enough)
// and twinkles in and out.
fn particles(p: vec2<f32>, cell: f32, t: f32, seed: f32, s: f32) -> f32 {
    let g = p / cell;
    // A particle strays at most 0.3 (jitter) + 0.42 (wander) + 0.25 (radius)
    // < 1 cell from its cell's centre, so it can only reach the nearer half
    // of a neighbour: the 2x2 cells around the pixel's quadrant cover it.
    let id = floor(g) + select(vec2<f32>(0.0), vec2<f32>(-1.0), fract(g) < vec2<f32>(0.5));
    var acc = 0.0;
    for (var y = 0; y <= 1; y = y + 1) {
        for (var x = 0; x <= 1; x = x + 1) {
            let c = id + vec2<f32>(f32(x), f32(y));
            let h = hash22(c + seed);
            let h2 = hash22(c + seed + 17.31);
            let ph = h * 6.2831853;
            let w = 0.35 + h2 * 0.9;
            let wander = vec2<f32>(sin(t * w.x + ph.x), cos(t * w.y + ph.y)) * 0.42;
            let pos = c + 0.5 + (h - 0.5) * 0.6 + wander;
            let d = length(g - pos) * cell;
            let rad = (0.55 + h2.x * 0.95) * s;
            let blink = 0.5 + 0.5 * sin(t * (1.1 + h2.y * 2.6) + ph.y * 3.0);
            acc = acc + (1.0 - smoothstep(rad * 0.15, rad, d)) * blink * blink;
        }
    }
    return acc;
}

// ---------------------------------------------------------- demo content ---

fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// A fake dark chat UI so the reveal has something to uncover.
fn demo_content(p: vec2<f32>, res: vec2<f32>, s: f32) -> vec3<f32> {
    let uv = p / res;
    var col = mix(vec3<f32>(0.010, 0.011, 0.016), vec3<f32>(0.020, 0.018, 0.032), uv.y + 0.3 * uv.x);
    let side = 250.0 * s;

    if (p.x < side) {
        col = vec3<f32>(0.016, 0.017, 0.022);
        let rowh = 62.0 * s;
        let row = floor(p.y / rowh);
        let ly = p.y - row * rowh;
        let av = length(vec2<f32>(p.x - 34.0 * s, ly - rowh * 0.5)) - 21.0 * s;
        let hue = hash22(vec2<f32>(row, 2.0));
        let avc = vec3<f32>(0.10 + hue.x * 0.25, 0.08 + hue.y * 0.15, 0.25);
        col = mix(col, avc, 1.0 - smoothstep(-1.0, 1.0, av));
        let l1 = sd_round_box(vec2<f32>(p.x - 130.0 * s, ly - rowh * 0.38), vec2<f32>(60.0 * s * (0.6 + hue.x * 0.4), 4.0 * s), 4.0 * s);
        let l2 = sd_round_box(vec2<f32>(p.x - 145.0 * s, ly - rowh * 0.66), vec2<f32>(75.0 * s * (0.5 + hue.y * 0.5), 3.5 * s), 3.5 * s);
        col = mix(col, vec3<f32>(0.35), 1.0 - smoothstep(-1.0, 1.0, l1));
        col = mix(col, vec3<f32>(0.10), 1.0 - smoothstep(-1.0, 1.0, l2));
        return col;
    }

    let w = res.x - side;
    let top = 18.0 * s;
    let rowh = 70.0 * s;
    let row = floor((p.y - top) / rowh);
    let h = hash12(vec2<f32>(row, 7.0));
    let outgoing = h > 0.55;
    let bw = (0.22 + 0.38 * hash12(vec2<f32>(row, 3.0))) * w;
    let bh = rowh - 14.0 * s;
    var cx = side + 22.0 * s + bw * 0.5;
    if (outgoing) {
        cx = res.x - 22.0 * s - bw * 0.5;
    }
    let center = vec2<f32>(cx, top + row * rowh + bh * 0.5);
    let d = sd_round_box(p - center, vec2<f32>(bw * 0.5, bh * 0.5), 16.0 * s);
    var bc = vec3<f32>(0.040, 0.043, 0.058);
    if (outgoing) {
        bc = vec3<f32>(0.16, 0.12, 0.42);
    }
    col = mix(col, bc, 1.0 - smoothstep(-1.0, 1.0, d));

    let lp = p - center;
    let t1 = sd_round_box(lp - vec2<f32>(-bw * 0.08, -bh * 0.16), vec2<f32>(bw * 0.36, 4.0 * s), 4.0 * s);
    let t2 = sd_round_box(lp - vec2<f32>(-bw * 0.18, bh * 0.18), vec2<f32>(bw * 0.26, 4.0 * s), 4.0 * s);
    let tm = max(1.0 - smoothstep(-1.0, 1.0, t1), 1.0 - smoothstep(-1.0, 1.0, t2));
    col = mix(col, vec3<f32>(0.55, 0.55, 0.62), tm * (1.0 - smoothstep(-1.0, 1.0, d)));
    return col;
}

// ---------------------------------------------------------------- main -----

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    let res = U.res_time.xy;
    let t = U.res_time.z;
    let s = U.res_time.w;
    let prog = U.reveal.x;
    let o = U.reveal.zw;

    // Mist (computed first so derivatives run in uniform control flow).
    let uv = p / (360.0 * s);
    let cl = cloud(uv, t * 0.3);
    let n = cl.x;
    let sheen = clamp((dpdx(n) - dpdy(n)) * 110.0 * s, -1.0, 1.0);

    // Reveal front: a wobbly circle growing from the origin.
    let maxd = max(
        max(length(o), length(o - vec2<f32>(res.x, 0.0))),
        max(length(o - vec2<f32>(0.0, res.y)), length(o - res)),
    );
    let edge = 170.0 * s;
    let dv = p - o;
    let dist = length(dv);
    let dir = dv / max(dist, 0.001);
    let wob = (fbm(p / (85.0 * s) + vec2<f32>(t * 0.35, -t * 0.22), 3) - 0.47) * edge * 1.2;
    let radius = mix(-edge * 1.3, maxd + edge * 1.7, prog);
    let k = clamp((radius - (dist + wob)) / edge, 0.0, 1.0); // 0 covered .. 1 revealed
    let rim = k * (1.0 - k) * 4.0;

    // Mist colour: gray body, soft white sheen, a breath of accent tint.
    let dens = smoothstep(0.22, 0.86, n);
    var cc = mix(U.base.rgb, U.cloud.rgb, dens * dens * (3.0 - 2.0 * dens));
    cc = cc + U.particle.rgb * max(sheen, 0.0) * 0.035 - vec3<f32>(max(-sheen, 0.0) * 0.012);
    let tmask = smoothstep(0.32, 0.78, cl.y);
    cc = mix(cc, U.tint.rgb * (0.55 + 0.7 * dens), tmask * U.tint.w);
    cc = cc * (0.94 + 0.06 * sin(t * 0.9 + n * 7.0));

    // Mist evaporates through its own density, so the edge is wispy.
    let diss = k * 1.25 + (n - 0.47) * 0.9 - 0.12;
    let cloud_a = 1.0 - smoothstep(0.30, 0.62, diss);

    // Dust: blown outward by the front (radial domain warp), bright on the rim.
    let push = edge * 0.9 * smoothstep(0.0, 1.0, k);
    // Dust also rides the mist's flow field, so it swirls with the kneading.
    let flow = cl.zw * 90.0 * s;
    let q = p - dir * push + flow;
    let tp = t * 1.6;
    var pa = particles(q, 6.0 * s, tp, 0.0, s) * 0.9;
    pa = pa + particles(q * 0.98 + vec2<f32>(37.0, 11.0) * s, 9.0 * s, tp * 0.8, 31.7, s * 1.15) * 0.75;
    pa = pa + particles(q * 0.95 + vec2<f32>(-13.0, 53.0) * s, 14.0 * s, tp * 0.6, 71.3, s * 1.4) * 0.55;
    let pfade = 1.0 - smoothstep(0.35, 0.95, k);
    pa = clamp(pa * pfade * (1.0 + rim * 2.6) * (0.7 + 0.5 * dens), 0.0, 1.0);
    let haze = rim * 0.10 * (1.0 - k);

    // Premultiplied composite: mist, then dust over it, then rim haze.
    let pc = U.particle.rgb;
    var rgb = cc * cloud_a;
    var a = cloud_a;
    rgb = pc * pa + rgb * (1.0 - pa);
    a = pa + a * (1.0 - pa);
    rgb = rgb + pc * haze;
    a = clamp(a + haze, 0.0, 1.0);

    if (U.reveal.y > 0.5) {
        rgb = rgb + demo_content(p, res, s) * (1.0 - a);
        a = 1.0;
    }
    return vec4<f32>(rgb, a);
}
