//! Native same-GPU scanouts with independent secondary render targets or secure mirroring.
//! It must never take over the currently running desktop. No automatic VT
//! switching, root execution or direct privileged device open is performed.
use crate::{
    display_backend::{AgeSource, DamageEpoch, DisplayBackend},
    state::State,
};
use ::winit::window::CursorIcon;
use smithay::{
    backend::{
        allocator::{
            Fourcc,
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            Bind, Frame, Offscreen, Renderer,
            gles::{GlesRenderer, GlesTarget, GlesTexture},
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent},
    },
    reexports::{
        calloop::LoopHandle,
        drm::control::{Device as ControlDevice, Event, Mode, ModeFlags, ModeTypeFlags, connector, crtc, property},
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, Physical, Rectangle, Size, Transform},
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    error::Error,
    fs,
    io::{self, IsTerminal},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use veyra_ui::display_ipc::{DisplayCatalog, DisplayConfig, DisplayHead, DisplayMode, DisplayLayout, DisplayPlacement};
type Surface = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;
use veyra_ui::display_ipc::{MAX_HEADS, MAX_MODES};
// Bound aggregate scanout capacity (including two 4K monitors). A missing
// allocator must be an inactive mirror, not an unusably large native session.
const MAX_SCANOUT_PIXELS:u64=18_000_000;
const TOPOLOGY_POLL:Duration=Duration::from_secs(1);
const HOTPLUG_RETRY:Duration=Duration::from_secs(5);

// Preserve surviving mode IDs across EDID reordering and never recycle an
// advertised ID: in-progress trials must not roll back to another timing.
fn replace_mode_ids<T:Eq>(old:&[T],ids:&[u32],new:&[T],next:&mut u32)->Result<Vec<u32>,Box<dyn Error>>{
    new.iter().map(|m| {
        if let Some(i)=old.iter().position(|v|v==m){return Ok(ids[i]);}
        *next=next.checked_add(1).ok_or("Display mode ID space exhausted")?;
        Ok(*next)
    }).collect()
}

// Each Smithay use_mode performs a per-CRTC TEST_ONLY and changes the
// *pending* mode only after success. If a later test fails, restore every
// earlier pending mode in reverse order before returning a rejection.
fn stage_modes<T:Copy+Eq,E>(changes:&[(usize,T,T)],mut set:impl FnMut(usize,T)->Result<(),E>)->Result<(),(E,bool)>{
    let mut staged=Vec::new();
    for &(index,old,new) in changes{
        if old==new{continue;}
        if let Err(err)=set(index,new){
            let mut restored=true;
            for (i,mode) in staged.into_iter().rev(){if set(i,mode).is_err(){restored=false;}}
            return Err((err,restored));
        }
        staged.push((index,old));
    }
    Ok(())
}
fn independent_frame_ready(extended:bool,heads:impl IntoIterator<Item=(bool,bool,bool)>)->bool{
    !extended||heads.into_iter().all(|(active,ready,texture)|!active||(ready&&texture))
}
fn mode_pixels(mode:Mode)->u64{let(w,h)=mode.size();u64::from(w)*u64::from(h)}

struct Scanout {
    connector:connector::Handle,
    label:String,
    modes:Vec<Mode>,
    mode_ids:Vec<u32>,
    next_mode_id:u32,
    selected:Mode,
    scale_percent:u16,
    origin:(i32,i32),
    surface:Option<Surface>,
    // Only a matched flip can establish that this mode has become visible.
    confirmed:Option<Mode>,
    queued:bool,
    prepared:bool, // next_fb retained inside Smithay if drawing failed
    retry_at:Instant,
    scene:Option<GlesTexture>,
    scene_ready:bool,
}
impl Scanout {
    fn id(&self)->u32{self.connector.into()}
    fn mode_id(&self,mode:Mode)->Option<u32>{
        self.modes.iter().position(|m|*m==mode).map(|i|self.mode_ids[i])
    }
    fn mode_by_id(&self,id:u32)->Option<Mode>{self.mode_ids.iter().position(|&m|m==id).map(|i|self.modes[i])}
    fn new(connector:connector::Handle,label:String,modes:Vec<Mode>,selected:Mode,surface:Option<Surface>)->Self{
        let next_mode_id=modes.len() as u32;
        Self{connector,label,modes,mode_ids:(1..=next_mode_id).collect(),next_mode_id,selected,scale_percent:100,origin:(0,0),surface,
            confirmed:None,queued:false,prepared:false,retry_at:Instant::now(),scene:None,scene_ready:false}
    }
    fn replace_modes(&mut self,modes:Vec<Mode>)->Result<bool,Box<dyn Error>>{
        if self.modes==modes{return Ok(false);}
        self.mode_ids=replace_mode_ids(&self.modes,&self.mode_ids,&modes,&mut self.next_mode_id)?;
        self.modes=modes;
        Ok(true)
    }
    fn retire_verified(&mut self)->Result<(),Box<dyn Error>>{
        // MST connectors may disappear entirely. Re-read the surface's
        // current connector list before clearing rather than writing stale
        // connector properties. Called only after exclusive routing checks
        // and with no unresolved buffer.
        if let Some(surface)=&self.surface{surface.surface().reset_state()?;}
        self.abandon()
    }
    fn abandon(&mut self)->Result<(),Box<dyn Error>>{
        // A formerly visible secondary can contain private content: don't
        // acknowledge a secure frame unless the secondary was also cleared.
        if let Some(surface)=self.surface.as_ref(){
            if self.confirmed.is_some() || self.queued {
                surface.surface().clear()?;
            }
        }
        self.surface.take();
        self.scene=None;
        self.scene_ready=false;
        self.retry_at=Instant::now()+HOTPLUG_RETRY;
        self.confirmed=None;
        self.queued=false;
        self.prepared=false;
        Ok(())
    }
}

pub(crate) struct NativeOutput {
    heads: Vec<Scanout>, // selected primary always first; CRTC ownership never reordered at the kernel
    writable: bool,
    topology: u64,
    renderer: GlesRenderer,
    gbm:GbmDevice<DrmDeviceFd>,
    // The desktop policy and temporary protected/power-frame rendering are
    // distinct: secure mirroring never changes the user's selected layout.
    configured_extended:bool,
    extended:bool,
    confirmed_layout:Option<DisplayLayout>,
    // Until every CRTC has presented the requested frame, secondary failures
    // are transaction failures, not an implicit successful partial layout.
    layout_pending:bool,
    // A failed multi-head commit can leave some actual modes/contents newer
    // than others. If the subsequent compensating restore is rejected, the
    // backend must stop instead of drawing a silently partial layout.
    recovery_required:bool,
    poisoned:bool,
    hotplug_enabled:bool,
    hotplug_epoch:Rc<Cell<u64>>,
    removed_device:Rc<Cell<bool>>,
    observed_hotplug_epoch:u64,
    last_poll:Instant,
    // A timed-out page flip can still arrive late. Never reassign its CRTC
    // to a different new surface within this native session.
    quarantined_crtcs:HashSet<crtc::Handle>,
    device: Rc<RefCell<DrmDevice>>,
    session: LibSeatSession,
    resume_epoch: Rc<std::cell::Cell<u64>>,
    applied_resume_epoch:u64,
}

fn is_tty_name(name: &str) -> bool {
    name.strip_prefix("tty").is_some_and(|n| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && n.parse::<u32>().is_ok_and(|v| (1..=63).contains(&v))
    })
}

pub(crate) fn check_session() -> Result<(), Box<dyn Error>> {
    if std::env::var_os("VEYRA_EXPERIMENTAL_DRM").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Err("Native DRM is experimental; requires explicit VEYRA_EXPERIMENTAL_DRM=1 in a separate test TTY".into());
    }
    // Never acquire DRM from a desktop-launched terminal, SSH, root or
    // an inactive VT. Check before libseat or any primary device is opened.
    if unsafe { libc::geteuid() } == 0
        || !io::stdin().is_terminal()
        || [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "SSH_CONNECTION",
            "SSH_TTY",
        ]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return Err("Native DRM requires a local unprivileged text console, without another graphical session".into());
    }
    let tty = fs::read_link("/proc/self/fd/0")?;
    let name = tty
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Missing TTY name")?;
    let active = fs::read_to_string("/sys/class/tty/tty0/active")?;
    if !is_tty_name(name) || tty != Path::new("/dev").join(name) || active.trim() != name {
        return Err("Native DRM refuses an inactive or non-kernel TTY".into());
    }
    Ok(())
}

fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

// In the root-installed native session prefer a usable internal panel,
// then the boot GPU and a deterministic connector. Unpackaged DRM tests
// retain their original ambiguity refusal; this does not take host outputs.
fn discover_output(sysfs:&Path,dev:&Path,installed:bool)->Result<(PathBuf,String),Box<dyn Error>>{
    let mut candidates=Vec::new();
    for entry in fs::read_dir(sysfs)? {
        let entry=entry?;let file=entry.file_name();let Some(name)=file.to_str()else{continue;};
        let Some((card,connector))=name.split_once('-')else{continue;};if !is_card_name(card){continue;}
        let status=fs::read_to_string(entry.path().join("status"))?;if status.trim()!="connected"{continue;}
        let modes=fs::read_to_string(entry.path().join("modes"))?;
        if modes.trim().is_empty(){if installed{continue;}else{return Err("Connected output has no modes".into());}}
        let panel=connector.starts_with("eDP-")||connector.starts_with("LVDS-")||connector.starts_with("DSI-");
        let boot=fs::read_to_string(sysfs.join(card).join("device/boot_vga")).ok().is_some_and(|s|s.trim()=="1");
        candidates.push((!panel,!boot,card.to_owned(),connector.to_owned()));
    }
    if candidates.is_empty()||(!installed&&candidates.len()!=1){return Err(format!("Native display: {} usable connected outputs",candidates.len()).into());}
    candidates.sort();let (_,_,card,connector)=candidates.remove(0);Ok((dev.join(card),connector))
}
#[cfg(test)]
fn discover_card(sysfs:&Path,dev:&Path)->Result<PathBuf,Box<dyn Error>>{discover_output(sysfs,dev,false).map(|v|v.0)}
// Smithay calculates the refresh from the actual pixel clock/totals, not
// the integer vrefresh convenience field (which loses e.g. 59.94 Hz).
fn timing_refresh(clock:u32,htotal:u16,vtotal:u16,flags:ModeFlags,vscan:u16)->Option<u32>{
    if clock==0||htotal==0||vtotal==0{return None;}
    let mut mhz=(u64::from(clock)*1_000_000/u64::from(htotal)+u64::from(vtotal)/2)/u64::from(vtotal);
    if flags.contains(ModeFlags::INTERLACE){mhz*=2;}
    if flags.contains(ModeFlags::DBLSCAN){mhz/=2;}
    if vscan>1{mhz/=u64::from(vscan);}
    u32::try_from(mhz).ok().filter(|r|(23_000..=240_500).contains(r))
}
fn mode_refresh(mode:Mode)->Option<u32>{
    timing_refresh(mode.clock(),mode.hsync().2,mode.vsync().2,mode.flags(),mode.vscan())
}
fn supported(mode:&Mode)->bool{
    let(w,h)=mode.size();
    (640..=4096).contains(&w)&&(480..=2160).contains(&h)&&mode_refresh(*mode).is_some()
}
fn mode_catalog(modes:&[Mode])->Vec<Mode>{
    // Keep preferred first; otherwise retain driver's order. Eliminate
    // duplicate display choices while retaining the exact chosen timings.
    let mut all=Vec::new();
    for preferred in [true,false] {
        for &mode in modes {
            if !supported(&mode)||mode.mode_type().contains(ModeTypeFlags::PREFERRED)!=preferred {continue;}
            if !all.iter().any(|m:&Mode|m.size()==mode.size()&&mode_refresh(*m)==mode_refresh(mode)){
                all.push(mode);
            }
            if all.len()==MAX_MODES{return all;}
        }
    }
    all
}
fn scale_fits((w,h):(u16,u16),scale:u16)->bool{
    veyra_ui::display_ipc::SCALES.contains(&scale)&&
    u32::from(w)*100>=640*u32::from(scale)&&u32::from(h)*100>=480*u32::from(scale)
}
fn scale_valid(mode:Mode,scale:u16)->bool{scale_fits(mode.size(),scale)}
fn mode_size(mode:Mode)->Size<i32,Physical>{
    (i32::from(mode.size().0),i32::from(mode.size().1)).into()
}

// One connector may have several possible encoders. Match free CRTCs
// deterministically by augmenting paths instead of a greedy first-fit,
// which can incorrectly reject a second monitor.
fn match_free<T:Copy+Eq+std::hash::Hash>(options:&[Vec<T>])->Vec<Option<T>>{
    fn find<T:Copy+Eq+std::hash::Hash>(i:usize,options:&[Vec<T>],assigned:&mut HashMap<T,usize>,seen:&mut HashSet<T>)->bool{
        for &crtc in &options[i] {
            if !seen.insert(crtc){continue;}
            let old=assigned.get(&crtc).copied();
            if old.is_none()||find(old.unwrap(),options,assigned,seen){
                assigned.insert(crtc,i);
                return true;
            }
        }
        false
    }
    let mut assigned=HashMap::new();
    for i in 0..options.len(){find(i,options,&mut assigned,&mut HashSet::new());}
    let mut result=vec![None;options.len()];
    for (crtc,i) in assigned {result[i]=Some(crtc);}
    result
}

// The primary might have two free encoders while a secondary has only
// one. Choose a deterministic primary that doesn't unnecessarily steal it.
fn maximize_outputs<T:Copy+Eq+std::hash::Hash>(primary:&[T],mirrors:&[Vec<T>])->Option<(T,Vec<Option<T>>)> {
    let mut best=None;
    let mut count=None;
    for &p in primary{
        let options:Vec<Vec<T>>=mirrors.iter().map(|choices|choices.iter().copied().filter(|c|*c!=p).collect()).collect();
        let matches=match_free(&options);
        let score=matches.iter().filter(|c|c.is_some()).count();
        if count.is_none_or(|previous|score>previous){best=Some((p,matches));count=Some(score);}
    }
    best
}
struct ConnectorPlan {
    connector:connector::Handle,
    label:String,
    modes:Vec<Mode>,
    crtc:Option<crtc::Handle>,
}
fn select_outputs(device:&DrmDevice,preferred:&str,installed:bool)->Result<Vec<ConnectorPlan>,Box<dyn Error>>{
    let resources=device.resource_handles()?;
    let mut connectors=resources.connectors().iter().map(|c|device.get_connector(*c,true)).collect::<Result<Vec<_>,_>>()?;
    connectors.sort_by_key(|c|(c.to_string()!=preferred,u32::from(c.handle())));
    let connected:Vec<_>=connectors.iter().filter(|c|c.state()==connector::State::Connected).collect();
    if !installed&&connected.len()!=1{return Err("DRM topology changed or multiple outputs connected; refusing modeset".into());}
    let primary=connected.first().filter(|c|c.to_string()==preferred).ok_or("Preferred connector changed or disappeared")?;
    let mut routes=HashMap::new();
    for conn in &connectors{
        for crtc in connector_routes(device,conn)?{routes.entry(crtc).or_insert_with(Vec::new).push(conn.handle());}
    }
    let mut active=HashSet::new();
    for &crtc in resources.crtcs(){if device.get_crtc(crtc)?.mode().is_some(){active.insert(crtc);}}
    let compatible=|conn:&connector::Info|->Result<Vec<crtc::Handle>,Box<dyn Error>>{
        let mut acc=HashSet::new();
        for &enc in conn.encoders(){
            let encoder=device.get_encoder(enc)?;
            acc.extend(resources.filter_crtcs(encoder.possible_crtcs()));
        }
        let mut result:Vec<_>=acc.into_iter().collect();
        result.sort_by_key(|h|u32::from(*h));
        Ok(result)
    };
    let assigned=|conn:connector::Handle|routes.iter().find_map(|(crtc,list)|list.contains(&conn).then_some(*crtc));
    let exclusive=|crtc:crtc::Handle,conn:connector::Handle|!route_conflict(&routes,crtc,conn);
    let primary_modes=mode_catalog(primary.modes());
    if primary_modes.is_empty(){return Err("No supported display mode".into());}
    let possible=compatible(primary)?;
    let primary_options=if let Some(current)=assigned(primary.handle()){
        // An already routed primary can be reused only when exclusive.
        possible.into_iter().filter(|&c|c==current&&exclusive(c,primary.handle())).collect::<Vec<_>>()
    }else{
        possible.into_iter().filter(|c|!active.contains(c)&&routes.get(c).is_none()).collect()
    };
    let mut plans=vec![ConnectorPlan{connector:primary.handle(),label:primary.to_string(),modes:primary_modes,crtc:None}];
    let mut options=Vec::new();
    if installed {
        for conn in connected.iter().skip(1).take(MAX_HEADS-1){
            let modes=mode_catalog(conn.modes());
            let current=assigned(conn.handle());
            // A secondary already using an active CRTC is not ours. Never
            // disable or reconfigure its route. Free inactive CRTCs only.
            let choices=if modes.is_empty(){Vec::new()}else{
                compatible(conn)?.into_iter().filter(|&c|!active.contains(&c)&&
                    current.is_none_or(|a|a==c)&&exclusive(c,conn.handle())).collect()
            };
            options.push(choices);
            plans.push(ConnectorPlan{connector:conn.handle(),label:conn.to_string(),modes,crtc:None});
        }
    }
    let (crtc,mirrors)=maximize_outputs(&primary_options,&options).ok_or("No isolated compatible primary CRTC")?;
    if !installed&&active.iter().any(|&c|c!=crtc){return Err("Another CRTC is active; refusing to disturb another output".into());}
    plans[0].crtc=Some(crtc);
    for (plan,c) in plans.iter_mut().skip(1).zip(mirrors){plan.crtc=c;}
    Ok(plans)
}

