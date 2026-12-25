//! A standalone pre-login Wayland client. Production runs as the isolated
//! greeter account under Cage. Only greetd/PAM can create the desktop session.
//! The preview never connects to greetd and never uses the host password.
#[allow(dead_code)]
#[path="../secret.rs"] mod secret;
#[path="veyra-greeter/power.rs"] mod power;
use power::{Menu,Hit};
use smithay_client_toolkit::{
    compositor::{CompositorHandler,CompositorState},
    delegate_compositor,delegate_keyboard,delegate_output,delegate_pointer,delegate_registry,
    delegate_seat,delegate_shm,delegate_xdg_shell,delegate_xdg_window,
    output::{OutputHandler,OutputState},
    registry::{ProvidesRegistryState,RegistryState},registry_handlers,
    seat::{Capability,SeatHandler,SeatState,keyboard::{KeyEvent,KeyboardHandler,Keysym,Modifiers},
        pointer::{PointerEvent,PointerEventKind,PointerHandler,cursor_shape::CursorShapeManager}},
    shell::{WaylandSurface,xdg::{XdgShell,window::{Window,WindowConfigure,WindowDecorations,WindowHandler}}},
    shm::{Shm,ShmHandler,slot::SlotPool},
};
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape,WpCursorShapeDeviceV1};
use std::{io::{self,Write},os::fd::AsRawFd,process::{Command,Stdio},sync::mpsc,time::{Duration,Instant}};
use veyra_shell::{Layout,LockScreenView,SessionScreen,SessionAuthView,SessionAuthMode,SessionAuthFeedback,LoginLanguage};
use veyra_ui::{Fonts,input_sources::Source};
use wayland_client::{Connection,Proxy,QueueHandle,globals::registry_queue_init,protocol::{wl_keyboard,wl_output,wl_pointer,wl_seat,wl_shm,wl_surface}};
const AUTH:&str="/opt/veyra/veyra-greetd-auth.py";
#[derive(Clone)]
struct Config{user:String,sources:Vec<Source>,preview:bool,passwordless:bool,dark:bool}
impl Config{
    fn preview(passwordless:bool)->Self{Self{user:"Андрей".into(),sources:vec![Source::Us,Source::Ru,Source::Ua],preview:true,passwordless,dark:true}}
    fn installed()->io::Result<Self>{
        use std::os::unix::fs::{MetadataExt,OpenOptionsExt};
        use std::io::Read;
        let path="/etc/veyra/greeter.conf";
        let f=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(path)?;
        let m=f.metadata()?;
        if !m.is_file()||m.uid()!=0||m.mode()&0o022!=0||m.len()>256||unsafe{libc::geteuid()}==0||unsafe{libc::geteuid()}==1000{return Err(io::Error::other("invalid greeter configuration"))}
        let mut data=String::new();f.take(256).read_to_string(&mut data)?;
        let mut lines=data.lines();let user=lines.next().unwrap_or("");
        if user.is_empty()||user.len()>32||!user.as_bytes()[0].is_ascii_lowercase()||!user.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_'||b==b'-'){return Err(io::Error::other("invalid account"))}
        let sources=lines.next().unwrap_or("").split(',').map(|x|Source::from_id(x).ok_or_else(||io::Error::other("invalid layout"))).collect::<io::Result<Vec<_>>>()?;
        if sources.is_empty()||sources.len()>4||lines.next().is_some(){return Err(io::Error::other("invalid layouts"))}
        Ok(Self{user:user.into(),sources,preview:false,passwordless:false,dark:std::env::var("VEYRA_SYSTEM_THEME").as_deref()!=Ok("light")})
    }
}
fn clock(language:LoginLanguage)->(String,String){
    let now=unsafe{libc::time(std::ptr::null_mut())};let mut t=unsafe{std::mem::zeroed::<libc::tm>()};
    if unsafe{libc::localtime_r(&now,&mut t)}.is_null(){return Default::default()}
    (language.date(t.tm_wday as usize,t.tm_mon as usize,t.tm_mday).unwrap_or_default(),format!("{:02}:{:02}",t.tm_hour,t.tm_min))
}
fn language(c:&Config)->LoginLanguage{if c.preview{LoginLanguage::Russian}else{LoginLanguage::from_locale(&std::env::var("LANG").unwrap_or_default())}}

