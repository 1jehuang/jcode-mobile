//! The jcode.sh ink engine (public/donut.js `startInkDonut`). GPUI has no
//! custom-shader hook, so both WebGL2 passes run on the CPU:
//!
//! 1. `FS_GBUF` raymarches the torus SDF into a G-buffer of view normal,
//!    lambert * ambient occlusion, and depth (quantized like the RGBA8 target).
//! 2. `FS_STYLE` draws ink from it: tremoring triple-stroke contour, two offset
//!    hairline passes, two cross-hatch layers with shade-driven width, wash,
//!    paper tooth and grain, and depth fade.
//!
//! The pen lives in the website canvas, not the small destination texture.
//! Filter details below one output pixel rather than raymarching a 720px logo.

/// Matches donut.js: rotation matrix in GLSL `mat3` layout, `m[col][row]`.
pub type Mat3 = [[f32; 3]; 3];

pub type Quat = [f32; 4];

pub fn q_mul(a: Quat, b: Quat) -> Quat {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

pub fn q_norm(q: Quat) -> Quat {
    let m = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !m.is_finite() || m == 0. {
        return [1., 0., 0., 0.];
    }
    [q[0] / m, q[1] / m, q[2] / m, q[3] / m]
}

pub fn q_axis_angle(ax: f32, ay: f32, az: f32, ang: f32) -> Quat {
    let h = ang * 0.5;
    let s = h.sin();
    [h.cos(), ax * s, ay * s, az * s]
}

pub fn q_to_mat3(q: Quat) -> Mat3 {
    let [w, x, y, z] = q;
    let (xx, yy, zz, xy, xz, yz, wx, wy, wz) = (
        x * x,
        y * y,
        z * z,
        x * y,
        x * z,
        y * z,
        w * x,
        w * y,
        w * z,
    );
    [
        [1. - 2. * (yy + zz), 2. * (xy + wz), 2. * (xz - wy)],
        [2. * (xy - wz), 1. - 2. * (xx + zz), 2. * (yz + wx)],
        [2. * (xz + wy), 2. * (yz - wx), 1. - 2. * (xx + yy)],
    ]
}

type V3 = [f32; 3];

fn mul(m: &Mat3, v: V3) -> V3 {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2],
    ]
}

