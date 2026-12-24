//! Window overview: render the actual client-owned surface trees directly on
//! the GPU. No screenshots, readback, duplicated buffers or synthetic content.
//! Window placement is supplied by the same layout used for input hit testing.
use crate::{
    spaces::SpaceId,
    spaces_layout::{EXPANDED_HEIGHT, SpacesLayout},
    state::{State, Tile},
    window_motion::ExternalHeaders,
    window_overview::{OverviewLayout, OverviewMode},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Color32F, Frame, ImportMem, Offscreen, Renderer, Texture,
            element::{
                Kind as ElementKind, render_elements,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::TextureRenderElement,
                utils::{CropRenderElement, Relocate, RelocateRenderElement, RescaleRenderElement},
            },
            gles::{
                GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture,
                Uniform, UniformName, UniformType,
            },
            utils::draw_render_elements,
        },
    },
    desktop::Window,
    utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use veyra_ui::{Fonts, Painter, TextWeight};

type PreviewTransform<T> = CropRenderElement<RelocateRenderElement<RescaleRenderElement<T>>>;

render_elements! {
    PreviewElement<=GlesRenderer>;
    Client=PreviewTransform<WaylandSurfaceRenderElement<GlesRenderer>>,
    Header=PreviewTransform<TextureRenderElement<GlesTexture>>,
}

const MAX_LABEL_WIDTH: u32 = 2048;
const MAX_LABELS: usize = 64;
const MAX_LABEL_GPU_BYTES: usize = 8 * 1024 * 1024;
const TITLE_SIZE: f32 = 13.;
const CHIP_TITLE_SIZE: f32 = 14.;
const CHIP_HEIGHT: i32 = 29;
const SHADOW_PAD: f32 = 20.;