fn view(config:&Config, count:usize, group:usize,feedback:SessionAuthFeedback,retry:u16,hover:bool,pressed:bool,focus:bool,preview_done:bool)->LockScreenView {
    let language=language(config);let (date,time)=clock(language);
    LockScreenView{language,screen:SessionScreen::Login,date,time,account_name:Some(config.user.clone()),input_source:config.sources.get(group).copied(),
        primary_hovered:hover,primary_pressed:pressed,primary_focused:focus,
        auth:SessionAuthView{mode:if config.passwordless{SessionAuthMode::Demo}else{SessionAuthMode::Password},native:true,masked_len:count.min(20) as u8,field_focused:!config.passwordless&&focus,feedback,retry_seconds:retry},
        preview_notice:if config.preview{Some(if preview_done{"Демонстрация: вход подтверждён, системный сеанс не затронут"}else if config.passwordless{"Демонстрация входа без пароля · системный сеанс не затронут"}else{"Демонстрация экрана входа · пароль только тестовый"})}else{None},
        login_power:true,
        ..Default::default()}
}
#[derive(Debug,PartialEq,Eq)] enum AuthResult{Success,Invalid,Unavailable}
fn authenticate(config:Config,mut password:secret::Secret)->AuthResult{
    if config.preview {
        let result=if config.passwordless||password.bytes()==b"veyra"{AuthResult::Success}else{AuthResult::Invalid};
        password.clear();std::thread::sleep(Duration::from_millis(350));return result
    }
    // The helper receives the secret over a private pipe; never argv/env,
    // logs or an editable credential/configuration file.
    let mut child=match Command::new("/usr/bin/python").args(["-I",AUTH]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn(){Ok(c)=>c,Err(_)=>return AuthResult::Unavailable};
    let written=child.stdin.take().is_some_and(|mut input|input.write_all(password.bytes()).is_ok());
    password.clear();
    if !written{let _=child.kill();let _=child.wait();return AuthResult::Unavailable}
    match child.wait().ok().and_then(|status|status.code()){Some(0)=>AuthResult::Success,Some(1)=>AuthResult::Invalid,_=>AuthResult::Unavailable}
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
struct Status{battery:Option<u8>,charging:bool,wifi:Option<bool>}
fn poll_status()->Status{
    let mut st=Status::default();
    if let Ok(entries)=std::fs::read_dir("/sys/class/power_supply"){
        for entry in entries.flatten().take(32){
            let path=entry.path();
            if std::fs::read_to_string(path.join("type")).ok().as_deref().map(str::trim)!=Some("Battery"){continue;}
            if let Some(p)=std::fs::read_to_string(path.join("capacity")).ok().and_then(|v|v.trim().parse::<u8>().ok()).filter(|p|*p<=100){
                st.battery=Some(p);
                st.charging=std::fs::read_to_string(path.join("status")).is_ok_and(|v|v.trim()=="Charging");break
            }
        }
    }
    if let Ok(out)=Command::new("/usr/bin/timeout").args(["1","/usr/bin/nmcli","-t","-f","TYPE,STATE","device","status"])
        .env("LC_ALL","C").stderr(Stdio::null()).output(){
        if out.status.success(){
            for line in String::from_utf8_lossy(&out.stdout).lines(){
                if let Some(state)=line.strip_prefix("wifi:"){
                    let active=state=="connected"||state.starts_with("connected (");
                    st.wifi=Some(st.wifi.unwrap_or(false)||active);
                }
            }
        }
    }
    st
}
fn density(size:(u32,u32),scale:u32)->u32{
    if scale==1&&size.0>=2560&&size.1>=1440&&size.0%2==0&&size.1%2==0{2}else{1}
}
fn primary_key_allowed(passwordless:bool,button_focus:bool,key:Keysym,ctrl:bool,alt:bool)->bool{
    !ctrl&&!alt && if passwordless{button_focus&&matches!(key,Keysym::Return|Keysym::KP_Enter|Keysym::space)}
    else{matches!(key,Keysym::Return|Keysym::KP_Enter)}
}
fn fade_level(elapsed:Duration)->u8{
    let t=(elapsed.as_secs_f32()/0.24).clamp(0.,1.);
    (255.*t*t*(3.-2.*t)).round() as u8
}
struct App{
    registry:RegistryState,seats:SeatState,outputs:OutputState,shm:Shm,pool:SlotPool,window:Window,
    keyboard:Option<wl_keyboard::WlKeyboard>,pointer:Option<wl_pointer::WlPointer>,cursor:Option<CursorShapeManager>,cursor_device:Option<WpCursorShapeDeviceV1>,cursor_serial:Option<u32>,last_shape:Option<Shape>,
    config:Config,fonts:Fonts,size:(u32,u32),scale:u32,configured:bool,dirty:bool,exit:bool,focus:bool,frame_reported:bool,
    group:usize,caps_lock:bool,hover:bool,pressed:bool,pressed_help:bool,help_open:bool,enter_pressed:Option<Keysym>,button_focus:bool,ctrl:bool,alt:bool,
    password:secret::Secret,feedback:SessionAuthFeedback,worker:Option<mpsc::Receiver<AuthResult>>,retry:Option<Instant>,failures:u32,
    preview_done:bool,last_minute:String,status:Status,status_worker:Option<mpsc::Receiver<Status>>,next_status:Instant,
    menu:Menu,available:[bool;3],power_hover:Option<Hit>,power_pressed:Option<Hit>,power_key:Option<(Keysym,Hit)>,
    power_check:Option<mpsc::Receiver<[bool;3]>>,power_work:Option<mpsc::Receiver<bool>>,power_notice:Option<&'static str>,
    cached:Option<veyra_ui::Pixmap>,intro:Option<Instant>,intro_done:bool,frame_pending:bool,
}
impl App{
    fn density(&self)->u32{density(self.size,self.scale)}
    fn layout(&self)->Layout{let d=self.density();Layout::new(self.size.0/d,self.size.1/d)}
    fn logical(&self,pos:(f64,f64))->(f64,f64){let d=self.density() as f64;(pos.0/d,pos.1/d)}
    fn render_scale(&self)->u32{self.scale*self.density()}
    fn power_hit(&self,pos:(f64,f64))->Option<Hit>{if self.worker.is_none()&&self.retry.is_none(){power::hit(&self.layout(),self.menu,self.logical(pos))}else{None}}
    fn open_menu(&mut self){
        if self.worker.is_some()||self.retry.is_some()||!self.focus{return}
        self.password.clear();self.help_open=false;self.enter_pressed=None;self.button_focus=false;self.pressed=false;self.pressed_help=false;
        self.menu=Menu::List;self.available=if self.config.preview{[true;3]}else{[false;3]};
        self.power_hover=None;self.power_notice=None;self.dirty=true;
        if !self.config.preview&&self.power_check.is_none(){
            let(tx,rx)=mpsc::channel();self.power_check=Some(rx);std::thread::spawn(move||{let _=tx.send(power::availability(false));});
        }
    }
    fn close_menu(&mut self){if self.menu!=Menu::Working{self.menu=Menu::Closed;self.power_hover=None;self.power_pressed=None;self.power_key=None;self.button_focus=false;self.dirty=true;}}
    fn activate_power(&mut self,h:Hit){
        if !self.focus||self.worker.is_some()||self.retry.is_some()||self.menu==Menu::Working{return}
        use veyra_shell::secure_power_menu::{Selection,selection};
        match selection(self.menu,h,self.available){
            Selection::Open=>self.open_menu(),
            Selection::Close=>self.close_menu(),
            Selection::Ask(i)=>{self.menu=Menu::Confirm(i);self.power_hover=Some(Hit::Cancel);},
            Selection::Execute(i)=>{
                self.menu=Menu::Working;self.power_hover=None;let preview=self.config.preview;
                let(tx,rx)=mpsc::channel();self.power_work=Some(rx);std::thread::spawn(move||{let _=tx.send(power::execute(preview,i));});
            },
            Selection::Ignore=>{},
        }
        self.dirty=true;
    }
    fn retry_seconds(&self)->u16{self.retry.map(|t|t.saturating_duration_since(Instant::now()).as_secs().saturating_add(1) as u16).unwrap_or(0)}
    fn ready(&self)->bool{self.worker.is_none()&&self.retry.is_none()&&(self.config.passwordless||!self.password.bytes().is_empty())}
    fn help_ready(&self)->bool{!self.config.passwordless&&self.password.bytes().is_empty()&&self.retry.is_none()&&self.worker.is_none()}
    fn submit(&mut self){
        if !self.ready()||!self.focus||self.menu!=Menu::Closed{return}
        let password=std::mem::take(&mut self.password);let config=self.config.clone();
        let (tx,rx)=mpsc::channel();self.worker=Some(rx);self.feedback=SessionAuthFeedback::Verifying;self.dirty=true;
        std::thread::spawn(move||{let _=tx.send(authenticate(config,password));});
    }
    fn tick(&mut self){
        if let Some(rx)=&self.power_check {
            match rx.try_recv(){Ok(a)=>{self.available=a;self.power_check=None;self.dirty=true;},Err(mpsc::TryRecvError::Disconnected)=>{self.power_check=None;},_=>{}}
        }
        if let Some(rx)=&self.power_work{
            let result=match rx.try_recv(){Ok(ok)=>Some(ok),Err(mpsc::TryRecvError::Disconnected)=>Some(false),_=>None};
            if let Some(ok)=result{self.power_work=None;self.menu=if ok{Menu::Closed}else{Menu::Failed};self.power_hover=None;self.dirty=true;
                if ok&&self.config.preview{self.power_notice=Some("Демонстрация: системное действие не выполнялось");}
            }
        }
        if let Some(rx)=self.status_worker.as_ref(){
            match rx.try_recv(){
                Ok(status)=>{self.status_worker=None;if status!=self.status{self.status=status;self.dirty=true;}},
                Err(mpsc::TryRecvError::Disconnected)=>{self.status_worker=None;},
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
        if self.status_worker.is_none()&&Instant::now()>=self.next_status{
            self.next_status=Instant::now()+Duration::from_secs(15);
            let (tx,rx)=mpsc::channel();self.status_worker=Some(rx);
            std::thread::spawn(move||{let _=tx.send(poll_status());});
        }
        if let Some(rx)=self.worker.as_ref(){
            let result=match rx.try_recv(){Ok(r)=>Some(r),Err(mpsc::TryRecvError::Disconnected)=>Some(AuthResult::Unavailable),Err(mpsc::TryRecvError::Empty)=>None};
            if let Some(r)=result {self.worker=None;self.dirty=true;match r {
                AuthResult::Success=>{if self.config.preview{self.preview_done=true;self.failures=0;self.feedback=SessionAuthFeedback::Ready;}else{eprintln!("VEYRA_GREETER=authenticated");self.exit=true;}},
                AuthResult::Invalid=>{if !self.config.preview{eprintln!("VEYRA_GREETER=auth-rejected");}self.failures=self.failures.saturating_add(1);self.feedback=SessionAuthFeedback::RateLimited;self.retry=Some(Instant::now()+Duration::from_secs(1u64 << self.failures.saturating_sub(1).min(5)));},
                AuthResult::Unavailable=>{self.feedback=SessionAuthFeedback::ConfigurationError;self.retry=Some(Instant::now()+Duration::from_secs(3));}
            }}
        }
        if self.retry.is_some_and(|t|Instant::now()>=t){self.retry=None;self.feedback=if self.feedback==SessionAuthFeedback::RateLimited{SessionAuthFeedback::Invalid}else{SessionAuthFeedback::Ready};self.dirty=true;}
        let current=clock(language(&self.config)).1;if current!=self.last_minute{self.last_minute=current;self.dirty=true}
    }
    fn draw(&mut self,qh:&QueueHandle<Self>)->Result<(),Box<dyn std::error::Error>>{
        if self.dirty||self.cached.is_none(){
            let mut v=view(&self.config,self.password.count(),self.group,self.feedback,self.retry_seconds(),self.hover,self.pressed,self.focus&&self.menu==Menu::Closed&&(!self.config.passwordless||self.button_focus),self.preview_done);
            v.caps_lock=self.caps_lock;v.password_help_open=self.help_open;v.battery_percent=self.status.battery;v.battery_charging=self.status.charging;v.network_connected=self.status.wifi;v.power_notice=self.power_notice;
            let l=self.layout();let scale=self.render_scale();
            let mut image=veyra_shell::render_lock_screen(&l,scale,self.config.dark,&self.fonts,&v).ok_or("greeter render failed")?.pixmap;
            power::paint(&mut image,&l,scale,&self.fonts,v.language,self.menu,self.available,self.power_hover,self.config.preview).ok_or("power menu render failed")?;
            self.cached=Some(image);
        }
        if !self.intro_done&&self.intro.is_none(){self.intro=Some(Instant::now());}
        let level=self.intro.map(|t|fade_level(t.elapsed())).unwrap_or(255);
        if level==255{self.intro_done=true;self.intro=None;}
        let image=self.cached.as_ref().ok_or("missing login buffer")?;
        let(pw,ph)=(image.width(),image.height());
        let(b,canvas)=self.pool.create_buffer(pw as i32,ph as i32,(pw*4) as i32,wl_shm::Format::Argb8888)?;
        veyra_ui::copy_argb8888(canvas,image.data());
        // The only animation source is already secure artwork. Never blend
        // with a desktop/client buffer; preserve every pixel's opaque alpha.
        if level!=255{for p in canvas[..image.data().len()].chunks_exact_mut(4){
            #[cfg(target_endian="little")] let channels=&mut p[..3];
            #[cfg(target_endian="big")] let channels=&mut p[1..];
            for c in channels{*c=(u16::from(*c)*u16::from(level)/255) as u8;}
        }}
        let s=self.window.wl_surface();s.set_buffer_scale(self.scale as i32);s.damage_buffer(0,0,pw as i32,ph as i32);b.attach_to(s)?;
        if !self.intro_done&&!self.frame_pending{s.frame(qh,s.clone());self.frame_pending=true;}
        self.window.commit();self.dirty=false;
        if !self.frame_reported&&self.intro_done{self.frame_reported=true;eprintln!("VEYRA_GREETER={}",if self.config.preview{"preview-frame"}else{"ready"});}
        Ok(())
    }
    fn hit(&self,pos:(f64,f64))->bool{let pos=self.logical(pos);veyra_shell::session_submit_button(&self.layout(),SessionScreen::Login,if self.config.passwordless{SessionAuthMode::Demo}else{SessionAuthMode::Password}).is_some_and(|b|b.contains(pos.0,pos.1))}
}
fn run(config:Config)->Result<(),Box<dyn std::error::Error>>{
    let conn=Connection::connect_to_env()?;let(globals,mut q)=registry_queue_init::<App>(&conn)?;let qh=q.handle();
    let comp=CompositorState::bind(&globals,&qh)?;let shell=XdgShell::bind(&globals,&qh)?;let shm=Shm::bind(&globals,&qh)?;
    let window=shell.create_window(comp.create_surface(&qh),WindowDecorations::RequestServer,&qh);
    window.set_title(if config.preview{"VeyraOS — экран входа (демонстрация)"}else{"VeyraOS"});window.set_app_id("local.veyra.Greeter");
    if !config.preview{window.set_fullscreen(None);}
    let pool=SlotPool::new(1000*670*4,&shm)?;
    let mut a=App{registry:RegistryState::new(&globals),seats:SeatState::new(&globals,&qh),outputs:OutputState::new(&globals,&qh),shm,pool,window,keyboard:None,pointer:None,cursor:CursorShapeManager::bind(&globals,&qh).ok(),cursor_device:None,cursor_serial:None,last_shape:None,config,fonts:Fonts::load()?,size:(1000,670),scale:1,configured:false,dirty:true,exit:false,focus:false,frame_reported:false,group:0,caps_lock:false,hover:false,pressed:false,pressed_help:false,help_open:false,enter_pressed:None,button_focus:false,ctrl:false,alt:false,password:Default::default(),feedback:SessionAuthFeedback::Ready,worker:None,retry:None,failures:0,preview_done:false,last_minute:String::new(),status:Status::default(),status_worker:None,next_status:Instant::now(),menu:Menu::Closed,available:[false;3],power_hover:None,power_pressed:None,power_key:None,power_check:None,power_work:None,power_notice:None,cached:None,intro:None,intro_done:false,frame_pending:false};
    a.window.commit();
    while !a.exit{
        q.dispatch_pending(&mut a)?;a.tick();if a.configured&&!a.exit&&(a.dirty||(!a.intro_done&&!a.frame_pending)){a.draw(&qh)?;}
        if a.exit{break}
        let Some(guard)=q.prepare_read() else{continue};q.flush()?;
        let mut fd=libc::pollfd{fd:guard.connection_fd().as_raw_fd(),events:libc::POLLIN,revents:0};
        let timeout=if a.worker.is_some()||a.power_check.is_some()||a.power_work.is_some(){50}else if a.retry.is_some(){250}else{1000};
        let rc=unsafe{libc::poll(&mut fd,1,timeout)};
        if rc<0 {if io::Error::last_os_error().kind()==io::ErrorKind::Interrupted{continue}return Err(io::Error::last_os_error().into())}
        if rc>0{guard.read()?;}else{drop(guard);}
        if a.retry.is_some(){a.dirty=true;}
    }
    Ok(())
}
impl CompositorHandler for App{
    fn scale_factor_changed(&mut self,_:&Connection,_:&QueueHandle<Self>,s:&wl_surface::WlSurface,factor:i32){if s==self.window.wl_surface(){self.scale=factor.clamp(1,2) as u32;self.dirty=true;}}
    fn transform_changed(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_surface::WlSurface,_:wl_output::Transform){}
    fn frame(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_surface::WlSurface,_:u32){self.frame_pending=false;}
    fn surface_enter(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_surface::WlSurface,_:&wl_output::WlOutput){}
    fn surface_leave(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_surface::WlSurface,_:&wl_output::WlOutput){}
}
impl OutputHandler for App{fn output_state(&mut self)->&mut OutputState{&mut self.outputs}
    fn new_output(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_output::WlOutput){}
    fn update_output(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_output::WlOutput){}
    fn output_destroyed(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_output::WlOutput){}
}
impl WindowHandler for App{
    fn request_close(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&Window){if self.config.preview&&self.worker.is_none(){self.exit=true;}}
    fn configure(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&Window,c:WindowConfigure,_:u32){
        self.size=(c.new_size.0.map(|v|v.get().clamp(320,7680)).unwrap_or(self.size.0),c.new_size.1.map(|v|v.get().clamp(240,4320)).unwrap_or(self.size.1));self.configured=true;self.power_pressed=None;self.power_key=None;self.dirty=true;
    }
}
impl SeatHandler for App{
    fn seat_state(&mut self)->&mut SeatState{&mut self.seats}
    fn new_seat(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_seat::WlSeat){}
    fn new_capability(&mut self,_:&Connection,qh:&QueueHandle<Self>,seat:wl_seat::WlSeat,cap:Capability){
        if cap==Capability::Keyboard&&self.keyboard.is_none(){self.keyboard=self.seats.get_keyboard(qh,&seat,None).ok();}
        if cap==Capability::Pointer&&self.pointer.is_none(){self.pointer=self.seats.get_pointer(qh,&seat).ok();
            self.cursor_device=self.pointer.as_ref().and_then(|p|self.cursor.as_ref().map(|m|m.get_shape_device(p,qh)));
        }
    }
    fn remove_capability(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_seat::WlSeat,cap:Capability){
        if cap==Capability::Keyboard{if let Some(k)=self.keyboard.take(){if k.version()>=3{k.release()}}self.focus=false;self.button_focus=false;self.password.clear();self.enter_pressed=None;self.power_key=None;self.power_pressed=None;self.close_menu();}
        if cap==Capability::Pointer{if let Some(d)=self.cursor_device.take(){d.destroy();}
            self.cursor_serial=None;self.last_shape=None;
            if let Some(p)=self.pointer.take(){if p.version()>=3{p.release()}}self.pressed=false;self.pressed_help=false;self.power_pressed=None;}
        self.dirty=true;
    }
    fn remove_seat(&mut self,_:&Connection,_:&QueueHandle<Self>,_:wl_seat::WlSeat){}
}
impl KeyboardHandler for App{
    fn enter(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_keyboard::WlKeyboard,s:&wl_surface::WlSurface,_:u32,_:&[u32],_:&[Keysym]){if s==self.window.wl_surface(){self.focus=true;self.dirty=true;}}
    fn leave(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_keyboard::WlKeyboard,_:&wl_surface::WlSurface,_:u32){self.focus=false;self.button_focus=false;self.password.clear();self.help_open=false;self.enter_pressed=None;self.ctrl=false;self.alt=false;self.power_pressed=None;self.power_key=None;self.close_menu();self.dirty=true;}
    fn press_key(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_keyboard::WlKeyboard,_:u32,mut e:KeyEvent){
        if !self.focus||self.worker.is_some()||self.retry.is_some(){if let Some(s)=e.utf8.as_mut(){unsafe{secret::wipe(s.as_bytes_mut());}}return}
        if self.config.preview&&e.keysym==Keysym::F2{self.config.dark=!self.config.dark;self.dirty=true;return;}
        if e.keysym==Keysym::F10&&!self.ctrl&&!self.alt&&self.menu==Menu::Closed{self.open_menu();return;}
        if self.menu!=Menu::Closed {
            if e.keysym==Keysym::Escape{self.close_menu();}
            else if matches!(e.keysym,Keysym::Tab|Keysym::Down|Keysym::Up|Keysym::Left|Keysym::Right){
                self.power_hover=match self.menu{
                    Menu::List=>{let start=match self.power_hover{Some(Hit::Row(i))=>i,_=>2};let delta=if e.keysym==Keysym::Up{2}else{1};(1..=3).map(|n|(start+n*delta)%3).find(|&i|self.available[i]).map(Hit::Row)},
                    Menu::Confirm(_)=>Some(if self.power_hover==Some(Hit::Confirm){Hit::Cancel}else{Hit::Confirm}),
                    Menu::Failed=>Some(Hit::Cancel),_=>None,
                };self.dirty=true;
            }else if matches!(e.keysym,Keysym::Return|Keysym::KP_Enter)&&!self.ctrl&&!self.alt{
                self.power_key=self.power_hover.map(|h|(e.keysym,h)); // match the exact release
            }
            if let Some(s)=e.utf8.as_mut(){unsafe{secret::wipe(s.as_bytes_mut());}}return
        }
        self.help_open=false;self.power_notice=None;
        if self.config.passwordless&&e.keysym==Keysym::Tab&&!self.ctrl&&!self.alt{self.button_focus=true;self.enter_pressed=None;}
        else if primary_key_allowed(self.config.passwordless,self.button_focus,e.keysym,self.ctrl,self.alt){self.enter_pressed=Some(e.keysym);}
        else if e.keysym==Keysym::Escape{self.password.clear();self.button_focus=false;self.enter_pressed=None;}
        else if e.keysym==Keysym::BackSpace{self.password.pop();self.enter_pressed=None;}
        else if !self.ctrl&&!self.alt&&!self.config.passwordless{if let Some(s)=e.utf8.as_deref(){self.password.push(s);self.feedback=SessionAuthFeedback::Ready;}self.enter_pressed=None;}
        if let Some(s)=e.utf8.as_mut(){unsafe{secret::wipe(s.as_bytes_mut());}}
        self.dirty=true;
    }
    fn release_key(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_keyboard::WlKeyboard,_:u32,e:KeyEvent){
        if self.menu!=Menu::Closed {
            if let Some((key,h))=self.power_key.take().filter(|(key,h)|*key==e.keysym&&Some(*h)==self.power_hover&&!self.ctrl&&!self.alt){
                let _=key;self.activate_power(h);
            }
            self.enter_pressed=None;
        }else if self.enter_pressed.take()==Some(e.keysym)&&primary_key_allowed(self.config.passwordless,self.button_focus,e.keysym,self.ctrl,self.alt){
            self.submit();
        }
    }
    fn update_modifiers(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_keyboard::WlKeyboard,_:u32,m:Modifiers,group:u32){self.ctrl=m.ctrl;self.alt=m.alt||m.logo;self.caps_lock=m.caps_lock;self.group=group as usize;self.dirty=true;}
}
impl PointerHandler for App{
    fn pointer_frame(&mut self,_:&Connection,_:&QueueHandle<Self>,_:&wl_pointer::WlPointer,events:&[PointerEvent]){
        for e in events {if &e.surface!=self.window.wl_surface(){continue}
            let ph=self.power_hit(e.position);
            let old=(self.hover,self.power_hover);let moving=matches!(e.kind,PointerEventKind::Motion{..});
            if self.menu!=Menu::Closed||ph.is_some(){
                match e.kind{
                    PointerEventKind::Enter{serial}=>{self.cursor_serial=Some(serial);self.last_shape=None;self.power_hover=ph;},
                    PointerEventKind::Motion{..}=>self.power_hover=ph,
                    PointerEventKind::Leave{..}=>{self.power_hover=None;self.power_pressed=None;self.cursor_serial=None;self.last_shape=None;},
                    PointerEventKind::Press{button:0x110,..}=>{self.power_pressed=ph;self.pressed=false;self.pressed_help=false;self.power_pressed=None;},
                    PointerEventKind::Release{button:0x110,..}=>{if let Some(h)=self.power_pressed.take().filter(|h|Some(*h)==ph){self.activate_power(h);}},
                    _=>{}
                }
                if let(Some(d),Some(serial))=(&self.cursor_device,self.cursor_serial){
                    let shape=if ph.is_some_and(|h|match h{Hit::Row(i)=>self.available[i],Hit::Dismiss=>false,_=>true}){Shape::Pointer}else{Shape::Default};
                    if self.last_shape!=Some(shape){d.set_shape(serial,shape);self.last_shape=Some(shape);}
                }
                self.hover=false;if !moving||old!=(self.hover,self.power_hover){self.dirty=true;}continue
            }
            self.power_hover=None;self.power_pressed=None;
            let hit=self.hit(e.position);
            match e.kind{
                PointerEventKind::Enter{serial}=>{self.cursor_serial=Some(serial);self.last_shape=None;self.hover=hit;},
                PointerEventKind::Motion{..}=>self.hover=hit,
                PointerEventKind::Leave{..}=>{self.hover=false;self.pressed=false;self.pressed_help=false;self.cursor_serial=None;self.last_shape=None;},
                PointerEventKind::Press{button:0x110,..}=>{
                    self.pressed_help=hit&&self.help_ready();
                    self.pressed=hit&&(self.ready()||self.pressed_help);
                },
                PointerEventKind::Release{button:0x110,..}=>{
                    let help=std::mem::take(&mut self.pressed_help);
                    if std::mem::take(&mut self.pressed)&&hit{
                        if help&&self.help_ready(){self.help_open=!self.help_open;}
                        else if !help&&self.ready(){self.submit();}
                    }
                },
                _=>{}
            };
            if let (Some(d),Some(serial))=(&self.cursor_device,self.cursor_serial){
                let field=!self.config.passwordless&&veyra_shell::session_password_field(&self.layout(),SessionScreen::Login)
                    .is_some_and(|r|{let pos=self.logical(e.position);r.contains(pos.0,pos.1)});
                let shape=if field{Shape::Text}else if hit&&(self.ready()||self.help_ready()){Shape::Pointer}else{Shape::Default};
                if self.last_shape!=Some(shape){d.set_shape(serial,shape);self.last_shape=Some(shape);}
            }
            if !moving||old!=(self.hover,self.power_hover){self.dirty=true;}
        }
    }
}
impl ShmHandler for App{fn shm_state(&mut self)->&mut Shm{&mut self.shm}}
impl ProvidesRegistryState for App{fn registry(&mut self)->&mut RegistryState{&mut self.registry}registry_handlers![OutputState,SeatState];}
delegate_compositor!(App);delegate_output!(App);delegate_shm!(App);delegate_seat!(App);delegate_keyboard!(App);delegate_pointer!(App);delegate_xdg_shell!(App);delegate_xdg_window!(App);delegate_registry!(App);
fn main()->std::process::ExitCode{
    let args:Vec<String>=std::env::args().skip(1).collect();
    let result:Result<(),Box<dyn std::error::Error>>=(||{
        if args==["--preview"]||args==["--preview-passwordless"]||args==["--preview-light"]{let mut c=Config::preview(args[0].ends_with("passwordless"));c.dark=args!=["--preview-light"];return run(c)}
        if args.first().map(String::as_str)==Some("--render-qa")&&args.len()==6{
            let w:u32=args[1].parse()?;let h:u32=args[2].parse()?;let scale:u32=args[3].parse()?;
            if !(320..=3840).contains(&w)||!(240..=2160).contains(&h)||!(1..=2).contains(&scale)||w*scale>7680||h*scale>4320{return Err("invalid QA resolution".into())}
            let dark=match args[4].as_str(){"dark"=>true,"light"=>false,_=>return Err("invalid QA theme".into())};
            let menu=match args[5].as_str(){"login"|"login-ru"|"hover-ru"|"typed-ru"=>Menu::Closed,"power"=>Menu::List,"confirm"=>Menu::Confirm(2),_=>return Err("invalid QA screen".into())};
            let ru=args[5].ends_with("-ru");let typed=args[5]=="typed-ru";let hover=(args[5]=="hover-ru").then_some(Hit::Toggle);
            let c=Config::preview(false);let f=Fonts::load()?;let mut v=view(&c,if typed{6}else{0},if ru{1}else{0},SessionAuthFeedback::Ready,0,false,false,menu==Menu::Closed,false);
            v.time="11:23".into();v.date="Пятница, 25 декабря".into();v.battery_percent=Some(78);v.network_connected=Some(true);
            let d=density((w,h),scale);let l=Layout::new(w/d,h/d);
            let mut image=veyra_shell::render_lock_screen(&l,scale*d,dark,&f,&v).ok_or("render failed")?.pixmap;
            power::paint(&mut image,&l,scale*d,&f,v.language,menu,[true;3],hover,true).ok_or("power render failed")?;
            std::io::stdout().write_all(&image.encode_png()?)?;return Ok(())
        }
        if args==["--render-preview"]||args==["--render-preview-passwordless"]||args==["--render-preview-typed"]||args==["--render-preview-help"]||args==["--render-reference-clock"]||args==["--render-reference-profile"]{
            let c=Config::preview(args[0].ends_with("passwordless"));let f=Fonts::load()?;
            let typed=args[0].ends_with("typed");
            let mut v=view(&c,if typed{6}else{0},0,SessionAuthFeedback::Ready,0,false,false,true,false);
            v.caps_lock=typed;v.password_help_open=args==["--render-preview-help"];
            if !args[0].starts_with("--render-reference"){
                let status=poll_status();v.battery_percent=status.battery;v.battery_charging=status.charging;v.network_connected=status.wifi;
            }
            // Deterministic screenshots for regression comparison only.
            if args==["--render-reference-clock"]{
                v.time="8:52".into();v.date="Thu Sep 10".into();v.language=LoginLanguage::English;
            }
            if args==["--render-reference-profile"]{
                v.time="9:41".into();v.date="Wed Apr 1".into();v.language=LoginLanguage::English;
                v.account_name=Some("Veyra User".into());v.power_notice=None;v.preview_notice=None;
            }
            let l=Layout::new(1280,800);let mut image=veyra_shell::render_lock_screen(&l,1,true,&f,&v).ok_or("render failed")?.pixmap;
            power::paint(&mut image,&l,1,&f,v.language,Menu::Closed,[true;3],None,true).ok_or("power render failed")?;
            std::io::stdout().write_all(&image.encode_png()?)?;return Ok(())
        }
        if !args.is_empty(){return Err("invalid greeter command".into())}
        run(Config::installed()?)
    })();
    match result{Ok(())=>std::process::ExitCode::SUCCESS,Err(_)=>{eprintln!("Veyra login screen unavailable");std::process::ExitCode::FAILURE}}
}
#[cfg(test)] mod tests{use super::*;
    #[test]fn explicit_passwordless_and_password_activation(){
        assert!(!primary_key_allowed(true,false,Keysym::Return,false,false));
        assert!(primary_key_allowed(true,true,Keysym::Return,false,false));
        assert!(primary_key_allowed(true,true,Keysym::space,false,false));
        assert!(!primary_key_allowed(true,true,Keysym::Return,true,false));
        assert!(primary_key_allowed(false,false,Keysym::Return,false,false));
        assert!(!primary_key_allowed(false,true,Keysym::space,false,false));
    }
    #[test]fn exact_output_density_and_bounded_fade(){
        for (size,scale,d) in [((1920,1080),1,1),((2560,1440),1,2),((3840,2160),1,2),((1920,1080),2,1),((2561,1440),1,1)]{
            assert_eq!(density(size,scale),d);assert_eq!((size.0/d*d*scale,size.1/d*d*scale),(size.0*scale,size.1*scale));
        }
        assert_eq!(fade_level(Duration::ZERO),0);assert_eq!(fade_level(Duration::from_millis(240)),255);
        assert!(fade_level(Duration::from_millis(100))<fade_level(Duration::from_millis(200)));
    }
    #[test] fn preview_never_authenticates_with_host(){let mut p=secret::Secret::default();p.push("invalid");assert_eq!(authenticate(Config::preview(false),p),AuthResult::Invalid);let mut p=secret::Secret::default();p.push("veyra");assert_eq!(authenticate(Config::preview(false),p),AuthResult::Success);assert_eq!(authenticate(Config::preview(true),Default::default()),AuthResult::Success);}
    #[test]fn only_masked_length_reaches_renderer(){let v=view(&Config::preview(false),255,2,SessionAuthFeedback::Ready,0,false,false,true,false);assert_eq!(v.auth.masked_len,20);assert_eq!(v.input_source,Some(Source::Ua));assert!(v.auth.native);}
}