fn mul_t(m: &Mat3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(v: V3) -> V3 {
    let l = dot(v, v).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

/// Product objects the pen can draw, all sized to the donut's frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    /// jcode.
    Donut,
    /// justrust: the spoked gear.
    Gear,
    /// FrameKernel: a core cube inside a box frame.
    Kernel,
    /// form lang: the proof tower of stacked slabs.
    Form,
}

impl Shape {
    pub const ALL: [Shape; 4] = [Shape::Donut, Shape::Gear, Shape::Kernel, Shape::Form];

    /// Canvas width before the website applies its capped backing scale.
    fn canvas_width(self) -> f32 {
        match self {
            Shape::Donut | Shape::Form => 360.,
            Shape::Gear | Shape::Kernel => 280.,
        }
    }

    /// One animation cycle (0..TAU). Start face-on like the website, including
    /// under Reduce Motion. The torus repeats after half a turn and the square
    /// stack after a quarter: spend all the cached frames on distinct poses.
    pub fn spin(self, a: f32) -> Quat {
        match self {
            Shape::Donut => q_norm(q_axis_angle(0.36, 0.93, 0., a * 0.5)),
            Shape::Gear => q_norm(q_axis_angle(0.14, 0.32, 0.94, a)),
            Shape::Kernel => q_norm(q_axis_angle(0.18, 0.98, 0., a)),
            Shape::Form => q_norm(q_mul(
                q_axis_angle(1., 0., 0., 0.451),
                q_axis_angle(0., 1., 0., a * 0.25),
            )),
        }
    }
}

fn round_box(p: V3, b: V3, r: f32) -> f32 {
    let q = [p[0].abs() - b[0], p[1].abs() - b[1], p[2].abs() - b[2]];
    let o = [q[0].max(0.), q[1].max(0.), q[2].max(0.)];
    dot(o, o).sqrt() + q[0].max(q[1]).max(q[2]).min(0.) - r
}

fn box_frame(p: V3, b: f32, e: f32) -> f32 {
    let p = [p[0].abs() - b, p[1].abs() - b, p[2].abs() - b];
    let q = [(p[0] + e).abs() - e, (p[1] + e).abs() - e, (p[2] + e).abs() - e];
    let edge = |a: V3| {
        let o = [a[0].max(0.), a[1].max(0.), a[2].max(0.)];
        dot(o, o).sqrt() + a[0].max(a[1]).max(a[2]).min(0.)
    };
    edge([p[0], q[1], q[2]]).min(edge([q[0], p[1], q[2]])).min(edge([q[0], q[1], p[2]]))
}

/// `ink-object.js` sdGear, already in the donut camera's coordinates.
fn gear(p: V3) -> f32 {
    use std::f32::consts::TAU;
    let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
    let a = p[1].atan2(p[0]);
    let u = fract(a * (12. / TAU)) - 0.5;
    let outer = 1.02 + 0.21 * ((0.3 - u.abs()) * 6.).clamp(0., 1.);
    let ring = (r - outer).max(0.62 - r);
    let su = (fract(a * (5. / TAU)) - 0.5) * (TAU / 5.);
    let spoke = ((su.sin() * r).abs() - 0.085).max(r - 0.65);
    let d2 = ring.min((r - 0.22).min(spoke)) + 0.04;
    let dz = p[2].abs() - 0.19;
    d2.max(dz).min(0.) + (d2.max(0.).powi(2) + dz.max(0.).powi(2)).sqrt() - 0.04
}

/// `ink-object.js` sdStack. Folding x/z repeats the tiled base and columns.
fn proof_stack(p: V3) -> f32 {
    let [x, y, z] = p.map(|v| v / 1.15);
    let y = y - 0.62;
    let slab =
        |h, offset, w, t, r| round_box([x.abs() - offset, y + h, z.abs() - offset], [w, t, w], r);
    let d = slab(1.2, 0., 0.84, 0.03, 0.02)
        .min(slab(1.11, 0.42, 0.375, 0.012, 0.013))
        .min(slab(0.98, 0., 0.68, 0.065, 0.02))
        .min(slab(0.82, 0., 0.56, 0.04, 0.015))
        .min(slab(0.505, 0.32, 0.115, 0.225, 0.015))
        .min(slab(0.505, 0., 0.09, 0.225, 0.015))
        .min(slab(0.19, 0., 0.50, 0.04, 0.015));
    let k = std::f32::consts::FRAC_1_SQRT_2;
    let cap = [(x + z) * k, y + 0.05, (z - x) * k];
    d.min(round_box(cap, [0.15, 0.05, 0.15], 0.012)) * 1.15
}

fn map_shape(shape: Shape, p: V3) -> f32 {
    match shape {
        Shape::Donut => {
            let qx = (p[0] * p[0] + p[1] * p[1]).sqrt() - 0.95;
            (qx * qx + p[2] * p[2]).sqrt() - 0.44
        }
        Shape::Gear => gear(p),
        Shape::Kernel => {
            // Fit kernel-hero.js's longer camera to ours. Keep the spinning
            // frame's corners, not just the face-on square, inside the pen.
            const S: f32 = 0.90;
            let q = p.map(|v| v / S);
            (box_frame(q, 1.05, 0.14) - 0.006).min(round_box(q, [0.45; 3], 0.012)) * S
        }
        Shape::Form => proof_stack(p),
    }
}

fn calc_normal(shape: Shape, p: V3) -> V3 {
    let e = 0.0025f32;
    let s = |o: V3| map_shape(shape, [p[0] + o[0], p[1] + o[1], p[2] + o[2]]);
    let (a, b, c, d) = (s([e, -e, -e]), s([-e, -e, e]), s([-e, e, -e]), s([e, e, e]));
    normalize([
        e * a - e * b - e * c + e * d,
        -e * a - e * b + e * c + e * d,
        -e * a + e * b - e * c + e * d,
    ])
}

fn q8(v: f32) -> f32 {
    (v.clamp(0., 1.) * 255.).round() / 255.
}

/// Pass 1 (`FS_GBUF`). Rows are stored bottom-up, like a GL framebuffer.
pub fn gbuffer(rot: &Mat3, w: usize, h: usize) -> Vec<[f32; 4]> {
    gbuffer_shape(Shape::Donut, rot, w, h)
}

fn gbuffer_shape(shape: Shape, rot: &Mat3, w: usize, h: usize) -> Vec<[f32; 4]> {
    let mut out = vec![[0.5, 0.5, 0., 0.]; w * h];
    let light = normalize([-0.48, 0.72, 0.50]);
    let oro = mul_t(rot, [0., 0., 4.836]);
    // Enclosing spheres including the rounded corners and march tolerance.
    let radius = match shape {
        Shape::Donut => 1.5,
        Shape::Gear => 1.26,
        Shape::Kernel => 1.66,
        Shape::Form => 1.59,
    };
    let bound_offset = dot(oro, oro) - radius * radius;
    raster_rows(&mut out, w, |y, row| {
        let v = ((y as f32 + 0.5) / h as f32) * 2. - 1.;
        for (x, px) in row.iter_mut().enumerate() {
            let u = ((x as f32 + 0.5) / w as f32) * 2. - 1.;
            let ord = mul_t(rot, normalize([u, v, -2.466]));
            // Misses are background. Start marching at the sphere surface.
            let b = dot(oro, ord);
            let disc = b * b - bound_offset;
            if disc < 0. {
                continue;
            }
            let root = disc.sqrt();
            let (near, far) = (-b - root, -b + root);
            let mut t = near.max(1.5);
            let mut hit = false;
            for _ in 0..64 {
                let d = map_shape(
                    shape,
                    [
                        oro[0] + ord[0] * t,
                        oro[1] + ord[1] * t,
                        oro[2] + ord[2] * t,
                    ],
                );
                if d < 0.0018 {
                    hit = true;
                    break;
                }
                t += d;
                if t > far.min(8.) {
                    break;
                }
            }
            if !hit {
                continue;
            }
            let pos = [
                oro[0] + ord[0] * t,
                oro[1] + ord[1] * t,
                oro[2] + ord[2] * t,
            ];
            let n = calc_normal(shape, pos);
            let at = |k: f32| {
                map_shape(
                    shape,
                    [pos[0] + n[0] * k, pos[1] + n[1] * k, pos[2] + n[2] * k],
                )
            };
            let ao = 1.
                - (0.08 - at(0.08)).max(0.) * 3.2
                - (0.20 - at(0.20)).max(0.) * 1.4
                - (0.40 - at(0.40)).max(0.) * 0.55;
            let nw = normalize(mul(rot, n));
            let diff = dot(nw, light).max(0.) * ao.clamp(0.25, 1.0);
            *px = [
                q8(nw[0] * 0.5 + 0.5),
                q8(nw[1] * 0.5 + 0.5),
                q8(diff),
                q8(((t - 2.2) / 4.0).clamp(0.01, 1.0)),
            ];
        }
    });
    out
}

/// Both passes use the caller for at least one chunk. Spinners and tests
/// (which already run in parallel) never start raster workers.
fn raster_rows<T: Send>(out: &mut [T], w: usize, draw: impl Fn(usize, &mut [T]) + Sync) {
    if out.is_empty() {
        return;
    }
    let run = |start: usize, chunk: &mut [T]| {
        for (i, row) in chunk.chunks_mut(w).enumerate() {
            draw(start + i, row);
        }
    };
    if cfg!(test) || out.len() < 128 * 128 {
        return run(0, out);
    }

    static THREADS: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
    });
    let h = out.len() / w;
    let threads = (*THREADS).min(h);
    if threads == 1 {
        return run(0, out);
    }
    // Only one pass can borrow extra cores at a time. Concurrent draws
    // still make progress on their callers instead of waiting or fanning out.
    static PARALLEL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_permit) = PARALLEL.try_lock() else {
        return run(0, out);
    };
    let rows_per = h.div_ceil(threads);
    let (own, rest) = out.split_at_mut(rows_per * w);
    std::thread::scope(|scope| {
        let run = &run;
        for (i, chunk) in rest.chunks_mut(rows_per * w).enumerate() {
            scope.spawn(move || run((i + 1) * rows_per, chunk));
        }
        run(0, own);
    });
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn hash21(p: [f32; 2]) -> f32 {
    let mut p = [fract(p[0] * 123.34), fract(p[1] * 456.21)];
    let d = p[0] * (p[0] + 45.32) + p[1] * (p[1] + 45.32);
    p = [p[0] + d, p[1] + d];
    fract(p[0] * p[1])
}

