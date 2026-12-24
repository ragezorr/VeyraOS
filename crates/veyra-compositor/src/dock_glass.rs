//! Live nested-Dock material. A bounded GPU texture copies just the backdrop
//! around the Dock from the *current Veyra frame*, before any shell overlays.
//! No CPU mapping, screen-capture protocol, or host pixel access.
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Frame, Offscreen, Texture,
            gles::{
                GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform,
                UniformName, UniformType, ffi,
            },
        },
    },
    utils::{Buffer, Logical, Physical, Rectangle, Size, Transform},
};

const FRAGMENT: &str = r#"
//_DEFINES
#ifdef EXTERNAL
#extension GL_OES_EGL_image_external : require
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 v_coords;
uniform float alpha;
uniform vec2 field_size;
uniform vec2 texture_size;
uniform vec2 tray_origin;
uniform vec2 tray_size;
uniform float device_scale;
uniform float dark_amount;
uniform float reference_radius;
uniform int window_count;
uniform vec4 overlap_0;
uniform vec4 overlap_1;
uniform vec4 overlap_2;
uniform vec4 overlap_3;
uniform float blur_center;
uniform int blur_pair_count;
uniform vec4 blur_pair_0;
uniform vec4 blur_pair_1;
uniform vec4 blur_pair_2;
uniform vec4 blur_pair_3;
uniform vec4 blur_pair_4;
uniform vec4 blur_pair_5;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif

vec3 at_pixel(vec2 p) {
    // Never wrap the edges, including when the padded rectangle meets an
    // edge of the nested framebuffer.
    return texture2D(tex, clamp(p, vec2(0.5), field_size - vec2(0.5)) / texture_size).rgb;
}

// Each positive sample exactly combines weights at adjacent physical
// texels via GL_LINEAR; mirrored samples cover every negative texel as well.
vec2 blur_pair(int i) {
    if (i == 0) { return blur_pair_0.xy; } if (i == 1) { return blur_pair_0.zw; }
    if (i == 2) { return blur_pair_1.xy; } if (i == 3) { return blur_pair_1.zw; }
    if (i == 4) { return blur_pair_2.xy; } if (i == 5) { return blur_pair_2.zw; }
    if (i == 6) { return blur_pair_3.xy; } if (i == 7) { return blur_pair_3.zw; }
    if (i == 8) { return blur_pair_4.xy; } if (i == 9) { return blur_pair_4.zw; }
    if (i == 10) { return blur_pair_5.xy; }
    return blur_pair_5.zw;
}

vec3 blur_row(vec2 p) {
    vec3 value = at_pixel(p) * blur_center;
    for (int i=0; i<12; ++i) {
        if (i >= blur_pair_count) { break; }
        vec2 tap = blur_pair(i);
        vec2 d = vec2(tap.x, 0.0);
        value += (at_pixel(p-d) + at_pixel(p+d)) * tap.y;
    }
    return value;
}

vec3 overlap_material(vec2 p) {
    // Keep V41's soft overlap, but use only the live backdrop: the
    // temporary window crossing must not turn on a pale coat or rim.
    vec3 blurred = blur_row(p) * blur_center;
    for (int i=0; i<12; ++i) {
        if (i >= blur_pair_count) { break; }
        vec2 tap = blur_pair(i);
        vec2 d = vec2(0.0, tap.x);
        blurred += (blur_row(p-d) + blur_row(p+d)) * tap.y;
    }
    return blurred;
}

// Area of a unit pixel cut by the tangent plane through signed distance d.
// A diagonal can touch pixel corners even beyond the old +/-0.5px band.
float pixel_coverage(float d, vec2 normal) {
    if (d <= -0.708) { return 1.0; }
    vec2 axis = abs(normal);
    float m = max(axis.x, axis.y);
    float n = min(axis.x, axis.y);
    if (m < 0.00001) { return step(d, 0.0); }
    float near = 0.5 * (m - n);
    float far = 0.5 * (m + n);
    float q = abs(d);
    float tail = max(far - q, 0.0);
    float outside = q > near
        ? 0.5 * tail * tail / max(m * n, 0.00001)
        : max(0.5 - q / m, 0.0);
    return d < 0.0 ? 1.0 - outside : outside;
}

float window_weight(vec2 p, vec4 r) {
    vec2 outside = max(max(r.xy - p, p - r.zw), vec2(0.0));
    float distance = length(outside) / device_scale;
    // Full Gaussian at the window edge, then fade into the original
    // refraction locally. A window affects its neighborhood before a
    // hard intersection so a one-pixel crossing causes no global pop.
    return 1.0 - smoothstep(4.0, 12.0, distance);
}

float overlap_weight(vec2 p) {
    if (window_count == 0) { return 0.0; }
    float w = window_weight(p, overlap_0);
    if (window_count > 1) { w = max(w, window_weight(p, overlap_1)); }
    if (window_count > 2) { w = max(w, window_weight(p, overlap_2)); }
    if (window_count > 3) { w = max(w, window_weight(p, overlap_3)); }
    return w;
}