fn aspect_fit(source:Size<i32,Physical>,target:Size<i32,Physical>)->Rectangle<i32,Physical>{
    let(sw,sh,tw,th)=(i64::from(source.w),i64::from(source.h),i64::from(target.w),i64::from(target.h));
    let(w,h)=if tw*sh<=th*sw{(tw,(tw*sh/sw).max(1))}else{((th*sw/sh).max(1),th)};
    Rectangle::new((((tw-w)/2) as i32,((th-h)/2) as i32).into(),(w as i32,h as i32).into())
}

fn new_scene(renderer:&mut GlesRenderer,mode:Mode)->Result<GlesTexture,Box<dyn Error>>{
    Ok(renderer.create_buffer(Fourcc::Abgr8888,(i32::from(mode.size().0),i32::from(mode.size().1)).into())?)
}
fn new_surface(drm:&mut DrmDevice,gbm:&GbmDevice<DrmDeviceFd>,renderer:&GlesRenderer,
    crtc:crtc::Handle,connector:connector::Handle,mode:Mode)->Result<Surface,Box<dyn Error>>{
    let formats=<GlesRenderer as Bind<Dmabuf>>::supported_formats(renderer).ok_or("No EGL dmabuf rendering formats")?;
    let allocator=GbmAllocator::new(gbm.clone(),GbmBufferFlags::RENDERING|GbmBufferFlags::SCANOUT);
    Ok(Surface::new(drm.create_surface(crtc,mode,&[connector])?,allocator,
        &[Fourcc::Argb8888,Fourcc::Xrgb8888],formats.iter().copied())?)
}

// Atomic CRTC_ID is authoritative even when a legacy encoder is absent.
// Reserve the union if the two views disagree; never assume a possible
// foreign route is free. Missing/unknown atomic route data is fatal.
fn connector_routes(drm:&DrmDevice,info:&connector::Info)->Result<Vec<crtc::Handle>,Box<dyn Error>>{
    let mut routes=Vec::new();
    if let Some(encoder)=info.current_encoder(){if let Some(crtc)=drm.get_encoder(encoder)?.crtc(){routes.push(crtc);}}
    if drm.is_atomic(){
        let properties=drm.get_properties(info.handle())?;
        let (ids,values)=properties.as_props_and_values();
        let mut found=false;
        for (&id,&value) in ids.iter().zip(values){
            let prop=drm.get_property(id)?;
            if prop.name().to_bytes()!=b"CRTC_ID"{continue;}
            found=true;
            match prop.value_type().convert_value(value){
                property::Value::CRTC(Some(crtc))=>{if !routes.contains(&crtc){routes.push(crtc);}},
                property::Value::CRTC(None)=>{},
                _=>return Err("Unknown atomic CRTC route property".into()),
            }
            break;
        }
        if !found{return Err("Missing atomic CRTC route property".into());}
    }
    Ok(routes)
}