fn vnoise(p: [f32; 2]) -> f32 {
    let (i, f) = ([p[0].floor(), p[1].floor()], [fract(p[0]), fract(p[1])]);
    let f = [
        f[0] * f[0] * (3. - 2. * f[0]),
        f[1] * f[1] * (3. - 2. * f[1]),
    ];
    mix(
        mix(hash21(i), hash21([i[0] + 1., i[1]]), f[0]),
        mix(
            hash21([i[0], i[1] + 1.]),
            hash21([i[0] + 1., i[1] + 1.]),
            f[0],
        ),
        f[1],
    )
}

fn len2(a: [f32; 4], b: [f32; 4]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

struct Tex<'a> {
    data: &'a [[f32; 4]],
    w: usize,
    h: usize,
    /// Destination pixels per pixel in the original WebGL drawing.
    scale: f32,
}

const MIN_NIB: f32 = 0.30;
const HATCH_FREQ: f32 = 0.13;

impl Tex<'_> {
    /// No ink is possible if every sampled depth is zero. The contour can
    /// reach 4.5 px of tremor + 1.265 px of stroke, the hairlines at most
    /// 5.4 px. Allow another pixel for bilinear filtering in both axes.
    fn ink_spans(&self) -> Vec<std::ops::Range<usize>> {
        let reach = 4.5 * self.scale + 1.265 * self.scale.max(MIN_NIB);
        let pad = reach.ceil() as usize + 1;
        let mut spans = vec![self.w..0; self.h];
        for (y, row) in self.data.chunks_exact(self.w).take(self.h).enumerate() {
            let hit = |p: &[f32; 4]| p[3] != 0.;
            let Some(first) = row.iter().position(hit) else {
                continue;
            };
            let last = row.iter().rposition(hit).unwrap();
            let left = first.saturating_sub(pad);
            let right = (last + pad + 1).min(self.w);
            for span in &mut spans[y.saturating_sub(pad)..(y + pad + 1).min(self.h)] {
                span.start = span.start.min(left);
                span.end = span.end.max(right);
            }
        }
        spans
    }

    /// LINEAR filtering with CLAMP_TO_EDGE, like the WebGL texture.
    fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let x = (uv[0] * self.w as f32 - 0.5).clamp(0., self.w as f32 - 1.);
        let y = (uv[1] * self.h as f32 - 0.5).clamp(0., self.h as f32 - 1.);
        let (x0, y0) = (x as usize, y as usize); // Already clamped nonnegative.
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let g = |x: usize, y: usize| self.data[x + y * self.w];
        let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
        let mut o = [0.; 4];
        for k in 0..4 {
            o[k] = mix(mix(a[k], b[k], fx), mix(c[k], d[k], fx), fy);
        }
        o
    }
}