void main() {
    vec2 screen_sample = v_coords * texture_size;
    vec2 local_gl = (screen_sample - tray_origin) / device_scale;
    vec2 half_size = 0.5 * tray_size / device_scale;
    // V41 handles its SDF in top-down CSS coordinates, while the copied
    // texture is bottom-up. Keep that normal convention for the light rim.
    vec2 p = vec2(local_gl.x, 2.0 * half_size.y - local_gl.y) - half_size;
    float radius = min(reference_radius, min(half_size.x, half_size.y));
    vec2 q = abs(p) - half_size + radius;
    vec2 outside = max(q, vec2(0.0));
    float d = length(outside) + min(max(q.x, q.y), 0.0) - radius;
    if (d * device_scale > 0.708) { discard; }
    vec2 normal = (dot(outside, outside) > 0.00001 ? normalize(outside)
                     : (q.x > q.y ? vec2(1.0, 0.0) : vec2(0.0, 1.0))) * sign(p);
    float a = pixel_coverage(d * device_scale, normal);
    if (a <= 0.0) { discard; }
    float depth = max(0.0, -d);
    float overlap = overlap_weight(screen_sample);
    vec3 color;
#ifdef VEYRA_LEGACY_DOCK_MATERIAL
    // Debug A/B path: identical V41 material, not a second texture pass.
    if (overlap >= 1.0) {
        color = overlap_material(screen_sample);
    } else {
    float shoulder = sin(3.14159265 * clamp(depth / 14.0, 0.0, 1.0));
    shoulder *= shoulder;
    vec2 bend = vec2(normal.x, -normal.y) * (9.5 * shoulder * device_scale);
    // The center reads the exact screen pixel, even when the tray changes
    // width. Only the narrow inner shoulder displaces the ray.
    vec3 backdrop = at_pixel(screen_sample - bend);

    float top = max(-normal.y, 0.0);
    float bottom = max(normal.y, 0.0);
    // Filter the narrow highlight over one physical pixel. The normalization
    // preserves total reflected light and converges to V41 at high scale.
    const float sigma = 0.66;
    float filtered = sqrt(sigma * sigma + 1.0 / (6.0 * device_scale * device_scale));
    float bead_distance = (depth - 0.60) / filtered;
    float bead = (sigma / filtered) * exp(-bead_distance * bead_distance);
    float gloss = bead * (0.020 + 0.26 * top + 0.105 * bottom)
                  + shoulder * (0.010 + 0.015 * top);
    vec3 material = mix(vec3(0.941, 0.953, 0.973), vec3(0.604, 0.663, 0.733), dark_amount);
    color = mix(mix(backdrop, material, 0.055), vec3(1.0), gloss);
    color *= 1.0 - 0.035 * bead * max(normal.x, 0.0) * (1.0 - top);
    if (overlap > 0.0) {
        color = mix(color, overlap_material(screen_sample), overlap);
    }
    }
#else
    // Refract only a narrow shoulder. The rise is fast and the return to
    // the undistorted center is longer and smooth. Limit displacement
    // relative to shoulder width so a straight contrast edge cannot fold
    // back on itself on the return; the SDF normal bends the rounded ends
    // radially instead of giving them a separate hard seam.
    float width = min(13.5, min(half_size.x, half_size.y) * 0.90);
    float peak_depth = 0.27 * width;
    float shoulder = smoothstep(0.0, peak_depth, depth) *
                     (1.0 - smoothstep(peak_depth, width, depth));
    float displacement = shoulder * min(5.8, 0.44 * width);
    vec2 bend = vec2(normal.x, -normal.y) * (displacement * device_scale);
    vec3 backdrop;
    if (overlap >= 1.0) {
        backdrop = overlap_material(screen_sample);
    } else {
        backdrop = at_pixel(screen_sample - bend);
        if (overlap > 0.0) {
            backdrop = mix(backdrop, overlap_material(screen_sample), overlap);
        }
    }

    // Keep the upper specular line thin. Its area is stable across device
    // pixel ratios, rather than using a thick uniform white stroke. Top and
    // bottom are distinct directions, with quieter vertical sides/corners.
    const float sigma = 0.48;
    float filtered = sqrt(sigma * sigma + 1.0 / (6.0 * device_scale * device_scale));
    float bead_distance = (depth - 0.50) / filtered;
    float bead = (sigma / filtered) * exp(-bead_distance * bead_distance);
    float top = max(-normal.y, 0.0);
    float bottom = max(normal.y, 0.0);
    float top_light = top * top;
    float bottom_light = bottom * bottom;
    float luminance = dot(backdrop, vec3(0.2126, 0.7152, 0.0722));

    // Material exposure adapts locally to the actual sampled backdrop.
    // In light mode preserve the center's low-opacity tint; on a foreground
    // window keep the existing Gaussian but fade this tint out. In dark
    // mode attenuate bright backdrop rather than raising the whole tray's
    // opacity. Very dark backdrop gets only a faint cool lift.
    vec3 light = mix(backdrop, vec3(0.941, 0.953, 0.973), 0.048 * (1.0 - overlap));
    float bright = smoothstep(0.14, 0.70, luminance);
    float low_lift = 0.032 * (1.0 - smoothstep(0.06, 0.40, luminance)) * (1.0 - overlap);
    vec3 dark = mix(backdrop * (1.0 - 0.23 * bright),
                    vec3(0.604, 0.663, 0.733), low_lift);
    color = mix(light, dark, dark_amount);

    float light_gloss = 0.022 + 0.59 * top_light + 0.24 * bottom_light;
    float dark_gloss = 0.015 + mix(0.25, 0.36, bright) * top_light
                     + 0.11 * bottom_light;
    float gloss = bead * mix(light_gloss, dark_gloss, dark_amount);
    // A local softened reflection remains when a window crosses the tray.
    // Do not introduce a pale veil over the blurred interior.
    gloss *= 1.0 - 0.30 * overlap;
    color = mix(color, vec3(1.0), gloss);
    // Very small inner-edge absorption on the trailing side gives the
    // refracting shoulder a boundary without painting a grey halo.
    color *= 1.0 - 0.025 * shoulder * max(normal.x, 0.0) * (1.0 - top_light);
#endif
#ifdef DEBUG_FLAGS
    color = mix(color, vec3(0.0, 0.45, 0.0), tint * 0.2);
#endif
    // Smithay uses premultiplied blending; V41's browser canvas didn't.
    a *= alpha;
    gl_FragColor = vec4(color * a, a);
}
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    /// Source read rectangle in bottom-left-origin OpenGL framebuffer coords.
    copy: Rectangle<i32, Buffer>,
    /// Bounds of tray inside the GPU texture, also bottom-left-origin.
    src: Rectangle<i32, Buffer>,
    dst: Rectangle<i32, Physical>,
    tray_origin: (f32, f32),
    tray_size: (f32, f32),
    scale: f32,
}