// All routes (including disconnected connectors and foreign owners) must
// be inspected before allocating, clearing or changing any owned CRTC.
struct TopologySnapshot{
    connected:Vec<(connector::Handle,String,Vec<Mode>)>,
    routes:HashMap<crtc::Handle,Vec<connector::Handle>>,
    active:HashSet<crtc::Handle>,
    crtcs:HashSet<crtc::Handle>,
    compatible:HashMap<connector::Handle,Vec<crtc::Handle>>,
}
fn route_conflict<C:Copy+Eq+std::hash::Hash,H:Copy+Eq>(routes:&HashMap<C,Vec<H>>,crtc:C,connector:H)->bool{
    routes.iter().any(|(&c,owners)|{
        (c==crtc&&owners.as_slice()!=[connector])||(c!=crtc&&owners.contains(&connector))
    })
}
fn free_route<C:Copy+Eq+std::hash::Hash,H:Copy+Eq>(routes:&HashMap<C,Vec<H>>,occupied:&HashSet<C>,reserved:&HashSet<C>,candidate:C,connector:H)->bool{
    !occupied.contains(&candidate)&&!reserved.contains(&candidate)&&!route_conflict(routes,candidate,connector)
}
fn topology_snapshot(drm:&DrmDevice,force:bool)->Result<TopologySnapshot,Box<dyn Error>>{
    let resources=drm.resource_handles()?;
    let crtcs=resources.crtcs().iter().copied().collect();
    let mut routes=HashMap::new();
    let mut connected=Vec::new();
    let mut compatible=HashMap::new();
    for &handle in resources.connectors(){
        let info=drm.get_connector(handle,force)?;
        for crtc in connector_routes(drm,&info)?{routes.entry(crtc).or_insert_with(Vec::new).push(handle);}
        if info.state()==connector::State::Connected{
            let mut options=HashSet::new();
            for &encoder in info.encoders(){
                options.extend(resources.filter_crtcs(drm.get_encoder(encoder)?.possible_crtcs()));
            }
            let mut options:Vec<_>=options.into_iter().collect();options.sort_by_key(|c|u32::from(*c));
            compatible.insert(handle,options);
            connected.push((handle,info.to_string(),mode_catalog(info.modes())));
        }
    }
    connected.sort_by_key(|(h,_,_)|u32::from(*h));
    let mut active=HashSet::new();
    for &c in resources.crtcs(){if drm.get_crtc(c)?.mode().is_some(){active.insert(c);}}
    Ok(TopologySnapshot{connected,routes,active,crtcs,compatible})
}
impl NativeOutput {
    fn selected_layout(&self)->Option<DisplayLayout>{
        let primary=self.heads.first()?.id();
        if self.heads.first()?.surface.is_none(){return None;}
        let extended=self.configured_extended&&self.heads.iter().filter(|h|h.surface.is_some()).count()>1;
        let mut placements=[None;MAX_HEADS];
        for (i,head) in self.heads.iter().filter(|h|h.surface.is_some()).enumerate(){
            if i>=MAX_HEADS{return None;}
            let (x,y)=if extended{head.origin}else{(0,0)};
            placements[i]=Some(DisplayPlacement{config:DisplayConfig{output:head.id(),mode:head.mode_id(head.selected)?,scale_percent:head.scale_percent},x,y});
        }
        Some(DisplayLayout{primary,extended,placements})
    }
    // Construct an internal validation catalog from actual owned scanouts
    // and the proposed exact mode IDs. This is not published as readback.
    // Use the same bounded geometry test as the authenticated wire protocol,
    // including overlap/edge connectivity and exact active-head membership.
    fn candidate_catalog(&self,layout:DisplayLayout)->DisplayCatalog{
        let heads=self.heads.iter().map(|head|DisplayHead{
            id:head.id(),label:head.label.clone(),primary:head.id()==layout.primary,active:head.surface.is_some(),
            current:layout.get(head.id()).map(|p|p.config.mode),
            modes:head.modes.iter().zip(&head.mode_ids).map(|(m,&id)|DisplayMode{id,width:m.size().0,height:m.size().1,
                refresh_mhz:mode_refresh(*m).unwrap(),preferred:m.mode_type().contains(ModeTypeFlags::PREFERRED)}).collect(),
        }).collect();
        DisplayCatalog{topology:self.topology,heads,current:layout.get(layout.primary).map(|p|p.config),writable:true,extended:layout.extended,layout:Some(layout)}
    }
    fn confirmed_layout_available(&self,layout:DisplayLayout)->bool{
        self.candidate_catalog(layout).valid()&&self.heads.iter().filter(|h|h.surface.is_some()).all(|head|
            head.confirmed.and_then(|m|head.mode_id(m))==layout.get(head.id()).map(|p|p.config.mode))
    }
    fn horizontalize_request(&self,layout:&mut DisplayLayout)->Result<(),Box<dyn Error>>{
        let primary=layout.primary;
        let ids=std::iter::once(primary).chain(layout.entries().filter(|p|p.config.output!=primary).map(|p|p.config.output)).collect::<Vec<_>>();
        let mut next_x=0i32;
        for id in ids{
            let placement=layout.placements.iter_mut().flatten().find(|p|p.config.output==id).ok_or("Missing arrangement head")?;
            let mode=self.heads.iter().find(|h|h.id()==id&&h.surface.is_some()).and_then(|h|h.mode_by_id(placement.config.mode)).ok_or("Unknown arrangement mode")?;
            if !scale_valid(mode,placement.config.scale_percent){return Err("Invalid arrangement scale".into());}
            placement.x=if layout.extended{next_x}else{0};placement.y=0;
            let scale=i32::from(placement.config.scale_percent);
            next_x=next_x.checked_add((i32::from(mode.size().0)*100+scale/2)/scale).ok_or("Arrangement coordinate overflow")?;
        }
        Ok(())
    }
    fn repair_positions(&mut self){
        // Surviving manual placement can remain unchanged when its union is
        // still navigable. If removal made a gap, or a newly attached head
        // shares the default origin, move to deterministic horizontal layout.
        let Some(mut layout)=self.selected_layout()else{return;};
        if !self.candidate_catalog(layout).valid(){
            if self.horizontalize_request(&mut layout).is_err(){self.poisoned=true;return;}
        }
        if !self.candidate_catalog(layout).valid(){self.poisoned=true;return;}
        for head in &mut self.heads{if let Some(p)=layout.get(head.id()){head.origin=(p.x,p.y);}}
    }
    fn apply_layout(&mut self,layout:DisplayLayout)->Result<(),Box<dyn Error>>{
        if !self.writable||!self.active()||self.poisoned||!crate::native_session::Policy::load()?.is_some_and(|p|!p.live){
            return Err("Native display changes are unavailable".into());
        }
        if self.heads.iter().any(|h|h.queued||h.prepared)||!self.candidate_catalog(layout).valid(){
            return Err("Invalid layout or unresolved native scanout frame".into());
        }
        let mut plan=Vec::new();
        let mut pixels=0u64;
        for (i,head) in self.heads.iter().enumerate().filter(|(_,h)|h.surface.is_some()){
            let placement=layout.get(head.id()).ok_or("Missing active head in layout")?;
            let mode=head.mode_by_id(placement.config.mode).ok_or("Unknown exact display mode")?;
            pixels=pixels.saturating_add(mode_pixels(mode));
            plan.push((i,placement,mode));
        }
        if pixels>MAX_SCANOUT_PIXELS{return Err("Display layout exceeds native scanout budget".into());}
        // Allocate every newly sized scene *before* asking any CRTC to stage
        // a mode. Existing texture/origin/scale and physical modes are intact
        // if any allocation or test-only request fails.
        let mut scenes=HashMap::new();
        for &(i,_,mode) in &plan{
            if self.heads[i].selected.size()!=mode.size()||self.heads[i].scene.is_none(){scenes.insert(i,new_scene(&mut self.renderer,mode)?);}
        }
        let inventory=topology_snapshot(&self.device.borrow(),true)?;
        for &(i,_,mode) in &plan{
            let head=&self.heads[i];let crtc=head.surface.as_ref().unwrap().crtc();
            if !inventory.crtcs.contains(&crtc)||route_conflict(&inventory.routes,crtc,head.connector)
                ||!inventory.connected.iter().any(|(h,_,m)|*h==head.connector&&m.contains(&mode)){
                return Err("Display disconnected, exact mode or routing changed".into());
            }
        }
        let changes=plan.iter().map(|&(i,_,mode)|(i,self.heads[i].selected,mode)).collect::<Vec<_>>();
        if let Err((error,restored))=stage_modes(&changes,|i,mode|self.heads[i].surface.as_mut().unwrap().use_mode(mode)){
            if !restored{self.poisoned=true;self.confirmed_layout=None;}
            return Err(error.into());
        }
        // All per-CRTC tests succeeded. Smithay still commits the real mode
        // on each surface's matching page flip, not here. A combined GPU
        // resource constraint can still fail in submit; rollback or fail
        // closed instead of reporting a partially applied layout.
        for (i,placement,mode) in plan{
            let head=&mut self.heads[i];
            head.selected=mode;head.scale_percent=placement.config.scale_percent;head.origin=(placement.x,placement.y);
            if let Some(scene)=scenes.remove(&i){head.scene=Some(scene);}
            head.scene_ready=false;
        }
        let primary_index=self.heads.iter().position(|h|h.id()==layout.primary&&h.surface.is_some()).unwrap();
        self.heads.swap(0,primary_index); // never reroute/unclaim the actual CRTC
        if layout.entries().count()>1{self.configured_extended=layout.extended;}
        self.layout_pending=true;
        Ok(())
    }
    /// Reconcile the actual same-card topology, keeping the original CRTC
    /// assignment of every surviving scanout. A primary disappearance or
    /// loss of route ownership is fatal, not an unsafe speculative handoff.
    fn reconcile_topology(&mut self,now:Instant,allow_attach:bool)->Result<bool,Box<dyn Error>>{
        if !self.active(){return Ok(false);}
        if self.removed_device.get(){
            self.device.borrow_mut().pause();
            return Err("Native DRM device removed; session scanout unavailable".into());
        }
        // Coalesce bursts and bound periodic cached DRM reads even while
        // animating. Resume/udev may request a force-probe on the next tick.
        if now.duration_since(self.last_poll)<TOPOLOGY_POLL{return Ok(false);}
        // An outstanding frame cannot be reconciled speculatively. The
        // resume bind path revalidates and resets previously owned buffers.
        if self.heads.iter().any(|h|h.queued||h.prepared){return Ok(false);}
        self.last_poll=now;
        let pending=self.hotplug_epoch.get();
        let snapshot=topology_snapshot(&self.device.borrow(),pending!=self.observed_hotplug_epoch);
        let mut snapshot=match snapshot{
            Ok(s)=>s,
            Err(e)=>{
                // A vanished object can make routing unverifiable. Suppress
                // destructive surface teardown when ownership is uncertain.
                self.device.borrow_mut().pause();return Err(e);
            }
        };
        self.observed_hotplug_epoch=pending;
        for head in &self.heads{
            if let Some(surface)=&head.surface{
                let c=surface.crtc();
                if !snapshot.crtcs.contains(&c)||route_conflict(&snapshot.routes,c,head.connector){
                    self.device.borrow_mut().pause();
                    return Err("Native hotplug changed exclusive CRTC routing".into());
                }
            }
        }
        let primary=&self.heads[0];
        let primary_ok=snapshot.connected.iter().any(|(h,_,m)|*h==primary.connector&&m.contains(&primary.selected));
        if !primary_ok||(!self.hotplug_enabled&&snapshot.connected.len()!=1){
            // All existing routes were verified above; remove only our
            // own visible surfaces. Do not select or modeset a new primary.
            for head in &mut self.heads{head.retire_verified()?;}
            self.topology=self.topology.saturating_add(1);
            self.confirmed_layout=None;
            return Err("Native primary disconnected or changed; stopped scanout without claiming a different display".into());
        }
        let old_active=self.heads.iter().filter(|h|h.surface.is_some()).map(Scanout::id).collect::<HashSet<_>>();
        let mut changed=false;
        let mut retired=false;
        let mut i=0;
        while i<self.heads.len(){
            let head=&mut self.heads[i];
            let inventory=snapshot.connected.iter().find(|(h,_,_)|*h==head.connector);
            let Some((_,label,modes))=inventory else {
                // Only secondary scanouts can reach here.
                retired|=head.surface.is_some();head.retire_verified()?;
                self.heads.remove(i);changed=true;continue;
            };
            if i>0&&head.surface.is_some()&&!modes.contains(&head.selected){
                retired=true;head.retire_verified()?;
                // Safe exact EDID replacement can try the new preferred
                // mode after reading the updated routing and CRTC occupancy.
                head.retry_at=now;
            }
            if head.label!=*label{head.label=label.clone();changed=true;}
            changed|=head.replace_modes(modes.clone())?;
            if head.surface.is_none(){if let Some(&mode)=head.modes.iter().find(|&&m|scale_valid(m,head.scale_percent)){head.selected=mode;}}
            i+=1;
        }
        if self.hotplug_enabled{
            for (connector,label,modes) in &snapshot.connected{
                if self.heads.len()>=MAX_HEADS{break;}
                if self.heads.iter().any(|h|h.connector==*connector){continue;}
                let selected=modes.iter().find(|&&m|scale_valid(m,100)).copied().unwrap_or(self.heads[0].selected);
                let mut head=Scanout::new(*connector,label.clone(),modes.clone(),selected,None);
                head.retry_at=now;self.heads.push(head);
                changed=true;
            }
            if retired{
                // Clear may free a CRTC, or another kernel route can have
                // appeared: never use the pre-clear route snapshot to allocate.
                let fresh=topology_snapshot(&self.device.borrow(),false);
                snapshot=match fresh{Ok(s)=>s,Err(e)=>{self.device.borrow_mut().pause();return Err(e);}};
                if self.heads.iter().any(|h|h.surface.as_ref().is_some_and(|s|!snapshot.crtcs.contains(&s.crtc())||route_conflict(&snapshot.routes,s.crtc(),h.connector))){
                    self.device.borrow_mut().pause();return Err("Native CRTC route changed during reconciliation".into());
                }
            }
            // A newly allocated scanout could exhaust the pixel budget or
            // constrain global scale and make an active trial impossible to
            // roll back. Catalog newly connected heads now, allocate only
            // after the existing primary transaction has resolved.
            if allow_attach {
            let mut pixels:u64=self.heads.iter().filter(|h|h.surface.is_some()).map(|h|mode_pixels(h.selected)).sum();
            let mut reserved:HashSet<_>=self.heads.iter().filter_map(|h|h.surface.as_ref().map(|s|s.crtc())).collect();
            reserved.extend(self.quarantined_crtcs.iter().copied());
            let candidates:Vec<_>=self.heads.iter().enumerate().skip(1).filter(|(_,h)|h.surface.is_none()&&now>=h.retry_at&&
                scale_valid(h.selected,h.scale_percent)&&!h.modes.is_empty()&&snapshot.connected.iter().any(|(conn,_,m)|*conn==h.connector&&m.contains(&h.selected)))
                .map(|(i,h)|(i,snapshot.compatible.get(&h.connector).into_iter().flatten().copied().filter(|&c|
                    free_route(&snapshot.routes,&snapshot.active,&reserved,c,h.connector)).collect::<Vec<_>>())).collect();
            let matches=match_free(&candidates.iter().map(|(_,c)|c.clone()).collect::<Vec<_>>());
            for ((i,_),crtc) in candidates.into_iter().zip(matches){
                let head=&mut self.heads[i];
                let Some(crtc)=crtc else{continue;};
                if pixels+mode_pixels(head.selected)>MAX_SCANOUT_PIXELS{continue;}
                head.retry_at=now+HOTPLUG_RETRY;
                let texture=match new_scene(&mut self.renderer,head.selected){
                    Ok(texture)=>texture,
                    Err(error)=>{eprintln!("native DRM hotplug {} scene unavailable: {error}",head.label);continue;}
                };
                match new_surface(&mut self.device.borrow_mut(),&self.gbm,&self.renderer,crtc,head.connector,head.selected){
                    Ok(surface)=>{
                        pixels+=mode_pixels(head.selected);head.surface=Some(surface);head.confirmed=None;
                        head.scene=Some(texture);head.scene_ready=false;
                        changed=true;
                        if std::env::var_os("VEYRA_NATIVE_TRACE").is_some(){eprintln!("native DRM hotplug selected connector={:?} crtc={:?}",head.connector,crtc);}
                    }
                    Err(e)=>eprintln!("native DRM hotplug {} unavailable: {e}",head.label),
                }
            }
            }
        }
        if changed{
            self.topology=self.topology.saturating_add(1);
            let new_active=self.heads.iter().filter(|h|h.surface.is_some()).map(Scanout::id).collect::<HashSet<_>>();
            if old_active!=new_active||retired {
                self.confirmed_layout=None;
                self.repair_positions();
            } else if self.confirmed_layout.is_some_and(|layout|!self.confirmed_layout_available(layout)){
                self.confirmed_layout=None;
            }
        }
        Ok(changed)
    }
}