fn add(uv: [f32; 2], x: f32, y: f32) -> [f32; 2] {
    [uv[0] + x, uv[1] + y]
}

/// Hairline edge for one offset sample point (`hEdge` / `h2Edge`).
fn hair_edge(tex: &Tex, uv: [f32; 2], tx: f32, ty: f32) -> f32 {
    let (l, r) = (tex.sample(add(uv, -tx, 0.)), tex.sample(add(uv, tx, 0.)));
    let (u, d) = (tex.sample(add(uv, 0., ty)), tex.sample(add(uv, 0., -ty)));
    let depth = smoothstep(0.038, 0.11, (l[3] - r[3]).abs().max((u[3] - d[3]).abs()));
    let normal = if l[3] > 0. && r[3] > 0. && u[3] > 0. && d[3] > 0. && tex.sample(uv)[3] > 0. {
        smoothstep(0.09, 0.23, len2(l, r).max(len2(u, d))) * 0.85
    } else {
        0.
    };
    depth.max(normal)
}

/// Pass 2 (`FS_STYLE`): ink alpha per pixel, rows top-down for upload.
fn style(g: &[[f32; 4]], w: usize, h: usize, reference_px: f32) -> Vec<f32> {
    let scale = (w.min(h) as f32 / reference_px).min(1.);
    let tex = Tex {
        data: g,
        w,
        h,
        scale,
    };
    let mut out = vec![0f32; w * h];
    if out.is_empty() {
        return out;
    }
    let spans = tex.ink_spans();
    if spans.iter().all(|span| span.is_empty()) {
        return out;
    }
    raster_rows(&mut out, w, |row, pixels| {
        let y = h - 1 - row; // GL origin is bottom-left.
        for x in spans[y].clone() {
            pixels[x] = style_pixel(&tex, x, y);
        }
    });
    out
}