impl Sample {
    fn backdrop_bounds(self, output: Size<i32, Physical>) -> Rectangle<i32, Physical> {
        let r = self.copy;
        Rectangle::new(
            (r.loc.x, output.h - r.loc.y - r.size.h).into(),
            (r.size.w, r.size.h).into(),
        )
    }

    fn new(
        output: Size<i32, Physical>,
        dock: Rectangle<f64, Physical>,
        scale: f64,
    ) -> Option<Self> {
        if output.w <= 0
            || output.h <= 0
            || !scale.is_finite()
            || !(0.5..=6.0).contains(&scale)
            || dock.size.w < 28.0 * scale
            || dock.size.h < 24.0 * scale
            || dock.size.w > 1024.
            || dock.size.h > 512.
            || ![dock.loc.x, dock.loc.y, dock.size.w, dock.size.h]
                .into_iter()
                .all(f64::is_finite)
        {
            return None;
        }
        let right = dock.loc.x + dock.size.w;
        let bottom = dock.loc.y + dock.size.h;
        // The native Dock slides only through the bottom edge. Keep the true
        // uncut tray for shader coordinates and SDF lighting, but clip the
        // draw/read region to the actual framebuffer. At the fully hidden
        // endpoint there are no visible pixels and no GPU copy is prepared.
        if !right.is_finite()
            || !bottom.is_finite()
            || dock.loc.x < 0.
            || dock.loc.y < 0.
            || right > f64::from(output.w)
            || dock.loc.y >= f64::from(output.h)
        {
            return None;
        }
        // Leave one physical pixel around the floating silhouette so diagonal
        // coverage is never clipped by the integer renderer destination.
        let draw_l = (dock.loc.x.floor() as i32 - 1).max(0);
        let draw_r = (right.ceil() as i32 + 1).min(output.w);
        let draw_t = (dock.loc.y.floor() as i32 - 1).max(0);
        let draw_b = (bottom.ceil() as i32 + 1).min(output.h);
        let pad = (12. * scale).ceil() as i32;
        let left = draw_l.saturating_sub(pad).max(0);
        let right_bound = draw_r.saturating_add(pad).min(output.w);
        let top = draw_t.saturating_sub(pad).max(0);
        let bottom_bound = draw_b.saturating_add(pad).min(output.h);
        let w = right_bound - left;
        let h = bottom_bound - top;
        if w <= 0 || h <= 0 || draw_r <= draw_l || draw_b <= draw_t || w > 1024 || h > 512 {
            // Maintain a small, predictable GPU allocation.
            return None;
        }
        Some(Self {
            copy: Rectangle::new((left, output.h - bottom_bound).into(), (w, h).into()),
            src: Rectangle::new(
                (draw_l - left, bottom_bound - draw_b).into(),
                (draw_r - draw_l, draw_b - draw_t).into(),
            ),
            dst: Rectangle::new(
                (draw_l, draw_t).into(),
                (draw_r - draw_l, draw_b - draw_t).into(),
            ),
            tray_origin: (
                (dock.loc.x - f64::from(left)) as f32,
                // Negative at a clipped bottom edge. This is intentional:
                // using the clipped height/origin would move the SDF rim to
                // the screen boundary and flatten the actual moving glass.
                (f64::from(bottom_bound) - bottom) as f32,
            ),
            tray_size: (dock.size.w as f32, dock.size.h as f32),
            scale: scale as f32,
        })
    }
}

/// A hover animates the ROI in small increments. The allocation instead grows
/// in bounded steps, keeping a bit of room for the next wider hover pose. Only
/// the ROI is copied and sampled; unused storage isn't initialized or drawn.
fn texture_capacity(
    sample: Sample,
    previous: Option<Size<i32, Buffer>>,
) -> Option<Size<i32, Buffer>> {
    let current = previous.unwrap_or_else(|| (0, 0).into());
    let required = sample.copy.size;
    if current.w >= required.w && current.h >= required.h {
        return None;
    }
    let bucket = |wanted: i32, max: i32| (wanted as u32).next_power_of_two().min(max as u32) as i32;
    let margin = (48.0 * sample.scale).ceil() as i32;
    Some(
        (
            if current.w >= required.w {
                current.w
            } else {
                bucket(required.w + margin, 1024)
            },
            if current.h >= required.h {
                current.h
            } else {
                bucket(required.h, 512)
            },
        )
            .into(),
    )
}

