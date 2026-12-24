//! Rounded shell popup backdrop effect. Copies only the necessary subregion
//! of this compositor's current GPU frame; never maps pixels to the CPU.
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
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::cell::Cell;
use veyra_shell::{
    ControlGlassTile, NotificationPatch, Rect, SpotlightPatch, StatusPopup, status_popup_backdrop,
    status_popup_radius,
};

// Gaussian fit to the same-screen before/after light Dock recording
// (22–24 physical px over the orange Pages control at 2x). The dark
// values are a visual fit to the available Golden Gate beta capture,
// not constants from Apple's renderer or a release-dark measurement.
const DOCK_LIGHT_SIGMA: f32 = 11.5;
const DOCK_DARK_SIGMA: f32 = 13.0;
// Veyra modal tuning: a continuous 8.5-logical-point diffusion under the
// shell's translucent warm coat. Not a measured WindowServer constant.
const POWER_DIALOG_SIGMA: f32 = 8.5;
// Golden Gate release, default/middle glass setting: same-scene fit from
// the Oct7 27 recording. These are Veyra's fitted parameters, not Apple
// renderer internals. Native desktop light CC only; all other panes keep
// their existing V41 materials. Shared scene scratch is bounded/released.
const CC_NATIVE_PAD: f64 = 172.;
const CC_NATIVE_MAX_PIXELS: i32 = 1_650_000;
const CC_NATIVE_SIGMA: f32 = 4.0;
const CC_NATIVE_SHIFT: f32 = 48.0;
const CC_NATIVE_BAND: f32 = 13.0;

fn dock_menu_optics(dark: bool) -> (f32, f32, f32) {
    if dark {
        (DOCK_DARK_SIGMA, 1.08, 1.0)
    } else {
        (DOCK_LIGHT_SIGMA, 1.23, 1.0)
    }
}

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
uniform vec2 panel_origin;
uniform vec2 panel_size;
uniform float scale_factor;
uniform float radius_css;
uniform vec3 material;
uniform float lens_css;
uniform float lens_band_css;
// 0: original popup; 1: legacy regional fallback; 2: lens card; 3: plain plate;
// 4 and 5: horizontal and masked vertical passes of continuous regional blur.
// 6 and 7: horizontal and lens-aware vertical passes for the banner only.
uniform float notifications_pass;
// Relative CSS x of the Dock menu's joined tip; negative means no tip.
uniform float dock_tail_css;

float dock_quadratic_inset(float edge_distance, float r) {
    if (r <= 0.0 || edge_distance >= r) { return 0.0; }
    float t = 1.0 - sqrt(max(0.0, edge_distance) / r);
    return r * t * t;
}

// Analytical cross-section of the observed Golden Gate Dock contour.
// Keep the joined shoulders and rounded tip in sync with the shell path.
float dock_menu_shape(vec2 p) {
    vec2 size = panel_size / scale_factor;
    vec2 q = vec2(p.x - panel_origin.x, panel_origin.y + panel_size.y - p.y) / scale_factor;
    if (q.y < 0.0 || q.x < 0.0 || q.x > size.x) { return 0.0; }
    if (q.y > size.y) {
        if (dock_tail_css < 0.0) { return 0.0; }
        float dy = q.y - size.y;
        if (dy > 9.7) { return 0.0; }
        float half_tail;
        if (dy <= 2.1) {
            float t = sqrt(dy / 2.1);
            float a = 1.0 - t;
            half_tail = 14.0 * a * a + 20.8 * a * t + 8.3 * t * t;
        } else if (dy <= 8.3) {
            half_tail = mix(8.3, 3.35, (dy - 2.1) / 6.2);
        } else {
            half_tail = 3.35 * sqrt(max(0.0, (9.7 - dy) / 1.4));
        }
        return step(abs(q.x - dock_tail_css), half_tail);
    }
    float r = min(radius_css, min(size.x, size.y) * 0.5);
    float bottom_l = dock_tail_css < 0.0 ? r : min(r, max(0.0, dock_tail_css - 14.0));
    float bottom_r = dock_tail_css < 0.0 ? r : min(r, max(0.0, size.x - dock_tail_css - 14.0));
    float top = dock_quadratic_inset(q.y, r);
    float left = max(top, dock_quadratic_inset(size.y - q.y, bottom_l));
    float right = max(top, dock_quadratic_inset(size.y - q.y, bottom_r));
    return step(left, q.x) * step(q.x, size.x - right);
}

float dock_menu_coverage(vec2 p) {
    // One coverage mask for the body, shoulders and tip, never two
    // independently alpha-blended panes.
    return 0.25 * (dock_menu_shape(p + vec2(-0.25, -0.25))
                 + dock_menu_shape(p + vec2( 0.25, -0.25))
                 + dock_menu_shape(p + vec2(-0.25,  0.25))
                 + dock_menu_shape(p + vec2( 0.25,  0.25)));
}