fn style_pixel(tex: &Tex, x: usize, y: usize) -> f32 {
    let (w, h) = (tex.w as f32, tex.h as f32);
    // Sample geometry in destination UVs, but keep noise, hatch pitch, tremor
    // and hairline offsets in the website's gl_FragCoord / texel units.
    let scale = tex.scale;
    let (tx, ty) = (scale / w, scale / h);
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let sc = [px / scale, py / scale];
    let s = |k: f32, ox: f32, oy: f32| [sc[0] * k + ox, sc[1] * k + oy];
    let v_uv = [px / w, py / h];
    let t1 = [
        vnoise(s(0.028, 0., 0.)) - 0.5,
        vnoise(s(0.028, 17.3, 9.1)) - 0.5,
    ];
    let t2 = [
        vnoise(s(0.085, 41.2, 3.7)) - 0.5,
        vnoise(s(0.085, 7.9, 53.1)) - 0.5,
    ];
    let tremor = [
        (t1[0] * 2.5 + t2[0] * 1.1) * 2.5,
        (t1[1] * 2.5 + t2[1] * 1.1) * 2.5,
    ];
    let pressure = 0.42 + 1.15 * vnoise(s(0.024, 5.7, 31.4));
    let uv = [v_uv[0] + tremor[0] * tx, v_uv[1] + tremor[1] * ty];
    // A subpixel depth comparison still needs enough separation to detect
    // the silhouette. Do not promote smooth changes of normal into creases.
    let nib = scale.max(MIN_NIB);
    let step = (0.48 + 0.50 * pressure) * nib;
    let st = [step / w, step / h];
    let c = tex.sample(uv);
    let (l, r) = (
        tex.sample(add(uv, -st[0], 0.)),
        tex.sample(add(uv, st[0], 0.)),
    );
    let (u, d) = (
        tex.sample(add(uv, 0., st[1])),
        tex.sample(add(uv, 0., -st[1])),
    );
    let (lu, rd) = (
        tex.sample(add(uv, -st[0], st[1])),
        tex.sample(add(uv, st[0], -st[1])),
    );
    let depth = c[3];
    let d_edge = (l[3] - r[3])
        .abs()
        .max((u[3] - d[3]).abs())
        .max((lu[3] - rd[3]).abs());
    let n_edge = if depth > 0. && l[3] > 0. && r[3] > 0. && u[3] > 0. && d[3] > 0. {
        len2(l, r).max(len2(u, d))
    } else {
        0.
    };
    let depth_fade = 1. - ((depth - 0.22) * 2.28).clamp(0., 0.80);
    let sil = smoothstep(0.035, 0.11, d_edge);
    let crease = smoothstep(0.08, 0.22, n_edge * scale / nib);
    let weight = mix(0.6, 1., scale);
    let contour = sil.max(crease * 0.90) * (0.32 + 0.68 * depth_fade) * weight;

    // At least one hatch cycle per output pixel. Fold that tone into the
    // wash instead of aliasing the tiny strokes. The two offset hairlines
    // coincide with the main line here, saving ten texture taps per pixel.
    if scale < HATCH_FREQ {
        let wash = if tex.data[y * tex.w + x][3] > 0. {
            (1. - c[2]).powf(1.55) * 0.52 * (0.32 + 0.68 * depth_fade)
        } else {
            0.
        };
        return (contour * (0.82 + 0.18 * pressure)).max(wash).min(0.94);
    }

    let tb = [
        (vnoise(s(0.027, 83.1, 19.4)) - 0.5) * 4.8,
        (vnoise(s(0.027, 11.7, 67.2)) - 0.5) * 4.8,
    ];
    let huv = [v_uv[0] + (tb[0] + 1.8) * tx, v_uv[1] + (tb[1] - 1.5) * ty];
    let tc = [
        (vnoise(s(0.023, 31.7, 94.2)) - 0.5) * 5.6,
        (vnoise(s(0.023, 62.5, 14.8)) - 0.5) * 5.6,
    ];
    let huv2 = [v_uv[0] + (tc[0] - 1.6) * tx, v_uv[1] + (tc[1] + 1.4) * ty];
    let hair = hair_edge(tex, huv, tx, ty).max(hair_edge(tex, huv2, tx, ty) * 0.64)
        * (0.32 + 0.68 * depth_fade)
        * weight;

    let ink = if depth > 0. {
        let grain = hash21([(sc[0] * 0.75).floor(), (sc[1] * 0.75).floor()]);
        let shade = 1. - c[2];
        let hp = [sc[0] + tremor[0] * 1.1, sc[1] + tremor[1] * 1.1];
        let th2 = [
            (vnoise(s(0.029, 71.4, 23.8)) - 0.5) * 5.48,
            (vnoise(s(0.029, 14.9, 89.3)) - 0.5) * 5.48,
        ];
        let hpb = [sc[0] + th2[0] + 1.5, sc[1] + th2[1] - 1.1];
        let tooth = 0.70 + 0.60 * vnoise(s(0.09, 3.1, 19.7));
        let tooth_b = 0.65 + 0.65 * vnoise(s(0.08, 43.7, 11.2));
        let line = |v: f32| (fract(v * HATCH_FREQ) - 0.5).abs() * 2.;
        let (h1, h2) = (line(hp[0] + hp[1]), line(hp[0] - hp[1]));
        let (h1b, h2b) = (line(hpb[0] + hpb[1]), line(hpb[0] - hpb[1]));
        let w1 = mix(0.06, 0.21, smoothstep(0.24, 0.72, shade));
        let w2 = mix(0.05, 0.18, smoothstep(0.54, 0.90, shade));
        // Box-filter a thin diagonal line over the pixel footprint. Restore
        // the site's exact smoothstep as we approach its native resolution.
        let half = 0.10 / scale;
        let stroke = |w: f32, v: f32| {
            let overlap = (w + half - v).clamp(0., 2. * w);
            let filtered = (overlap / (2. * half)).min(1.);
            let native = 1. - smoothstep(w - 0.05, w + 0.06, v);
            mix(filtered, native, smoothstep(0.5, 1., scale))
        };
        let hatch1 = (stroke(w1, h1) * smoothstep(0.22, 0.44, shade * tooth))
            .max(stroke(w1, h1b) * smoothstep(0.26, 0.48, shade * tooth_b) * 0.55);
        let hatch2 = (stroke(w2, h2) * smoothstep(0.52, 0.76, shade * tooth))
            .max(stroke(w2, h2b) * smoothstep(0.56, 0.80, shade * tooth_b) * 0.55);
        let base_wash = shade.powf(1.55)
            * mix(0.52, 0.42, scale)
            * (0.32 + 0.68 * depth_fade)
            * (0.86 + 0.28 * grain);
        let hatch =
            (hatch1 * 0.71).max(hatch2 * 0.96) * (0.32 + 0.68 * depth_fade) * (0.82 + 0.30 * grain);
        base_wash
            .max(hatch)
            .max((contour * (0.82 + 0.18 * pressure)).max(hair))
    } else {
        let nb = l[3].max(r[3]).max(u[3].max(d[3]));
        let nb_fade = 1. - ((nb - 0.22) * 2.28).clamp(0., 0.80);
        (sil * (0.32 + 0.68 * nb_fade) * 0.90 * weight).max(hair)
    };
    ink.clamp(0., 0.94)
}

/// The live hero uses a 360 CSS px canvas at up to 2x backing scale.
pub fn draw(orient: Quat, w: usize, h: usize, backing_scale: f32) -> Vec<f32> {
    let g = gbuffer(&q_to_mat3(orient), w, h);
    style(&g, w, h, Shape::Donut.canvas_width() * backing_scale)
}

/// Busy marks use the respective 2x product canvas as the pen reference.
pub fn draw_shape(shape: Shape, orient: Quat, w: usize, h: usize) -> Vec<f32> {
    let g = gbuffer_shape(shape, &q_to_mat3(orient), w, h);
    style(&g, w, h, shape.canvas_width() * 2.)
}

pub const KERNEL_SIDE: usize = 66;