// The shell never samples an image of the desktop. These two tiny programs
// draw only the border/shadow (pixel program) and clip the original *client*
// textures to a rounded preview. Rectangular clipping remains if compilation
// is unsupported on the active renderer.
const SHAPE_SHADER: &str = r#"
precision mediump float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
uniform vec2 body_size;
uniform float radius;
uniform float pixel_scale;
uniform float selected;
uniform float outline_css;
uniform float pass;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
float sd(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + vec2(r);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
void main() {
    vec2 p = v_coords * size - size * 0.5;
    float d = sd(p, body_size * 0.5, radius);
    if (pass < 0.5) {
        // Analytic diffuse drop shadow. A local penumbra outside the window,
        // never an extra translucent duplicate of the client content.
        float shifted = sd(p - vec2(0.0, 3.0 * pixel_scale), body_size * 0.5, radius);
        float q = max(shifted, 0.0) / (5.5 * pixel_scale);
        float a = 0.20 * exp(-0.5 * q * q) * alpha * clamp(d + 0.5, 0.0, 1.0);
        a *= 1.0 - smoothstep(16.0 * pixel_scale, 19.0 * pixel_scale, d);
        gl_FragColor = vec4(0.0, 0.0, 0.0, a);
    } else {
        // Hover/keyboard selection is one continuous outside contour.
        // Released Golden Gate recording: roughly 5–6px OUTSIDE a
        // hovered preview (x574..820 around x580..814 at inferred 1x).
        float outer = outline_css * pixel_scale;
        float cover = clamp(d + 0.5, 0.0, 1.0) * clamp(outer + 0.5 - d, 0.0, 1.0) * selected * alpha;
        gl_FragColor = vec4(vec3(0.25, 0.64, 0.98) * cover, cover);
    }
#ifdef DEBUG_FLAGS
    if (tint > 0.5) { gl_FragColor.rgb = mix(gl_FragColor.rgb, vec3(0.0, gl_FragColor.a, 0.0), 0.2); }
#endif
}
"#;

const MASK_SHADER: &str = r#"
//_DEFINES_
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
uniform vec2 clip_center;
uniform vec2 clip_size;
uniform float clip_radius;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
void main() {
    vec2 q = abs(gl_FragCoord.xy - clip_center) - clip_size * 0.5 + vec2(clip_radius);
    float d = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - clip_radius;
    float coverage = clamp(0.5 - d, 0.0, 1.0);
    vec4 color = texture2D(tex, v_coords);
#ifdef NO_ALPHA
    color.a = 1.0;
#endif
    color *= alpha * coverage;
#ifdef DEBUG_FLAGS
    if (tint > 0.5) { color.rgb = mix(color.rgb, vec3(0.0, color.a, 0.0), 0.2); }
#endif
    gl_FragColor = color;
}
"#;

// The real wallpaper texture used in DesktopRender is sampled directly.
// Only the 40px strip is tinted/softened; preview and wallpaper elsewhere
// remain unblurred, undimmed. No screen capture or additional wallpaper copy.
const SPACES_SHADER: &str = r#"
//_DEFINES_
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
uniform vec2 sample_step;
uniform float dark;
#ifdef DEBUG_FLAGS
uniform float tint;
#endif
float weight(int i) {
    if (i == 0) return 1.0;
    if (i == 1 || i == -1) return 0.91;
    if (i == 2 || i == -2) return 0.69;
    if (i == 3 || i == -3) return 0.43;
    return 0.22;
}
void main() {
    vec3 result = vec3(0.0);
    // Close, rotated taps avoid the visible 12px bands in the first
    // measured preview. Rotation decorrelates the step from straight and
    // curved wallpaper edges; all 81 taps remain inside the 40px strip pass.
    for (int x = -4; x <= 4; x++) {
        for (int y = -4; y <= 4; y++) {
            vec2 p = vec2(0.92388 * float(x) - 0.38268 * float(y),
                          0.38268 * float(x) + 0.92388 * float(y));
            vec2 sample_at = clamp(v_coords + p * sample_step, vec2(0.0), vec2(1.0));
            result += texture2D(tex, sample_at).rgb * weight(x) * weight(y);
        }
    }
    result /= 30.25;
    // Fit to the observed light wallpaper-tinted strip. The dark variant
    // is a theme adaptation, not a measured release-dark screenshot.
    result = mix(result, vec3(0.94), 0.24 * (1.0 - dark));
    result = mix(result, vec3(0.12), 0.24 * dark);
    gl_FragColor = vec4(result * alpha, alpha);
#ifdef DEBUG_FLAGS
    if (tint > 0.5) { gl_FragColor.rgb = mix(gl_FragColor.rgb, vec3(0.0, alpha, 0.0), 0.2); }
#endif
}
"#;

#[derive(Clone, Copy, Eq, PartialEq)]
enum LabelStyle {
    Expose,
    Hover {
        dark: bool,
    },
    Space {
        dark: bool,
        highlighted: bool,
        expanded: bool,
    },
    Plus {
        dark: bool,
    },
    Close {
        dark: bool,
    },
}

#[derive(Clone, Eq, PartialEq)]
struct LabelKey {
    title: String,
    width: u32,
    height: u32,
    raster_scale: u32,
    style: LabelStyle,
}
impl LabelKey {
    fn bytes(&self) -> usize {
        self.width as usize
            * self.height as usize
            * (self.raster_scale * self.raster_scale) as usize
            * 4
    }
}
struct LabelTexture {
    key: LabelKey,
    texture: GlesTexture,
}

struct PreparedPreview {
    window: Window,
    stacking: usize,
    rect: Rectangle<i32, Physical>,
    selected: bool,
    radius: f32,
    elements: Vec<PreviewElement>,
    label: Option<(GlesTexture, Rectangle<i32, Physical>)>,
}

pub(crate) struct OverviewPrepared {
    previews: Vec<PreparedPreview>,
    progress: f32,
}
impl OverviewPrepared {
    pub fn hide_dragged(&mut self, window: &Window) {
        self.previews.retain(|preview| preview.window != *window);
    }
}

/// The controller owns hit testing; the painter receives the presented
/// stable-ID layout plus the interaction state for this frame.
#[derive(Default)]
pub(crate) struct SpaceRenderState {
    pub hovered: Option<SpaceId>,
    pub close_hovered: Option<SpaceId>,
    pub plus_hovered: bool,
    pub drag: Option<(Window, Rectangle<i32, Logical>)>,
}

type TextureQuad = (GlesTexture, Rectangle<i32, Physical>);
struct PreparedSpaceCard {
    thumbnail: Rectangle<i32, Physical>,
    active: bool,
    drop_target: bool,
    elements: Vec<PreviewElement>,
    label: Option<TextureQuad>,
    close: Option<TextureQuad>,
}
pub(crate) struct SpacesPrepared {
    strip: Rectangle<i32, Physical>,
    cards: Vec<PreparedSpaceCard>,
    plus: Option<TextureQuad>,
    plus_preview: Option<Rectangle<i32, Physical>>,
    drag: Option<PreparedPreview>,
    dark: bool,
    progress: f32,
}
struct SlideScene {
    viewport: Rectangle<i32, Physical>,
    elements: Vec<PreviewElement>,
}
pub(crate) struct SlidePrepared {
    scenes: [SlideScene; 2],
    zooming: bool,
}
impl SlidePrepared {
    pub fn offsets(&self) -> (i32, i32) {
        (self.scenes[0].viewport.loc.x, self.scenes[1].viewport.loc.x)
    }
    pub fn zooming(&self) -> bool {
        self.zooming
    }
}
#[derive(Clone, Copy, PartialEq)]
struct StripCacheKey {
    wallpaper: u32,
    output: Size<i32, Physical>,
    scale: f64,
    dark: bool,
}
struct StripCache {
    key: StripCacheKey,
    physical_height: i32,
    texture: GlesTexture,
}

pub(crate) struct OverviewRender {
    headers: ExternalHeaders,
    fonts: Option<Fonts>,
    labels: Vec<LabelTexture>,
    shape_program: Option<GlesPixelProgram>,
    mask_program: Option<GlesTexProgram>,
    spaces_program: Option<GlesTexProgram>,
    strip_cache: Option<StripCache>,
    strip_failed_key: Option<StripCacheKey>,
    shader_attempted: bool,
    warm_pending: bool,
    warm_textures: Vec<GlesTexture>,
    font_attempted: bool,
    active: bool,
}

impl OverviewRender {
    pub fn new() -> Self {
        Self {
            headers: ExternalHeaders::new(),
            fonts: None,
            labels: Vec::new(),
            shape_program: None,
            mask_program: None,
            spaces_program: None,
            strip_cache: None,
            strip_failed_key: None,
            shader_attempted: false,
            warm_pending: false,
            warm_textures: Vec::new(),
            font_attempted: false,
            active: false,
        }
    }

    /// Release client title/decoration textures immediately when leaving the
    /// overview. The small programs and bundled fonts are shared lazily across
    /// openings; neither depends on a client nor holds a window buffer.
    pub fn clear(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.labels.clear();
        // This renderer uses a separate header cache; don't keep references
        // to any client Window in that cache once the overview has closed.
        self.headers = ExternalHeaders::new();
    }

    // Compile once during desktop startup, before a user can request an
    // overview. Cold Mesa compilation in first-entry QA took ~307 ms and
    // skipped animation frames; there is no compilation in normal entry.
    pub fn warm(&mut self, renderer: &mut GlesRenderer) {
        if self.shader_attempted {
            return;
        }
        self.shader_attempted = true;
        let start = std::time::Instant::now();
        match renderer.compile_custom_pixel_shader(
            SHAPE_SHADER,
            &[
                UniformName::new("body_size", UniformType::_2f),
                UniformName::new("radius", UniformType::_1f),
                UniformName::new("pixel_scale", UniformType::_1f),
                UniformName::new("selected", UniformType::_1f),
                UniformName::new("outline_css", UniformType::_1f),
                UniformName::new("pass", UniformType::_1f),
            ],
        ) {
            Ok(program) => self.shape_program = Some(program),
            Err(err) => eprintln!("Overview window penumbra unavailable: {err}"),
        }
        match renderer.compile_custom_texture_shader(
            MASK_SHADER,
            &[
                UniformName::new("clip_center", UniformType::_2f),
                UniformName::new("clip_size", UniformType::_2f),
                UniformName::new("clip_radius", UniformType::_1f),
            ],
        ) {
            Ok(program) => self.mask_program = Some(program),
            Err(err) => eprintln!("Overview window rounded clip unavailable: {err}"),
        }
        match renderer.compile_custom_texture_shader(
            SPACES_SHADER,
            &[
                UniformName::new("sample_step", UniformType::_2f),
                UniformName::new("dark", UniformType::_1f),
            ],
        ) {
            Ok(program) => self.spaces_program = Some(program),
            Err(err) => eprintln!("Overview Spaces wallpaper softening unavailable: {err}"),
        }
        // Tiny synthetic textures cover the ordinary RGBA wallpaper and
        // alpha/opaque SHM texture formats used by Wayland clients. They are
        // consumed by the one startup frame and never retained afterward.
        if self.mask_program.is_some() {
            let mut pixels = [0_u8; 4 * 4 * 4];
            for texel in pixels.chunks_exact_mut(4) {
                texel.copy_from_slice(&[64, 72, 80, 128]);
            }
            for (format, alpha) in [
                (Fourcc::Abgr8888, 128),
                (Fourcc::Argb8888, 128),
                (Fourcc::Xrgb8888, 255),
            ] {
                for texel in pixels.chunks_exact_mut(4) {
                    texel[3] = alpha;
                }
                match renderer.import_memory(&pixels, format, (4, 4).into(), false) {
                    Ok(texture) => self.warm_textures.push(texture),
                    Err(err) => eprintln!("Overview synthetic warm texture unavailable: {err}"),
                }
            }
        }
        self.warm_pending = self.shape_program.is_some() || !self.warm_textures.is_empty();
        if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "desktop overview warm prepare_us={} pending={} textures={}",
                start.elapsed().as_micros(),
                self.warm_pending,
                self.warm_textures.len(),
            );
        }
    }

    /// Mesa/other GLES drivers may defer shader pipeline JIT until the first
    /// draw, despite successful linking. Exercise the actual tiny shader
    /// variants on the already-cleared real presentation target before its
    /// first swap. The caller MUST clear again when this returns true.
    /// This uses no client buffers, readback, fixture, or retained scratch.
    /// External dmabuf formats/driver-specific variants are not guaranteed.
    pub fn warm_frame(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        output: Size<i32, Physical>,
    ) -> bool {
        if !std::mem::take(&mut self.warm_pending) {
            return false;
        }
        let start = std::time::Instant::now();
        let textures = std::mem::take(&mut self.warm_textures);
        let dest = Rectangle::<i32, Physical>::from_size(
            (output.w.clamp(1, 16), output.h.clamp(1, 16)).into(),
        );
        let damage = [Rectangle::from_size(dest.size)];
        let mut draws = 0;
        if let Some(program) = &self.shape_program {
            let size: Size<i32, Buffer> = (dest.size.w, dest.size.h).into();
            for pass in [0., 1.] {
                match frame.render_pixel_shader_to(
                    program,
                    Rectangle::from_size(size.to_f64()),
                    dest,
                    size,
                    Some(&damage),
                    0.75,
                    &[
                        Uniform::new("body_size", (8., 8.)),
                        Uniform::new("radius", 3.),
                        Uniform::new("pixel_scale", 1.),
                        Uniform::new("selected", 1.),
                        Uniform::new("outline_css", 5.5),
                        Uniform::new("pass", pass),
                    ],
                ) {
                    Ok(()) => draws += 1,
                    Err(err) => eprintln!("Overview shape warm-up unavailable: {err}"),
                }
            }
        }
        if let Some(program) = &self.mask_program {
            let center = projected_center(frame, dest, output);
            // Use the same override entry as the real surface elements, so
            // alpha and opaque 2D pipelines exercise the same renderer path.
            for texture in &textures {
                frame.override_default_tex_program(
                    program.clone(),
                    vec![
                        Uniform::new("clip_center", center),
                        Uniform::new("clip_size", (dest.size.w as f32, dest.size.h as f32)),
                        Uniform::new("clip_radius", 3.),
                    ],
                );
                let result = Frame::render_texture_from_to(
                    frame,
                    texture,
                    Rectangle::from_size(texture.size().to_f64()),
                    dest,
                    &damage,
                    &[],
                    Transform::Normal,
                    1.,
                );
                frame.clear_tex_program_override();
                match result {
                    Ok(()) => draws += 1,
                    Err(err) => eprintln!("Overview clip warm-up unavailable: {err}"),
                }
            }
        }
        // Real wallpaper is baked by prepare_strip_cache; do not also
        // exercise its expensive sampler on fake pixels.
        if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "desktop overview warm draw_us={} draws={}",
                start.elapsed().as_micros(),
                draws,
            );
        }
        // Even a failed warm pass may have painted some pixels.
        true
    }

    #[allow(clippy::too_many_arguments)] // Shared view, live state and exact frame geometry.
    pub fn prepare(
        &mut self,
        renderer: &mut GlesRenderer,
        layout: &OverviewLayout<Window>,
        state: &State,
        hovered: Option<&Window>,
        output_scale: f64,
        dark: bool,
        progress: f64,
    ) -> Result<OverviewPrepared, GlesError> {
        self.warm(renderer);
        self.active = true;
        let progress = progress.clamp(0., 1.);
        let raster_scale = (output_scale.ceil() as u32).clamp(1, 2);
        let mut previews = Vec::with_capacity(layout.entries.len());
        self.headers.prune(&state.tiles);
        // Bounds in the layout are logical outer window geometry, including
        // a negotiated SSD header. Convert edges consistently once before
        // transforming all real toplevel/subsurface texture quads.
        for entry in &layout.entries {
            let Some((stacking, tile)) = state
                .tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| tile.mapped && tile.window == entry.id)
            else {
                continue;
            };
            let Some(top) = tile.window.toplevel() else {
                continue;
            };
            let source = entry.source.to_physical_precise_round(output_scale);
            let target = entry
                .rect_at(progress)
                .to_physical_precise_round(output_scale);
            if source.size.is_empty() || target.size.is_empty() {
                continue;
            }
            let transform = Scale::from((
                f64::from(target.size.w) / f64::from(source.size.w),
                f64::from(target.size.h) / f64::from(source.size.h),
            ));
            let mut elements = Vec::new();
            // The parent surface tree only: menus/popovers do not become
            // phantom windows. No titlebar is invented for CSD windows.
            if let Some(mut decoration) = state.overview_decoration(tile) {
                // Hover/press controls belong to the actual window, not to
                // the miniature navigation surface.
                decoration.hover = None;
                decoration.pressed = None;
                if let Some(header) = self
                    .headers
                    .element(renderer, &tile.window, &decoration, output_scale, dark)
                    .and_then(|element| {
                        transform_element(element, source, target, output_scale, transform)
                    })
                {
                    elements.push(PreviewElement::from(header));
                }
            }
            elements.extend(
                render_elements_from_surface_tree::<
                    GlesRenderer,
                    WaylandSurfaceRenderElement<GlesRenderer>,
                >(
                    renderer,
                    top.wl_surface(),
                    tile.pos.to_physical_precise_round(output_scale),
                    output_scale,
                    1.,
                    ElementKind::Unspecified,
                )
                .into_iter()
                .filter_map(|element| {
                    transform_element(element, source, target, output_scale, transform)
                })
                .map(PreviewElement::from),
            );
            if elements.is_empty() {
                continue;
            }
            let scale = transform.x.min(transform.y) as f32;
            let radius = (14. * scale).clamp(3., 14.) * output_scale as f32;
            let selected = hovered == Some(&entry.id);
            // Exposé shows plain white titles below every preview. Mission
            // Control only reveals a natural-width neutral chip over the
            // hovered window, including titles wider than the window itself.
            let label = match layout.mode {
                OverviewMode::AppExpose if progress > 0.40 => {
                    let label_rect = entry.label.to_physical_precise_round(output_scale);
                    self.label(
                        renderer,
                        &entry.title,
                        entry.label.size,
                        raster_scale,
                        LabelStyle::Expose,
                    )?
                    .map(|texture| (texture, label_rect))
                }
                OverviewMode::MissionControl if selected && progress > 0.90 => {
                    let max_width = (layout.output.w - 12).clamp(1, 480);
                    let width =
                        (Fonts::bundled_semibold_width(&entry.title, CHIP_TITLE_SIZE).ceil()
                            as i32
                            + 28)
                            .clamp(42.min(max_width), max_width);
                    let logical = Rectangle::<i32, Logical>::new(
                        (
                            (entry.preview.loc.x + (entry.preview.size.w - width) / 2)
                                .clamp(0, (layout.output.w - width).max(0)),
                            (entry.preview.loc.y + (entry.preview.size.h - CHIP_HEIGHT) / 2)
                                .clamp(0, (layout.output.h - CHIP_HEIGHT).max(0)),
                        )
                            .into(),
                        (width, CHIP_HEIGHT).into(),
                    );
                    self.label(
                        renderer,
                        &entry.title,
                        logical.size,
                        raster_scale,
                        LabelStyle::Hover { dark },
                    )?
                    .map(|texture| (texture, logical.to_physical_precise_round(output_scale)))
                }
                _ => None,
            };
            previews.push(PreparedPreview {
                window: tile.window.clone(),
                stacking,
                rect: target,
                radius: radius.min(target.size.w.min(target.size.h) as f32 * 0.5),
                selected,
                elements,
                label,
            });
        }
        previews.sort_unstable_by_key(|preview| preview.stacking);
        Ok(OverviewPrepared {
            previews,
            progress: progress as f32,
        })
    }

    fn label(
        &mut self,
        renderer: &mut GlesRenderer,
        title: &str,
        label_size: Size<i32, Logical>,
        raster_scale: u32,
        style: LabelStyle,
    ) -> Result<Option<GlesTexture>, GlesError> {
        let width = label_size.w.max(0).min(MAX_LABEL_WIDTH as i32) as u32;
        let height = label_size.h.clamp(0, 64) as u32;
        if width < 8 || height < 10 || title.is_empty() {
            return Ok(None);
        }
        // Keep untrusted labels bounded independently of surface size.
        let key = LabelKey {
            title: title.chars().take(256).collect(),
            width,
            height,
            raster_scale,
            style,
        };
        if let Some(idx) = self.labels.iter().position(|x| x.key == key) {
            let entry = self.labels.remove(idx);
            let tex = entry.texture.clone();
            self.labels.push(entry);
            return Ok(Some(tex));
        }
        if !self.font_attempted {
            self.font_attempted = true;
            self.fonts = Fonts::load().ok();
            if self.fonts.is_none() {
                eprintln!("Overview title fonts unavailable");
            }
        }
        let Some(fonts) = &self.fonts else {
            return Ok(None);
        };
        let Some(mut painter) = Painter::new(width, height, raster_scale, fonts) else {
            return Ok(None);
        };
        let (font_size, weight, padding, ink) = match style {
            LabelStyle::Expose => (TITLE_SIZE, TextWeight::Regular, 8., [255, 255, 255]),
            LabelStyle::Hover { dark } => {
                painter.fill(
                    veyra_ui::Box2::at(0., 0., width as f32, height as f32),
                    height as f32 * 0.5,
                    if dark { [54, 57, 63] } else { [218, 223, 230] },
                );
                multiply_alpha(painter.pixmap_mut(), if dark { 239 } else { 245 });
                (
                    CHIP_TITLE_SIZE,
                    TextWeight::SemiBold,
                    26.,
                    if dark { [249, 249, 250] } else { [23, 24, 27] },
                )
            }
            LabelStyle::Space {
                dark,
                highlighted,
                expanded,
            } => {
                if highlighted {
                    painter.fill(
                        veyra_ui::Box2::at(0., 0., width as f32, height as f32),
                        6.,
                        if dark { [255, 255, 255] } else { [12, 9, 7] },
                    );
                    multiply_alpha(painter.pixmap_mut(), 40);
                }
                (
                    if expanded {
                        TITLE_SIZE
                    } else {
                        CHIP_TITLE_SIZE
                    },
                    TextWeight::Regular,
                    4.,
                    if dark { [249, 249, 250] } else { [31, 25, 21] },
                )
            }
            LabelStyle::Plus { dark } | LabelStyle::Close { dark } => {
                paint_space_glyph(painter.pixmap_mut(), raster_scale, style, dark);
                (0., TextWeight::Regular, 0., [0, 0, 0])
            }
        };
        if font_size > 0. {
            let label = fitted_title(
                &painter,
                &key.title,
                width as f32 - padding,
                font_size,
                weight,
            );
            let left = (width as f32 - painter.measure_weight(&label, font_size, weight)) * 0.5;
            let baseline = height as f32 * 0.5 + font_size * 0.34;
            if style == LabelStyle::Expose {
                // A very soft local shadow observed under the white Exposé
                // labels, not a global change to the approved topbar type.
                painter.text_over(&label, (left, baseline + 1.), font_size, weight, [0, 0, 0]);
                soften_text_shadow(painter.pixmap_mut(), raster_scale);
            }
            painter.text_over(&label, (left, baseline), font_size, weight, ink);
        }
        let image = painter.finish();
        let texture = renderer.import_memory(
            image.data(),
            Fourcc::Abgr8888,
            (image.width() as i32, image.height() as i32).into(),
            false,
        )?;
        while self.labels.len() >= MAX_LABELS
            || self
                .labels
                .iter()
                .map(|entry| entry.key.bytes())
                .sum::<usize>()
                + key.bytes()
                > MAX_LABEL_GPU_BYTES
        {
            if self.labels.is_empty() {
                return Ok(Some(texture));
            }
            self.labels.remove(0);
        }
        self.labels.push(LabelTexture {
            key,
            texture: texture.clone(),
        });
        Ok(Some(texture))
    }

    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        prepared: &OverviewPrepared,
        output_scale: f64,
        damage: Rectangle<i32, Physical>,
        _wallpaper: Option<&GlesTexture>,
    ) -> Result<(), GlesError> {
        // Back-to-front is independent for preview groups because individual
        // windows are laid out without overlap. During entry/exit they can
        // overlap; preserve the actual compositor stack from bottom to top.
        for preview in &prepared.previews {
            self.draw_shape(
                frame,
                preview,
                output_scale,
                prepared.progress,
                false,
                damage,
            )?;
            if let Some(program) = &self.mask_program {
                // The same physical transform is used for every child buffer
                // and the SSD texture. Derive framebuffer coordinates from
                // Smithay's actual projection, including output reflection.
                let clip_center = projected_center(frame, preview.rect, damage.size);
                frame.override_default_tex_program(
                    program.clone(),
                    vec![
                        Uniform::new("clip_center", clip_center),
                        Uniform::new(
                            "clip_size",
                            (preview.rect.size.w as f32, preview.rect.size.h as f32),
                        ),
                        Uniform::new("clip_radius", preview.radius),
                    ],
                );
            }
            let result = draw_render_elements(frame, output_scale, &preview.elements, &[damage]);
            frame.clear_tex_program_override();
            result?;
            if preview.selected {
                self.draw_shape(
                    frame,
                    preview,
                    output_scale,
                    prepared.progress,
                    true,
                    damage,
                )?;
            }
        }
        // Labels are a separate chrome texture, never part of a client
        // capture. They fade in only after window geometry begins settling.
        let fade = ((prepared.progress - 0.40) / 0.60).clamp(0., 1.);
        if fade > 0. {
            for (texture, rect) in prepared
                .previews
                .iter()
                .filter_map(|preview| preview.label.as_ref())
            {
                let mut rect = *rect;
                rect.loc.x = rect.loc.x.clamp(
                    damage.loc.x,
                    (damage.loc.x + damage.size.w - rect.size.w).max(damage.loc.x),
                );
                let Some(mut region) = damage.intersection(rect) else {
                    continue;
                };
                region.loc -= rect.loc;
                Frame::render_texture_from_to(
                    frame,
                    texture,
                    Rectangle::from_size(texture.size().to_f64()),
                    rect,
                    &[region],
                    &[],
                    Transform::Normal,
                    fade,
                )?;
            }
        }
        Ok(())
    }

    /// A static, softly blurred wallpaper strip can be baked once, not
    /// sampled 81 times per pixel on every Mission Control frame. Half
    /// physical resolution keeps the prefiltered texture cheap (at
    /// 1280×720 this is 640×73), and retains the same soft optical field.
    pub fn prepare_strip_cache(
        &mut self,
        renderer: &mut GlesRenderer,
        wallpaper: Option<&GlesTexture>,
        output: Size<i32, Physical>,
        scale: f64,
        dark: bool,
    ) {
        let (Some(wallpaper), Some(program)) = (wallpaper, &self.spaces_program) else {
            return;
        };
        if output.is_empty() || !scale.is_finite() || scale <= 0. {
            return;
        }
        let key = StripCacheKey {
            wallpaper: wallpaper.tex_id(),
            output,
            scale,
            dark,
        };
        if self
            .strip_cache
            .as_ref()
            .is_some_and(|cache| cache.key == key)
            || self.strip_failed_key == Some(key)
        {
            return;
        }
        self.strip_cache = None;
        self.strip_failed_key = None;
        let start = std::time::Instant::now();
        let physical_h = ((f64::from(EXPANDED_HEIGHT) * scale).ceil() as i32).clamp(1, output.h);
        let cache_width = ((output.w + 1) / 2).clamp(1, 2048);
        let cache_height = ((f64::from(physical_h) * f64::from(cache_width) / f64::from(output.w))
            .ceil() as i32)
            .max(1);
        let cache_size: Size<i32, Physical> = (cache_width, cache_height).into();
        let result = (|| -> Result<GlesTexture, GlesError> {
            let mut texture: GlesTexture =
                renderer.create_buffer(Fourcc::Abgr8888, (cache_width, cache_height).into())?;
            {
                let mut target = renderer.bind(&mut texture)?;
                // An offscreen texture has logical row zero at texture y=0,
                // like import_memory. Normal (not the window FBO's flipped
                // transform) preserves that orientation when sampled later.
                let mut frame = renderer.render(&mut target, cache_size, Transform::Normal)?;
                let rect = Rectangle::from_size(cache_size);
                frame.clear(Color32F::new(0., 0., 0., 1.), &[rect])?;
                let original = wallpaper.size().to_f64();
                let mut src = wallpaper_source(wallpaper, output);
                src.size.h *= f64::from(physical_h) / f64::from(output.h);
                let fit = f64::from(output.w) / src.size.w;
                let step = 4. * scale / fit;
                frame.render_texture_from_to(
                    wallpaper,
                    src,
                    rect,
                    &[rect],
                    &[],
                    Transform::Normal,
                    1.,
                    Some(program),
                    &[
                        Uniform::new(
                            "sample_step",
                            ((step / original.w) as f32, (step / original.h) as f32),
                        ),
                        Uniform::new("dark", f32::from(u8::from(dark))),
                    ],
                )?;
                let _ = frame.finish()?;
            }
            Ok(texture)
        })();
        match result {
            Ok(texture) => {
                self.strip_cache = Some(StripCache {
                    key,
                    physical_height: physical_h,
                    texture,
                });
                if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
                    eprintln!(
                        "desktop Spaces backdrop cache {}x{} us={}",
                        cache_width,
                        cache_height,
                        start.elapsed().as_micros()
                    );
                }
            }
            Err(error) => {
                self.strip_failed_key = Some(key);
                eprintln!("Spaces backdrop cache unavailable; using direct strip: {error}");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_spaces(
        &mut self,
        renderer: &mut GlesRenderer,
        state: &State,
        layout: &SpacesLayout<SpaceId>,
        view: SpaceRenderState,
        scale: f64,
        dark: bool,
        progress: f64,
    ) -> Result<SpacesPrepared, GlesError> {
        self.warm(renderer);
        self.active = true;
        let raster = (scale.ceil() as u32).clamp(1, 2);
        let source =
            Rectangle::from_size(layout.output.to_physical_precise_round::<f64, i32>(scale));
        let mut cards = Vec::with_capacity(layout.cards.len());
        for card in &layout.cards {
            let thumbnail = card.thumbnail.to_physical_precise_round(scale);
            let elements = if thumbnail.size.is_empty() || source.size.is_empty() {
                Vec::new()
            } else {
                self.prepare_space_scene(renderer, state, card.id, source, thumbnail, scale, dark)
            };
            let label_rect = if layout.expanded {
                card.label
            } else {
                card.chip
            };
            let style = LabelStyle::Space {
                dark,
                highlighted: !layout.expanded && card.active,
                expanded: layout.expanded,
            };
            let label = self
                .label(renderer, &card.title, label_rect.size, raster, style)?
                .map(|texture| (texture, label_rect.to_physical_precise_round(scale)));
            let close = if view.hovered == Some(card.id) || view.close_hovered == Some(card.id) {
                if let Some(rect) = card.close {
                    self.label(
                        renderer,
                        "close",
                        rect.size,
                        raster,
                        LabelStyle::Close { dark },
                    )?
                    .map(|texture| (texture, rect.to_physical_precise_round(scale)))
                } else {
                    None
                }
            } else {
                None
            };
            cards.push(PreparedSpaceCard {
                thumbnail,
                active: card.active,
                drop_target: view.drag.is_some() && view.hovered == Some(card.id),
                elements,
                label,
                close,
            });
        }
        let plus = if let Some(rect) = layout.plus {
            self.label(renderer, "+", rect.size, raster, LabelStyle::Plus { dark })?
                .map(|texture| (texture, rect.to_physical_precise_round(scale)))
        } else {
            None
        };
        let plus_preview = (view.plus_hovered || view.drag.is_some())
            .then_some(layout.plus_preview)
            .flatten()
            .map(|rect| rect.to_physical_precise_round(scale));
        let drag = if let Some((window, rect)) = view.drag {
            self.prepare_drag(renderer, state, &window, rect, scale, dark)
        } else {
            None
        };
        Ok(SpacesPrepared {
            strip: layout.strip.to_physical_precise_round(scale),
            cards,
            plus,
            plus_preview,
            drag,
            dark,
            progress: progress.clamp(0., 1.) as f32,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_space_scene(
        &mut self,
        renderer: &mut GlesRenderer,
        state: &State,
        space: SpaceId,
        source: Rectangle<i32, Physical>,
        target: Rectangle<i32, Physical>,
        scale: f64,
        dark: bool,
    ) -> Vec<PreviewElement> {
        if source.size.is_empty() || target.size.is_empty() {
            return Vec::new();
        }
        let factor = Scale::from((
            f64::from(target.size.w) / f64::from(source.size.w),
            f64::from(target.size.h) / f64::from(source.size.h),
        ));
        let mut elements = Vec::new();
        // Same actual z-stack and eligibility as the normal workspace.
        // Render only parent trees, never captured images or stale popups.
        for tile in state
            .tiles
            .iter()
            .rev()
            .filter(|tile| state.tile_in_space(tile, space))
            .take(64)
        {
            self.append_live_tile(
                renderer,
                state,
                tile,
                source,
                target,
                scale,
                dark,
                factor,
                &mut elements,
            );
        }
        elements
    }

    #[allow(clippy::too_many_arguments)]
    fn append_live_tile(
        &mut self,
        renderer: &mut GlesRenderer,
        state: &State,
        tile: &Tile,
        source: Rectangle<i32, Physical>,
        target: Rectangle<i32, Physical>,
        scale: f64,
        dark: bool,
        factor: Scale<f64>,
        elements: &mut Vec<PreviewElement>,
    ) {
        let Some(top) = tile.window.toplevel() else {
            return;
        };
        if let Some(mut decor) = state.overview_decoration(tile) {
            decor.hover = None;
            decor.pressed = None;
            if let Some(header) = self
                .headers
                .element(renderer, &tile.window, &decor, scale, dark)
                .and_then(|element| transform_element(element, source, target, scale, factor))
            {
                elements.push(PreviewElement::from(header));
            }
        }
        elements.extend(
            render_elements_from_surface_tree::<
                GlesRenderer,
                WaylandSurfaceRenderElement<GlesRenderer>,
            >(
                renderer,
                top.wl_surface(),
                tile.pos.to_physical_precise_round(scale),
                scale,
                1.,
                ElementKind::Unspecified,
            )
            .into_iter()
            .filter_map(|element| transform_element(element, source, target, scale, factor))
            .map(PreviewElement::from),
        );
    }

    fn prepare_drag(
        &mut self,
        renderer: &mut GlesRenderer,
        state: &State,
        window: &Window,
        rect: Rectangle<i32, Logical>,
        scale: f64,
        dark: bool,
    ) -> Option<PreparedPreview> {
        let tile = state
            .tiles
            .iter()
            .find(|tile| tile.mapped && tile.window == *window)?;
        let mut bounds = tile.window.bbox();
        bounds.loc += tile.pos;
        if let Some(decor) = state.overview_decoration(tile) {
            bounds = bounds.merge(decor.bounds);
        }
        let source = bounds.to_physical_precise_round(scale);
        let target = rect.to_physical_precise_round(scale);
        if source.size.is_empty() || target.size.is_empty() {
            return None;
        }
        let factor = Scale::from((
            f64::from(target.size.w) / f64::from(source.size.w),
            f64::from(target.size.h) / f64::from(source.size.h),
        ));
        let mut elements = Vec::new();
        self.append_live_tile(
            renderer,
            state,
            tile,
            source,
            target,
            scale,
            dark,
            factor,
            &mut elements,
        );
        (!elements.is_empty()).then_some(PreparedPreview {
            window: window.clone(),
            stacking: 0,
            rect: target,
            selected: false,
            radius: (8. * scale as f32).min(target.size.w.min(target.size.h) as f32 / 2.),
            elements,
            label: None,
        })
    }

    /// Two genuinely live workspace scenes pass across the viewport. The
    /// compositor owns focus and input; this is only the visual transform.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_slide(
        &mut self,
        renderer: &mut GlesRenderer,
        state: &State,
        from: SpaceId,
        to: SpaceId,
        reverse: bool,
        progress: f64,
        output: Size<i32, Logical>,
        scale: f64,
        dark: bool,
        origin: Option<Rectangle<i32, Logical>>,
    ) -> Result<SlidePrepared, GlesError> {
        self.warm(renderer);
        self.active = true;
        self.headers.prune(&state.tiles);
        let src = Rectangle::from_size(output.to_physical_precise_round::<f64, i32>(scale));
        let phase = progress.clamp(0., 1.);
        let eased = phase * phase * (3. - 2. * phase);
        let origin = origin
            .filter(|rect| !rect.size.is_empty())
            .map(|rect| rect.to_physical_precise_round(scale));
        let (from_rect, to_rect) = if let Some(origin) = origin {
            // Selecting a visible Spaces thumbnail expands its real
            // desktop plane from the exact presented bounds. The live
            // outgoing desktop remains underneath; no crossfade.
            let blend = |a: i32, b: i32| {
                (f64::from(a) + (f64::from(b) - f64::from(a)) * eased).round() as i32
            };
            let zoom = Rectangle::new(
                (blend(origin.loc.x, 0), blend(origin.loc.y, 0)).into(),
                (
                    blend(origin.size.w, src.size.w).max(1),
                    blend(origin.size.h, src.size.h).max(1),
                )
                    .into(),
            );
            (src, zoom)
        } else {
            // Actual 27 keyboard slide has a dark 64px seam at 1280×720.
            let direction = if reverse { 1. } else { -1. };
            let seam = (output.w / 20).clamp(0, 64);
            let seam_px = (f64::from(seam) * scale).round() as i32;
            let travel = src.size.w.saturating_add(seam_px);
            let from_x = (direction * f64::from(travel) * eased).round() as i32;
            let to_x = from_x - (direction * f64::from(travel)).round() as i32;
            (
                Rectangle::new((from_x, 0).into(), src.size),
                Rectangle::new((to_x, 0).into(), src.size),
            )
        };
        Ok(SlidePrepared {
            zooming: origin.is_some(),
            scenes: [
                SlideScene {
                    viewport: from_rect,
                    elements: self
                        .prepare_space_scene(renderer, state, from, src, from_rect, scale, dark),
                },
                SlideScene {
                    viewport: to_rect,
                    elements: self
                        .prepare_space_scene(renderer, state, to, src, to_rect, scale, dark),
                },
            ],
        })
    }

    pub fn draw_slide(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        prepared: &SlidePrepared,
        scale: f64,
        damage: Rectangle<i32, Physical>,
        wallpaper: Option<&GlesTexture>,
    ) -> Result<(), GlesError> {
        frame.clear(Color32F::new(0., 0., 0., 1.), &[damage])?;
        for scene in &prepared.scenes {
            let Some(visible) = damage.intersection(scene.viewport) else {
                continue;
            };
            if let Some(wallpaper) = wallpaper {
                draw_texture_quad(
                    frame,
                    wallpaper,
                    wallpaper_source(wallpaper, damage.size),
                    scene.viewport,
                    visible,
                    1.,
                )?;
            }
            draw_render_elements(frame, scale, &scene.elements, &[visible])?;
        }
        Ok(())
    }

    pub fn draw_spaces_view(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        prepared: &SpacesPrepared,
        scale: f64,
        damage: Rectangle<i32, Physical>,
        wallpaper: Option<&GlesTexture>,
    ) -> Result<(), GlesError> {
        let alpha = prepared.progress;
        if alpha <= 0. {
            return Ok(());
        }
        self.draw_strip_backdrop(
            frame,
            prepared.strip,
            wallpaper,
            scale,
            prepared.dark,
            damage,
            alpha,
        )?;
        for card in &prepared.cards {
            if !card.thumbnail.size.is_empty() {
                let radius = (2. * scale as f32)
                    .min(card.thumbnail.size.w.min(card.thumbnail.size.h) as f32 * 0.5);
                self.set_clip(frame, card.thumbnail, radius, damage.size);
                let result = (|| -> Result<(), GlesError> {
                    if let Some(wallpaper) = wallpaper {
                        draw_texture_quad(
                            frame,
                            wallpaper,
                            wallpaper_source(wallpaper, damage.size),
                            card.thumbnail,
                            damage,
                            alpha,
                        )?;
                    }
                    // Actual mapped buffers, without recoloring or CPU
                    // processing. Rounded frame clip also affects windows.
                    draw_render_elements(frame, scale, &card.elements, &[damage])?;
                    Ok(())
                })();
                frame.clear_tex_program_override();
                result?;
                if card.drop_target {
                    let inset = (3. * scale).ceil() as i32;
                    let shade = Rectangle::new(
                        (card.thumbnail.loc.x + inset, card.thumbnail.loc.y + inset).into(),
                        (
                            card.thumbnail.size.w.saturating_sub(2 * inset),
                            card.thumbnail.size.h.saturating_sub(2 * inset),
                        )
                            .into(),
                    );
                    if !shade.size.is_empty() {
                        frame.draw_solid(
                            shade,
                            &[Rectangle::from_size(shade.size)],
                            Color32F::new(0., 0., 0., 0.12),
                        )?;
                    }
                }
                if card.active {
                    self.draw_contour(
                        frame,
                        card.thumbnail,
                        radius,
                        scale,
                        alpha,
                        true,
                        3.,
                        damage,
                    )?;
                }
            }
            if let Some((texture, rect)) = &card.label {
                draw_texture_quad(
                    frame,
                    texture,
                    Rectangle::from_size(texture.size().to_f64()),
                    *rect,
                    damage,
                    alpha,
                )?;
            }
            if let Some((texture, rect)) = &card.close {
                draw_texture_quad(
                    frame,
                    texture,
                    Rectangle::from_size(texture.size().to_f64()),
                    *rect,
                    damage,
                    alpha,
                )?;
            }
        }
        if let (Some(rect), Some(wallpaper)) = (prepared.plus_preview, wallpaper) {
            // The right-edge affordance is a preview of creating an empty
            // space, not a fake existing workspace. Show just its visible
            // left half of the real wallpaper, as in the reference.
            let mut src = wallpaper_source(wallpaper, damage.size);
            let full_width =
                f64::from(rect.size.h) * f64::from(damage.size.w) / f64::from(damage.size.h.max(1));
            src.size.w *= (f64::from(rect.size.w) / full_width.max(1.)).min(1.);
            draw_texture_quad(frame, wallpaper, src, rect, damage, alpha)?;
        }
        if let Some((texture, rect)) = &prepared.plus {
            draw_texture_quad(
                frame,
                texture,
                Rectangle::from_size(texture.size().to_f64()),
                *rect,
                damage,
                alpha,
            )?;
        }
        if let Some(ghost) = &prepared.drag {
            self.draw_shape(frame, ghost, scale, 1., false, damage)?;
            self.set_clip(frame, ghost.rect, ghost.radius, damage.size);
            let result = draw_render_elements(frame, scale, &ghost.elements, &[damage]);
            frame.clear_tex_program_override();
            result?;
        }
        Ok(())
    }

    fn set_clip(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        rect: Rectangle<i32, Physical>,
        radius: f32,
        output: Size<i32, Physical>,
    ) {
        if let Some(program) = &self.mask_program {
            let center = projected_center(frame, rect, output);
            frame.override_default_tex_program(
                program.clone(),
                vec![
                    Uniform::new("clip_center", center),
                    Uniform::new("clip_size", (rect.size.w as f32, rect.size.h as f32)),
                    Uniform::new("clip_radius", radius),
                ],
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strip_backdrop(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        strip: Rectangle<i32, Physical>,
        wallpaper: Option<&GlesTexture>,
        scale: f64,
        dark: bool,
        damage: Rectangle<i32, Physical>,
        alpha: f32,
    ) -> Result<(), GlesError> {
        let Some(mut region) = damage.intersection(strip) else {
            return Ok(());
        };
        region.loc -= strip.loc;
        let cached = self.strip_cache.as_ref().filter(|cache| {
            Some(cache.key.wallpaper) == wallpaper.map(GlesTexture::tex_id)
                && cache.key.output == damage.size
                && cache.key.scale == scale
                && cache.key.dark == dark
        });
        if let Some(cache) = cached {
            let mut src = Rectangle::from_size(cache.texture.size().to_f64());
            src.size.h *= f64::from(strip.size.h) / f64::from(cache.physical_height);
            Frame::render_texture_from_to(
                frame,
                &cache.texture,
                src,
                strip,
                &[region],
                &[],
                Transform::Normal,
                alpha,
            )?;
        } else if let (Some(program), Some(wallpaper)) = (&self.spaces_program, wallpaper) {
            let original = wallpaper.size().to_f64();
            let mut src = wallpaper_source(wallpaper, damage.size);
            src.size.h *= f64::from(strip.size.h) / f64::from(damage.size.h);
            let fit = f64::from(damage.size.w) / src.size.w;
            let step = 4. * scale / fit;
            frame.render_texture_from_to(
                wallpaper,
                src,
                strip,
                &[region],
                &[],
                Transform::Normal,
                alpha,
                Some(program),
                &[
                    Uniform::new(
                        "sample_step",
                        ((step / original.w) as f32, (step / original.h) as f32),
                    ),
                    Uniform::new("dark", f32::from(u8::from(dark))),
                ],
            )?;
        } else {
            let coat_alpha = 0.23 * alpha;
            let shade = if dark { 0. } else { coat_alpha };
            frame.draw_solid(
                strip,
                &[region],
                Color32F::new(shade, shade, shade, coat_alpha),
            )?;
        }
        let line = Rectangle::new(
            (strip.loc.x, strip.loc.y + strip.size.h - 1).into(),
            (strip.size.w, 1).into(),
        );
        frame.draw_solid(
            line,
            &[Rectangle::from_size(line.size)],
            Color32F::new(0., 0., 0., 0.08 * alpha),
        )?;
        Ok(())
    }

    fn draw_shape(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        preview: &PreparedPreview,
        output_scale: f64,
        alpha: f32,
        outline: bool,
        damage: Rectangle<i32, Physical>,
    ) -> Result<(), GlesError> {
        self.draw_contour(
            frame,
            preview.rect,
            preview.radius,
            output_scale,
            alpha,
            outline,
            5.5,
            damage,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_contour(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        bounds: Rectangle<i32, Physical>,
        radius: f32,
        output_scale: f64,
        alpha: f32,
        outline: bool,
        outline_css: f32,
        damage: Rectangle<i32, Physical>,
    ) -> Result<(), GlesError> {
        let Some(program) = &self.shape_program else {
            return Ok(());
        };
        if alpha <= 0. {
            return Ok(());
        }
        let pad = ((if outline {
            outline_css + 1.5
        } else {
            SHADOW_PAD
        }) * output_scale as f32)
            .ceil() as i32;
        let rect = Rectangle::new(
            (bounds.loc.x - pad, bounds.loc.y - pad).into(),
            (bounds.size.w + 2 * pad, bounds.size.h + 2 * pad).into(),
        );
        let Some(mut region) = damage.intersection(rect) else {
            return Ok(());
        };
        region.loc -= rect.loc;
        // Penumbra and outline only exist near the outer contour. Keep
        // a narrow corner/edge band, skipping the opaque center completely.
        // This reduces GPU fragment work for large previews during motion.
        let inset = radius.ceil() as i32 + 2;
        let inner_size = (bounds.size.w - inset * 2, bounds.size.h - inset * 2);
        let regions = if inner_size.0 > 0 && inner_size.1 > 0 {
            let inner = Rectangle::new((pad + inset, pad + inset).into(), inner_size.into());
            region.subtract_rect(inner)
        } else {
            vec![region]
        };
        let size: Size<i32, Buffer> = (rect.size.w, rect.size.h).into();
        frame.render_pixel_shader_to(
            program,
            Rectangle::from_size(size.to_f64()),
            rect,
            size,
            Some(&regions),
            alpha,
            &[
                Uniform::new("body_size", (bounds.size.w as f32, bounds.size.h as f32)),
                Uniform::new("radius", radius),
                Uniform::new("pixel_scale", output_scale as f32),
                Uniform::new("selected", 1.),
                Uniform::new("outline_css", outline_css),
                Uniform::new("pass", f32::from(u8::from(outline))),
            ],
        )
    }
}

fn wallpaper_source(texture: &GlesTexture, output: Size<i32, Physical>) -> Rectangle<f64, Buffer> {
    let original = texture.size().to_f64();
    let fit = (f64::from(output.w) / original.w).max(f64::from(output.h) / original.h);
    let visible = Size::<f64, Buffer>::from((f64::from(output.w) / fit, f64::from(output.h) / fit));
    Rectangle::new(
        ((original.w - visible.w) / 2., (original.h - visible.h) / 2.).into(),
        visible,
    )
}

fn draw_texture_quad(
    frame: &mut GlesFrame<'_, '_>,
    texture: &GlesTexture,
    source: Rectangle<f64, Buffer>,
    target: Rectangle<i32, Physical>,
    damage: Rectangle<i32, Physical>,
    alpha: f32,
) -> Result<(), GlesError> {
    let Some(mut region) = damage.intersection(target) else {
        return Ok(());
    };
    region.loc -= target.loc;
    Frame::render_texture_from_to(
        frame,
        texture,
        source,
        target,
        &[region],
        &[],
        Transform::Normal,
        alpha,
    )
}

/// Native plus and close are vector shapes, not text glyphs or screenshots.
/// Released 27 close is a filled white D22 disk centered on the thumbnail's
/// top-left, with a little gray round-ended X; the guide's outline icon is
/// not used in place of the observed actual desktop UI.
fn paint_space_glyph(image: &mut veyra_ui::Pixmap, scale: u32, style: LabelStyle, dark: bool) {
    use tiny_skia::{
        Color, FillRule, LineCap, Paint, PathBuilder, Stroke, Transform as SkiaTransform,
    };
    let logical_w = image.width() as f32 / scale as f32;
    let logical_h = image.height() as f32 / scale as f32;
    let (cx, cy) = (logical_w / 2., logical_h / 2.);
    let tf = SkiaTransform::from_scale(scale as f32, scale as f32);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let arms = matches!(style, LabelStyle::Plus { .. });
    let (extent, width) = if arms {
        paint.set_color(Color::from_rgba8(
            if dark { 229 } else { 68 },
            if dark { 229 } else { 64 },
            if dark { 233 } else { 61 },
            255,
        ));
        ((logical_w.min(logical_h) / 2. - 2.).clamp(1., 9.4), 1.5)
    } else {
        // The exact released light capture shows a soft white disk. Use
        // the same neutral control in dark until release dark evidence.
        let radius = (logical_w.min(logical_h) / 2. - 0.4).max(1.);
        let mut disk = PathBuilder::new();
        disk.push_circle(cx, cy + 0.35, radius);
        if let Some(path) = disk.finish() {
            paint.set_color(Color::from_rgba8(0, 0, 0, 30));
            image.fill_path(&path, &paint, FillRule::Winding, tf, None);
        }
        let mut disk = PathBuilder::new();
        disk.push_circle(cx, cy, (radius - 0.4).max(0.5));
        if let Some(path) = disk.finish() {
            paint.set_color(Color::from_rgba8(250, 250, 251, 255));
            image.fill_path(&path, &paint, FillRule::Winding, tf, None);
        }
        paint.set_color(Color::from_rgba8(91, 89, 88, 255));
        ((radius * 0.38).min(3.8), 1.3)
    };
    let mut lines = PathBuilder::new();
    if arms {
        lines.move_to(cx - extent, cy);
        lines.line_to(cx + extent, cy);
        lines.move_to(cx, cy - extent);
        lines.line_to(cx, cy + extent);
    } else {
        lines.move_to(cx - extent, cy - extent);
        lines.line_to(cx + extent, cy + extent);
        lines.move_to(cx + extent, cy - extent);
        lines.line_to(cx - extent, cy + extent);
    }
    if let Some(path) = lines.finish() {
        image.stroke_path(
            &path,
            &paint,
            &Stroke {
                width,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            tf,
            None,
        );
    }
}

fn transform_element<E: smithay::backend::renderer::element::Element>(
    element: E,
    source: Rectangle<i32, Physical>,
    target: Rectangle<i32, Physical>,
    output_scale: f64,
    transform: Scale<f64>,
) -> Option<PreviewTransform<E>> {
    let scaled = RescaleRenderElement::from_element(element, source.loc, transform);
    let moved =
        RelocateRenderElement::from_element(scaled, target.loc - source.loc, Relocate::Relative);
    CropRenderElement::from_element(moved, output_scale, target)
}

fn projected_center(
    frame: &GlesFrame<'_, '_>,
    rect: Rectangle<i32, Physical>,
    output_size: Size<i32, Physical>,
) -> (f32, f32) {
    let p = frame.projection();
    let center: Point<f32, Physical> = (
        rect.loc.x as f32 + rect.size.w as f32 * 0.5,
        rect.loc.y as f32 + rect.size.h as f32 * 0.5,
    )
        .into();
    let clip_x = p[0] * center.x + p[3] * center.y + p[6];
    let clip_y = p[1] * center.x + p[4] * center.y + p[7];
    (
        (clip_x + 1.) * output_size.w as f32 * 0.5,
        (clip_y + 1.) * output_size.h as f32 * 0.5,
    )
}

fn multiply_alpha(image: &mut veyra_ui::Pixmap, opacity: u8) {
    for channel in image.data_mut() {
        *channel = ((u32::from(*channel) * u32::from(opacity) + 127) / 255) as u8;
    }
}

// Local shadow glyph alpha, separable [1,2,1] at the raster scale. This is
// small shell title art only; there is no CPU processing of client surfaces.
fn soften_text_shadow(image: &mut veyra_ui::Pixmap, scale: u32) {
    let width = image.width() as usize;
    let height = image.height() as usize;
    let step = scale as usize;
    let alpha: Vec<_> = image.data().chunks_exact(4).map(|pixel| pixel[3]).collect();
    let mut horizontal = vec![0u8; alpha.len()];
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let left = x
                .checked_sub(step)
                .map_or(0, |v| u16::from(alpha[y * width + v]));
            let right = if x + step < width {
                u16::from(alpha[i + step])
            } else {
                0
            };
            horizontal[i] = ((left + 2 * u16::from(alpha[i]) + right + 2) / 4) as u8;
        }
    }
    for (i, pixel) in image.data_mut().chunks_exact_mut(4).enumerate() {
        let y = i / width;
        let up = y
            .checked_sub(step)
            .map_or(0, |_| u16::from(horizontal[i - step * width]));
        let down = if y + step < height {
            u16::from(horizontal[i + step * width])
        } else {
            0
        };
        let soft = (up + 2 * u16::from(horizontal[i]) + down + 2) / 4;
        pixel.copy_from_slice(&[0, 0, 0, (soft * 3 / 5) as u8]);
    }
}

fn fitted_title(
    painter: &Painter<'_>,
    title: &str,
    width: f32,
    size: f32,
    weight: TextWeight,
) -> String {
    let measure = |text: &str| painter.measure_weight(text, size, weight);
    let mut label: String = title
        .chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(256)
        .collect();
    if measure(&label) <= width {
        return label;
    }
    if width < measure("…") {
        return String::new();
    }
    while label.pop().is_some() {
        if measure(&label) + measure("…") <= width {
            label.push('…');
            return label;
        }
    }
    "…".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_titles_are_measured_truncated_without_bidi_controls() {
        let fonts = Fonts::load().unwrap();
        let painter = Painter::new(400, 30, 1, &fonts).unwrap();
        let title = fitted_title(
            &painter,
            "Пример\u{202e} — окно с очень длинным названием",
            90.,
            TITLE_SIZE,
            TextWeight::Regular,
        );
        assert!(!title.contains('\u{202e}'));
        assert!(title.ends_with('…'));
        assert!(painter.measure_weight(&title, TITLE_SIZE, TextWeight::Regular) <= 90.);
        assert_eq!(
            fitted_title(&painter, "Notes", 200., TITLE_SIZE, TextWeight::Regular),
            "Notes"
        );
        assert!(fitted_title(&painter, "Notes", 1., TITLE_SIZE, TextWeight::Regular).is_empty());
    }
}
