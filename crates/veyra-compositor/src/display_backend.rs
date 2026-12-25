//! Output/backend boundary. The desktop and Wayland state must not require a
//! window-system event type. The existing Winit adapter is the baseline; a
//! direct DRM adapter must supply its own real presentation and cursor policy.
use crate::state::State;
use veyra_ui::display_ipc::{DisplayCatalog, DisplayConfig, DisplayHead, DisplayLayout, DisplayMode, DisplayPlacement, MAX_HEADS};
use ::winit::window::CursorIcon;
use smithay::{
    backend::{
        egl::ffi::egl,
        renderer::{
            Bind, ExportMem, Frame, Offscreen, Renderer, TextureMapping,
            gles::{GlesFrame, GlesRenderer, GlesTarget, GlesTexture},
        },
        allocator::Fourcc,
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    reexports::calloop::LoopHandle,
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::{
    cell::Cell, error::Error, rc::Rc,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) type DamageEpoch = Rc<Cell<u64>>;

// A buffer age is only meaningful for the exact bound target. Do not reuse
// an EGL window age for a GBM swapchain or claim retention on unknown targets.
#[derive(Clone, Copy)]
pub(crate) enum AgeSource {
    EglWindow(egl::types::EGLSurface),
    // A non-EGL target with no verified age must take the full repaint path.
    #[cfg_attr(not(feature = "native-drm"), allow(dead_code))]
    Unknown,
}

impl AgeSource {
    pub(crate) fn bound_age(self, frame: &GlesFrame<'_, '_>) -> Option<usize> {
        let Self::EglWindow(expected) = self else {
            return None;
        };
        if !frame.egl_context().display().supports_damage() {
            return None;
        }
        // SAFETY: the frame owns the current EGL context; compare the opaque
        // handles only. QuerySurface writes one EGLint and takes no ownership.
        unsafe {
            let display = egl::GetCurrentDisplay();
            let surface = egl::GetCurrentSurface(egl::DRAW as i32);
            if display == egl::NO_DISPLAY || surface == egl::NO_SURFACE || surface != expected {
                return None;
            }
            let mut age = 0;
            if egl::QuerySurface(display, surface, egl::BUFFER_AGE_EXT as i32, &mut age)
                == egl::FALSE
            {
                let _ = egl::GetError();
                return None;
            }
            usize::try_from(age).ok()
        }
    }
}

pub(crate) trait DisplayBackend: Sized {
    fn open(
        logical_size: (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>>;
    fn size(&self) -> Size<i32, Physical>;
    fn scale(&self) -> f64;
    fn refresh_mhz(&self) -> i32 {
        60_000
    }
    fn is_native_session(&self) -> bool { false }
    fn active(&self)->bool {true}
    /// Native backends reconcile connected outputs periodically. No-op for nested.
    fn poll_output_topology(&mut self, _allow_attach: bool) -> Result<bool,Box<dyn Error>> { Ok(false) }
    /// Selected scanout sizes, primary first, including newly attached heads.
    fn desktop_heads(&self)->Vec<(u32,Size<i32,Physical>,i32)> { Vec::new() }
    /// Selected physical modes and logical placement, in primary-first order.
    /// A mirror policy exposes only its primary logical output.
    fn desktop_placements(&self)->Vec<(DisplayPlacement,Size<i32,Physical>,i32)> { Vec::new() }
    /// Configured independent desktop policy, regardless of a temporary
    /// secure-frame mirror override.
    fn desktop_extended(&self)->bool {false}
    /// Test-only opt-in to the real private display persistence path.
    fn test_display_persistence(&self)->bool {false}
    fn current_display_layout(&self)->Option<DisplayLayout>{None}
    fn apply_display_layout(&mut self,_layout:DisplayLayout)->Result<(),Box<dyn Error>>{
        Err("Display layout configuration is unavailable for this backend".into())
    }
    fn set_extended(&mut self,_enabled:bool) {}
    fn bind_secondary(&mut self,_id:u32)->Result<(&mut GlesRenderer,GlesTarget<'_>),Box<dyn Error>> {
        Err("Secondary output unavailable".into())
    }
    fn display_catalog(&self) -> Option<veyra_ui::display_ipc::DisplayCatalog> {None}
    fn current_display_config(&self) -> Option<veyra_ui::display_ipc::DisplayConfig> {None}
    fn apply_display(&mut self, _config:veyra_ui::display_ipc::DisplayConfig)->Result<(),Box<dyn Error>> {
        Err("Display configuration is unavailable for this backend".into())
    }

    /// True only when rollback can safely reuse the scanout machinery.
    fn discard_unsubmitted_display_frame(&mut self) -> bool { false }

    fn software_cursor(&self) -> bool {
        false
    }
    fn transform(&self) -> Transform;
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>>;
    fn age_source(&self) -> AgeSource;
    // Synchronous success contract used by the current scene: the underlying
    // backend accepted presentation. A native KMS implementation must also
    // account for the outstanding page flip before retiring its old buffer.
    fn submit(&mut self, damage: Option<&[Rectangle<i32, Physical>]>)
    -> Result<(), Box<dyn Error>>;
    fn set_cursor(&self, icon: CursorIcon);
    fn hide_on_secure_failure(&mut self);
}

/// Test-only synthetic second monitor, drawn by the same compositor scene
/// path as native DRM, with no KMS or host display setting access. Captures
/// are accepted only into a private explicitly named scratch directory.
const FIXTURE_SECONDARY: (i32, i32) = (800, 600);
struct ExtendedFixture {
    directory: PathBuf,
    connected: bool,
    topology: u64,
    fixed_size: Size<i32,Physical>,
    selected: DisplayLayout,
    confirmed: Option<DisplayLayout>,
    resume_extended: bool,
    render_independent: bool,
    scene_ready: bool,
    scene: Option<GlesTexture>,
    scene_size: Option<Size<i32,Physical>>,
    serial: u64,
}
impl ExtendedFixture {
    fn open(fixed_size:Size<i32,Physical>) -> Result<Option<Self>, Box<dyn Error>> {
        if !(cfg!(debug_assertions)
            && std::env::var("VEYRA_EXTENDED_TEST").as_deref() == Ok("1")
            && std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1")
            && std::env::var("VEYRA_SYSTEM_CONTROLS").as_deref() == Ok("fixture")
            && std::env::var("DISPLAY").is_ok_and(|v| v.starts_with(':'))
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("WAYLAND_SOCKET").is_none())
        {
            return Ok(None);
        }
        let xauth = PathBuf::from(std::env::var_os("XAUTHORITY").ok_or("missing fixture Xauthority")?);
        if !xauth.is_file() || !xauth.parent().and_then(Path::file_name).is_some_and(|n| n.to_string_lossy().starts_with("xvfb-run.")) {
            return Err("Extended fixture requires private xvfb-run authentication".into());
        }
        let directory = PathBuf::from(std::env::var_os("VEYRA_EXTENDED_TEST_DIR").ok_or("missing fixture capture directory")?);
        if directory.parent() != Some(Path::new("/tmp")) || !directory.file_name().is_some_and(|n| n.to_string_lossy().starts_with("veyra-extended-fixture.")) {
            return Err("Extended fixture requires isolated /tmp/veyra-extended-fixture.*".into());
        }
        let info=fs::symlink_metadata(&directory)?;
        // SAFETY: geteuid takes no pointer or external input.
        if !info.is_dir() || info.mode() & 0o777 != 0o700 || info.uid() != unsafe { libc::geteuid() } {
            return Err("Extended fixture directory is not private and owned".into());
        }
        let selected=Self::default_layout(fixed_size,true,100,100,true);
        Ok(Some(Self {directory, connected:true, topology:1, fixed_size, selected,
            confirmed:None, resume_extended:true, render_independent:false,
            scene_ready:false, scene:None, scene_size:None, serial:0}))
    }

    fn default_layout(size:Size<i32,Physical>,connected:bool,primary_scale:u16,secondary_scale:u16,extended:bool)->DisplayLayout {
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config:DisplayConfig{output:1,mode:1,scale_percent:primary_scale},x:0,y:0});
        if connected {
            placements[1]=Some(DisplayPlacement{config:DisplayConfig{output:2,mode:1,scale_percent:secondary_scale},
                x:if extended{((i64::from(size.w)*100+i64::from(primary_scale)/2)/i64::from(primary_scale)) as i32}else{0},y:0});
        }
        DisplayLayout{primary:1,extended:extended&&connected,placements}
    }
    fn mode_size(&self,config:DisplayConfig)->Option<Size<i32,Physical>> {
        match (config.output,config.mode){
            (1,1)|(2,2)=>Some(self.fixed_size),
            (2,1)=>Some(FIXTURE_SECONDARY.into()),
            _=>None,
        }
    }
    fn secondary_placement(&self)->Option<DisplayPlacement>{
        self.selected.entries().find(|p|p.config.output!=self.selected.primary)
    }
    fn secondary_size(&self)->Option<Size<i32,Physical>>{
        self.mode_size(self.secondary_placement()?.config)
    }
    fn catalog(&self)->Option<DisplayCatalog>{
        let layout=self.confirmed?;
        let mut heads=Vec::new();
        for p in layout.entries(){
            let id=p.config.output;
            let modes=if id==1{vec![1]}else{vec![1,2]};
            let modes=modes.into_iter().map(|number|{
                let size=self.mode_size(DisplayConfig{output:id,mode:number,scale_percent:100})?;
                Some(DisplayMode{id:number,width:u16::try_from(size.w).ok()?,height:u16::try_from(size.h).ok()?,
                    refresh_mhz:60_000,preferred:number==1})
            }).collect::<Option<Vec<_>>>()?;
            heads.push(DisplayHead{id,label:format!("Fixture display {id}"),primary:id==layout.primary,
                active:true,current:Some(p.config.mode),modes});
        }
        Some(DisplayCatalog{topology:self.topology,heads,current:layout.get(layout.primary).map(|p|p.config),
            writable:true,extended:layout.extended,layout:Some(layout)})
    }
    fn apply_layout(&mut self,layout:DisplayLayout)->Result<(),Box<dyn Error>> {
        if !self.catalog().is_some_and(|c|c.accepts_layout(layout)){
            return Err("Invalid fixture layout or topology".into());
        }
        let primary=layout.get(layout.primary).ok_or("Fixture layout missing primary")?;
        // The outer Winit framebuffer is the real primary scene target. No
        // pretending that a smaller/larger mode was applied: only its actual
        // size is a valid primary. Select head 2's same-size mode before
        // changing primary; secondary modes still allocate real GL textures.
        if self.mode_size(primary.config)!=Some(self.fixed_size){
            return Err("Fixture primary must match real fixed Winit framebuffer size".into());
        }
        self.selected=layout;
        self.scene_ready=false;
        self.resume_extended=layout.extended;
        Ok(())
    }
    fn placements(&self)->Vec<(DisplayPlacement,Size<i32,Physical>,i32)>{
        let mut entries=self.selected.entries().filter(|p|self.selected.extended||p.config.output==self.selected.primary)
            .filter_map(|p|Some((p,self.mode_size(p.config)?,60_000))).collect::<Vec<_>>();
        entries.sort_by_key(|(p,_,_)|(p.config.output!=self.selected.primary,p.config.output));
        entries
    }
    fn poll(&mut self, allow_attach:bool) -> Result<bool, Box<dyn Error>> {
        let disconnected = match fs::symlink_metadata(self.directory.join("disconnect")) {
            Ok(meta) => {
                if !meta.is_file() || meta.uid()!=unsafe { libc::geteuid() } {
                    return Err("Invalid isolated test disconnect marker".into());
                }
                true
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
            Err(e)=>return Err(e.into()),
        };
        let connected=!disconnected;
        if connected==self.connected || (connected&&!allow_attach) { return Ok(false); }
        self.connected=connected;
        self.topology=self.topology.saturating_add(1);
        self.scene=None;
        self.scene_size=None;
        self.scene_ready=false;
        self.confirmed=None;
        let primary_scale=self.selected.get(1).map_or(100,|p|p.config.scale_percent);
        let secondary_scale=self.selected.get(2).map_or(100,|p|p.config.scale_percent);
        self.selected=Self::default_layout(self.fixed_size,connected,primary_scale,secondary_scale,self.resume_extended);
        if !connected {
            match fs::remove_file(self.directory.join("secondary.ppm")) {
                Ok(())=>{},
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(e)=>return Err(e.into()),
            }
        }
        eprintln!("fixture secondary topology={} connected={connected}",self.topology);
        Ok(true)
    }

    // Atomically replace the observed frame; a reader never sees half a PPM.
    fn capture(&mut self, pixels:&[u8]) -> Result<(), Box<dyn Error>> {
        let size=self.secondary_size().ok_or("Missing fixture secondary capture dimensions")?;
        let (w,h)=(size.w,size.h);
        if pixels.len()!=w as usize*h as usize*3 { return Err("Invalid secondary readback length".into()); }
        self.serial=self.serial.checked_add(1).ok_or("fixture frame serial exhausted")?;
        let temp=self.directory.join(format!(".secondary-{}.ppm",self.serial));
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        write!(file,"P6\n{w} {h}\n255\n")?;
        file.write_all(pixels)?;
        drop(file);
        fs::rename(temp,self.directory.join("secondary.ppm"))?;
        eprintln!("fixture secondary presented frame={} independent={} output={} size={}x{}",self.serial,self.render_independent,
            self.secondary_placement().ok_or("Missing fixture secondary")?.config.output,w,h);
        Ok(())
    }
}

/// GL readback is contiguous RGBA (ABGR8888 in DRM format names), not a
/// screenshot of the outer X11 window. Flip its row order for top-left PPM.
fn rgb_rows(rgba:&[u8], size:Size<i32,Physical>, flipped:bool) -> Result<Vec<u8>,Box<dyn Error>> {
    let (w,h)=(usize::try_from(size.w)?,usize::try_from(size.h)?);
    if w==0||h==0||rgba.len()!=w.checked_mul(h).and_then(|n|n.checked_mul(4)).ok_or("readback overflow")? {
        return Err("Invalid GL RGBA readback".into());
    }
    let mut rgb=Vec::with_capacity(w*h*3);
    for y in 0..h {
        let row=if flipped {h-1-y} else {y};
        for pixel in rgba[row*w*4..(row+1)*w*4].chunks_exact(4) {
            rgb.extend_from_slice(&pixel[..3]);
        }
    }
    Ok(rgb)
}

/// Emulate the safe mirror path for a secure/power frame in the test only.
/// Its input is actual primary framebuffer pixels, never the old independent
/// secondary texture. The production backend still performs KMS rendering.
fn fixture_mirror(rgb:&[u8],size:Size<i32,Physical>,target:Size<i32,Physical>)->Vec<u8>{
    let (w,h)=(target.w,target.h);
    let (sw,sh)=(size.w,size.h);
    let ratio=(f64::from(w)/f64::from(sw)).min(f64::from(h)/f64::from(sh));
    let (dw,dh)=((f64::from(sw)*ratio).round() as i32,(f64::from(sh)*ratio).round() as i32);
    let (left,top)=((w-dw)/2,(h-dh)/2);
    let mut out=vec![0;w as usize*h as usize*3];
    for y in 0..dh {
        for x in 0..dw {
            let from=((y*sh/dh)*sw+x*sw/dw) as usize*3;
            let to=((top+y)*w+left+x) as usize*3;
            out[to..to+3].copy_from_slice(&rgb[from..from+3]);
        }
    }
    out
}

pub(crate) struct WindowOutput(WinitGraphicsBackend<GlesRenderer>,Option<ExtendedFixture>);

impl DisplayBackend for WindowOutput {
    fn open(
        (width, height): (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>> {
        // Only the private fixture may freeze Winit's physical window size.
        // Real nested sessions retain normal host resize behavior.
        let fixture=ExtendedFixture::open((i32::try_from(width)?,i32::try_from(height)?).into())?;
        let is_fixture=fixture.is_some();
        let (backend, source) = winit::init_from_attributes::<GlesRenderer>(
            ::winit::window::Window::default_attributes()
                .with_title("Veyra — тестовый сеанс")
                .with_inner_size(::winit::dpi::LogicalSize::new(
                    f64::from(width),
                    f64::from(height),
                ))
                .with_resizable(!is_fixture)
                .with_visible(true),
        )?;
        if fixture.as_ref().is_some_and(|f|f.fixed_size!=backend.window_size()){
            return Err("Fixture Winit framebuffer has unexpected initial dimensions".into());
        }
        handle.insert_source(source, move |event, _, state| {
            if matches!(
                event,
                WinitEvent::Resized { .. } | WinitEvent::Redraw | WinitEvent::Focus(_)
            ) {
                damage_epoch.set(damage_epoch.get().wrapping_add(1));
            }
            match event {
                WinitEvent::Resized { size, scale_factor } => {
                    if is_fixture {state.dirty=true;}else{state.resize(size, scale_factor);}
                },
                WinitEvent::Input(event) => state.input(event),
                WinitEvent::Redraw => state.dirty = true,
                WinitEvent::Focus(active) => state.host_focus(active),
                WinitEvent::CloseRequested => state.running = false,
            }
        })?;
        Ok(Self(backend,fixture))
    }
    fn size(&self) -> Size<i32, Physical> {
        self.0.window_size()
    }
    fn scale(&self) -> f64 {
        self.1.as_ref().and_then(|f|f.selected.get(f.selected.primary)).map_or_else(||self.0.scale_factor(),|p|f64::from(p.config.scale_percent)/100.)
    }
    fn transform(&self) -> Transform {
        Transform::Flipped180
    }
    fn software_cursor(&self)->bool{self.1.is_some()}
    fn poll_output_topology(&mut self,allow_attach:bool)->Result<bool,Box<dyn Error>>{
        if let Some(f)=self.1.as_mut(){
            if f.fixed_size!=self.0.window_size(){return Err("Fixture primary framebuffer unexpectedly resized".into());}
            f.poll(allow_attach)
        }else{Ok(false)}
    }
    fn desktop_heads(&self)->Vec<(u32,Size<i32,Physical>,i32)>{
        self.desktop_placements().into_iter().map(|(p,size,refresh)|(p.config.output,size,refresh)).collect()
    }
    fn desktop_placements(&self)->Vec<(DisplayPlacement,Size<i32,Physical>,i32)>{
        self.1.as_ref().map_or_else(Vec::new,ExtendedFixture::placements)
    }
    fn desktop_extended(&self)->bool{
        self.1.as_ref().is_some_and(|f|f.selected.extended)
    }
    fn test_display_persistence(&self)->bool{
        cfg!(debug_assertions)&&std::env::var("VEYRA_TEST_SAVE_LAYOUT").as_deref()==Ok("1")
            &&self.1.as_ref().is_some_and(|f|std::env::var_os("XDG_CONFIG_HOME")
                .is_some_and(|p|Path::new(&p)==f.directory.join("config")))
    }
    fn display_catalog(&self)->Option<DisplayCatalog>{self.1.as_ref()?.catalog()}
    fn current_display_layout(&self)->Option<DisplayLayout>{Some(self.1.as_ref()?.selected)}
    fn current_display_config(&self)->Option<DisplayConfig>{
        let f=self.1.as_ref()?;
        f.selected.get(f.selected.primary).map(|p|p.config)
    }
    fn apply_display_layout(&mut self,layout:DisplayLayout)->Result<(),Box<dyn Error>>{
        self.1.as_mut().ok_or("Extended fixture unavailable")?.apply_layout(layout)
    }
    fn discard_unsubmitted_display_frame(&mut self)->bool {self.1.is_some()}
    fn set_extended(&mut self,enabled:bool){
        if let Some(f)=self.1.as_mut(){f.render_independent=enabled&&f.connected&&f.selected.extended;f.scene_ready=false;}
    }
    fn bind_secondary(&mut self,id:u32)->Result<(&mut GlesRenderer,GlesTarget<'_>),Box<dyn Error>>{
        let f=self.1.as_mut().ok_or("Extended fixture unavailable")?;
        if !f.render_independent||!f.connected||f.secondary_placement().is_none_or(|p|p.config.output!=id){
            return Err("Invalid fixture secondary target".into());
        }
        let size=f.secondary_size().ok_or("Missing fixture secondary dimensions")?;
        let renderer=self.0.renderer();
        if f.scene.is_none()||f.scene_size!=Some(size){
            f.scene=Some(renderer.create_buffer(Fourcc::Abgr8888,(size.w,size.h).into())?);
            f.scene_size=Some(size);
        }
        let target=renderer.bind(f.scene.as_mut().ok_or("Missing fixture texture")?)?;
        f.scene_ready=true;
        Ok((renderer,target))
    }
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>> {
        Ok(self.0.bind()?)
    }
    fn age_source(&self) -> AgeSource {
        if self.1.is_some(){AgeSource::Unknown}else{AgeSource::EglWindow(self.0.egl_surface().get_surface_handle())}
    }
    fn submit(
        &mut self,
        damage: Option<&[Rectangle<i32, Physical>]>,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(f)=self.1.as_mut().filter(|f|f.connected) {
            let primary_size=self.0.window_size();
            let target_size=f.secondary_size().ok_or("Missing fixture secondary size")?;
            let pixels=if f.render_independent {
                if !f.scene_ready{return Err("Fixture independent scene was not rendered this frame".into());}
                let renderer=self.0.renderer();
                let mapping=renderer.copy_texture(f.scene.as_ref().ok_or("Fixture scene missing")?,Rectangle::from_size((target_size.w,target_size.h).into()),Fourcc::Abgr8888)?;
                let flipped=mapping.flipped();
                rgb_rows(renderer.map_texture(&mapping)?,target_size,flipped)?
            }else{
                let (renderer,target)=self.0.bind()?;
                let mapping=renderer.copy_framebuffer(&target,Rectangle::from_size((primary_size.w,primary_size.h).into()),Fourcc::Abgr8888)?;
                let flipped=mapping.flipped();
                let rgb=rgb_rows(renderer.map_texture(&mapping)?,primary_size,flipped)?;
                fixture_mirror(&rgb,primary_size,target_size)
            };
            // Exporting GL memory can change the bound EGL/FBO target.
            // Rebind the primary without drawing over its completed frame.
            {
                let (renderer,mut target)=self.0.bind()?;
                renderer.render(&mut target,primary_size,Transform::Flipped180)?.finish()?.wait()?;
            }
            self.0.submit(damage)?;
            f.capture(&pixels)?;
            f.scene_ready=false;
            f.confirmed=Some(f.selected);
            Ok(())
        }else{
            self.0.submit(damage)?;
            if let Some(f)=self.1.as_mut(){f.confirmed=Some(f.selected);}
            Ok(())
        }
    }
    fn set_cursor(&self, icon: CursorIcon) {
        if self.1.is_some(){self.0.window().set_cursor_visible(false);}else{self.0.window().set_cursor(icon);}
    }
    fn hide_on_secure_failure(&mut self) {
        self.0.window().set_visible(false);
        if let Some(f)=self.1.as_mut(){
            let _=fs::remove_file(f.directory.join("secondary.ppm"));
            f.confirmed=None;
            f.scene=None;
            f.scene_size=None;
        }
    }
}

/// Physical mice supply relative deltas, unlike the nested absolute host
/// pointer. Reject non-finite events and keep the result on a valid logical
/// output pixel, including a temporarily 1x1 screen during initialization.
pub(crate) fn relative_pointer_position(
    pos: Point<f64, Logical>,
    delta: Point<f64, Logical>,
    extent: Size<i32, Logical>,
) -> Option<Point<f64, Logical>> {
    if extent.w <= 0
        || extent.h <= 0
        || ![pos.x, pos.y, delta.x, delta.y]
            .into_iter()
            .all(f64::is_finite)
    {
        return None;
    }
    Some(
        (
            (pos.x + delta.x).clamp(0., f64::from(extent.w - 1)),
            (pos.y + delta.y).clamp(0., f64::from(extent.h - 1)),
        )
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_motion_preserves_fractional_logical_coordinates() {
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (2.5, -4.25).into(), (100, 100).into()),
            Some((22.5, 25.75).into())
        );
    }
    #[test]
    fn relative_motion_clamps_all_edges_and_one_pixel_output() {
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (-999., 999.).into(), (100, 80).into()),
            Some((0., 79.).into())
        );
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (999., -999.).into(), (100, 80).into()),
            Some((99., 0.).into())
        );
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (999., 999.).into(), (1, 1).into()),
            Some((0., 0.).into())
        );
    }
    #[test]
    fn invalid_relative_motion_and_empty_output_ignored() {
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (f64::NAN, 0.).into(), (100, 100).into()),
            None
        );
        assert_eq!(
            relative_pointer_position(
                (0., 0.).into(),
                (f64::INFINITY, 0.).into(),
                (100, 100).into()
            ),
            None
        );
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (0., 0.).into(), (0, 100).into()),
            None
        );
    }
}