/// One still of FrameKernel for both states. At footer size the foreground
/// beams would obscure the core. Knock out a one-point gutter around its
/// isometric silhouette and give the occupied faces a stronger wash.
#[allow(dead_code)] // Called by build.rs and by the mask regression test.
pub fn kernel_icons() -> (Vec<u8>, Vec<u8>) {
    const N: usize = 72;
    let pose = q_mul(
        q_axis_angle(1., 0., 0., (1. / 3_f32.sqrt()).asin()),
        q_axis_angle(0., 1., 0., -std::f32::consts::FRAC_PI_4),
    );
    let shape = Shape::Kernel;
    let g = gbuffer_shape(shape, &q_to_mat3(pose), N, N);
    let ink = style(&g, N, N, shape.canvas_width() * 2.);
    let mut frame = Vec::with_capacity(KERNEL_SIDE * KERNEL_SIDE);
    let mut kernel = Vec::with_capacity(KERNEL_SIDE * KERNEL_SIDE);
    // The perspective camera places the centre of the outline three samples
    // below the projected origin. Keep equal margins around the outer beams.
    for y in 6..N {
        for x in 3..N - 3 {
            let dx = (x as f32 + 0.5 - N as f32 / 2.).abs();
            let dy = (y as f32 + 0.5 - N as f32 / 2.).abs();
            let radius = dx.max(0.5 * dx + 0.5 * 3_f32.sqrt() * dy);
            let a = ink[y * N + x];
            let hit = g[(N - 1 - y) * N + x][3] > 0.; // bottom-up depth
            let rim = if radius < 15. { 0. } else { (a * 2.15).max(if hit { 0.3 } else { 0. }) };
            let filled = if radius < 11.5 { 0.65 + 0.5 * a } else { rim };
            frame.push((rim * 255.).round() as u8);
            kernel.push((filled * 255.).round() as u8);
        }
    }
    (frame, kernel)
}

/// Calm, single-stroke pen for UI chrome. The noise follows the mark, not
/// the screen or clock, so scrolling doesn't make a line shimmer.
fn line_ink(distance: f32, wobble: f32, pressure: f32, emphasis: f32) -> f32 {
    let d = distance + (wobble - 0.5) * 0.9;
    let coverage = (1.25 + emphasis * 0.5 - d.abs()).clamp(0., 1.);
    (coverage * (0.8 + 0.2 * pressure)).min(0.9)
}

/// Rounded card outline. A focused map card adds one logical pixel of ink
/// about the same centre line, rather than drawing a second contour.
pub fn outline(w: usize, h: usize, radius: f32, inset: f32, emphasis: f32) -> Vec<f32> {
    let (hw, hh) = (w as f32 / 2. - inset, h as f32 / 2. - inset);
    let r = radius.min(hw).min(hh).max(0.);
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let sc = [x as f32 + 0.5, y as f32 + 0.5];
            let px = (sc[0] - w as f32 / 2.).abs() - (hw - r);
            let py = (sc[1] - h as f32 / 2.).abs() - (hh - r);
            let d = px.max(0.).hypot(py.max(0.)) + px.max(py).min(0.) - r;
            if d.abs() > 1.7 + emphasis * 0.5 {
                continue; // Beyond the reach of the pen including its wobble.
            }
            let wobble = vnoise([sc[0] * 0.035, sc[1] * 0.035]);
            let pressure = vnoise([sc[0] * 0.05 + 5.7, sc[1] * 0.05 + 31.4]);
            out[x + y * w] = line_ink(d, wobble, pressure, emphasis);
        }
    }
    out
}

/// One pen run down the middle of the strip, transposed for side rules.
pub fn rule(w: usize, h: usize, vertical: bool) -> Vec<f32> {
    let (length, width) = if vertical { (h, w) } else { (w, h) };
    let mut out = vec![0f32; w * h];
    for i in 0..length {
        let along = i as f32 + 0.5;
        let wobble = vnoise([along * 0.035, 3.1]);
        let pressure = vnoise([along * 0.05 + 5.7, 31.4]);
        for j in 0..width {
            let d = j as f32 + 0.5 - width as f32 / 2.;
            let idx = if vertical { j + i * w } else { i + j * w };
            out[idx] = line_ink(d, wobble, pressure, 0.);
        }
    }
    out
}

/// A nib moving down one four-point sample slot. Leave paper on both sides:
/// a solid mask right up to its edges cuts off the pen's tremor and hairline.
/// Seed the curve and grain by slot, not by level or time.
pub fn voice_stroke(w: usize, h: usize, slot: u8) -> Vec<f32> {
    let scale = w as f32 / 4.;
    let seed = slot as f32 + 1.;
    let variation = |n| hash21([seed, n]) * 2. - 1.;
    // At a four-point pitch, the pen should read as texture. Let the sound,
    // not the slot's random slope or weight, determine which marks stand out.
    let lean = variation(1.) * 0.21;
    let bend = variation(2.) * 0.14;
    let weight = variation(3.);
    let down = variation(4.) > 0.;
    let dot = h < w;
    let mut mask = vec![0.; w * h];
    for (y, row) in mask.chunks_exact_mut(w).enumerate() {
        let along = (y as f32 + 0.5) / h as f32;
        let t = 2. * along - 1.;
        let pressure = vnoise([seed * 3.7, along * 3.2 + 5.7]);
        let (center, radius) = if dot {
            (lean * 0.25, 0.98 + weight * 0.04)
        } else {
            let taper = smoothstep(0.55, 1., if down { along } else { 1. - along });
            let center = (lean * t + bend * (1. - 2. * t * t)).clamp(-0.30, 0.30);
            let nib = (0.92 + weight * 0.06) * (0.93 + 0.14 * pressure) * (1. - taper * 0.17);
            (center, nib)
        };
        let r = radius * scale;
        let cap = (r - (y.min(h - 1 - y) as f32 + 0.5)).max(0.);
        for (x, alpha) in row.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - (2. + center) * scale;
            *alpha = (r + 0.5 - dx.hypot(cap)).clamp(0., 1.);
        }
    }
    let mut stamp = pen_at(&mask, w, h, 0.08 * scale, seed * 17.);
    for row in stamp.chunks_exact_mut(w) {
        row[0] = 0.;
        row[w - 1] = 0.;
    }
    stamp
}