const BLUR_PAIR_UNIFORMS: [&str; 6] = [
    "blur_pair_0",
    "blur_pair_1",
    "blur_pair_2",
    "blur_pair_3",
    "blur_pair_4",
    "blur_pair_5",
];

#[derive(Clone, Copy, Debug)]
struct BlurKernel {
    scale: f32,
    center: f32,
    pairs: i32,
    packed: [[f32; 4]; 6],
}
impl BlurKernel {
    fn new(scale: f32) -> Self {
        // Practical nested output scales 0.5x–3x retain an approximately
        // 3 CSS px sigma. Larger scales use the same contiguous, bounded
        // 24-physical-pixel support; ROI storage/sampling never grow here.
        let sigma = 3. * scale.clamp(0.5, 3.);
        let pairs = ((2.65 * sigma / 2.).ceil() as usize).min(12);
        let weight = |p: usize| (-0.5 * (p as f32 / sigma).powi(2)).exp();
        let sum = 1. + 2. * (1..=pairs * 2).map(weight).sum::<f32>();
        let mut packed = [[0.; 4]; 6];
        for i in 0..pairs {
            let first = 2 * i + 1;
            let a = weight(first);
            let b = weight(first + 1);
            let sum_pair = a + b;
            let dst = &mut packed[i / 2][(i % 2) * 2..(i % 2) * 2 + 2];
            dst.copy_from_slice(&[first as f32 + b / sum_pair, sum_pair / sum]);
        }
        Self {
            scale,
            center: 1. / sum,
            pairs: pairs as i32,
            packed,
        }
    }
}