float rounded_distance(vec2 p, vec2 half_size, float radius) {
    vec2 q = abs(p) - half_size + vec2(radius);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

float gaussian_weight(int d) {
    if (d == 0) { return 0.39905028; }
    if (d == 1 || d == -1) { return 0.24203623; }
    if (d == 2 || d == -2) { return 0.05400558; }
    return 0.00443305;
}

vec3 fetch_scene(vec2 p) {
    return texture2D(tex, clamp(p, vec2(0.5), field_size - vec2(0.5)) / texture_size).rgb;
}

vec2 mirror_tile(vec2 p) {
    // CSS backdrop blur mirrors at the border box, then the rounded clip
    // is applied to the filtered pixels. Never drink in neighboring tiles.
    vec2 q = abs(p - panel_origin);
    return panel_origin + clamp(q - 2.0 * max(q - panel_size, vec2(0.0)),
                                vec2(0.5), panel_size - vec2(0.5));
}

vec2 lens_map_pixel(vec2 p, vec2 half_css, float radius_css_rounded, float band_css) {
    float distance = rounded_distance(p, half_css, radius_css_rounded);
    if (distance >= 0.0 || distance <= -band_css) { return vec2(0.0); }
    bool card = notifications_pass == 2.0;
    float ramp = pow(max(sin(3.14159265 * -distance / band_css), 0.0), card ? 1.35 : 1.65);
    // V41 authors this map in CSS-sized, byte-quantized coordinates.
    vec2 ux = vec2(0.5, 0.0);
    vec2 uy = vec2(0.0, 0.5);
    vec2 normal = vec2(
        rounded_distance(p + ux, half_css, radius_css_rounded) - rounded_distance(p - ux, half_css, radius_css_rounded),
        rounded_distance(p + uy, half_css, radius_css_rounded) - rounded_distance(p - uy, half_css, radius_css_rounded)
    );
    if (card) { return floor(109.0 * ramp * normal + vec2(0.5)); }
    return -floor(119.0 * ramp * normal + vec2(0.5));
}

vec2 lens_shift(vec2 scene_position) {
    vec2 map_size = floor(panel_size / scale_factor + vec2(0.5));
    vec2 half_css = map_size * 0.5;
    // CSS feImage uses top-down coordinates.
    vec2 uv = (scene_position - panel_origin) / panel_size;
    vec2 pixel = vec2(uv.x, 1.0 - uv.y) * map_size;
    vec2 center_pixel = clamp(floor(pixel) + vec2(0.5), vec2(0.5), map_size - vec2(0.5));
    float map_radius = min(floor(radius_css + 0.5), min(half_css.x, half_css.y));
    float map_band = lens_band_css > 0.0 ? lens_band_css : min(16.0, map_size.y * 0.34);
    vec2 channels = lens_map_pixel(center_pixel - half_css, half_css, map_radius, map_band);
    // V41 map's neutral byte is 128, not the exact normalized midpoint.
    return (channels + vec2(0.5)) * vec2(1.0, -1.0) * (lens_css * scale_factor / 119.0);
}

vec3 lens_sample(vec2 p) {
    vec2 mirrored = mirror_tile(p);
    vec2 shift = lens_shift(mirrored);
    vec3 c = fetch_scene(mirrored + shift);
    if (dot(shift, shift) > 1.0) {
        c.r = fetch_scene(mirrored + shift * 1.061).r;
        c.b = fetch_scene(mirrored + shift * 0.934).b;
    }
    return c;
}

// Native light CC: adjacent logical texels in a truncated σ=3 Gaussian
// are paired by bilinear sampling (9 effective taps / axis, 5 reads).
// This is deliberately denser than the V41 sparse σ-spaced texture taps;
// fine text underneath no longer yields several displaced ghost glyphs.
float control_dense_offset(int i) {
    if (i == 0) { return 0.0; }
    float offset = (i == 1 || i == -1) ? 1.45842952 : 3.40398481;
    return i < 0 ? -offset : offset;
}
float control_dense_weight(int i) {
    if (i == 0) { return 0.15317033; }
    return (i == 1 || i == -1) ? 0.26754213 : 0.15587270;
}

// The rectangular SVG displacement output is transparent outside its
// filter crop. Blur that alpha before applying the rounded CSS clip.
// RGB reflection supplies edge color; alpha carries the measured falloff.
vec4 gaussian_cdf(vec4 x) {
    vec4 t = 1.0 / (1.0 + 0.2316419 * abs(x));
    vec4 tail = 0.3989423 * exp(-0.5 * x * x) * t *
      (0.31938154 + t * (-0.35656378 + t * (1.78147794 + t * (-1.82125598 + t * 1.33027443))));
    return mix(tail, 1.0 - tail, step(vec4(0.0), x));
}

float svg_crop_alpha(vec2 local, vec2 half_size, float sigma) {
    vec2 near = half_size - abs(local);
    if (min(near.x, near.y) >= sigma * 3.5) { return 1.0; }
    vec4 d = vec4(half_size + local, half_size - local);
    vec4 c = gaussian_cdf(d / sigma);
    return max(c.x + c.z - 1.0, 0.0) * max(c.y + c.w - 1.0, 0.0);
}

float region_mask(vec2 local_css, vec2 extent_css) {
    float h = local_css.x / extent_css.x;
    float left;
    if (h < 0.08) { left = mix(0.0, 0.133333, h / 0.08); }
    else if (h < 0.16) { left = mix(0.133333, 0.533333, (h - 0.08) / 0.08); }
    else if (h < 0.28) { left = mix(0.533333, 0.933333, (h - 0.16) / 0.12); }
    else { left = mix(0.933333, 1.0, clamp((h - 0.28) / 0.12, 0.0, 1.0)); }
    float top = extent_css.y - local_css.y;
    float upper = top < 12.0 ? top / 12.0 * 0.533333
        : mix(0.533333, 1.0, clamp((top - 12.0) / 18.0, 0.0, 1.0));
    return clamp(left * upper * clamp(local_css.y / 76.0, 0.0, 1.0), 0.0, 1.0);
}

vec3 gaussian_input(vec2 p, bool mirror) {
    return fetch_scene(mirror ? mirror_tile(p) : p);
}

vec3 region_gaussian(vec2 p, vec2 axis, float sigma, bool mirror) {
    // Pair adjacent device-pixel taps into a single bilinear read. Unlike
    // the sparse popup sampler, every pixel within 3σ contributes, so the
    // underlying text cannot produce shifted replicas between cards.
    int extent = int(ceil(sigma * 3.0));
    float factor = -0.5 / (sigma * sigma);
    float total = 1.0;
    vec3 result = gaussian_input(p, mirror);
    for (int k = 0; k < 78; ++k) {
        int offset = 1 + k * 2;
        if (offset > extent) { break; }
        float a = float(offset);
        float b = a + 1.0;
        float wa = exp(factor * a * a);
        float wb = offset + 1 <= extent ? exp(factor * b * b) : 0.0;
        float w = wa + wb;
        vec2 t = axis * (a + wb / w);
        result += w * (gaussian_input(p - t, mirror) + gaussian_input(p + t, mirror));
        total += 2.0 * w;
    }
    return result / total;
}

// V41's dark menu SVG applies two piecewise sRGB transfers: lift the
// background channels, then overlay black with a luma-dependent alpha.
float file_menu_lift(float v) {
    float t = clamp(v, 0.0, 1.0) * 5.0;
    if (t < 1.0) return mix(.076, .285, t);
    if (t < 2.0) return mix(.285, .46, t - 1.0);
    if (t < 3.0) return mix(.46, .65, t - 2.0);
    if (t < 4.0) return mix(.65, .83, t - 3.0);
    return mix(.83, 1.0, t - 4.0);
}

float file_menu_shade(float luma) {
    float t = clamp(luma, 0.0, 1.0) * 6.0;
    if (t < 2.0) return 0.0;
    if (t < 3.0) return mix(0.0, .05, t - 2.0);
    if (t < 4.0) return mix(.05, .30, t - 3.0);
    if (t < 5.0) return mix(.30, .48, t - 4.0);
    return mix(.48, .56, t - 5.0);
}

void main() {
    vec2 p = v_coords * texture_size;
    if (notifications_pass == 4.0 || notifications_pass == 6.0) {
        gl_FragColor = vec4(region_gaussian(p, vec2(1.0, 0.0), material.x * scale_factor,
                                          notifications_pass == 6.0), 1.0);
        return;
    }
    vec2 half_size = panel_size * 0.5;
    vec2 center = panel_origin + half_size;
    float radius = min(radius_css * scale_factor, min(half_size.x, half_size.y));
    vec2 local = p - center;
    float distance = rounded_distance(local, half_size, radius);
    bool dock_menu = notifications_pass == 14.0 || notifications_pass == 15.0;
    float coverage = (dock_menu ? dock_menu_coverage(p) : clamp(0.5 - distance, 0.0, 1.0)) * alpha;
    if (notifications_pass == 1.0 || notifications_pass == 5.0) {
        coverage *= region_mask((p - panel_origin) / scale_factor, panel_size / scale_factor);
    }
    if (coverage <= 0.0) { discard; }


    float sigma = material.x * scale_factor;
    vec2 dx = vec2(0.9205, 0.3907) * sigma;
    vec2 dy = vec2(-0.3907, 0.9205) * sigma;
    vec3 blurred = vec3(0.0);
    if (notifications_pass == 5.0 || notifications_pass == 21.0) {
        // Pass 21 is the ordinary rounded modal, without notification-region
        // feathering, mirror tiling or lens displacement. Its shell coat
        // supplies the warm tone and crisp foreground afterwards.
        gl_FragColor = vec4(region_gaussian(p, vec2(0.0, 1.0), sigma, false) * coverage, coverage);
        return;
    }
    if (notifications_pass == 14.0) {
        // The joined tip samples the same continuous scene as the body.
        blurred = region_gaussian(p, vec2(0.0, 1.0), sigma, false);
    } else if (notifications_pass == 7.0) {
        vec2 q = p + lens_shift(p);
        if (any(notEqual(q, clamp(q, panel_origin, panel_origin + panel_size)))) { discard; }
        blurred = region_gaussian(q, vec2(0.0, 1.0), sigma, true);
    } else if (notifications_pass == 8.0 || notifications_pass == 9.0
            || notifications_pass == 12.0) {
        blurred = region_gaussian(p, vec2(0.0, 1.0), sigma, true);
    } else if (notifications_pass > 0.0 && notifications_pass < 8.0) {
        // V41 applies its notification filter after the blur (unlike Control).
        // The plain regional pass reads the surrounding scene, not an inset.
        vec2 sample_point = p;
        if (notifications_pass == 2.0) {
            sample_point += lens_shift(p);
            vec2 bounded = clamp(sample_point, panel_origin, panel_origin + panel_size);
            if (any(notEqual(bounded, sample_point))) { discard; }
        }
        for (int iy = -2; iy <= 2; ++iy) {
            for (int ix = -2; ix <= 2; ++ix) {
                vec2 tap = sample_point + dx * float(ix) + dy * float(iy);
                if (notifications_pass != 1.0) { tap = mirror_tile(tap); }
                blurred += fetch_scene(tap) * (gaussian_weight(ix) * gaussian_weight(iy));
            }
        }
        blurred *= 1.01797076;
    } else if (notifications_pass == 16.0) {
        // Same 25 reads as the old lens kernel, but paired adjacent texels
        // cover the fine glyph strokes densely. No separate framebuffer
        // pass, no mipmap, no crop-alpha/white halo inside the rounded pane.
        for (int iy = -2; iy <= 2; ++iy) {
            for (int ix = -2; ix <= 2; ++ix) {
                vec2 tap = p + vec2(control_dense_offset(ix), control_dense_offset(iy)) * scale_factor;
                blurred += lens_sample(tap) * control_dense_weight(ix) * control_dense_weight(iy);
            }
        }
        // The physical rounded-distance antialias coverage above is the
        // sole mask. Unlike the CSS/V41 filter crop, real glass does not
        // fade to unfiltered wallpaper for several px inside its rim.
    } else if (lens_css > 0.0) {
        // Blur the displaced image, not the source image. Each tap has its
        // own displacement, so joints between lens band and center soften.
        for (int iy = -2; iy <= 2; ++iy) {
            for (int ix = -2; ix <= 2; ++ix) {
                vec2 tap = p + dx * float(ix) + dy * float(iy);
                blurred += lens_sample(tap)
                    * (gaussian_weight(ix) * gaussian_weight(iy));
            }
        }
        // Normalize the truncated 5×5 kernel.
        blurred *= 1.01797076;
        coverage *= svg_crop_alpha(local, half_size, sigma);
    } else {
        // Keep the existing Battery and Wi-Fi path byte-for-byte.
        for (int iy = -3; iy <= 3; ++iy) {
            for (int ix = -3; ix <= 3; ++ix) {
                vec2 tap = p + dx * float(ix) + dy * float(iy);
                blurred += fetch_scene(tap) * (gaussian_weight(ix) * gaussian_weight(iy));
            }
        }
    }
    float luma = dot(blurred, vec3(0.213, 0.715, 0.072));
    vec3 adjusted = clamp(mix(vec3(luma), blurred, material.y) * material.z, 0.0, 1.0);
    if (notifications_pass == 9.0 || notifications_pass == 11.0
            || notifications_pass == 12.0 || notifications_pass == 13.0) {
        adjusted = vec3(file_menu_lift(adjusted.r), file_menu_lift(adjusted.g),
                        file_menu_lift(adjusted.b));
        adjusted *= 1.0 - file_menu_shade(dot(adjusted, vec3(.213, .715, .072)));
    }
    if (notifications_pass == 12.0 || notifications_pass == 13.0) {
        // Dark app-menu only: an inner one-CSS-pixel catch-light cut from the
        // same SDF as the pane. Use the existing blur result, so the rim
        // inherits the wall/window hue without another sample or GPU pass.
        float rim = min(coverage, clamp(0.5 + distance + scale_factor, 0.0, 1.0));
        if (rim > 0.0) {
            vec2 axis = abs(local) - (half_size - vec2(radius));
            float horizontal = smoothstep(-radius, radius, axis.y - axis.x);
            float direction = mix(0.62, mix(0.91, 1.0, step(0.0, local.y)), horizontal);
            vec3 sheen = (vec3(.028) + 0.29 * blurred) * direction;
            adjusted = clamp(adjusted + sheen * (rim / coverage), 0.0, 1.0);
        }
    }
    if (notifications_pass == 16.0) {
        // Released macOS 27 light desktop Control Center only. The rim is
        // sampled from the same displaced/blurred field as the pane:
        // colored wallpaper keeps its hue, and a white window makes a
        // bright catch-light. No synthetic white stroke or extra texture
        // sample/pass. Keep the catch-light within about one logical px,
        // instead of a broad luminous band on light window content.
        float depth = max(0.0, -distance / scale_factor);
        float t = (depth - .45) / .38;
        float peak = .16 * exp(-t * t);
        float feather = .035 * exp(-depth / 1.4);
        vec2 axis = abs(local) - (half_size - vec2(radius));
        float horizontal = smoothstep(-radius, radius, axis.y - axis.x);
        float directional = mix(.78, 1.0, horizontal);
        adjusted = clamp(adjusted + blurred * (peak + feather) * directional, 0.0, 1.0);
    }
    gl_FragColor = vec4(adjusted * coverage, coverage);
}
"#;

// Native desktop light CC uses an independent compact fragment program.
// These are the exact verified functions/expressions previously in FRAGMENT;
// separating them avoids llvmpipe JIT of unrelated menu/Dock/notification
// branches on first CC use. Legacy FRAGMENT still supplies the prior fallback.
const CC_NATIVE_FRAGMENT: &str = r#"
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
uniform vec2 panel_origin;
uniform vec2 panel_size;
uniform float scale_factor;
uniform float radius_css;
uniform vec3 material;
uniform float lens_css;
uniform float lens_band_css;
// 0: original popup; 1: legacy regional fallback; 2: lens card; 3: plain plate;
// 4 and 5: horizontal and masked vertical passes of continuous regional blur.
// 6 and 7: horizontal and lens-aware vertical passes for the banner only.
uniform float notifications_pass;
// Relative CSS x of the Dock menu's joined tip; negative means no tip.
uniform float dock_tail_css;

float rounded_distance(vec2 p, vec2 half_size, float radius) {
    vec2 q = abs(p) - half_size + vec2(radius);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

vec3 fetch_scene(vec2 p) {
    return texture2D(tex, clamp(p, vec2(0.5), field_size - vec2(0.5)) / texture_size).rgb;
}

vec2 mirror_tile(vec2 p) {
    // CSS backdrop blur mirrors at the border box, then the rounded clip
    // is applied to the filtered pixels. Never drink in neighboring tiles.
    vec2 q = abs(p - panel_origin);
    return panel_origin + clamp(q - 2.0 * max(q - panel_size, vec2(0.0)),
                                vec2(0.5), panel_size - vec2(0.5));
}

vec3 gaussian_input(vec2 p, bool mirror) {
    return fetch_scene(mirror ? mirror_tile(p) : p);
}

vec3 region_gaussian(vec2 p, vec2 axis, float sigma, bool mirror) {
    // Pair adjacent device-pixel taps into a single bilinear read. Unlike
    // the sparse popup sampler, every pixel within 3σ contributes, so the
    // underlying text cannot produce shifted replicas between cards.
    int extent = int(ceil(sigma * 3.0));
    float factor = -0.5 / (sigma * sigma);
    float total = 1.0;
    vec3 result = gaussian_input(p, mirror);
    for (int k = 0; k < 78; ++k) {
        int offset = 1 + k * 2;
        if (offset > extent) { break; }
        float a = float(offset);
        float b = a + 1.0;
        float wa = exp(factor * a * a);
        float wb = offset + 1 <= extent ? exp(factor * b * b) : 0.0;
        float w = wa + wb;
        vec2 t = axis * (a + wb / w);
        result += w * (gaussian_input(p - t, mirror) + gaussian_input(p + t, mirror));
        total += 2.0 * w;
    }
    return result / total;
}

// The whole-panel atmospheric field is separate from each refractive
// tile. The copied live scene is preblurred once in both directions.
// Coordinates are CSS pixels, top-down relative to the entire panel.
vec2 cc_relative(vec2 p) {
    return vec2(p.x - panel_origin.x,
                panel_origin.y + panel_size.y - p.y) / scale_factor;
}
float cc_sigmoid(float z) { return 1.0 / (1.0 + exp(-1.6 * z)); }
vec2 cc_atmosphere(vec2 q) {
    float h = panel_size.y / scale_factor;
#ifdef VEYRA_CC_DARK
    // Genuine released dark footage, approximately zoom-registered:
    // fit of exterior wallpaper attenuation ~.1197 (not native 1x).
    float dim = .120 * cc_sigmoid((q.x + 50.0) / 55.0)
        * cc_sigmoid((h + 58.0 - q.y) / 55.0)
        * cc_sigmoid((q.y + 42.0) / 38.0);
#else
    float dim = .124 * cc_sigmoid((q.x + 50.0) / 55.0)
        * cc_sigmoid((h + 58.0 - q.y) / 55.0)
        * cc_sigmoid((q.y + 42.0) / 38.0);
#endif
    // Fade to exactly zero at the bounded scene-copy edges. No panel box.
    dim *= smoothstep(-172.0, -145.0, q.x)
        * (1.0 - smoothstep(h + 137.0, h + 172.0, q.y));
    // Two independent releases resolve the left text progressively:
    // x945..960 effective mix ~.29, x960..973 ~.60 (old .62/.91).
    float diffusion = .93 * smoothstep(-48.0, 22.0, q.x)
        * smoothstep(-42.0, 5.0, q.y)
        * (1.0 - smoothstep(h + 10.0, h + 65.0, q.y));
    // Dock geometry comes from the actual tray in this frame. The
    // atmospheric field ends before it, with a smooth 24px feather.
    float dock_fade = dock_tail_css >= 0.0
        ? 1.0 - smoothstep(dock_tail_css - 24.0, dock_tail_css, q.y) : 1.0;
    // Native panel top is y33; leave the transparent 25px top bar
    // and everything above it bit-identical.
    return vec2(dim, diffusion) * dock_fade * smoothstep(-8.0, 0.0, q.y);
}
vec2 cc_normal(vec2 p, vec2 half_size, float r) {
    // Analytic gradient of the rounded rectangle, not a byte-quantized
    // displacement map. Corners retain continuous normal at any DPI.
    vec2 q = abs(p) - half_size + vec2(r);
    vec2 outside = max(q, vec2(0.0));
    float n = length(outside);
    if (n > .0001) { return outside / n * sign(p); }
    return (q.x > q.y ? vec2(sign(p.x), 0.0) : vec2(0.0, sign(p.y)));
}
vec3 cc_thick_glass(vec2 p, vec2 local, vec2 half_size, float radius, float distance) {
    float depth = max(0.0, -distance / scale_factor);
    vec2 normal = cc_normal(local, half_size, radius);
    // A folded inward edge samples farther into the actual backdrop at
    // the silhouette, decaying through a 13px bevel. Contrast this with
    // V41's shallow 7px sinusoidal map, zero at the rim. Blur BEFORE
    // refraction so the fold cannot be averaged away or repeat text.
    // Two released, matched backgrounds (Bridge and Stage inspector) fit
    // a stronger outer fold with a steep falloff; the center remains
    // unshifted. No CPU/screenshot lookup or quantized displacement map.
    float shift = lens_css * pow(max(0.0, 1.0 - depth / lens_band_css), 1.8);
    vec2 warp = -normal * shift * scale_factor;
    vec3 c = fetch_scene(p + warp);
    if (shift > .6) {
        // Weak spectral split, at most 1.35 CSS px at the outermost fold.
        c.r = fetch_scene(p + warp * 1.028).r;
        c.b = fetch_scene(p + warp * .972).b;
    }
    float l = dot(c, vec3(.213, .715, .072));
#ifdef VEYRA_CC_DARK
    // Released Oct23 dark recording with approximate editor-zoom
    // registration: core fit on 10,949 masked smooth pixels y=.06857+
    // .60187*l, chroma gain .915 (rounded to .94 for compression/scale).
    // This is a separate dark fit, NOT the light curve or private Apple
    // shader. Bright wallpaper attenuates, near-black details lift.
    vec3 adjusted = vec3(.06857 + .60187 * l) + (c - vec3(l)) * .94;
    float outer_t = (depth - .45) / .55;
    float inner_t = (depth - 1.45) / .95;
    float side_face = .025 * exp(-outer_t * outer_t)
        - .060 * exp(-inner_t * inner_t) + .004 * exp(-depth / 5.0);
    float facing = smoothstep(.22, .87, abs(normal.y));
    // Browser-scale fitted residual from the authentic dark sample:
    // horizontal ~53 levels near rim, ~17.5 at1.3–2.5px, ~8.8 at2.5–4px;
    // lateral near zero. Strong, narrow reflected light, no white ring.
    float dark_t = (depth - .5) / .85;
    float dark_strength = mix(.52, 1.0, smoothstep(.13, .36, l));
    float highlight = (.17 * exp(-dark_t * dark_t)
        + .095 * exp(-depth / 2.8) * (1.0 - smoothstep(6.0, 9.0, depth)))
        * dark_strength;
    vec3 reflection = vec3(1.0) + (c - vec3(l)) * .65;
    adjusted = clamp(adjusted + mix(c * side_face * .60,
        reflection * highlight, facing), 0.0, 1.0);
    // Native dark shell uses a modest fallback coat, not its former 49%
    // matte black fill. Compensate it for the fitted final composite.
    float coat = .16 * clamp(depth / 1.2, 0.0, 1.0);
    return clamp((adjusted - vec3(22.0, 26.0, 35.0) / 255.0 * coat)
        / (1.0 - coat), 0.0, 1.0);
#else
    // Nonlinear tone transfer measured against the same closed/open scene:
    // white255 -> ~176, dark details lift; saturated red/blue survive.
    vec3 adjusted = vec3(.095 + .662 * l - .064 * l * l)
        + (c - vec3(l)) * (1.078 + .008 * l);
    float e1 = exp(-depth / 1.8);
    float e5 = exp(-depth / 5.0);
    float t = (depth - .5) / .65;
    float peak = .159 * exp(-t * t);
    // Signed direction-dependent bevel. Both real releases have narrow
    // bright top/bottom peaks, while the left/right face is darker than
    // its body (e.g. neutral 176 -> 162 at 1.5px inward). A uniform white
    // ring was the dominant remaining error on the capsules and circles.
    // Blend analytically by the local SDF normal for continuous corners.
    float horizontal_face = peak + .115 * e1 + .016 * e5
        + (.003 * e1 - .009 * e5) * normal.y;
    float outer_t = (depth - .45) / .55;
    float inner_t = (depth - 1.45) / .95;
    float side_face = .025 * exp(-outer_t * outer_t)
        - .060 * exp(-inner_t * inner_t) + .004 * e5;
    float facing = smoothstep(.22, .87, abs(normal.y));
    float edge = mix(side_face, horizontal_face, facing);
    adjusted = clamp(adjusted + c * edge, 0.0, 1.0);
    // Released same-scene colored flat rim, distinct from the existing
    // white/neutral catchlight: source sky and orange bridge retain their
    // hue but gain a short reflected highlight (top 0–7 logical px).
    // Fit on independently matched native media/display top/bottom and
    // textured sound bottom strips. Not a constant white perimeter.
    float plate = max(smoothstep(2.8, 3.8, half_size.x / half_size.y),
                      smoothstep(95.0, 115.0, 2.0 * half_size.y / scale_factor));
    float horizontal = smoothstep(.60, .96, abs(normal.y));
    float chroma = max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
    if (horizontal > 0.0 && chroma > .11 && depth < 8.0) {
        float gate = horizontal * smoothstep(.11, .24, chroma)
            * (1.0 - smoothstep(.75, .97, l));
        // Reduce the reflection on sharply changing source textures, e.g.
        // rocks at the bottom of Sound. No extra read on neutral or core.
        vec3 variation = abs(fetch_scene(p + warp * .75) - c);
        float stable = 1.0 - smoothstep(.04, .16,
            max(variation.r, max(variation.g, variation.b)));
        float t2 = (depth - .5) / .7;
        float specular = .15 * exp(-t2 * t2) * (.72 + .28 * stable);
        float rolloff = .075 * exp(-depth / 3.0)
            * (1.0 - smoothstep(5.0, 8.0, depth)) * (.28 + .72 * stable);
        float top = smoothstep(-.2, .2, normal.y);
        // Large flat plates support the strong measured upper reflection;
        // small curved controls retain a weaker specular response. The
        // bottom correction was too broad on the previous fit.
        float direction = mix(mix(.30, .40, top), mix(.72, 1.0, top), plate);
        // Reflection towards white apportions energy according to sampled
        // local color; blue sky gets warm reflection and orange retains
        // saturated warm base. Equal luma normalization fits both regions.
        vec3 reflected = vec3(1.0) - .85 * c;
        reflected /= max(dot(reflected, vec3(.213, .715, .072)), .1);
        adjusted = clamp(adjusted + reflected * gate * (specular + rolloff)
            * direction, 0.0, 1.0);
    }
    // The shell retains its very thin 6% fallback coat + contact shadow.
    // Compensate that shared coat here so the FINAL composite (not an
    // isolated pass) matches the fitted tone and local colors.
    float coat = .06 * clamp(depth / 1.2, 0.0, 1.0);
    return clamp((adjusted - vec3(25.0, 29.0, 37.0) / 255.0 * coat)
        / (1.0 - coat), 0.0, 1.0);
#endif
}

// A dark, scene-adaptive contact contour confined to the lateral bevel.
// Direct comparison of both releases shows essentially no exterior shadow
// on white, but about .15 opacity in the first colored/dark side pixel.
// The shell's former uniform dark contact penumbra is no longer needed.
float cc_side_contact(vec2 p, vec2 local, vec2 half_size, float radius, float distance) {
    float d = max(0.0, distance / scale_factor);
    if (d >= 1.8) { return 0.0; }
    vec2 normal = cc_normal(local, half_size, radius);
    float side = 1.0 - smoothstep(.35, .82, abs(normal.y));
    if (side <= .001) { return 0.0; }
    vec3 sample_color = fetch_scene(p);
    float luma = dot(sample_color, vec3(.213, .715, .072));
    float density = .010 + .235 * (1.0 - smoothstep(.42, .84, luma));
    float t = d / .68;
    return side * density * exp(-t * t) * (1.0 - smoothstep(1.0, 1.8, d));
}

void main() {
    vec2 p = v_coords * texture_size;
    if (notifications_pass == 17.0 || notifications_pass == 18.0) {
        // Paired adjacent physical texels, one shared horizontal/vertical
        // pass. Skip the far feather where only attenuation is visible.
        vec2 q = cc_relative(p);
        float h = panel_size.y / scale_factor;
        float margin = material.x * 3.0 + 1.0;
        bool needed = q.x > -48.0 - margin && q.y > -42.0 - margin
            && q.y < h + 65.0 + margin;
        vec2 axis = notifications_pass == 17.0 ? vec2(1.0, 0.0) : vec2(0.0, 1.0);
        vec3 c = needed ? region_gaussian(p, axis, material.x * scale_factor, false)
                        : fetch_scene(p);
        gl_FragColor = vec4(c, 1.0);
        return;
    }
    if (notifications_pass == 19.0) {
        vec2 atmosphere = cc_atmosphere(cc_relative(p));
        // Premultiplied blend over the untouched live framebuffer:
        // (1-dim) * mix(real_backdrop, preblur, diffusion).
        float a = 1.0 - (1.0 - atmosphere.x) * (1.0 - atmosphere.y);
        gl_FragColor = vec4(fetch_scene(p) * (1.0 - atmosphere.x) * atmosphere.y * alpha,
                            a * alpha);
        return;
    }
    vec2 half_size = panel_size * 0.5;
    vec2 center = panel_origin + half_size;
    float radius = min(radius_css * scale_factor, min(half_size.x, half_size.y));
    vec2 local = p - center;
    float distance = rounded_distance(local, half_size, radius);
    if (notifications_pass == 20.0) {
        float mask = clamp(0.5 - distance, 0.0, 1.0);
        float coverage = mask * alpha;
        float contact = 0.0;
        if (mask < 1.0) {
            contact = (1.0 - mask) * alpha * cc_side_contact(p, local, half_size, radius, distance);
        }
        if (coverage <= 0.0 && contact <= 0.0) { discard; }
        vec3 c = coverage > 0.0 ? cc_thick_glass(p, local, half_size, radius, distance)
                               : vec3(0.0);
        gl_FragColor = vec4(c * coverage, coverage + contact);
        return;
    }
    discard;
}
"#;

#[derive(Clone, Copy)]
struct Sample {
    copy: Rectangle<i32, Buffer>,
    source: Rectangle<i32, Buffer>,
    target: Rectangle<i32, Physical>,
    scale: f32,
}

impl Sample {
    fn new(
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
        kind: StatusPopup,
    ) -> Option<Self> {
        // Control tiles need at most 7.14px of displacement plus 9.84px
        // for the furthest blur tap. Most other popups need a wider margin.
        let logical_pad = match kind {
            StatusPopup::Control => 19.,
            StatusPopup::Spotlight => 38.,
            StatusPopup::Notifications | StatusPopup::NotificationBanner => 36.,
            StatusPopup::AppMenu(_) => 64.,
            _ => 88.,
        };
        let extended = kind == StatusPopup::Notifications;
        Self::new_region(output, bounds, scale, logical_pad, extended)
    }

    fn new_region(
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
        logical_pad: f64,
        extended: bool,
    ) -> Option<Self> {
        if !(0.5..=4.).contains(&scale) || bounds.width == 0 || bounds.height == 0 {
            return None;
        }
        // Same logical-to-physical rounding as UploadedLayer::draw. Round
        // position and size separately, not their sum.
        let position: Point<i32, Logical> = (bounds.x, bounds.y).into();
        let size: Size<i32, Logical> = (
            i32::try_from(bounds.width).ok()?,
            i32::try_from(bounds.height).ok()?,
        )
            .into();
        let position: Point<i32, Physical> = position.to_physical_precise_round(scale);
        let size: Size<i32, Physical> = size.to_physical_precise_round(scale);
        if position.x < 0
            || position.y < 0
            || size.w <= 0
            || size.h <= 0
            || position.x.checked_add(size.w)? > output.w
            || position.y.checked_add(size.h)? > output.h
        {
            return None;
        }
        let pad = (logical_pad * scale).ceil() as i32;
        let left = (position.x - pad).max(0);
        let top = (position.y - pad).max(0);
        let right = (position.x + size.w).saturating_add(pad).min(output.w);
        let bottom = (position.y + size.h).saturating_add(pad).min(output.h);
        let w = right - left;
        let h = bottom - top;
        let (limit_h, limit_pixels) = if extended {
            (4320, 4_000_000)
        } else {
            (1024, 1_250_000)
        };
        if w > 2048 || h > limit_h || w.checked_mul(h)? > limit_pixels {
            return None;
        }
        let origin = (position.x - left, bottom - position.y - size.h);
        Some(Self {
            copy: Rectangle::new((left, output.h - bottom).into(), (w, h).into()),
            source: Rectangle::new(origin.into(), (size.w, size.h).into()),
            target: Rectangle::new(position, size),
            scale: scale as f32,
        })
    }
}

#[derive(Clone, Copy)]
struct GlassPatch {
    target: Rectangle<i32, Physical>,
    source: Rectangle<i32, Buffer>,
    radius: f32,
    origin: (f32, f32),
    size: (f32, f32),
    material: (f32, f32, f32),
    lens: f32,
    lens_band: f32,
    notifications_pass: f32,
    dock_tail_css: f32,
}

impl Sample {
    fn dock_context(
        self,
        body: ControlGlassTile,
        tail_x: Option<f32>,
        dark: bool,
    ) -> Option<GlassPatch> {
        let tail = tail_x.map(|x| x - body.x);
        if tail.is_some_and(|x| !x.is_finite() || !(0. ..=body.width).contains(&x)) {
            return None;
        }
        let nub = if tail.is_some() {
            veyra_shell::DOCK_MENU_TAIL_HEIGHT as f32
        } else {
            0.
        };
        let mut patch = self.tile(
            ControlGlassTile {
                height: body.height + nub,
                ..body
            },
            dark,
        )?;
        // The blit source and target include the joined tip, but the shader
        // needs the original body extent in its bottom-up sample coordinates.
        patch.origin.1 += nub * self.scale;
        patch.size.1 -= nub * self.scale;
        patch.dock_tail_css = tail.unwrap_or(-1.);
        patch.material = dock_menu_optics(dark);
        patch.lens = 0.;
        patch.notifications_pass = 14.;
        Some(patch)
    }

    fn tile(self, bounds: ControlGlassTile, dark: bool) -> Option<GlassPatch> {
        self.tile_with_clip(bounds, dark, false)
    }

    fn tile_with_clip(
        self,
        bounds: ControlGlassTile,
        dark: bool,
        clip: bool,
    ) -> Option<GlassPatch> {
        let scale = self.scale;
        let x = bounds.x * scale;
        let y = bounds.y * scale;
        let w = bounds.width * scale;
        let h = bounds.height * scale;
        if ![x, y, w, h, bounds.radius].into_iter().all(f32::is_finite) || w <= 0. || h <= 0. {
            return None;
        }
        // The integer blit covers all pixels of the exact fractional mask.
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let target = Rectangle::new(
            (x0, y0).into(),
            ((x + w).ceil() as i32 - x0, (y + h).ceil() as i32 - y0).into(),
        );
        let copy_top =
            self.target.loc.y + self.source.loc.y + self.source.size.h - self.copy.size.h;
        let copy_bottom = copy_top + self.copy.size.h;
        let target = if clip {
            // Clip the blit, not panel_origin or panel_size: the visible
            // slice is still part of the same moving rounded glass plate.
            target.intersection(Rectangle::new(
                (self.copy.loc.x, copy_top).into(),
                (self.copy.size.w, self.copy.size.h).into(),
            ))?
        } else {
            target
        };
        let local_x = target.loc.x - self.copy.loc.x;
        let local_y = copy_bottom - target.loc.y - target.size.h;
        if local_x < 0
            || local_y < 0
            || local_x + target.size.w > self.copy.size.w
            || local_y + target.size.h > self.copy.size.h
        {
            return None;
        }
        let circular =
            (bounds.width - bounds.height).abs() <= 1. && bounds.radius >= bounds.height * 0.45;
        let brightness = match (dark, circular) {
            (false, false) => 0.73,
            (false, true) => 0.76,
            (true, false) => 0.77,
            (true, true) => 0.895,
        };
        Some(GlassPatch {
            target,
            source: Rectangle::new(
                (local_x, local_y).into(),
                (target.size.w, target.size.h).into(),
            ),
            radius: bounds.radius,
            origin: (x - self.copy.loc.x as f32, copy_bottom as f32 - (y + h)),
            size: (w, h),
            material: (if dark { 2.5 } else { 2.25 }, 1.14, brightness),
            lens: 15.3 * 119. / 255.,
            lens_band: 0.,
            notifications_pass: 0.,
            dock_tail_css: -1.,
        })
    }
}

fn native_control_tiles(tiles: &[ControlGlassTile]) -> bool {
    // Exact measured desktop geometry only. Compact V41 and other popups
    // keep their legacy material; native dark has its own source fit.
    tiles.len() == 11
        && tiles
            .iter()
            .any(|t| (t.width - 293.).abs() < 0.1 && (t.height - 64.).abs() < 0.1)
}
fn control_optics(mut patch: GlassPatch, native_light: bool) -> GlassPatch {
    if native_light {
        // Observed white-window tile/gap ratio 176/223≈.789; paired
        // with ~6% native shell tint over a .82 live sample.
        // The controlled screenshot core measured 195/250≈.781
        // already close to .79. Its bright near-edge ROI was caused by
        // crop-alpha bleed, not the core tint. The dense paired kernel's
        // effective logical standard deviation is ~2.23.
        patch.material.0 = 2.23;
        patch.material.2 = 0.82;
        patch.notifications_pass = 16.;
    }
    patch
}

fn control_native_optics(mut patch: GlassPatch, dark: bool) -> GlassPatch {
    patch.material.0 = CC_NATIVE_SIGMA;
    patch.lens = CC_NATIVE_SHIFT;
    patch.lens_band = CC_NATIVE_BAND;
    // Native tags select separately compiled theme variants; preserve
    // all previous light values and all legacy shader uniforms.
    if dark {
        patch.material.2 = -1.;
    }
    patch.notifications_pass = 20.;
    patch
}

impl Sample {
    fn native_control_tile(self, bounds: ControlGlassTile, dark: bool) -> Option<GlassPatch> {
        let mut patch = self.tile(bounds, dark)?;
        let pad = (2. * self.scale).ceil() as i32;
        let copy_top =
            self.target.loc.y + self.source.loc.y + self.source.size.h - self.copy.size.h;
        let copy_bottom = copy_top + self.copy.size.h;
        let expanded = Rectangle::new(
            (patch.target.loc.x - pad, patch.target.loc.y - pad).into(),
            (patch.target.size.w + 2 * pad, patch.target.size.h + 2 * pad).into(),
        )
        .intersection(Rectangle::new(
            (self.copy.loc.x, copy_top).into(),
            (self.copy.size.w, self.copy.size.h).into(),
        ))?;
        patch.target = expanded;
        patch.source = Rectangle::new(
            (
                expanded.loc.x - self.copy.loc.x,
                copy_bottom - expanded.loc.y - expanded.size.h,
            )
                .into(),
            (expanded.size.w, expanded.size.h).into(),
        );
        // The SDF is still the actual tile rectangle, NOT the padded blit.
        Some(control_native_optics(patch, dark))
    }

    fn native_control(
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
        safe_bottom: f32,
    ) -> Option<Self> {
        // Wider soft field than V41's 19px lens margin; 2× desktop fits the
        // bounded allocation, oversized surfaces keep the previous material.
        let mut sample = Self::new_region(output, bounds, scale, CC_NATIVE_PAD, true)?;
        // Exclude even underlying Dock glass from the preblur sample. The
        // actual tray animates; this is its currently presented top minus
        // safety inset, not a guessed screen-height proportion.
        if !safe_bottom.is_finite() {
            return None;
        }
        let safe_bottom = (f64::from(safe_bottom) * scale).floor() as i32;
        let panel_bottom = sample.target.loc.y.checked_add(sample.target.size.h)?;
        if safe_bottom < panel_bottom {
            return None;
        }
        let old_bottom = output.h.checked_sub(sample.copy.loc.y)?;
        let cut = old_bottom.saturating_sub(safe_bottom).max(0);
        sample.copy.loc.y = sample.copy.loc.y.checked_add(cut)?;
        sample.copy.size.h = sample.copy.size.h.checked_sub(cut)?;
        sample.source.loc.y = sample.source.loc.y.checked_sub(cut)?;
        (sample.copy.size.w.checked_mul(sample.copy.size.h)? <= CC_NATIVE_MAX_PIXELS)
            .then_some(sample)
    }

    fn control_atmosphere(self, safe_bottom: f32, dark: bool) -> GlassPatch {
        let copy_top =
            self.target.loc.y + self.source.loc.y + self.source.size.h - self.copy.size.h;
        GlassPatch {
            target: Rectangle::new(
                (self.copy.loc.x, copy_top).into(),
                (self.copy.size.w, self.copy.size.h).into(),
            ),
            source: Rectangle::from_size(self.copy.size),
            radius: 0.,
            origin: (self.source.loc.x as f32, self.source.loc.y as f32),
            size: (self.target.size.w as f32, self.target.size.h as f32),
            material: (CC_NATIVE_SIGMA, 1., if dark { -1. } else { 1. }),
            lens: 0.,
            lens_band: 0.,
            notifications_pass: 19.,
            // This tag reuses the otherwise unused dock-tail uniform for
            // the logical atmosphere cutoff relative to panel top.
            dock_tail_css: safe_bottom,
        }
    }
}

fn spotlight_backdrop(dark: bool) -> (f32, f32, f32) {
    if dark {
        (5.5, 1.12, 0.89)
    } else {
        (5., 1.12, 1.035)
    }
}

pub(crate) struct PopupGlass {
    program: GlesTexProgram,
    control_program: Option<GlesTexProgram>,
    control_program_failed: bool,
    control_dark_program: Option<GlesTexProgram>,
    control_dark_program_failed: bool,
    texture: Option<GlesTexture>,
    regional_intermediate: Option<GlesTexture>,
    reported_regional_gaussian: Cell<bool>,
    sample: Option<Sample>,
    control_sample: Option<Sample>,
    control_safe_bottom: f32,
    control_texture: Option<GlesTexture>,
    control_intermediate: Option<GlesTexture>,
    dock_context_sample: Option<Sample>,
    dock_context_texture: Option<GlesTexture>,
    dock_context_intermediate: Option<GlesTexture>,
}

fn popup_uniforms() -> [UniformName<'static>; 11] {
    [
        UniformName::new("field_size", UniformType::_2f),
        UniformName::new("texture_size", UniformType::_2f),
        UniformName::new("panel_origin", UniformType::_2f),
        UniformName::new("panel_size", UniformType::_2f),
        UniformName::new("scale_factor", UniformType::_1f),
        UniformName::new("radius_css", UniformType::_1f),
        UniformName::new("material", UniformType::_3f),
        UniformName::new("lens_css", UniformType::_1f),
        UniformName::new("lens_band_css", UniformType::_1f),
        UniformName::new("notifications_pass", UniformType::_1f),
        UniformName::new("dock_tail_css", UniformType::_1f),
    ]
}

impl PopupGlass {
    pub fn new(renderer: &mut GlesRenderer) -> Result<Self, GlesError> {
        Ok(Self {
            program: renderer.compile_custom_texture_shader(FRAGMENT, &popup_uniforms())?,
            control_program: None,
            control_program_failed: false,
            control_dark_program: None,
            control_dark_program_failed: false,
            texture: None,
            regional_intermediate: None,
            reported_regional_gaussian: Cell::new(false),
            sample: None,
            control_sample: None,
            control_safe_bottom: -1.,
            control_texture: None,
            control_intermediate: None,
            dock_context_sample: None,
            dock_context_texture: None,
            dock_context_intermediate: None,
        })
    }

    pub fn prepare(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
        kind: StatusPopup,
    ) -> Result<bool, GlesError> {
        self.sample = None;
        let Some(sample) = Sample::new(output, bounds, scale, kind) else {
            return Ok(false);
        };
        let needs_intermediate = matches!(
            kind,
            StatusPopup::Notifications | StatusPopup::NotificationBanner | StatusPopup::AppMenu(_)
        );
        Self::prepare_storage(
            renderer,
            sample,
            &mut self.texture,
            needs_intermediate.then_some(&mut self.regional_intermediate),
        )?;
        self.sample = Some(sample);
        Ok(true)
    }

    pub fn prepare_control(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
        native_theme: Option<bool>,
        safe_bottom: f32,
    ) -> Result<bool, GlesError> {
        self.control_sample = None;
        self.sample = None;
        if let Some(dark) = native_theme
            && let Some(sample) = Sample::native_control(output, bounds, scale, safe_bottom)
            && self.ensure_control_program(renderer, dark)
            && Self::prepare_storage(
                renderer,
                sample,
                &mut self.control_texture,
                Some(&mut self.control_intermediate),
            )
            .is_ok()
            && self.control_intermediate.is_some()
        {
            self.control_sample = Some(sample);
            self.control_safe_bottom = if safe_bottom.is_finite() {
                (safe_bottom - bounds.y as f32).max(0.)
            } else {
                bounds.height as f32
            };
            return Ok(true);
        }
        self.clear_control();
        self.prepare(renderer, output, bounds, scale, StatusPopup::Control)
    }

    fn ensure_control_program(&mut self, renderer: &mut GlesRenderer, dark: bool) -> bool {
        // Each native theme compiles lazily on first real use, sharing exact
        // geometry/warp/common code but independently specialized tone and
        // reflection. No startup warm-up or idle draw. The preprocessor
        // excludes dark arithmetic from the verified light shader.
        let (program, failed) = if dark {
            (
                &mut self.control_dark_program,
                &mut self.control_dark_program_failed,
            )
        } else {
            (&mut self.control_program, &mut self.control_program_failed)
        };
        if program.is_none() && !*failed {
            let result = if dark {
                renderer.compile_custom_texture_shader(
                    format!("#define VEYRA_CC_DARK\n{CC_NATIVE_FRAGMENT}"),
                    &popup_uniforms(),
                )
            } else {
                renderer.compile_custom_texture_shader(CC_NATIVE_FRAGMENT, &popup_uniforms())
            };
            match result {
                Ok(compiled) => *program = Some(compiled),
                Err(err) => {
                    *failed = true;
                    eprintln!("Native Control Center theme program unavailable: {err}");
                }
            }
        }
        program.is_some()
    }

    pub fn clear_control(&mut self) {
        self.control_sample = None;
        self.control_safe_bottom = -1.;
        self.control_texture = None;
        self.control_intermediate = None;
    }

    pub fn prepare_dock_context(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
    ) -> Result<bool, GlesError> {
        self.dock_context_sample = None;
        // Cover the larger theme's 3σ footprint plus two logical pixels
        // for texel interpolation, within the bounded popup texture limits.
        let pad = f64::from(DOCK_DARK_SIGMA) * 3. + 2.;
        let Some(sample) = Sample::new_region(output, bounds, scale, pad, false) else {
            return Ok(false);
        };
        // A banner can share the frame with this menu. Give the menu its
        // own bounded scratch while open, otherwise the different sample
        // aspect ratios can evict each other's texture on every frame.
        Self::prepare_storage(
            renderer,
            sample,
            &mut self.dock_context_texture,
            Some(&mut self.dock_context_intermediate),
        )?;
        self.dock_context_sample = Some(sample);
        Ok(true)
    }

    /// The switcher's release reference retains fine text shapes under the
    /// glass; its blur fit is much smaller than the menu material's sigma.
    /// The same bounded scene copy/separable pass is reused, on the switcher's
    /// own PopupGlass instance, so opening it cannot evict menu scratch.
    pub fn prepare_switcher_context(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
    ) -> Result<bool, GlesError> {
        self.dock_context_sample = None;
        let Some(sample) = Sample::new_region(output, bounds, scale, 9., false) else {
            return Ok(false);
        };
        Self::prepare_storage(
            renderer,
            sample,
            &mut self.dock_context_texture,
            Some(&mut self.dock_context_intermediate),
        )?;
        self.dock_context_sample = Some(sample);
        Ok(true)
    }

    /// The power dialog owns a separate PopupGlass instance; reuse its bounded
    /// context scratch while open, with no allocations in the frame draw.
    pub fn prepare_power_dialog(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        bounds: Rect,
        scale: f64,
    ) -> Result<bool, GlesError> {
        self.dock_context_sample = None;
        let pad = f64::from(POWER_DIALOG_SIGMA) * 3. + 2.;
        let Some(sample) = Sample::new_region(output, bounds, scale, pad, false) else {
            return Ok(false);
        };
        Self::prepare_storage(
            renderer,
            sample,
            &mut self.dock_context_texture,
            Some(&mut self.dock_context_intermediate),
        )?;
        // Require both passes: never substitute the legacy sparse/tiling
        // shader for the modal and then mark it as a successful live material.
        if self.dock_context_intermediate.is_none() {
            return Ok(false);
        }
        self.dock_context_sample = Some(sample);
        Ok(true)
    }

    /// Called only after the desktop scrim and before foreground art. Copies
    /// no more than the padded dialog rectangle; the vertical pass applies
    /// its exact rounded shell mask rather than a rectangular blurred panel.
    pub fn draw_power_dialog(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        body: ControlGlassTile,
        opacity: f32,
    ) -> bool {
        let (Some(sample), Some(texture), Some(intermediate)) = (
            self.dock_context_sample,
            self.dock_context_texture.as_ref(),
            self.dock_context_intermediate.as_ref(),
        ) else {
            return false;
        };
        let Some(mut patch) = sample.tile(body, false) else {
            return false;
        };
        patch.material = (POWER_DIALOG_SIGMA, 1., 1.);
        patch.lens = 0.;
        patch.lens_band = 0.;
        patch.notifications_pass = 21.;
        if !self.copy_scene(frame, sample, texture)
            || !self.blur_region_horizontally(
                frame,
                sample,
                texture,
                intermediate,
                POWER_DIALOG_SIGMA,
                None,
            )
        {
            return false;
        }
        self.draw_patch_with_opacity(frame, sample, intermediate, patch, opacity)
    }

    pub fn clear_dock_context(&mut self) {
        self.dock_context_sample = None;
        self.dock_context_texture = None;
        self.dock_context_intermediate = None;
    }

    fn prepare_storage(
        renderer: &mut GlesRenderer,
        sample: Sample,
        texture: &mut Option<GlesTexture>,
        intermediate: Option<&mut Option<GlesTexture>>,
    ) -> Result<(), GlesError> {
        let needed = sample.copy.size;
        if texture.as_ref().is_none_or(|texture| {
            let old = texture.size();
            old.w < needed.w || old.h < needed.h
        }) {
            *texture = Some(renderer.create_buffer(Fourcc::Abgr8888, needed)?);
        }
        if let Some(intermediate) = intermediate.filter(|buffer| {
            buffer.as_ref().is_none_or(|texture| {
                let old = texture.size();
                old.w < needed.w || old.h < needed.h
            })
        }) {
            // The current shader remains a fallback on drivers which cannot
            // allocate or render to this optional intermediate.
            *intermediate = renderer.create_buffer(Fourcc::Abgr8888, needed).ok();
        }
        Ok(())
    }

    // Prepare one common scene snapshot for both panels. The submenu can
    // draw later without reading parent glyphs, hover paint or shadow.
    pub fn begin_dock_context<'a>(
        &'a self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
    ) -> Option<DockContextBackdrop<'a>> {
        self.begin_context(frame, dark, dock_menu_optics(dark))
    }

    /// Independent switcher material. The measured light capture's fit is
    /// sigma about 2.2 logical pixels; dark remains an explicit approximation.
    pub fn begin_switcher_context<'a>(
        &'a self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
    ) -> Option<DockContextBackdrop<'a>> {
        self.begin_context(frame, dark, (2.2, if dark { 1.08 } else { 1.16 }, 1.0))
    }

    fn begin_context<'a>(
        &'a self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
        material: (f32, f32, f32),
    ) -> Option<DockContextBackdrop<'a>> {
        let sample = self.dock_context_sample?;
        let texture = self.dock_context_texture.as_ref()?;
        if !self.copy_scene(frame, sample, texture) {
            return None;
        }
        let sigma = material.0;
        let blurred = self
            .dock_context_intermediate
            .as_ref()
            .filter(|intermediate| {
                self.blur_region_horizontally(frame, sample, texture, intermediate, sigma, None)
            });
        Some(DockContextBackdrop {
            glass: self,
            sample,
            texture: blurred.unwrap_or(texture),
            horizontal: blurred.is_some(),
            dark,
            material,
        })
    }

    pub fn draw(&self, frame: &mut GlesFrame<'_, '_>, dark: bool) -> bool {
        self.draw_simple(
            frame,
            status_popup_radius(dark),
            status_popup_backdrop(dark),
        )
    }

    pub fn draw_arrange(&self, frame: &mut GlesFrame<'_, '_>, dark: bool) -> bool {
        // Same bounded background capture and blur as shell panels, with
        // the real arrangement card's 13px rounded rectangle.
        self.draw_simple(
            frame,
            13.,
            if dark { (8., 0.9, 1.05) } else { (8., 1., 1.) },
        )
    }

    fn draw_simple(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        radius: f32,
        material: (f32, f32, f32),
    ) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        self.copy_scene(frame, sample, texture)
            && self.draw_patch(
                frame,
                sample,
                texture,
                GlassPatch {
                    target: sample.target,
                    source: sample.source,
                    radius,
                    origin: (sample.source.loc.x as f32, sample.source.loc.y as f32),
                    size: (sample.source.size.w as f32, sample.source.size.h as f32),
                    material,
                    lens: 0.,
                    lens_band: 0.,
                    notifications_pass: 0.,
                    dock_tail_css: -1.,
                },
            )
    }

    pub fn draw_app_menu(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
        adaptive_rim: bool,
        tile: ControlGlassTile,
    ) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        let Some(mut patch) = sample.tile(tile, false) else {
            return false;
        };
        if !self.copy_scene(frame, sample, texture) {
            return false;
        }
        patch.material = if dark {
            (15., 1.08, 1.)
        } else {
            (21., 1.28, 1.)
        };
        patch.lens = 0.;
        if let Some(intermediate) = self.regional_intermediate.as_ref().filter(|intermediate| {
            self.blur_region_horizontally(
                frame,
                sample,
                texture,
                intermediate,
                patch.material.0,
                Some(patch),
            )
        }) {
            patch.notifications_pass = match (dark, adaptive_rim) {
                (true, true) => 12.,
                (true, false) => 9.,
                (false, _) => 8.,
            };
            self.draw_patch(frame, sample, intermediate, patch)
        } else {
            patch.notifications_pass = match (dark, adaptive_rim) {
                (true, true) => 13.,
                (true, false) => 11.,
                (false, _) => 10.,
            };
            self.draw_patch(frame, sample, texture, patch)
        }
    }

    pub fn draw_control(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
        tiles: &[ControlGlassTile],
    ) -> bool {
        if tiles.is_empty() {
            return false;
        }
        let native_desktop = native_control_tiles(tiles);
        let native_light = native_desktop && !dark;
        if native_desktop
            && let (Some(sample), Some(texture), Some(intermediate)) = (
                self.control_sample,
                self.control_texture.as_ref(),
                self.control_intermediate.as_ref(),
            )
        {
            if !self.copy_scene(frame, sample, texture) {
                return false;
            }
            let panel = sample.control_atmosphere(self.control_safe_bottom, dark);
            // Ping-pong one shared scene copy. The actual framebuffer stays
            // untouched until both passes succeed; no tiles/labels feedback.
            let preblurred = self.blur_region_pass(
                frame,
                sample,
                texture,
                intermediate,
                CC_NATIVE_SIGMA,
                Some(panel),
                17.,
            ) && self.blur_region_pass(
                frame,
                sample,
                intermediate,
                texture,
                CC_NATIVE_SIGMA,
                Some(panel),
                18.,
            );
            if preblurred {
                let mut drew = self.draw_patch(frame, sample, texture, panel);
                for &rect in tiles {
                    if let Some(patch) = sample.native_control_tile(rect, dark) {
                        drew |= self.draw_patch(frame, sample, texture, patch);
                    }
                }
                return drew;
            }
            // Optional FBO path failed. Recopy raw live scene, because the
            // second pass may have partially overwritten the source.
            if !self.copy_scene(frame, sample, texture) {
                return false;
            }
            return self.draw_control_legacy(frame, sample, texture, dark, tiles, native_light);
        }
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        if !self.copy_scene(frame, sample, texture) {
            return false;
        }
        self.draw_control_legacy(frame, sample, texture, dark, tiles, native_light)
    }

    fn draw_control_legacy(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        texture: &GlesTexture,
        dark: bool,
        tiles: &[ControlGlassTile],
        native_light: bool,
    ) -> bool {
        // Dark, compact, oversized, and failed optional FBO paths retain
        // the previous material without touching their geometry or state.
        let mut drew = false;
        for &rect in tiles {
            if let Some(patch) = sample.tile(rect, dark) {
                drew |=
                    self.draw_patch(frame, sample, texture, control_optics(patch, native_light));
            }
        }
        drew
    }

    pub fn draw_spotlight(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        dark: bool,
        tiles: &[SpotlightPatch],
    ) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        if tiles.is_empty() || !self.copy_scene(frame, sample, texture) {
            return false;
        }
        let mut drew = false;
        for tile in tiles {
            let geometry = ControlGlassTile {
                x: tile.x,
                y: tile.y,
                width: tile.width,
                height: tile.height,
                radius: tile.radius,
            };
            if let Some(mut patch) = sample.tile(geometry, dark) {
                // Measured final V41 cascade: the field and result plate
                // have different coats, but share the same live lens.
                patch.material = spotlight_backdrop(dark);
                patch.lens = 30. * 119. / 255.;
                patch.lens_band = 23.;
                drew |= self.draw_patch(frame, sample, texture, patch);
            }
        }
        drew
    }

    pub fn draw_notifications(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        region: Rect,
        compact: bool,
        tiles: &[NotificationPatch],
        offset_x: i32,
        backdrop_alpha: u8,
    ) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        if !self.copy_scene(frame, sample, texture) {
            return false;
        }
        let mut drew = false;
        if backdrop_alpha != 0
            && let Some(mut patch) = sample.tile(
                ControlGlassTile {
                    x: region.x as f32,
                    y: region.y as f32,
                    width: region.width as f32,
                    height: region.height as f32,
                    radius: 0.,
                },
                false,
            )
        {
            patch.material = (if compact { 6. } else { 7. }, 1., 1.);
            patch.lens = 0.;
            if let Some(intermediate) = self.regional_intermediate.as_ref().filter(|intermediate| {
                self.blur_region_horizontally(
                    frame,
                    sample,
                    texture,
                    intermediate,
                    patch.material.0,
                    None,
                )
            }) {
                patch.notifications_pass = 5.;
                drew = self.draw_patch_with_opacity(
                    frame,
                    sample,
                    intermediate,
                    patch,
                    f32::from(backdrop_alpha) / 255.,
                );
                if drew
                    && !self.reported_regional_gaussian.replace(true)
                    && std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1")
                {
                    eprintln!("desktop notifications regional gaussian gpu active");
                }
            }
            if !drew {
                patch.notifications_pass = 1.;
                drew = self.draw_patch_with_opacity(
                    frame,
                    sample,
                    texture,
                    patch,
                    f32::from(backdrop_alpha) / 255.,
                );
            }
        }
        // Capture again so the cards see the feathered regional blur behind
        // them. All peers still sample the same backdrop, never one another.
        if drew && !self.copy_scene(frame, sample, texture) {
            return drew;
        }
        for tile in tiles {
            if let Some(mut patch) = sample.tile_with_clip(
                ControlGlassTile {
                    x: tile.x + offset_x as f32,
                    y: tile.y,
                    width: tile.width,
                    height: tile.height,
                    radius: tile.radius,
                },
                false,
                offset_x != 0,
            ) {
                patch.material = (13., 1.2, 1.);
                patch.lens = 9.6 * 119. / 255.;
                patch.lens_band = 11.;
                patch.notifications_pass = if tile.lens { 2. } else { 3. };
                drew |= self.draw_patch(frame, sample, texture, patch);
            }
        }
        drew
    }

    // A transient banner is a single optical card. Never draw the
    // Notification Center's regional veil while this surface is shown.
    pub fn draw_notification_banner(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        tile: NotificationPatch,
        offset_x: i32,
    ) -> bool {
        let (Some(sample), Some(texture)) = (self.sample, self.texture.as_ref()) else {
            return false;
        };
        let Some(mut patch) = sample.tile_with_clip(
            ControlGlassTile {
                x: tile.x + offset_x as f32,
                y: tile.y,
                width: tile.width,
                height: tile.height,
                radius: tile.radius,
            },
            false,
            offset_x != 0,
        ) else {
            return false;
        };
        patch.material = (13., 1.2, 1.);
        patch.lens = 9.6 * 119. / 255.;
        patch.lens_band = 11.;
        patch.notifications_pass = 2.;
        if !self.copy_scene(frame, sample, texture) {
            return false;
        }
        if let Some(intermediate) = self.regional_intermediate.as_ref().filter(|intermediate| {
            self.blur_region_horizontally(
                frame,
                sample,
                texture,
                intermediate,
                patch.material.0,
                Some(patch),
            )
        }) && self.draw_patch(
            frame,
            sample,
            intermediate,
            GlassPatch {
                notifications_pass: 7.,
                ..patch
            },
        ) {
            return true;
        }
        self.draw_patch(frame, sample, texture, patch)
    }

    fn blur_region_horizontally(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        scene: &GlesTexture,
        intermediate: &GlesTexture,
        sigma: f32,
        mirror: Option<GlassPatch>,
    ) -> bool {
        self.blur_region_pass(
            frame,
            sample,
            scene,
            intermediate,
            sigma,
            mirror,
            if mirror.is_some() { 6. } else { 4. },
        )
    }

    #[allow(clippy::too_many_arguments)] // Explicit source/target/panel/pass; shared FBO lifecycle.
    fn blur_region_pass(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        scene: &GlesTexture,
        intermediate: &GlesTexture,
        sigma: f32,
        panel: Option<GlassPatch>,
        pass: f32,
    ) -> bool {
        let copy = sample.copy;
        // Use the active frame's projection, translated by the GL-space
        // origin of this subregion. Restore both GL bindings and viewport
        // before any composite draw, even if rendering to the FBO fails.
        let Ok(Some((fbo, previous, viewport))) = frame.with_context(|gl| unsafe {
            let mut previous = 0;
            let mut viewport = [0; 4];
            let mut fbo = 0;
            gl.GetIntegerv(ffi::FRAMEBUFFER_BINDING, &mut previous);
            gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());
            if viewport[0] != 0 || viewport[1] != 0 || gl.GetError() != ffi::NO_ERROR {
                return None;
            }
            gl.GenFramebuffers(1, &mut fbo);
            if fbo == 0 {
                return None;
            }
            gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
            gl.FramebufferTexture2D(
                ffi::FRAMEBUFFER,
                ffi::COLOR_ATTACHMENT0,
                ffi::TEXTURE_2D,
                intermediate.tex_id(),
                0,
            );
            if gl.CheckFramebufferStatus(ffi::FRAMEBUFFER) != ffi::FRAMEBUFFER_COMPLETE {
                gl.BindFramebuffer(ffi::FRAMEBUFFER, previous as u32);
                gl.DeleteFramebuffers(1, &fbo);
                return None;
            }
            gl.Viewport(-copy.loc.x, -copy.loc.y, viewport[2], viewport[3]);
            Some((fbo, previous, viewport))
        }) else {
            return false;
        };
        let target = Rectangle::new(
            (copy.loc.x, viewport[3] - copy.loc.y - copy.size.h).into(),
            (copy.size.w, copy.size.h).into(),
        );
        let source = Rectangle::from_size(copy.size);
        let result = self.draw_patch(
            frame,
            sample,
            scene,
            GlassPatch {
                target,
                source,
                radius: 0.,
                origin: panel.map_or((0., 0.), |p| p.origin),
                size: panel.map_or((copy.size.w as f32, copy.size.h as f32), |p| p.size),
                material: (
                    sigma,
                    1.,
                    if (17. ..=18.).contains(&pass) {
                        panel.map_or(1., |p| p.material.2)
                    } else {
                        1.
                    },
                ),
                lens: 0.,
                lens_band: 0.,
                notifications_pass: pass,
                dock_tail_css: -1.,
            },
        );
        let restored = frame.with_context(|gl| unsafe {
            let rendered = gl.GetError() == ffi::NO_ERROR;
            gl.BindFramebuffer(ffi::FRAMEBUFFER, previous as u32);
            gl.Viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
            gl.DeleteFramebuffers(1, &fbo);
            rendered && gl.GetError() == ffi::NO_ERROR
        });
        result && matches!(restored, Ok(true))
    }

    fn copy_scene(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        texture: &GlesTexture,
    ) -> bool {
        if frame.transformation() != Transform::Flipped180 {
            return false;
        }
        let copy = sample.copy;
        let copied = frame.with_context(|gl| unsafe {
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
        matches!(copied, Ok(true))
    }

    fn draw_patch(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        texture: &GlesTexture,
        patch: GlassPatch,
    ) -> bool {
        self.draw_patch_with_opacity(frame, sample, texture, patch, 1.)
    }

    fn draw_patch_with_opacity(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        sample: Sample,
        texture: &GlesTexture,
        patch: GlassPatch,
        opacity: f32,
    ) -> bool {
        let storage = texture.size();
        let program = if (17. ..=20.).contains(&patch.notifications_pass) {
            let native_program = if patch.material.2 < 0. {
                self.control_dark_program.as_ref()
            } else {
                self.control_program.as_ref()
            };
            let Some(program) = native_program else {
                return false;
            };
            program
        } else {
            &self.program
        };
        frame
            .render_texture_from_to(
                texture,
                patch.source.to_f64(),
                patch.target,
                &[Rectangle::from_size(patch.target.size)],
                &[],
                Transform::Flipped180,
                opacity,
                Some(program),
                &[
                    Uniform::new(
                        "field_size",
                        (sample.copy.size.w as f32, sample.copy.size.h as f32),
                    ),
                    Uniform::new("texture_size", (storage.w as f32, storage.h as f32)),
                    Uniform::new("panel_origin", patch.origin),
                    Uniform::new("panel_size", patch.size),
                    Uniform::new("scale_factor", sample.scale),
                    Uniform::new("material", patch.material),
                    Uniform::new("radius_css", patch.radius),
                    Uniform::new("lens_css", patch.lens),
                    Uniform::new("lens_band_css", patch.lens_band),
                    Uniform::new("notifications_pass", patch.notifications_pass),
                    Uniform::new("dock_tail_css", patch.dock_tail_css),
                ],
            )
            .is_ok()
    }
}

/// Borrowed only during one frame; the main and child menus share its blur.
pub(crate) struct DockContextBackdrop<'a> {
    glass: &'a PopupGlass,
    sample: Sample,
    texture: &'a GlesTexture,
    horizontal: bool,
    dark: bool,
    material: (f32, f32, f32),
}