/// The pen applied to a coverage mask (icons): the style pass's tremor and
/// pressure, scaled to icon size, plus its faint offset hairline and grain.
pub fn pen(mask: &[f32], w: usize, h: usize, wobble: f32) -> Vec<f32> {
    pen_at(mask, w, h, wobble, 0.)
}

fn pen_at(mask: &[f32], w: usize, h: usize, wobble: f32, origin: f32) -> Vec<f32> {
    let sample = |x: f32, y: f32| -> f32 {
        let x = (x - 0.5).clamp(0., w as f32 - 1.);
        let y = (y - 0.5).clamp(0., h as f32 - 1.);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let g = |x: usize, y: usize| mask[x + y * w];
        mix(mix(g(x0, y0), g(x1, y0), fx), mix(g(x0, y1), g(x1, y1), fx), fy)
    };
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let sc = [x as f32 + 0.5, y as f32 + 0.5];
            let s = |k: f32, ox: f32, oy: f32| [(sc[0] + origin) * k + ox, sc[1] * k + oy];
            let t1 = [vnoise(s(0.11, 0., 0.)) - 0.5, vnoise(s(0.11, 17.3, 9.1)) - 0.5];
            let t2 = [vnoise(s(0.34, 41.2, 3.7)) - 0.5, vnoise(s(0.34, 7.9, 53.1)) - 0.5];
            let tremor = [
                (t1[0] * 2.5 + t2[0] * 1.1) * wobble,
                (t1[1] * 2.5 + t2[1] * 1.1) * wobble,
            ];
            let pressure = 0.42 + 1.15 * vnoise(s(0.096, 5.7, 31.4));
            let grain = hash21([((sc[0] + origin) * 0.75).floor(), (sc[1] * 0.75).floor()]);
            let line = sample(sc[0] + tremor[0], sc[1] + tremor[1]);
            let hair = sample(sc[0] - tremor[1] + 0.7 * wobble, sc[1] + tremor[0] - 0.6 * wobble) * 0.45;
            let ink = (line * (0.82 + 0.18 * pressure)).max(hair) * (0.86 + 0.28 * grain);
            out[x + y * w] = ink.clamp(0., 0.94);
        }
    }
    out
}

/// Spin state from donut.js: idle spin about (0.36, 0.93) at 0.32 rad/s,
/// 0.011 rad of trackball rotation per pixel dragged, fling decay 0.32^dt.
#[derive(Clone, Copy)]
pub struct Spin {
    pub orient: Quat,
    axis: [f32; 2],
    speed: f32,
}

pub const IDLE_SPEED: f32 = 0.32;

impl Default for Spin {
    fn default() -> Self {
        Self {
            orient: [1., 0., 0., 0.],
            axis: [0.36, 0.93],
            speed: IDLE_SPEED,
        }
    }
}

impl Spin {
    /// True until a release has decayed back to the idle spin rate.
    pub fn is_flinging(&self) -> bool {
        self.speed > IDLE_SPEED
    }

    pub fn tick(&mut self, dt: f32) {
        let dt = dt.clamp(0., 0.05);
        let ex = self.speed - IDLE_SPEED;
        self.speed = if ex > 0.001 {
            IDLE_SPEED + ex * 0.32f32.powf(dt)
        } else {
            IDLE_SPEED
        };
        self.orient = q_norm(q_mul(
            q_axis_angle(self.axis[0], self.axis[1], 0., self.speed * dt),
            self.orient,
        ));
    }

    /// Screen-space drag (y down), as `pointermove` reports it.
    pub fn drag(&mut self, dx: f32, dy: f32) {
        let (ay, ax) = (dx * 0.011, dy * 0.011);
        let mag = (ax * ax + ay * ay).sqrt();
        if mag > 0.0005 && mag.is_finite() {
            self.orient = q_norm(q_mul(
                q_axis_angle(ax / mag, ay / mag, 0., mag),
                self.orient,
            ));
        }
    }