impl DisplayBackend for NativeOutput {
    fn open(
        _logical_size: (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>> {
        check_session()?;
        let policy=crate::native_session::Policy::load()?;
        let installed=policy.is_some();
        let writable=policy.as_ref().is_some_and(|p|!p.live);
        let (card,preferred)=discover_output(Path::new("/sys/class/drm"),Path::new("/dev/dri"),installed)?;
        let meta = fs::symlink_metadata(&card)?;
        if !meta.file_type().is_char_device() {
            return Err("DRM card is not a primary character device".into());
        }
        let (mut session, notifier) = LibSeatSession::new()?;
        if !session.is_active() || session.seat() != "seat0" {
            return Err("libseat did not grant an active seat0; no device opened".into());
        }
        let fd = session.open(&card, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)?;
        // Ensure libseat returned the same kernel device we selected.
        let stat = smithay::reexports::rustix::fs::fstat(&fd)?;
        if stat.st_rdev != meta.rdev() {
            return Err("DRM card identity changed".into());
        }
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let (mut drm, _notifier) = DrmDevice::new(fd.clone(), false)?;
        let plans=select_outputs(&drm,&preferred,installed)?;
        let primary=plans.first().ok_or("No primary plan")?;
        let connector=primary.connector;
        let crtc=primary.crtc.ok_or("Missing primary CRTC")?;
        let mode=primary.modes[0];
        let gbm = GbmDevice::new(fd)?;
        // GBM and its owned device descriptor remain alive inside the display
        // and allocator. No host EGL window or X11 connection is created.
        let display = unsafe { EGLDisplay::new(gbm.clone())? };
        let context = EGLContext::new(&display)?;
        let mut renderer = unsafe { GlesRenderer::new(context)? };
        let mut heads=Vec::new();
        let mut scanout_pixels=0u64;
        for (i,plan) in plans.into_iter().enumerate() {
            // No supported mode means an explicitly inactive head with an
            // empty advertised list. The internal fallback is never used
            // for scanout because this plan has no CRTC.
            let selected=plan.modes.first().copied().unwrap_or(mode);
            let mut texture=None;
            let surface=if let Some(crtc)=plan.crtc.filter(|_|scanout_pixels+mode_pixels(selected)<=MAX_SCANOUT_PIXELS) {
                let allocation=(||->Result<Surface,Box<dyn Error>>{
                    texture=Some(new_scene(&mut renderer,selected)?);
                    new_surface(&mut drm,&gbm,&renderer,crtc,plan.connector,selected)
                })();
                match allocation{
                    Ok(s)=>{if i>0 && std::env::var_os("VEYRA_NATIVE_TRACE").is_some(){eprintln!("native DRM mirror selected connector={:?} crtc={:?}",plan.connector,crtc);}scanout_pixels+=mode_pixels(selected);Some(s)},
                    Err(e) if i==0=>return Err(e),
                    Err(e)=>{texture=None;eprintln!("native secondary {} unavailable: {e}",plan.label);None}
                }
            }else{None};
            let mut head=Scanout::new(plan.connector,plan.label,plan.modes,selected,surface);
            head.scene=texture;heads.push(head);
        }
        let writable=writable && heads[0].surface.as_ref().is_some_and(|s|!s.surface().is_legacy());
        let device = Rc::new(RefCell::new(drm));
        // Udev wakes idle native sessions immediately; force-probe only when
        // an actual card event arrives, never on every painted frame.
        let hotplug_epoch=Rc::new(Cell::new(0u64));
        let removed_device=Rc::new(Cell::new(false));
        let card_id=device.borrow().device_id();
        match UdevBackend::new(session.seat()){
            Ok(udev)=>{
                let event_epoch=hotplug_epoch.clone();
                let event_removed=removed_device.clone();
                handle.insert_source(udev,move |event,_,_state|{
                    match event {
                        UdevEvent::Changed{device_id}|UdevEvent::Added{device_id,..} if device_id==card_id=>{
                            event_epoch.set(event_epoch.get().wrapping_add(1));
                        }
                        UdevEvent::Removed{device_id} if device_id==card_id=>{
                            event_removed.set(true);
                            event_epoch.set(event_epoch.get().wrapping_add(1));
                        }
                        _=>{}
                    }
                })?;
            }
            Err(e)=>eprintln!("native DRM hotplug notification unavailable, cached inventory polling: {e}"),
        }
        let mut input = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
        input
            .udev_assign_seat(&session.seat())
            .map_err(|_| "Cannot attach libinput to active seat")?;
        let mut pause_input = input.clone();
        let pause_device = device.clone();
        let resume_epoch=Rc::new(std::cell::Cell::new(0u64));
        let resume_notify=resume_epoch.clone();
        let resume_hotplug=hotplug_epoch.clone();
        let mut was_paused=false;
        handle.insert_source(notifier, move |event, _, state| {
            match event {
                SessionEvent::PauseSession=>{
                    was_paused=true;
                    state.native_force_lock();state.host_focus(false);
                    pause_input.suspend();pause_device.borrow_mut().pause();
                    damage_epoch.set(damage_epoch.get().wrapping_add(1));
                    // The unpackaged experimental backend still exits on VT loss.
                    if state.native_policy.is_none(){state.running=false;}
                }
                SessionEvent::ActivateSession=>{
                    if was_paused && state.native_policy.is_some(){
                        was_paused=false;
                        if pause_device.borrow_mut().activate(false).is_err() || pause_input.resume().is_err(){state.running=false;return;}
                        resume_notify.set(resume_notify.get().wrapping_add(1));
                        resume_hotplug.set(resume_hotplug.get().wrapping_add(1));
                        damage_epoch.set(damage_epoch.get().wrapping_add(1));
                        state.native_force_lock();state.host_focus(true);state.dirty=true;
                    }
                }
            }
        })?;
        let active = session.clone();
        handle.insert_source(LibinputInputBackend::new(input), move |event, _, state| {
            if !active.is_active() || !state.running {
                return;
            }
            let motion = matches!(
                &event,
                InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. }
            );
            state.observe_native_resume();
            state.input(event);
            if motion {
                // The software cursor is a full-screen redraw in v1.
                state.dirty = true;
            }
        })?;
        eprintln!(
            "native DRM selected {:?} connector={connector:?} crtc={crtc:?} {}x{} {}Hz",
            card,
            mode.size().0,
            mode.size().1,
            mode.vrefresh()
        );
        let mut output=Self {
            heads,writable,topology:1,
            renderer,gbm,configured_extended:true,extended:false,confirmed_layout:None,layout_pending:false,recovery_required:false,poisoned:false,
            hotplug_enabled:installed,hotplug_epoch,removed_device,
            observed_hotplug_epoch:0,last_poll:Instant::now(),quarantined_crtcs:HashSet::new(),
            device,session,resume_epoch,applied_resume_epoch:0,
        };
        output.repair_positions();
        Ok(output)
    }
    fn size(&self) -> Size<i32, Physical> {mode_size(self.heads[0].selected)}
    fn scale(&self) -> f64 {f64::from(self.heads[0].scale_percent)/100.}
    fn current_display_config(&self)->Option<DisplayConfig>{self.current_display_layout()?.get(self.heads[0].id()).map(|p|p.config)}
    fn current_display_layout(&self)->Option<DisplayLayout>{self.selected_layout()}
    fn display_catalog(&self)->Option<DisplayCatalog>{
        let active=self.active();
        let layout=if active{self.confirmed_layout.filter(|&l|self.confirmed_layout_available(l))}else{None};
        let primary_id=layout.map_or(self.heads.first()?.id(),|l|l.primary);
        let heads=self.heads.iter().map(|head|DisplayHead{
            id:head.id(),label:head.label.clone(),primary:head.id()==primary_id,
            active:active&&head.surface.is_some()&&head.confirmed.is_some(),
            // Expose only physically confirmed modes; never claim a partial
            // transaction as a confirmed full layout.
            current:if active{layout.and_then(|l|l.get(head.id()).map(|p|p.config.mode)).or_else(||head.confirmed.and_then(|m|head.mode_id(m)))}else{None},
            modes:head.modes.iter().zip(&head.mode_ids).map(|(m,&id)|DisplayMode{id,
                width:m.size().0,height:m.size().1,refresh_mhz:mode_refresh(*m).unwrap(),
                preferred:m.mode_type().contains(ModeTypeFlags::PREFERRED)}).collect(),
        }).collect();
        let current=layout.and_then(|l|l.get(primary_id).map(|p|p.config));
        Some(DisplayCatalog{topology:self.topology,extended:layout.is_some_and(|l|l.extended),heads,current,layout,
            writable:self.writable&&active&&self.heads.iter().all(|h|!h.queued&&!h.prepared)&&layout.is_some()})
    }
    fn apply_display(&mut self,config:DisplayConfig)->Result<(),Box<dyn Error>>{
        let mut layout=self.selected_layout().ok_or("No selected layout")?;
        if layout.primary!=config.output{return Err("Legacy mode change must target the primary".into());}
        for placement in layout.placements.iter_mut().flatten(){if placement.config.output==config.output{placement.config=config;}}
        // Legacy requests don't carry a full arrangement; use deterministic
        // adjacent positions when changing the primary viewport size.
        if layout.extended {self.horizontalize_request(&mut layout)?;}
        self.apply_display_layout(layout)
    }
    fn apply_display_layout(&mut self,layout:DisplayLayout)->Result<(),Box<dyn Error>>{
        let recovery=self.recovery_required;
        let result=self.apply_layout(layout);
        if result.is_ok(){self.recovery_required=false;}
        else if recovery{self.poisoned=true;self.confirmed_layout=None;}
        result
    }
    fn discard_unsubmitted_display_frame(&mut self)->bool {
        // Smithay has no API for releasing its private next_fb without a
        // submission; reset_buffers only resets the swapchain. Refuse to
        // reuse any retained slot or in-flight flip during rollback.
        self.active() && !self.poisoned && self.heads.iter().all(|h|!h.queued&&!h.prepared)
    }
    fn refresh_mhz(&self) -> i32 {
        mode_refresh(self.heads[0].selected).unwrap() as i32
    }
    fn is_native_session(&self) -> bool { true }
    fn active(&self)->bool{self.session.is_active() && self.device.borrow().is_active()}
    fn software_cursor(&self) -> bool {
        true
    }
    fn transform(&self) -> Transform {
        Transform::Flipped180
    }
    fn desktop_heads(&self)->Vec<(u32,Size<i32,Physical>,i32)>{
        if !self.active(){return Vec::new();}
        self.heads.iter().filter(|h|h.surface.is_some()).map(|h|(h.id(),mode_size(h.selected),mode_refresh(h.selected).unwrap() as i32)).collect()
    }
    fn desktop_extended(&self)->bool{self.configured_extended&&self.heads.iter().filter(|h|h.surface.is_some()).count()>1}
    fn desktop_placements(&self)->Vec<(DisplayPlacement,Size<i32,Physical>,i32)>{
        if !self.active(){return Vec::new();}
        self.heads.iter().filter(|h|h.surface.is_some()&&(self.desktop_extended()||h.id()==self.heads[0].id())).filter_map(|h|{
            Some((DisplayPlacement{config:DisplayConfig{output:h.id(),mode:h.mode_id(h.selected)?,scale_percent:h.scale_percent},x:h.origin.0,y:h.origin.1},mode_size(h.selected),mode_refresh(h.selected)? as i32))
        }).collect()
    }
    fn set_extended(&mut self,enabled:bool){self.extended=enabled&&self.desktop_extended();}
    fn bind_secondary(&mut self,id:u32)->Result<(&mut GlesRenderer,GlesTarget<'_>),Box<dyn Error>>{
        if !self.active()||!self.extended{return Err("Secondary scene is not available".into());}
        let head=self.heads.iter_mut().skip(1).find(|h|h.id()==id&&h.surface.is_some()&&!h.queued&&!h.prepared)
            .ok_or("Unknown or unavailable secondary scanout")?;
        let target=self.renderer.bind(head.scene.as_mut().ok_or("Missing allocated secondary scene")?)?;
        head.scene_ready=true;
        Ok((&mut self.renderer,target))
    }
    fn poll_output_topology(&mut self,allow_attach:bool)->Result<bool,Box<dyn Error>>{
        if self.poisoned{return Err("Native layout rollback could not safely restore pending modes".into());}
        self.reconcile_topology(Instant::now(),allow_attach)
    }
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>> {
        if !self.active()||self.poisoned {
            return Err("Native seat inactive or display state uncertain".into());
        }
        if self.applied_resume_epoch!=self.resume_epoch.get(){
            // Revalidate only our surfaces when returning from another VT.
            // No whole-device reset (which would disable foreign CRTCs).
            let check=(||->Result<(),Box<dyn Error>>{
                let device=self.device.borrow();
                let snapshot=topology_snapshot(&device,false)?;
                for head in self.heads.iter().filter(|h|h.surface.is_some()){
                    let own=head.surface.as_ref().unwrap().crtc();
                    if !snapshot.crtcs.contains(&own)||route_conflict(&snapshot.routes,own,head.connector){
                        return Err("Native CRTC routing changed during VT switch".into());
                    }
                }
                Ok(())
            })();
            if let Err(e)=check{
                // Do not drop active surfaces and let their destructor
                // clear a CRTC we can no longer prove belongs to us.
                self.device.borrow_mut().pause();
                return Err(e);
            }
            for head in self.heads.iter_mut(){
                if let Some(surface)=head.surface.as_mut(){
                    surface.surface().reset_state()?;
                    surface.reset_buffers();
                    head.confirmed=None;
                }
            }
            self.confirmed_layout=None;
            self.applied_resume_epoch=self.resume_epoch.get();
        }
        if self.heads.first().is_none_or(|h|h.surface.is_none()||h.queued||h.prepared){
            return Err("Missing primary or unresolved scanout buffer".into());
        }
        // A secondary must be supplied fresh by this frame, never reuse stale
        // desktop pixels when secure content changes or a head is attached.
        for head in &mut self.heads{head.scene_ready=false;}
        let head=&mut self.heads[0];
        let target = self.renderer.bind(head.scene.as_mut().ok_or("Missing allocated primary scene")?)?;
        head.scene_ready=true;
        Ok((&mut self.renderer, target))
    }
    fn age_source(&self) -> AgeSource {
        AgeSource::Unknown
    }
    fn submit(
        &mut self,
        _damage: Option<&[Rectangle<i32, Physical>]>,
    ) -> Result<(), Box<dyn Error>> {
        if !self.active()||self.poisoned {
            return Err("Native seat inactive or display state uncertain".into());
        }
        // Do not present anything if an extended head has not received a
        // fresh scene during this primary frame. Secure mode deliberately
        // mirrors the fully opaque secure primary; no prior secondary pixels.
        if !self.heads[0].scene_ready||!independent_frame_ready(self.extended,self.heads.iter().skip(1).map(|h|(h.surface.is_some(),h.scene_ready,h.scene.is_some()))){
            return Err("Missing fresh independent secondary scene".into());
        }
        // Independent swapchains get distinct desktop scenes, or the same
        // aspect-fitted primary scene for mirroring/secure presentation.
        let primary_texture=self.heads[0].scene.as_ref().ok_or("Missing primary presentation texture")?.clone();
        let primary_size=mode_size(self.heads[0].selected);
        let mut frame_error=None;
        let mut topology_lost=false;
        for (i,head) in self.heads.iter_mut().enumerate(){
            let Some(surface)=head.surface.as_mut() else{continue;};
            let render=(||->Result<(),Box<dyn Error>>{
                if head.queued||head.prepared{return Err("Unresolved scanout buffer".into());}
                // Conservatively mark the slot retained even if exporting
                // its dmabuf fails after Smithay acquired the slot.
                head.prepared=true;
                let (mut buffer,_)=surface.next_buffer()?;
                let size=mode_size(head.selected);
                let mut target=self.renderer.bind(&mut buffer)?;
                let mut frame=self.renderer.render(&mut target,size,Transform::Normal)?;
                let damage=Rectangle::from_size(size);
                let (texture,source_size)=if self.extended&&i>0{(head.scene.as_ref().unwrap(),size)}else{(&primary_texture,primary_size)};
                let source=Rectangle::from_size((f64::from(source_size.w),f64::from(source_size.h)).into());
                let dst=aspect_fit(source_size,size);
                if dst!=damage{frame.clear(smithay::backend::renderer::Color32F::new(0.,0.,0.,1.),&[damage])?;}
                Frame::render_texture_from_to(&mut frame,texture,source,dst,&[Rectangle::from_size(dst.size)],&[],Transform::Flipped180,1.0)?;
                head.scene_ready=false;
                frame.finish()?.wait()?;
                let queued=surface.queue_buffer(None,None,());
                // When the surface is still active queue_buffer consumed
                // next_fb even if the kernel rejected the page flip. Then a
                // confirmed-mode rollback may safely allocate a fresh slot.
                if surface.surface().is_active(){head.prepared=false;}
                queued?;
                head.queued=true;
                Ok(())
            })();
            if let Err(e)=render{
                if i==0{return Err(e);}
                if self.layout_pending{
                    // Stop staging additional flips but retire every already
                    // queued matching event. A safe failed-submit rollback
                    // requires no unresolved slot or in-flight page flip.
                    frame_error=Some(e);break;
                }
                eprintln!("native secondary {} retired: {e}",head.label);
                // A cable may have gone away between hotplug poll and
                // submit. Revalidate ownership before any actual clear.
                let crtc=head.surface.as_ref().unwrap().crtc();
                let snapshot=topology_snapshot(&self.device.borrow(),false);
                if !snapshot.as_ref().is_ok_and(|s|s.crtcs.contains(&crtc)&&!route_conflict(&s.routes,crtc,head.connector)){
                    self.device.borrow_mut().pause();return Err("Secondary route no longer verifiable after render failure".into());
                }
                if head.queued||head.prepared{self.quarantined_crtcs.insert(crtc);head.abandon()?;}
                else{head.retire_verified()?;}
                self.topology=self.topology.saturating_add(1);topology_lost=true;
            }
        }
        let deadline=Instant::now()+Duration::from_millis(250);
        let drm=self.device.borrow();
        let mut poll=libc::pollfd{fd:drm.as_fd().as_raw_fd(),events:libc::POLLIN,revents:0};
        while self.heads.iter().any(|h|h.queued){
            let remaining=deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero(){break;}
            poll.revents=0;
            // SAFETY: bounded poll of the borrowed DRM descriptor.
            let result=unsafe{libc::poll(&mut poll,1,remaining.as_millis().max(1).min(250) as i32)};
            if result<0{
                let err=io::Error::last_os_error();
                if err.kind()==io::ErrorKind::Interrupted{continue;}
                return Err(err.into());
            }
            if poll.revents&(libc::POLLERR|libc::POLLHUP|libc::POLLNVAL)!=0{return Err("DRM session lost during presentation".into());}
            if poll.revents&libc::POLLIN==0{continue;}
            for event in drm.receive_events()?{
                if let Event::PageFlip(flip)=event {
                    // Ignore unrelated or duplicate CRTC events, never retire
                    // another surface's outstanding buffer.
                    if let Some(head)=self.heads.iter_mut().find(|h|h.queued&&h.surface.as_ref().is_some_and(|s|s.crtc()==flip.crtc)){
                        if head.surface.as_mut().unwrap().frame_submitted()?.is_none(){
                            return Err("Unexpected matching DRM flip".into());
                        }
                        head.queued=false;
                        head.confirmed=Some(head.selected);
                        if std::env::var_os("VEYRA_NATIVE_TRACE").is_some(){
                            eprintln!("native DRM frame presented crtc={:?} sequence={}",flip.crtc,flip.frame);
                        }
                    }
                }
            }
        }
        drop(drm);
        if self.heads[0].queued||(self.layout_pending&&self.heads.iter().any(|h|h.queued)){
            // Never guess that the primary scanout finished. Keep its
            // unresolved buffer outstanding so rollback cannot reuse it.
            self.confirmed_layout=None;
            return Err("Native layout page flip timed out".into());
        }
        for head in self.heads.iter_mut().skip(1).filter(|h|h.queued){
            eprintln!("native secondary {} timed out, clearing scanout",head.label);
            let crtc=head.surface.as_ref().unwrap().crtc();
            let snapshot=topology_snapshot(&self.device.borrow(),false);
            if !snapshot.as_ref().is_ok_and(|s|s.crtcs.contains(&crtc)&&!route_conflict(&s.routes,crtc,head.connector)){
                self.device.borrow_mut().pause();return Err("Secondary route no longer verifiable after flip timeout".into());
            }
            self.quarantined_crtcs.insert(crtc);
            head.abandon()?;
            self.topology=self.topology.saturating_add(1);topology_lost=true;
        }
        if let Some(error)=frame_error{
            self.confirmed_layout=None;self.recovery_required=true;
            return Err(error);
        }
        if topology_lost{
            // This frame used the old survivor placement. Reconcile geometry
            // now, and wait for the next complete frame to certify it.
            self.confirmed_layout=None;self.repair_positions();
        } else if (!self.desktop_extended()||self.extended)&&self.heads.iter().filter(|h|h.surface.is_some()).all(|h|h.confirmed==Some(h.selected)){
            // Every selected head's mode has physically flipped, and an
            // extended desktop actually rendered independent scenes. Only
            // now expose full layout readback and start the user's trial.
            self.confirmed_layout=self.selected_layout();self.layout_pending=false;self.recovery_required=false;
        }
        // Protected temporary mirroring cannot confirm a new extended
        // arrangement or relabel an existing confirmed extended desktop.
        Ok(())
    }
    fn set_cursor(&self, _icon: CursorIcon) { /* shared software cursor */
    }
    fn hide_on_secure_failure(&mut self) {
        // Drop only the owned CRTC surface; Smithay retires/clears it.
        // This is a development session, not yet a host login/security boundary.
        for head in &mut self.heads{
            let _=head.abandon();
            head.surface.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_modes_reverse_previous_tests_on_later_rejection(){
        let mut calls=Vec::new();
        let plan=[(0,11,12),(1,20,20),(2,31,32),(3,41,42)];
        let result=stage_modes(&plan,|i,mode|{
            calls.push((i,mode));
            if (i,mode)==(3,42){Err("rejected")}else{Ok(())}
        });
        assert_eq!(result,Err(("rejected",true)));
        assert_eq!(calls,[(0,12),(2,32),(3,42),(2,31),(0,11)]);
    }
    #[test]
    fn staged_modes_reports_unrestoreable_pending_state_and_continues_other_restores(){
        let mut calls=Vec::new();
        let result=stage_modes(&[(0,1,2),(1,3,4),(2,5,6)],|i,mode|{
            calls.push((i,mode));if (i,mode)==(2,6)||(i,mode)==(1,3){Err("failed")}else{Ok(())}
        });
        assert_eq!(result,Err(("failed",false)));
        assert_eq!(calls,[(0,2),(1,4),(2,6),(1,3),(0,1)]);
        assert_eq!(stage_modes(&[(0,1,1),(1,3,4)],|_,_|Ok::<_,()>(())),Ok(()));
    }
    #[test]
    fn mode_ids_survive_reordering_and_removed_ids_are_never_recycled(){
        let mut next=3;
        let old=[11,22,33];let ids=[1,2,3];
        let order=[33,11,44];let reordered=replace_mode_ids(&old,&ids,&order,&mut next).unwrap();
        assert_eq!(reordered,[3,1,4]);
        assert_eq!(replace_mode_ids(&order,&reordered,&[22,44],&mut next).unwrap(),[5,4]);
        assert_eq!(next,5);
        let mut exhausted=u32::MAX;
        assert!(replace_mode_ids(&[1],&[7],&[2],&mut exhausted).is_err());
    }
    #[test]
    fn hotplug_refuses_foreign_active_reserved_and_reassigned_routes(){
        let mut routes=HashMap::from([(1,vec![100]),(2,vec![200,201]),(3,vec![300])]);
        let active=HashSet::from([1]);let reserved=HashSet::from([5]);
        assert!(!free_route(&routes,&active,&reserved,1,100));
        assert!(!free_route(&routes,&active,&reserved,2,200));
        assert!(!free_route(&routes,&active,&reserved,3,400));
        assert!(!free_route(&routes,&active,&reserved,4,300));
        assert!(!free_route(&routes,&active,&reserved,5,500));
        assert!(free_route(&routes,&active,&reserved,4,400));
        assert!(!route_conflict(&routes,1,100));
        routes.insert(1,vec![100,999]);assert!(route_conflict(&routes,1,100));
        routes.remove(&3);assert!(free_route(&routes,&active,&reserved,3,400));
    }
    #[test]
    fn extended_requires_fresh_scene_for_every_active_secondary(){
        assert!(independent_frame_ready(true,[(true,true,true),(false,false,false)]));
        assert!(!independent_frame_ready(true,[(true,false,true)]));
        assert!(!independent_frame_ready(true,[(true,true,false)]));
        assert!(independent_frame_ready(false,[(true,false,true)])); // secure primary mirror
    }
    #[test]
    fn matching_maximizes_mirrors_without_stealing_reserved_crtc(){
        assert_eq!(match_free(&[vec![1,2],vec![1],vec![2,3]]),vec![Some(2),Some(1),Some(3)]);
        assert_eq!(match_free(&[vec![7],vec![7]]),vec![Some(7),None]);
        let (primary,mirrors)=maximize_outputs(&[1,2],&[vec![1],vec![3]]).unwrap();
        assert_eq!(primary,2);
        assert_eq!(mirrors,vec![Some(1),Some(3)]);
        let (primary,mirrors)=maximize_outputs(&[1],&[vec![1],vec![2,3]]).unwrap();
        assert_eq!(primary,1);
        assert_eq!(mirrors,vec![None,Some(2)]);
        assert!(maximize_outputs::<u32>(&[],&[]).is_none());
    }
    #[test]
    fn physical_mirror_preserves_aspect_ratio_with_centered_black_bars(){
        assert_eq!(aspect_fit((1920,1080).into(),(1280,1024).into()),
            Rectangle::new((0,152).into(),(1280,720).into()));
        assert_eq!(aspect_fit((1280,1024).into(),(1920,1080).into()),
            Rectangle::new((285,0).into(),(1350,1080).into()));
        assert_eq!(aspect_fit((1920,1080).into(),(3840,2160).into()),
            Rectangle::from_size((3840,2160).into()));
        assert_eq!(aspect_fit((1920,1080).into(),(1920,1080).into()),
            Rectangle::from_size((1920,1080).into()));
    }
    #[test]
    fn exact_refresh_and_scale_not_integer_rounding_or_invalid_canvas(){
        let flags=ModeFlags::empty();
        assert_eq!(timing_refresh(148500,2200,1125,flags,0),Some(60000));
        assert_eq!(timing_refresh(148352,2200,1125,flags,0),Some(59940));
        assert_eq!(timing_refresh(0,2200,1125,flags,0),None);
        assert_eq!(timing_refresh(148500,0,1125,flags,0),None);
        assert_eq!(timing_refresh(74250,2200,1125,ModeFlags::INTERLACE,0),Some(60000));
        assert!(scale_fits((1920,1080),200));
        assert!(scale_fits((800,600),125));
        assert!(!scale_fits((800,600),150));
        assert!(!scale_fits((1920,1080),99));
    }
    #[test]
    fn tty_and_card_names_are_strict() {
        for s in ["tty1", "tty63"] {
            assert!(is_tty_name(s));
        }
        for s in ["tty0", "tty64", "tty", "ttyS0", "pts/1", "tty-1"] {
            assert!(!is_tty_name(s));
        }
        assert!(is_card_name("card19"));
        for s in ["renderD128", "card", "card0-eDP-1", "card-1"] {
            assert!(!is_card_name(s));
        }
    }
    #[test]
    fn discovery_refuses_ambiguity_and_empty_modes() -> Result<(), Box<dyn Error>> {
        let d = tempfile::tempdir()?;
        let sys = d.path().join("sys");
        fs::create_dir(&sys)?;
        let dev = d.path().join("dev");
        let add = |name: &str, status: &str, modes: &str| -> io::Result<()> {
            let p = sys.join(name);
            fs::create_dir(&p)?;
            fs::write(p.join("status"), status)?;
            fs::write(p.join("modes"), modes)
        };
        add("card1-DP-1", "connected", "1920x1080\n")?;
        add("card2-HDMI-A-1", "disconnected", "")?;
        assert_eq!(discover_card(&sys, &dev)?, dev.join("card1"));
        add("card1-DP-2", "connected", "1920x1080\n")?;
        assert!(discover_card(&sys, &dev).is_err());
        assert_eq!(discover_output(&sys,&dev,true)?,(dev.join("card1"),"DP-1".into()));
        add("card2-eDP-1","connected","1920x1080\n")?;
        assert_eq!(discover_output(&sys,&dev,true)?,(dev.join("card2"),"eDP-1".into()));
        fs::write(sys.join("card2-eDP-1/status"),"disconnected")?;
        fs::write(sys.join("card1-DP-2/status"), "disconnected")?;
        fs::write(sys.join("card1-DP-1/modes"), "")?;
        assert!(discover_card(&sys, &dev).is_err());
        Ok(())
    }
}