impl DockContextBackdrop<'_> {
    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        body: ControlGlassTile,
        tail_x: Option<f32>,
    ) -> bool {
        let Some(mut patch) = self.sample.dock_context(body, tail_x, self.dark) else {
            return false;
        };
        patch.material = self.material;
        if !self.horizontal {
            patch.notifications_pass = 15.;
        }
        self.glass
            .draw_patch(frame, self.sample, self.texture, patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_blur_is_bounded_and_uses_exact_rounded_panel_at_native_scale() {
        for scale in [1., 2.] {
            let output: Size<i32, Physical> =
                ((1000. * scale) as i32, (670. * scale) as i32).into();
            let panel = Rect {
                x: 328,
                y: 222,
                width: 344,
                height: 226,
            };
            let sample = Sample::new_region(
                output,
                panel,
                scale,
                f64::from(POWER_DIALOG_SIGMA) * 3. + 2.,
                false,
            )
            .unwrap();
            let patch = sample
                .tile(
                    ControlGlassTile {
                        x: 328.,
                        y: 222.,
                        width: 344.,
                        height: 226.,
                        radius: 25.,
                    },
                    false,
                )
                .unwrap();
            assert_eq!(patch.radius, 25.);
            assert_eq!(
                patch.target.loc,
                ((328. * scale) as i32, (222. * scale) as i32).into()
            );
            assert_eq!(
                patch.target.size,
                ((344. * scale) as i32, (226. * scale) as i32).into()
            );
            assert_eq!(
                (patch.target.size.w, patch.target.size.h),
                (patch.source.size.w, patch.source.size.h)
            );
            assert!(Rectangle::from_size(sample.copy.size).contains_rect(patch.source));
            assert!(sample.copy.size.w * sample.copy.size.h < 600_000);
            assert!(sample.copy.size.w * sample.copy.size.h < output.w * output.h / 3);
            assert!(sample.copy.loc.x >= 0 && sample.copy.loc.y >= 0);
            assert!(
                sample.copy.loc.x + sample.copy.size.w <= output.w
                    && sample.copy.loc.y + sample.copy.size.h <= output.h
            );
        }
    }

    #[test]
    fn dock_context_body_and_tail_share_one_sampling_target() {
        let body = ControlGlassTile {
            x: 408.,
            y: 480.,
            width: 184.,
            height: 124.,
            radius: 14.,
        };
        let output = (1000, 670).into();
        let bounds = Rect {
            x: 408,
            y: 480,
            width: 184,
            height: 134,
        };
        let sample = Sample::new_region(output, bounds, 1., 68., false).unwrap();
        let patch = sample.dock_context(body, Some(500.), true).unwrap();
        assert_eq!(patch.target.loc, (408, 480).into());
        assert_eq!(patch.target.size, (184, 134).into());
        assert_eq!(patch.source.size, (184, 134).into());
        assert_eq!(patch.size, (184., 124.));
        assert_eq!(patch.origin.1, patch.source.loc.y as f32 + 10.);
        assert_eq!(patch.dock_tail_css, 92.);
        assert_eq!(patch.material, (13., 1.08, 1.0));
        assert!(sample.dock_context(body, Some(f32::NAN), false).is_none());
        assert!(sample.dock_context(body, Some(800.), false).is_none());
        let below = sample.dock_context(body, None, false).unwrap();
        assert_eq!(below.target.size, (184, 124).into());
        assert_eq!(below.dock_tail_css, -1.);
        assert_eq!(below.material, (11.5, 1.23, 1.0));
    }

    #[test]
    fn dock_submenu_and_primary_use_the_same_two_x_scene_coordinates() {
        let sample = Sample::new_region(
            (2000, 1340).into(),
            Rect {
                x: 401,
                y: 470,
                width: 390,
                height: 164,
            },
            2.,
            41.,
            false,
        )
        .unwrap();
        let primary = sample
            .dock_context(
                ControlGlassTile {
                    x: 401.,
                    y: 470.,
                    width: 184.,
                    height: 154.,
                    radius: 14.,
                },
                Some(428.5),
                false,
            )
            .unwrap();
        let submenu = sample
            .dock_context(
                ControlGlassTile {
                    x: 582.,
                    y: 527.,
                    width: 209.,
                    height: 88.,
                    radius: 14.,
                },
                None,
                false,
            )
            .unwrap();
        assert_eq!(primary.target.size, (368, 328).into());
        assert_eq!(submenu.target.size, (418, 176).into());
        assert_eq!(primary.dock_tail_css, 27.5);
        assert!(submenu.dock_tail_css < 0.);
        assert_eq!(primary.origin.1, primary.source.loc.y as f32 + 20.);
        assert_eq!(submenu.origin.1, submenu.source.loc.y as f32);
        assert_eq!(submenu.source.loc.x - primary.source.loc.x, 362);
        assert_eq!(primary.material, submenu.material);
    }

    #[test]
    fn cc_original_light_optics_are_scoped_to_measured_desktop_geometry() {
        let rect = Rect {
            x: 693,
            y: 33,
            width: 293,
            height: 444,
        };
        let sample = Sample::new((1000, 740).into(), rect, 1., StatusPopup::Control).unwrap();
        let tiles = veyra_shell::control_popup_tiles(rect);
        assert!(native_control_tiles(&tiles));
        let compact = Rect {
            x: 78,
            y: 33,
            width: 301,
            height: 371,
        };
        assert!(!native_control_tiles(&veyra_shell::control_popup_tiles(
            compact
        )));
        assert!(!native_control_tiles(&tiles[..1]));
        let tile = tiles[9];
        let base = sample.tile(tile, false).unwrap();
        let changed = control_optics(base, true);
        assert_eq!(changed.material, (2.23, base.material.1, 0.82));
        assert_eq!(changed.notifications_pass, 16.);
        assert_eq!(changed.target, base.target);
        assert_eq!(changed.source, base.source);
        assert_eq!(changed.radius, base.radius);
        assert_eq!(changed.lens, base.lens);
        assert_eq!(control_optics(base, false).material, base.material);
        assert_eq!(
            control_optics(base, false).notifications_pass,
            base.notifications_pass
        );
    }

    #[test]
    fn native_control_atmosphere_and_bevel_are_bounded_and_scale_consistent() {
        assert!(CC_NATIVE_FRAGMENT.contains("cc_thick_glass"));
        assert!(!CC_NATIVE_FRAGMENT.contains("file_menu_shade"));
        assert!(!CC_NATIVE_FRAGMENT.contains("lens_map_pixel"));
        assert!(!FRAGMENT.contains("cc_thick_glass"));
        assert!(FRAGMENT.contains("lens_map_pixel"));
        let bounds = Rect {
            x: 693,
            y: 33,
            width: 293,
            height: 444,
        };
        let tiles = veyra_shell::control_popup_tiles(bounds);
        for factor in [1, 2] {
            let sample = Sample::native_control(
                (1000 * factor, 740 * factor).into(),
                bounds,
                f64::from(factor),
                600.,
            )
            .unwrap();
            assert_eq!(sample.copy.loc.x, 521 * factor);
            assert_eq!(sample.copy.loc.y, 140 * factor);
            assert_eq!(sample.copy.size.h, 600 * factor);
            assert_eq!(sample.copy.size.w, 479 * factor);
            assert!(sample.copy.size.w * sample.copy.size.h <= CC_NATIVE_MAX_PIXELS);
            let field = sample.control_atmosphere(600., false);
            assert_eq!(field.notifications_pass, 19.);
            assert_eq!(field.dock_tail_css, 600.);
            assert_eq!(field.origin.0, 172. * factor as f32);
            assert_eq!(field.target.size.w, sample.copy.size.w);
            assert_eq!(field.source.size, sample.copy.size);
            let patch = control_native_optics(sample.tile(tiles[9], false).unwrap(), false);
            assert_eq!(patch.notifications_pass, 20.);
            assert_eq!(patch.material.0, 4.);
            assert_eq!(patch.lens, 48.);
            assert_eq!(patch.lens_band, 13.);
            assert_eq!(patch.target.size, (293 * factor, 64 * factor).into());
            let padded = sample.native_control_tile(tiles[9], false).unwrap();
            assert_eq!(padded.origin, patch.origin);
            assert_eq!(padded.size, patch.size);
            assert_eq!(padded.radius, patch.radius);
            assert_eq!(padded.target.size, (297 * factor, 68 * factor).into());
            let dark = sample.native_control_tile(tiles[9], true).unwrap();
            assert_eq!(dark.material.2, -1.);
            assert_eq!(dark.target, padded.target);
            assert_eq!(dark.lens, padded.lens);
            assert_eq!(sample.control_atmosphere(600., true).material.2, -1.);
            assert!(patch.material.2 > 0.);
        }
        assert!(Sample::native_control((4000, 2960).into(), bounds, 4., 600.).is_none());
        assert!(Sample::native_control((1000, 740).into(), bounds, 1., 476.).is_none());
    }

    #[test]
    fn moving_card_clips_pixels_without_changing_its_glass_shape() {
        let bounds = Rect {
            x: 594,
            y: 39,
            width: 406,
            height: 500,
        };
        let sample =
            Sample::new((1000, 670).into(), bounds, 1., StatusPopup::Notifications).unwrap();
        let tile = ControlGlassTile {
            x: 988.,
            y: 42.,
            width: 330.,
            height: 58.,
            radius: 18.,
        };
        assert!(sample.tile(tile, false).is_none());
        let clipped = sample.tile_with_clip(tile, false, true).unwrap();
        assert_eq!(
            clipped.target,
            Rectangle::new((988, 42).into(), (12, 58).into())
        );
        assert_eq!(clipped.size, (330., 58.));
        assert_eq!(clipped.radius, 18.);
        assert_eq!(clipped.source.size.w, 12);
        assert!(
            sample
                .tile_with_clip(ControlGlassTile { x: 1001., ..tile }, false, true)
                .is_none()
        );
    }

    #[test]
    fn near_top_right_copy_tracks_panel_in_gl_coordinates() {
        let rect = Rect {
            x: 691,
            y: 29,
            width: 303,
            height: 98,
        };
        let sample = Sample::new((1000, 670).into(), rect, 1., StatusPopup::Battery).unwrap();
        assert_eq!(
            sample.copy,
            Rectangle::new((603, 455).into(), (397, 215).into())
        );
        assert_eq!(
            sample.source,
            Rectangle::new((88, 88).into(), (303, 98).into())
        );
        assert_eq!(
            sample.target,
            Rectangle::new((691, 29).into(), (303, 98).into())
        );
    }

    #[test]
    fn shared_backdrop_keeps_wifi_light_and_battery_dark() {
        assert_eq!(status_popup_backdrop(false), (20., 1.25, 1.06));
        assert_eq!(status_popup_backdrop(true), (22., 1.20, 0.83));
        assert_eq!(status_popup_radius(false), 15.);
        assert_eq!(status_popup_radius(true), 16.);
    }

    #[test]
    fn control_tiles_share_one_source_and_are_registered_at_double_scale() {
        let panel = Rect {
            x: 687,
            y: 33,
            width: 302,
            height: 415,
        };
        let capture = Sample::new((2000, 1340).into(), panel, 2., StatusPopup::Control).unwrap();
        let tile = ControlGlassTile {
            x: 687.,
            y: 33.,
            width: 146.5,
            height: 60.,
            radius: 30.,
        };
        let patch = capture.tile(tile, false).unwrap();
        assert_eq!(patch.origin, (38., 748.));
        assert_eq!(patch.size, (293., 120.));
        let fractional = capture
            .tile(
                ControlGlassTile {
                    x: 687.25,
                    y: 33.25,
                    ..tile
                },
                false,
            )
            .unwrap();
        assert_eq!(fractional.origin, (38.5, 747.5));
        assert_eq!(fractional.size, (293., 120.));
        assert_eq!(
            patch.target,
            Rectangle::new((1374, 66).into(), (293, 120).into())
        );
        assert_eq!(
            patch.source,
            Rectangle::new((38, 748).into(), (293, 120).into())
        );
        assert_eq!(patch.material, (2.25, 1.14, 0.73));
        assert!(patch.lens > 7. && patch.lens < 8.);
        assert!(
            capture
                .tile(ControlGlassTile { x: 1., ..tile }, false)
                .is_none()
        );
    }

    #[test]
    fn notification_capture_reaches_only_right_region_at_double_scale() {
        let bounds = Rect {
            x: 594,
            y: 39,
            width: 406,
            height: 631,
        };
        let capture = Sample::new((2000, 1340).into(), bounds, 2., StatusPopup::Notifications)
            .expect("expanded notification center at 2x");
        let tile = ControlGlassTile {
            x: 652.,
            y: 42.,
            width: 330.,
            height: 67.,
            radius: 19.,
        };
        let patch = capture.tile(tile, false).unwrap();
        assert_eq!(
            patch.target,
            Rectangle::new((1304, 84).into(), (660, 134).into())
        );
        assert_eq!(
            patch.source,
            Rectangle::new((188, 1122).into(), (660, 134).into())
        );
        assert!(capture.copy.loc.x > 1000);
        assert!(
            capture
                .tile(ControlGlassTile { x: 0., ..tile }, false)
                .is_none()
        );
    }

    #[test]
    fn rejects_bad_size_scale_and_outside_surface() {
        let rect = Rect {
            x: 691,
            y: 29,
            width: 303,
            height: 98,
        };
        assert!(Sample::new((900, 670).into(), rect, 1., StatusPopup::Battery).is_none());
        assert!(Sample::new((1000, 670).into(), rect, f64::NAN, StatusPopup::Battery).is_none());
        assert!(Sample::new((8000, 4000).into(), rect, 4., StatusPopup::Battery).is_none());
    }
}