    /// Fling with the drag's recent velocity in pixels per second.
    pub fn release(&mut self, vx: f32, vy: f32) {
        let (ay, ax) = (vx * 0.011, vy * 0.011);
        let mag = (ax * ax + ay * ay).sqrt();
        if mag > 0.002 && mag.is_finite() {
            self.axis = [ax / mag, ay / mag];
            self.speed = mag.clamp(IDLE_SPEED, 14.);
        } else {
            self.speed = IDLE_SPEED;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_tests_stay_on_the_caller() {
        let caller = std::thread::current().id();
        for n in [40, 160] {
            let mut rows = vec![0u8; n * n];
            raster_rows(&mut rows, n, |_, _| {
                assert_eq!(std::thread::current().id(), caller);
            });
        }
    }

    #[test]
    fn sparse_style_matches_full_shader() {
        let (w, h) = (53, 41);
        let mut g = vec![[0.5, 0.5, 0., 0.]; w * h];
        for (x, y) in [(0, 0), (w - 1, h - 1), (19, 23), (34, 23)] {
            g[x + y * w] = [0.3, 0.7, 0.1, 0.8];
        }
        for reference in [h as f32, 120., 720.] {
            let tex = Tex {
                data: &g,
                w,
                h,
                scale: h as f32 / reference,
            };
            let alpha = style(&g, w, h, reference);
            for (i, pixel) in alpha.iter().enumerate() {
                let (x, y) = (i % w, h - 1 - i / w);
                assert_eq!(
                    pixel.to_bits(),
                    style_pixel(&tex, x, y).to_bits(),
                    "{x},{y} at {reference}"
                );
            }
        }
    }

    #[test]
    fn mobile_heroes_keep_the_website_ink_weight() {
        // Mean alpha of the face-on jcode.sh WebGL canvas: 0.0746 at
        // 360px and 0.0591 at 720px. Allow for filtering and quantization.
        for (scale, expected) in [(1, 0.0746), (2, 0.0591)] {
            for side in [88, 120, 140] {
                let n = side * scale;
                let alpha = draw(Spin::default().orient, n, n, scale as f32);
                let mean = alpha.iter().sum::<f32>() / alpha.len() as f32;
                assert!((mean - expected).abs() < 0.012, "{side}pt @{scale}x: {mean}");
                let mid = &alpha[n * (n / 2)..][..n];
                assert_eq!(mid[n / 2], 0., "clear hole");
                assert!(mid[n / 10..n / 5].iter().any(|&a| a > 0.4), "outer rim");
            }
        }
    }

    #[test]
    fn draws_contour_hatch_and_clear_paper() {
        let orient = q_norm(q_mul(q_axis_angle(1., 0., 0., 0.9), [1., 0., 0., 0.]));
        let a = draw(orient, 96, 96, 1.);
        assert!(a.iter().all(|v| v.is_finite() && (0. ..=0.94).contains(v)));
        // Corners are paper; the drawing has solid strokes and light areas.
        assert_eq!(a[0], 0.);
        assert!(a.iter().filter(|v| **v > 0.6).count() > 150);
        assert!(a.iter().filter(|v| **v > 0. && **v < 0.2).count() > 150);
    }

    #[test]
    fn spin_matches_donut_js_motion() {
        let mut s = Spin::default();
        assert!(!s.is_flinging());
        s.release(1000., 0.);
        assert!(s.is_flinging());
        assert!((s.speed - 11.).abs() < 1e-3);
        for _ in 0..200 {
            s.tick(0.05);
        }
        assert_eq!(s.speed, IDLE_SPEED);
        assert!(!s.is_flinging());
        s.drag(f32::NAN, 3.);
        assert!(s.orient.iter().all(|v| v.is_finite()));
    }
}

#[cfg(test)]
mod preview {
    /// `cargo test ink_png -- --ignored` prints the frame as hex PNG.
    #[test]
    #[ignore]
    fn ink_png() {
        let orient = super::q_norm(super::q_axis_angle(0.8, 0.6, 0., 0.9));
        let n = 400;
        let a = super::draw(orient, n, n, 2.);
        let img = image::GrayImage::from_fn(n as u32, n as u32, |x, y| {
            image::Luma([(255. * (1. - a[x as usize + y as usize * n] * (1. - 0.067))) as u8])
        });
        // Printed as hex so the preview survives hosted test runs.
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let hex: String = png
            .into_inner()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        println!("INKPNG {hex}");
    }
}

#[cfg(test)]
mod shape_preview {
    /// `INK_SHAPES_DIR=… cargo test ink_shapes -- --ignored` writes one PNG per object.
    #[test]
    #[ignore]
    fn ink_shapes() {
        let dir = std::env::var("INK_SHAPES_DIR").unwrap_or_else(|_| "/tmp".into());
        for shape in super::Shape::ALL {
            let o = shape.spin(0.7);
            let a = super::draw_shape(shape, o, 160, 160);
            let img = image::GrayImage::from_fn(160, 160, |x, y| image::Luma([255 - (a[(y * 160 + x) as usize] * 255.) as u8]));
            let mut png = std::io::Cursor::new(Vec::new());
            img.write_to(&mut png, image::ImageFormat::Png).unwrap();
            let hex: String = png.into_inner().iter().map(|b| format!("{b:02x}")).collect();
            println!("SHAPE {dir}/{shape:?}.png {hex}");
        }
    }
}

#[cfg(test)]
mod perf {
    #[test]
    #[ignore]
    fn ink_perf() {
        for n in [40usize, 60, 160] {
            for shape in super::Shape::ALL {
                let t = std::time::Instant::now();
                for i in 0..36 {
                    let _ = super::draw_shape(shape, shape.spin(i as f32 * 0.17), n, n);
                }
                println!("PERF {n}px {shape:?} 36 frames {:?}", t.elapsed());
            }
        }
    }
}