const OVERLAP_UNIFORMS: [&str; 4] = ["overlap_0", "overlap_1", "overlap_2", "overlap_3"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Overlap {
    count: i32,
    bounds: [[f32; 4]; 4],
}

impl Overlap {
    fn new(
        sample: Sample,
        output: Size<i32, Physical>,
        windows: impl Iterator<Item = Rectangle<i32, Logical>>,
    ) -> Self {
        let mut overlap = Self::default();
        let scale = sample.scale;
        let tray_l = sample.tray_origin.0;
        let tray_t = sample.tray_origin.1;
        let tray_r = tray_l + sample.tray_size.0;
        let tray_b = tray_t + sample.tray_size.1;
        let reach = 12. * scale;
        let x0 = sample.copy.loc.x as f32;
        let y0 = (output.h - sample.copy.loc.y) as f32;
        for rect in windows {
            if rect.size.w <= 0 || rect.size.h <= 0 {
                continue;
            }
            let x1 = rect.loc.x as f32 * scale - x0;
            let x2 = x1 + rect.size.w as f32 * scale;
            let y2 = y0 - rect.loc.y as f32 * scale;
            let mut y1 = y2 - rect.size.h as f32 * scale;
            if sample.tray_origin.1 < 0. {
                // Offscreen portions cannot tint an onscreen fragment. The
                // clipped copy touches the bottom output edge (field y=0).
                if y2 <= 0. {
                    continue;
                }
                y1 = y1.max(0.);
            }
            if x2 <= tray_l - reach
                || x1 >= tray_r + reach
                || y2 <= tray_t - reach
                || y1 >= tray_b + reach
            {
                continue;
            }
            // Clip to the useful halo, not the tray itself. This preserves
            // all local distances inside the mask and deduplicates regions
            // fully covered by an already submitted foreground rectangle.
            let candidate = [
                x1.max(tray_l - reach),
                y1.max(tray_t - reach),
                x2.min(tray_r + reach),
                y2.min(tray_b + reach),
            ];
            if overlap.bounds[..overlap.count as usize].iter().any(|r| {
                r[0] <= candidate[0]
                    && r[1] <= candidate[1]
                    && r[2] >= candidate[2]
                    && r[3] >= candidate[3]
            }) {
                continue;
            }
            overlap.bounds[overlap.count as usize] = candidate;
            overlap.count += 1;
            if overlap.count as usize == overlap.bounds.len() {
                break;
            }
        }
        overlap
    }
}

/// Compare actual clipped/ordered shader uniforms, not approximated window ink.
#[derive(Default)]
struct OpticalRevision(u64);
impl OpticalRevision {
    fn update(
        &mut self,
        before: (Option<Sample>, Overlap),
        now: (Option<Sample>, Overlap),
        storage_changed: bool,
    ) {
        if storage_changed || before != now {
            self.0 = self.0.saturating_add(1);
        }
    }
    fn valid(&self) -> Option<u64> {
        (0 < self.0 && self.0 < u64::MAX).then_some(self.0)
    }
}
pub(crate) struct DockGlass {
    program: GlesTexProgram,
    texture: Option<GlesTexture>,
    sample: Option<Sample>,
    kernel: BlurKernel,
    overlap: Overlap,
    optical_revision: OpticalRevision,
}

impl DockGlass {
    pub fn new(renderer: &mut GlesRenderer) -> Result<Self, GlesError> {
        let mut uniforms = vec![
            UniformName::new("field_size", UniformType::_2f),
            UniformName::new("texture_size", UniformType::_2f),
            UniformName::new("tray_origin", UniformType::_2f),
            UniformName::new("tray_size", UniformType::_2f),
            UniformName::new("device_scale", UniformType::_1f),
            UniformName::new("dark_amount", UniformType::_1f),
            UniformName::new("reference_radius", UniformType::_1f),
            UniformName::new("window_count", UniformType::_1i),
            UniformName::new("blur_center", UniformType::_1f),
            UniformName::new("blur_pair_count", UniformType::_1i),
        ];
        uniforms.extend(OVERLAP_UNIFORMS.map(|name| UniformName::new(name, UniformType::_4f)));
        uniforms.extend(BLUR_PAIR_UNIFORMS.map(|name| UniformName::new(name, UniformType::_4f)));
        // Legacy material is a shader compile-time branch: no extra shader
        // work per fragment, same bounded capture and damage path for A/B.
        let legacy = std::env::var("VEYRA_DOCK_MATERIAL").as_deref() == Ok("v41");
        let source = legacy.then(|| {
            FRAGMENT.replacen(
                "//_DEFINES",
                "//_DEFINES\n#define VEYRA_LEGACY_DOCK_MATERIAL",
                1,
            )
        });
        let program = renderer
            .compile_custom_texture_shader(source.as_deref().unwrap_or(FRAGMENT), &uniforms)?;

        Ok(Self {
            program,
            texture: None,
            sample: None,
            kernel: BlurKernel::new(1.),
            overlap: Overlap::default(),
            optical_revision: OpticalRevision::default(),
        })
    }

    /// Reserve the reusable small copy texture before beginning the render pass.
    pub fn prepare(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        dock: Rectangle<f64, Physical>,
        scale: f64,
        windows: impl Iterator<Item = Rectangle<i32, Logical>>,
    ) -> Result<bool, GlesError> {
        let previous_sample = self.sample.take();
        let Some(sample) = Sample::new(output, dock.to_f64(), scale) else {
            return Ok(false);
        };
        let previous = self.texture.as_ref().map(Texture::size);
        let required_capacity = texture_capacity(sample, previous);
        if let Some(capacity) = required_capacity {
            self.texture = Some(renderer.create_buffer(Fourcc::Abgr8888, capacity)?);
        }
        if self.kernel.scale != sample.scale {
            self.kernel = BlurKernel::new(sample.scale);
        }
        let overlap = Overlap::new(sample, output, windows);
        self.optical_revision.update(
            (previous_sample, self.overlap),
            (Some(sample), overlap),
            required_capacity.is_some(),
        );
        self.overlap = overlap;
        self.sample = Some(sample);
        Ok(true)
    }

    pub fn prepared_revision(&self) -> Option<u64> {
        self.sample?;
        self.optical_revision.valid()
    }

    /// Whole source read by CopyTexSubImage2D, not just the visible tray.
    /// Return top-left output coordinates for the nested repaint planner.
    pub fn backdrop_bounds(&self, output: Size<i32, Physical>) -> Option<Rectangle<i32, Physical>> {
        self.sample.map(|sample| sample.backdrop_bounds(output))
    }

    /// Draw within the original pass, directly after all backdrop content.
    /// Returns false for unsupported transforms, copy, or shader errors so the
    /// caller can draw the ordinary tinted Dock instead.
    pub fn draw(&self, frame: &mut GlesFrame<'_, '_>, dark: bool, radius: f32) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        if frame.transformation() != Transform::Flipped180 || !radius.is_finite() || radius < 0.0 {
            return false;
        }
        let copy = sample.copy;
        let storage = texture.size();
        let copied = frame.with_context(|gl| unsafe {
            // Same GLES context as the Frame; commands are ordered before
            // the shader draw below. Preserve the previously bound texture.
            if gl.GetError() != ffi::NO_ERROR {
                return false;
            }
            let mut old = 0;
            gl.GetIntegerv(ffi::TEXTURE_BINDING_2D, &mut old);
            gl.BindTexture(ffi::TEXTURE_2D, texture.tex_id());
            gl.CopyTexSubImage2D(
                ffi::TEXTURE_2D,
                0,
                0,
                0,
                copy.loc.x,
                copy.loc.y,
                copy.size.w,
                copy.size.h,
            );
            gl.BindTexture(ffi::TEXTURE_2D, old as u32);
            gl.GetError() == ffi::NO_ERROR
        });
        if !matches!(copied, Ok(true)) {
            return false;
        }
        let drawn = frame
            .render_texture_from_to(
                texture,
                sample.src.to_f64(),
                sample.dst,
                &[Rectangle::from_size(sample.dst.size)],
                &[],
                Transform::Flipped180,
                1.0,
                Some(&self.program),
                &[
                    Uniform::new("field_size", (copy.size.w as f32, copy.size.h as f32)),
                    Uniform::new("texture_size", (storage.w as f32, storage.h as f32)),
                    Uniform::new("tray_origin", sample.tray_origin),
                    Uniform::new("tray_size", sample.tray_size),
                    Uniform::new("device_scale", sample.scale),
                    Uniform::new("dark_amount", if dark { 1.0 } else { 0.0 }),
                    Uniform::new("reference_radius", radius),
                    Uniform::new("window_count", self.overlap.count),
                    Uniform::new(OVERLAP_UNIFORMS[0], self.overlap.bounds[0]),
                    Uniform::new(OVERLAP_UNIFORMS[1], self.overlap.bounds[1]),
                    Uniform::new(OVERLAP_UNIFORMS[2], self.overlap.bounds[2]),
                    Uniform::new(OVERLAP_UNIFORMS[3], self.overlap.bounds[3]),
                    Uniform::new("blur_center", self.kernel.center),
                    Uniform::new("blur_pair_count", self.kernel.pairs),
                    Uniform::new(BLUR_PAIR_UNIFORMS[0], self.kernel.packed[0]),
                    Uniform::new(BLUR_PAIR_UNIFORMS[1], self.kernel.packed[1]),
                    Uniform::new(BLUR_PAIR_UNIFORMS[2], self.kernel.packed[2]),
                    Uniform::new(BLUR_PAIR_UNIFORMS[3], self.kernel.packed[3]),
                    Uniform::new(BLUR_PAIR_UNIFORMS[4], self.kernel.packed[4]),
                    Uniform::new(BLUR_PAIR_UNIFORMS[5], self.kernel.packed[5]),
                ],
            )
            .is_ok();
        if drawn && sample.tray_origin.1 < 0. {
            static TRACE_CLIPPED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *TRACE_CLIPPED
                .get_or_init(|| std::env::var("VEYRA_DOCK_GLASS_CLIP_TRACE").as_deref() == Ok("1"))
            {
                eprintln!(
                    "dock glass clipped draw scale={} dark={} dst={},{},{}x{} copy={},{},{}x{} tray_origin_y={:.3} tray_height={:.3}",
                    sample.scale,
                    u8::from(dark),
                    sample.dst.loc.x,
                    sample.dst.loc.y,
                    sample.dst.size.w,
                    sample.dst.size.h,
                    copy.loc.x,
                    copy.loc.y,
                    copy.size.w,
                    copy.size.h,
                    sample.tray_origin.1,
                    sample.tray_size.1
                );
            }
        }
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_overlap_tracks_window_before_and_after_one_pixel_entry() {
        let output = (1000, 670).into();
        let tray = Rectangle::new((448., 609.).into(), (103., 57.).into());
        let sample = Sample::new(output, tray, 1.).unwrap();
        let window = |y| Rectangle::new((500, y).into(), (475, 340).into());
        assert_eq!(
            Overlap::new(sample, output, [window(252)].into_iter()).count,
            0
        );
        for (y, base) in [(268, 62.), (269, 61.), (270, 60.)] {
            let w = window(y);
            let overlap = Overlap::new(sample, output, [w, w].into_iter());
            assert_eq!(overlap.count, 1);
            assert_eq!(overlap.bounds[0], [65., base, 128., 73.]);
            let left_untouched = 460. - sample.copy.loc.x as f32;
            assert!(overlap.bounds[0][0] - left_untouched > 12.);
        }
    }

    // A window need not cover an actual tray pixel to alter its material.
    // This also exercises the exact CopyTexSubImage2D sample rectangle used
    // by the planner at *physical* 1x and 2x, not a magnified 1x image.
    #[test]
    fn moving_window_in_halo_changes_dock_input_without_covering_tray() {
        for scale in [1., 2.] {
            let output = ((800. * scale) as i32, (500. * scale) as i32).into();
            let dock = Rectangle::new(
                (330.25 * scale, 439.75 * scale).into(),
                (140.5 * scale, 55.5 * scale).into(),
            );
            let sample = Sample::new(output, dock, scale).unwrap();
            let window = |y| Rectangle::<i32, Logical>::new((330, y).into(), (150, 200).into());
            let far = window(220); // leaves > 12 logical px
            let near = window(233); // leaves 6.75 logical px
            let src = sample.backdrop_bounds(output);
            let near_pixels = near.to_physical_precise_round(scale);
            assert!(!sample.dst.overlaps(near_pixels));
            assert!(src.overlaps(near_pixels));
            assert_eq!(Overlap::new(sample, output, [far].into_iter()).count, 0);
            assert_eq!(Overlap::new(sample, output, [near].into_iter()).count, 1);
            assert_eq!(Overlap::new(sample, output, [far].into_iter()).count, 0);
        }
    }

    // The shader receives logical bbox_with_popups(), not only the union
    // of each opaque surface's ink. A popup can change the overlap mask
    // even when NEITHER physical surface overlaps the padded source.
    #[test]
    fn separated_popup_can_change_dock_material_without_source_pixel_damage() {
        for scale in [1., 2.] {
            let output = ((800. * scale) as i32, (500. * scale) as i32).into();
            let dock = Rectangle::new(
                (330.25 * scale, 439.75 * scale).into(),
                (140.5 * scale, 55.5 * scale).into(),
            );
            let sample = Sample::new(output, dock, scale).unwrap();
            let body = Rectangle::<i32, Logical>::new((10, 80).into(), (120, 115).into());
            let popup = Rectangle::<i32, Logical>::new((660, 420).into(), (110, 48).into());
            let src = sample.backdrop_bounds(output);
            assert!(!src.overlaps(body.to_physical_precise_round(scale)));
            assert!(!src.overlaps(popup.to_physical_precise_round(scale)));
            assert_eq!(Overlap::new(sample, output, [body].into_iter()).count, 0);
            assert_eq!(
                Overlap::new(sample, output, [body.merge(popup)].into_iter()).count,
                1
            );
        }
    }

    #[test]
    fn identical_optical_inputs_reuse_revision_but_mask_and_storage_invalidate_it() {
        let output = (800, 500).into();
        let sample = Sample::new(
            output,
            Rectangle::new((330.25, 439.75).into(), (140.5, 55.5).into()),
            1.,
        )
        .unwrap();
        let mask = |x, y| {
            Overlap::new(
                sample,
                output,
                [Rectangle::new((x, y).into(), (100, 200).into())].into_iter(),
            )
        };
        let far = (Some(sample), mask(20, 20));
        let also_far = (Some(sample), mask(30, 30));
        let into_halo = (Some(sample), mask(345, 233));
        let mut rev = OpticalRevision::default();
        assert!(rev.valid().is_none());
        rev.update((None, Overlap::default()), far, true);
        let initial = rev.valid().unwrap();
        rev.update(far, also_far, false);
        assert_eq!(rev.valid(), Some(initial));
        rev.update(also_far, into_halo, false);
        let inside = rev.valid().unwrap();
        assert_ne!(inside, initial);
        rev.update(into_halo, into_halo, true);
        assert_ne!(rev.valid(), Some(inside));
        rev = OpticalRevision(u64::MAX - 1);
        rev.update(into_halo, far, false);
        assert!(rev.valid().is_none());
    }

    #[test]
    fn overlap_gaussian_has_contiguous_normalized_device_pixel_weights() {
        for scale in [0.5_f32, 1., 1.25, 1.5, 2., 3., 6.] {
            let k = BlurKernel::new(scale);
            let mut weights = vec![k.center];
            for i in 0..k.pairs as usize {
                let [offset, weight] = k.packed[i / 2][(i % 2) * 2..(i % 2) * 2 + 2] else {
                    unreachable!()
                };
                let first = 2 * i + 1;
                let fraction = offset - first as f32;
                assert!(
                    fraction > 0. && fraction < 1.,
                    "pair skips physical texels at scale {scale}"
                );
                weights.push(weight * (1. - fraction));
                weights.push(weight * fraction);
            }
            assert!(weights.windows(2).all(|v| v[0] > v[1] && v[1] > 0.));
            let norm = weights[0] + 2. * weights[1..].iter().sum::<f32>();
            assert!((norm - 1.).abs() < 1e-6);
            let variance = 2.
                * weights
                    .iter()
                    .enumerate()
                    .map(|(x, w)| x.pow(2) as f32 * w)
                    .sum::<f32>();
            let effective_css_sigma = variance.sqrt() / scale.min(3.);
            assert!(
                (2.82..=3.01).contains(&effective_css_sigma),
                "{scale}: {effective_css_sigma}"
            );
            // A horizontal step changes at every sample across the transition;
            // a sparse 3px grid leaves gaps here.
            let mut step = 0.;
            for w in weights.iter().rev().chain(weights.iter().skip(1)) {
                let next = step + w;
                assert!(next > step);
                step = next;
            }
            assert!((step - 1.).abs() < 1e-6);
        }
    }

    #[test]
    fn nested_coordinates_preserve_screen_registration() {
        let dst = Rectangle::new((437, 602).into(), (126, 56).into());
        let sample = Sample::new((1000, 670).into(), dst.to_f64(), 1.0).unwrap();
        assert_eq!(sample.copy.loc, (424, 0).into());
        assert_eq!(sample.copy.size, (152, 81).into());
        assert_eq!(sample.src.loc, (12, 11).into());
        assert_eq!(
            sample.dst,
            Rectangle::new((436, 601).into(), (128, 58).into())
        );
        assert_eq!(sample.tray_origin, (13., 12.));
    }

    #[test]
    fn damage_contains_every_glass_read_and_edge_pixel_at_native_scales() {
        for scale in [1.0f64, 1.25, 2.0, 3.0] {
            let output = (
                (1000. * scale).round() as i32,
                (670. * scale).round() as i32,
            )
                .into();
            for (x, y) in [(0., 0.), (435.375, 550.125), (859.625, 613.25)] {
                let dock = Rectangle::new(
                    (x * scale, y * scale).into(),
                    (140.375 * scale, 56.75 * scale).into(),
                );
                let s = Sample::new(output, dock, scale).unwrap();
                let underlay = s.backdrop_bounds(output);
                assert!(underlay.contains_rect(s.dst));
                assert!(Rectangle::from_size(output).contains_rect(underlay));
                let p = (12. * scale).ceil() as i32;
                let padded = Rectangle::new(
                    (s.dst.loc.x - p, s.dst.loc.y - p).into(),
                    (s.dst.size.w + 2 * p, s.dst.size.h + 2 * p).into(),
                );
                assert_eq!(
                    padded.intersection(Rectangle::from_size(output)),
                    Some(underlay)
                );
            }
        }
    }

    #[test]
    fn fractional_tray_edges_keep_screen_sample_and_antialias_border() {
        let tray = Rectangle::new((433.375, 609.125).into(), (141.8125, 56.75).into());
        let sample = Sample::new((1000, 670).into(), tray, 1.).unwrap();
        assert_eq!(
            sample.dst,
            Rectangle::new((432, 608).into(), (145, 59).into())
        );
        assert_eq!(sample.tray_origin, (13.375, 4.125));
        assert_eq!(sample.tray_size, (141.8125, 56.75));
        assert_eq!(sample.src.size, (145, 59).into());
    }

    #[test]
    fn incremental_hover_does_not_allocate_at_most_widths() {
        for scale in [1.0, 1.25, 2.0, 3.0] {
            let raster = |n: i32| (f64::from(n) * scale).round() as i32;
            let output = (raster(1000), raster(670)).into();
            let mut previous = None;
            let mut allocations = 0;
            for width in (100..=170).chain((100..=170).rev()) {
                let dock = Rectangle::new(
                    (raster((1000 - width) / 2), raster(609)).into(),
                    (raster(width), raster(57)).into(),
                );
                let sample = Sample::new(output, dock.to_f64(), scale).unwrap();
                if let Some(capacity) = texture_capacity(sample, previous) {
                    allocations += 1;
                    previous = Some(capacity);
                }
                let capacity = previous.unwrap();
                assert!(sample.copy.size.w <= capacity.w && sample.copy.size.h <= capacity.h);
                assert!(capacity.w <= 1024 && capacity.h <= 512);
            }
            assert!(
                allocations <= 2,
                "{allocations} allocations at scale {scale}"
            );
        }
    }

    #[test]
    fn sliding_tray_clips_read_draw_but_preserves_full_sdf_registration() {
        for scale in [1.0f64, 1.25, 2.0, 3.0] {
            let output: Size<i32, Physical> = (
                (1000. * scale).round() as i32,
                (670. * scale).round() as i32,
            )
                .into();
            let left = 430.25 * scale;
            let width = 140.5 * scale;
            let height = 56.75 * scale;
            let mut previous = None;
            let mut allocations = 0;
            for shift in (0..=60).chain((0..=60).rev()) {
                let top = 609.0 * scale + f64::from(shift) * scale;
                let tray = Rectangle::new((left, top).into(), (width, height).into());
                let sample =
                    Sample::new(output, tray, scale).expect("visible portion must retain glass");
                let backdrop = sample.backdrop_bounds(output);
                assert!(Rectangle::from_size(output).contains_rect(backdrop));
                assert!(backdrop.contains_rect(sample.dst));
                assert!(Rectangle::from_size(sample.copy.size).contains_rect(sample.src));
                assert_eq!((sample.src.size.w, sample.src.size.h), (sample.dst.size.w, sample.dst.size.h));
                assert_eq!(sample.tray_size, (width as f32, height as f32));
                if top + height > f64::from(output.h) {
                    assert_eq!(sample.copy.loc.y, 0);
                    assert_eq!(sample.dst.loc.y + sample.dst.size.h, output.h);
                    assert_eq!(sample.src.loc.y, 0);
                    assert!(sample.tray_origin.1 < 0.);
                }
                // A screen pixel at the draw's top maps to the same copied
                // field position regardless of clipping. The SDF evaluates
                // the original full tray, not the visible 1–56 px crop.
                let screen_y = f64::from(sample.dst.loc.y) + 0.5;
                let field_y = f64::from(output.h) - screen_y - f64::from(sample.copy.loc.y);
                assert!(
                    (field_y - f64::from(sample.tray_origin.1) - (top + height - screen_y)).abs()
                        < 1e-4
                );
                assert_eq!(
                    field_y,
                    f64::from(sample.src.loc.y + sample.src.size.h) - 0.5
                );
                if let Some(capacity) = texture_capacity(sample, previous) {
                    allocations += 1;
                    previous = Some(capacity);
                }
            }
            assert_eq!(
                allocations, 1,
                "show/hide should reuse storage at scale={scale}"
            );
            let hidden = Rectangle::new((left, f64::from(output.h)).into(), (width, height).into());
            assert!(Sample::new(output, hidden, scale).is_none());
            let below = Rectangle::new(
                (left, f64::from(output.h) + 1.).into(),
                (width, height).into(),
            );
            assert!(Sample::new(output, below, scale).is_none());
        }
    }

    #[test]
    fn clipped_tray_ignores_window_overlap_completely_past_screen_edge() {
        for scale in [1., 2.] {
            let output = ((1000. * scale) as i32, (670. * scale) as i32).into();
            let tray = Rectangle::new(
                (430. * scale, 650. * scale).into(),
                (140. * scale, 56. * scale).into(),
            );
            let sample = Sample::new(output, tray, scale).unwrap();
            let invisible = Rectangle::new((450, 670).into(), (80, 80).into());
            assert_eq!(
                Overlap::new(sample, output, [invisible].into_iter()).count,
                0
            );
            let visible = Rectangle::new((450, 660).into(), (80, 80).into());
            let overlap = Overlap::new(sample, output, [visible].into_iter());
            assert_eq!(overlap.count, 1);
            assert_eq!(overlap.bounds[0][1], 0.);
            assert_eq!(overlap.bounds[0][3], (10. * scale) as f32);
        }
    }

    #[test]
    fn sample_is_clamped_and_bounded() {
        let edge = Rectangle::new((0, 30).into(), (40, 30).into());
        let sample = Sample::new((40, 60).into(), edge.to_f64(), 1.0).unwrap();
        assert_eq!(sample.copy.size, (40, 43).into());
        assert_eq!(sample.src.loc, (0, 0).into());
        assert!(
            Sample::new(
                (2000, 1080).into(),
                Rectangle::from_size((1500., 56.).into()),
                1.
            )
            .is_none()
        );
        assert!(Sample::new((40, 60).into(), edge.to_f64(), f64::NAN).is_none());
        let tiny = Rectangle::new((0, 52).into(), (40, 8).into());
        assert!(Sample::new((40, 60).into(), tiny.to_f64(), 1.0).is_none());
    }
}
