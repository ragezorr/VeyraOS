//! Display trials are compositor-local, bound to the verified Settings child,
//! exact catalog generation and native presentation. No privilege elevation,
//! saved only after authenticated confirmation, with time-bounded rollback.
use crate::{display_backend::DisplayBackend,state::State};
use std::time::{Duration,Instant};
use veyra_ui::{display_ipc::*,system_control_ipc::{Ack,AckStatus}};
type Owner=u32;
type Reply=(Owner,Ack);
type Incoming=(Owner,u64,DisplayRequest);

trait Target {
    fn catalog(&self)->Option<DisplayCatalog>;
    fn configured(&self)->Option<DisplayConfig>;
    fn configured_layout(&self)->Option<DisplayLayout>{None}
    /// True means physical/logical geometry must be updated before rendering.
    fn apply(&mut self,c:DisplayConfig)->Result<bool,()>;
    fn apply_layout(&mut self,_:DisplayLayout)->Result<bool,()>{Err(())}
    fn save_confirmed(&mut self)->Result<(),()>{Ok(())}
}
#[derive(Clone,Copy,Debug)]
enum Choice { Legacy(DisplayConfig), Layout(DisplayLayout) }
fn same_layout(a:DisplayLayout,b:DisplayLayout)->bool{
    a.primary==b.primary&&a.extended==b.extended
        &&a.entries().count()==b.entries().count()
        &&a.entries().all(|p|b.get(p.config.output)==Some(p))
}
impl Choice{
    fn observed(self,catalog:Option<&DisplayCatalog>)->bool{
        match self{
            Self::Legacy(c)=>catalog.and_then(|c|c.current)==Some(c),
            Self::Layout(l)=>catalog.and_then(|c|c.layout).is_some_and(|c|same_layout(c,l)),
        }
    }
    fn configured(self,target:&impl Target)->bool{
        match self{
            Self::Legacy(c)=>target.configured()==Some(c),
            Self::Layout(l)=>target.configured_layout().is_some_and(|c|same_layout(c,l)),
        }
    }
    fn apply(self,target:&mut impl Target)->Result<bool,()>{
        match self{Self::Legacy(c)=>target.apply(c),Self::Layout(l)=>target.apply_layout(l)}
    }
}
#[derive(Clone,Copy)]
enum Stage{
    Applying{until:Instant,seq:u64},
    SavedApplying{until:Instant},
    Confirm{until:Instant},
    Reverting{until:Instant,reply:Option<Reply>,outcome:DisplayStatus},
}
#[derive(Clone,Copy)]
struct Trial{
    owner:Owner,token:u64,previous:Choice,desired:Choice,topology:u64,stage:Stage,
}
struct Delta{resize:bool,reply:Option<Reply>,display:DisplayState}
struct Machine{trial:Option<Trial>,serial:u64,status:DisplayStatus}
impl Default for Machine{fn default()->Self{Self{trial:None,serial:0,status:DisplayStatus::Idle}}}
fn ack(owner:Owner,sequence:u64,status:AckStatus)->Reply{(owner,Ack{sequence,status})}
const FRAME_WAIT:Duration=Duration::from_secs(3);

// A connector may disappear during a trial. Never reuse its old ID or
// invent a mode: restore the prior surviving exact modes where possible and
// normalize a connected layout for the still-owned active heads.
fn repair_previous(previous:DisplayLayout,current:DisplayLayout,catalog:&DisplayCatalog)->Option<DisplayLayout>{
    // Topology reconciliation can invalidate confirmed readback before the
    // next frame. Build a private validator from the selected *owned* heads
    // and advertised modes, never publish it as confirmed Settings data.
    let mut validation=catalog.clone();
    if current.entries().count()!=validation.heads.iter().filter(|h|h.active).count()
        ||validation.heads.iter().filter(|h|h.active).any(|h|current.get(h.id).is_none()){return None;}
    validation.layout=Some(current);validation.extended=current.extended;
    validation.current=current.get(current.primary).map(|p|p.config);validation.writable=true;
    for h in &mut validation.heads{
        h.primary=h.id==current.primary;
        h.current=current.get(h.id).map(|p|p.config.mode);
    }
    if !validation.valid(){return None;}
    if validation.accepts_layout(previous){return Some(previous);}
    let primary=if current.get(previous.primary).is_some(){previous.primary}else{current.primary};
    let count=current.entries().count();
    let extended=previous.extended&&count>1;
    let mut placements=[None;MAX_HEADS];
    let mut x=0i32;
    let mut at=0;
    for now in current.get(primary).into_iter().chain(current.entries().filter(|p|p.config.output!=primary)){
        let mut p=previous.get(now.config.output).unwrap_or(now);
        let head=catalog.heads.iter().find(|h|h.id==now.config.output&&h.active)?;
        let valid=|c:DisplayConfig|head.modes.iter().any(|m|m.id==c.mode&&m.refresh_mhz>0&&
            u32::from(m.width)*100>=640*u32::from(c.scale_percent)&&u32::from(m.height)*100>=480*u32::from(c.scale_percent));
        if !valid(p.config){p.config=now.config;}
        let mode=head.modes.iter().find(|m|m.id==p.config.mode)?;
        p.x=if extended{x}else{0};p.y=0;
        x=x.checked_add((i32::from(mode.width)*100+i32::from(p.config.scale_percent)/2)/i32::from(p.config.scale_percent))?;
        if at>=MAX_HEADS{return None;} placements[at]=Some(p);at+=1;
    }
    let repaired=DisplayLayout{primary,extended,placements};
    validation.accepts_layout(repaired).then_some(repaired)
}

impl Machine{
    fn state(&self,target:&impl Target,now:Instant)->DisplayState{
        let catalog=target.catalog().filter(DisplayCatalog::valid);
        let trial=self.trial.and_then(|t|match t.stage{
            Stage::Confirm{until}=>{
                Some(DisplayTrial{token:t.token,seconds:((until.saturating_duration_since(now).as_millis()+999)/1000).clamp(1,u128::from(TRIAL_SECONDS))as u8})
            }_=>None,
        }).filter(|_|catalog.as_ref().is_some_and(|c|c.writable));
        let status=if catalog.is_none(){DisplayStatus::Unavailable}
            else if trial.is_some(){DisplayStatus::Applied}
            else if self.status==DisplayStatus::Applied{DisplayStatus::Idle}else{self.status};
        DisplayState{catalog,trial,status}
    }

    fn revert(&mut self,target:&mut impl Target,mut t:Trial,reply:Option<Reply>,mut outcome:DisplayStatus,now:Instant)->(bool,Option<Reply>){
        self.status=DisplayStatus::Idle;
        if let Choice::Layout(prior)=t.previous {
            if let (Some(current),Some(catalog))=(target.configured_layout(),target.catalog()){
                if catalog.topology!=t.topology{
                    // A changed physical inventory cannot restore a removed
                    // head. Revert compatible surviving settings only, and
                    // never advertise a successful exact rollback when impossible.
                    if let Some(repaired)=repair_previous(prior,current,&catalog){
                        if !same_layout(prior,repaired){outcome=DisplayStatus::Failed;}
                        t.previous=Choice::Layout(repaired);
                    }
                }
            }
        }
        let result=if t.previous.configured(target){Ok(false)}else{t.previous.apply(target)};
        match result{
            Ok(resize)=>{
                t.stage=Stage::Reverting{until:now+FRAME_WAIT,reply,outcome};
                self.trial=Some(t);
                (resize,None)
            }
            Err(())=>{
                self.trial=None;self.status=DisplayStatus::Failed;
                (false,reply.map(|(pid,a)|ack(pid,a.sequence,AckStatus::Failed)))
            }
        }
    }
    fn start_saved(&mut self,target:&mut impl Target,layout:DisplayLayout,now:Instant)->bool{
        let Some(catalog)=target.catalog().filter(|c|c.accepts_layout(layout))else{return false;};
        let Some(previous)=catalog.layout else{return false;};
        if same_layout(previous,layout)||self.trial.is_some(){return false;}
        let trial=Trial{owner:0,token:0,previous:Choice::Layout(previous),desired:Choice::Layout(layout),topology:catalog.topology,
            stage:Stage::SavedApplying{until:now+FRAME_WAIT}};
        match target.apply_layout(layout){
            Ok(resize)=>{self.trial=Some(trial);self.status=DisplayStatus::Idle;resize}
            Err(())=>{
                if !trial.previous.configured(target){self.revert(target,trial,None,DisplayStatus::Failed,now).0}
                else{self.status=DisplayStatus::Failed;false}
            }
        }
    }

    fn step(&mut self,target:&mut impl Target,owner:Option<Owner>,request:Option<Incoming>,now:Instant)->Delta{
        let mut resize=false;let mut reply=None;
        if let Some(mut t)=self.trial.take(){
            let catalog=target.catalog();
            let same_topology=catalog.as_ref().is_some_and(|c|c.writable&&c.topology==t.topology);
            match t.stage{
                Stage::Applying{until,seq}=>{
                    if owner!=Some(t.owner)||!same_topology||now>=until{
                        (resize,reply)=self.revert(target,t,Some(ack(t.owner,seq,AckStatus::Failed)),DisplayStatus::Failed,now);
                    }else if t.desired.observed(catalog.as_ref()){
                        t.stage=Stage::Confirm{until:now+Duration::from_secs(TRIAL_SECONDS as u64)};
                        self.status=DisplayStatus::Applied;self.trial=Some(t);
                        reply=Some(ack(t.owner,seq,AckStatus::Confirmed));
                    }else{self.trial=Some(t);}
                }
                Stage::SavedApplying{until}=>{
                    if !same_topology||now>=until{
                        (resize,reply)=self.revert(target,t,None,DisplayStatus::Failed,now);
                    }else if t.desired.observed(catalog.as_ref()){
                        self.status=DisplayStatus::Confirmed;
                    }else{self.trial=Some(t);}
                }
                Stage::Confirm{until}=>{
                    if owner!=Some(t.owner)||!same_topology||!t.desired.observed(catalog.as_ref())||now>=until{
                        (resize,reply)=self.revert(target,t,None,DisplayStatus::Reverted,now);
                    }else{self.trial=Some(t);}
                }
                Stage::Reverting{until,reply:done,outcome}=>{
                    if t.previous.observed(catalog.as_ref()){
                        self.status=outcome;
                        reply=if outcome==DisplayStatus::Failed{done.map(|(pid,a)|ack(pid,a.sequence,AckStatus::Failed))}else{done};
                    }else if now>=until{
                        self.status=DisplayStatus::Failed;
                        reply=done.map(|(pid,a)|ack(pid,a.sequence,AckStatus::Failed));
                    }else{self.trial=Some(t);}
                }
            }
        }
        if let Some((pid,seq,action))=request{
            if owner!=Some(pid)||reply.is_some(){if reply.is_none(){reply=Some(ack(pid,seq,AckStatus::Rejected));}}
            else{match action{
                DisplayRequest::Apply{topology,config}=>{
                    let catalog=target.catalog();
                    let old=catalog.as_ref().filter(|c|c.layout.is_none()&&c.topology==topology&&c.accepts(config)).and_then(|c|c.current);
                    if let Some(prior)=old.filter(|_|self.trial.is_none()){
                        (resize,reply)=self.begin(target,pid,seq,topology,Choice::Legacy(prior),Choice::Legacy(config),now);
                    }else{reply=Some(ack(pid,seq,AckStatus::Rejected));}
                }
                DisplayRequest::ApplyLayout{topology,layout}=>{
                    let catalog=target.catalog();
                    let old=catalog.as_ref().filter(|c|c.topology==topology&&c.accepts_layout(layout)).and_then(|c|c.layout);
                    if let Some(prior)=old.filter(|_|self.trial.is_none()){
                        (resize,reply)=self.begin(target,pid,seq,topology,Choice::Layout(prior),Choice::Layout(layout),now);
                    }else{reply=Some(ack(pid,seq,AckStatus::Rejected));}
                }
                DisplayRequest::Keep{token}|DisplayRequest::Revert{token}=>{
                    let matched=self.trial.filter(|t|t.owner==pid&&t.token==token&&matches!(t.stage,Stage::Confirm{..}));
                    if let Some(t)=matched{
                        if matches!(action,DisplayRequest::Keep{..}){
                            if target.save_confirmed().is_ok(){
                                self.trial=None;self.status=DisplayStatus::Confirmed;reply=Some(ack(pid,seq,AckStatus::Confirmed));
                            }else{
                                (resize,reply)=self.revert(target,t,Some(ack(pid,seq,AckStatus::Failed)),DisplayStatus::Failed,now);
                            }
                        }else{
                            let (changed,a)=self.revert(target,t,Some(ack(pid,seq,AckStatus::Confirmed)),DisplayStatus::Reverted,now);resize|=changed;reply=a;
                        }
                    }else{reply=Some(ack(pid,seq,AckStatus::Rejected));}
                }
            }}
        }
        Delta{resize,reply,display:self.state(target,now)}
    }
    fn begin(&mut self,target:&mut impl Target,pid:Owner,seq:u64,topology:u64,previous:Choice,desired:Choice,now:Instant)->(bool,Option<Reply>){
        if desired.observed(target.catalog().as_ref()){
            self.status=DisplayStatus::Confirmed;
            return (false,Some(ack(pid,seq,AckStatus::Confirmed)));
        }
        self.serial=self.serial.saturating_add(1).max(1);
        let trial=Trial{owner:pid,token:self.serial,previous,desired,topology,stage:Stage::Applying{until:now+FRAME_WAIT,seq}};
        match desired.apply(target){
            Ok(changed)=>{self.status=DisplayStatus::Idle;self.trial=Some(trial);(changed,None)}
            Err(())=>{
                if !previous.configured(target){
                    self.revert(target,trial,Some(ack(pid,seq,AckStatus::Failed)),DisplayStatus::Failed,now)
                }else{self.status=DisplayStatus::Failed;(false,Some(ack(pid,seq,AckStatus::Failed)))}
            }
        }
    }

    fn timeout(&self,now:Instant)->Option<Duration>{
        let t=self.trial?;
        Some(match t.stage{
            Stage::Confirm{until}=>until.saturating_duration_since(now).min(Duration::from_millis(250)),
            Stage::Applying{until,..}|Stage::SavedApplying{until}|Stage::Reverting{until,..}=>until.saturating_duration_since(now).min(Duration::from_millis(20)),
        })
    }
}

fn fixture_catalog()->DisplayCatalog{
    let modes=vec![
        DisplayMode{id:1,width:1920,height:1080,refresh_mhz:60000,preferred:true},
        DisplayMode{id:2,width:1920,height:1080,refresh_mhz:75000,preferred:false},
        DisplayMode{id:3,width:1600,height:900,refresh_mhz:60000,preferred:false},
        DisplayMode{id:4,width:1280,height:800,refresh_mhz:60000,preferred:false},
    ];
    DisplayCatalog{topology:1,heads:vec![
        DisplayHead{id:1,label:"Тестовый экран".into(),primary:true,active:true,modes:modes.clone(),current:Some(1)},
        DisplayHead{id:2,label:"Тестовый монитор (дублирование)".into(),primary:false,active:true,modes:vec![DisplayMode{id:1,width:1280,height:1024,refresh_mhz:60000,preferred:true}],current:Some(1)},
    ],current:Some(DisplayConfig{output:1,mode:1,scale_percent:100}),writable:true,extended:false,layout:None}
}
fn fixture_allowed(native:bool)->bool{
    !native&&cfg!(debug_assertions)&&std::env::var("VEYRA_DISPLAY_FIXTURE").as_deref()==Ok("1")
        &&std::env::var("VEYRA_TEST_XVFB").as_deref()==Ok("1")
        &&std::env::var("VEYRA_SYSTEM_CONTROLS").as_deref()==Ok("fixture")
        &&std::env::var_os("DISPLAY").is_some()
        &&std::env::var_os("WAYLAND_DISPLAY").is_none()&&std::env::var_os("WAYLAND_SOCKET").is_none()
}
struct BackendTarget<'a,B>{backend:&'a mut B,fixture:&'a mut Option<DisplayCatalog>,readonly:&'a Option<DisplayCatalog>,persist:bool}
impl<B:DisplayBackend> Target for BackendTarget<'_,B>{
    fn catalog(&self)->Option<DisplayCatalog>{self.fixture.clone().or_else(||self.backend.display_catalog()).or_else(||self.readonly.clone())}
    fn configured(&self)->Option<DisplayConfig>{self.fixture.as_ref().and_then(|c|c.current).or_else(||self.backend.current_display_config())}
    fn configured_layout(&self)->Option<DisplayLayout>{self.backend.current_display_layout()}
    fn apply_layout(&mut self,l:DisplayLayout)->Result<bool,()>{self.backend.apply_display_layout(l).map(|_|true).map_err(|_|())}
    fn save_confirmed(&mut self)->Result<(),()>{
        if !self.persist{return Ok(());}
        let catalog=self.backend.display_catalog().ok_or(())?;
        if catalog.layout.is_none(){return Err(());}
        crate::display_persistence::save(&catalog).map_err(|e|{eprintln!("display settings save failed: {e}");})
    }
    fn apply(&mut self,c:DisplayConfig)->Result<bool,()>{
        if let Some(fixture)=self.fixture{
            if !fixture.accepts(c){return Err(());}
            fixture.current=Some(c);
            if let Some(h)=fixture.heads.iter_mut().find(|h|h.id==c.output){h.current=Some(c.mode);}
            Ok(false)
        }else{self.backend.apply_display(c).map(|_|true).map_err(|_|())}
    }
}
pub(crate) struct Runtime{machine:Machine,fixture:Option<DisplayCatalog>,readonly:Option<DisplayCatalog>,restore_attempted:bool}
impl Runtime{
    pub(crate) fn new(native:bool)->Self{
        let fixture=fixture_allowed(native).then(fixture_catalog);
        let readonly=if !native&&fixture.is_none()&&std::env::var("VEYRA_TEST_XVFB").as_deref()!=Ok("1"){crate::kms_preflight::display_inventory()}else{None};
        Self{machine:Machine::default(),fixture,readonly,restore_attempted:false}
    }
    pub(crate) fn timeout(&self,now:Instant)->Option<Duration>{self.machine.timeout(now)}
    pub(crate) fn trial_active(&self)->bool{self.machine.trial.is_some()}
    pub(crate) fn tick<B:DisplayBackend>(&mut self,backend:&mut B,state:&mut State,now:Instant){
        let owner=state.settings_control_pid().filter(|pid|state.display_owner_active(*pid));
        let request=state.take_display_request();
        if request.is_some(){self.restore_attempted=true;}
        let persist=(backend.is_native_session()&&state.native_policy.as_ref().is_some_and(|p|!p.live)
            ||backend.test_display_persistence())&&state.session_screen()==veyra_shell::SessionScreen::Desktop;
        let mut target=BackendTarget{backend,fixture:&mut self.fixture,readonly:&self.readonly,persist};
        let mut restored=false;
        if persist&&!self.restore_attempted&&self.machine.trial.is_none()&&request.is_none(){
            if let Some(catalog)=target.catalog().filter(|c|c.valid()&&c.writable&&c.layout.is_some()){
                self.restore_attempted=true;
                if let Some(layout)=crate::display_persistence::load(&catalog){
                    restored=self.machine.start_saved(&mut target,layout,now);
                }
            }
        }
        let delta=if restored{
            Delta{resize:true,reply:None,display:self.machine.state(&target,now)}
        }else{self.machine.step(&mut target,owner,request,now)};
        if delta.resize{state.resize_with_refresh(target.backend.size(),target.backend.scale(),target.backend.refresh_mhz());state.dirty=true;}
        if let Some((_,a))=delta.reply{eprintln!("display transaction seq={} status={:?}",a.sequence,a.status);}
        state.publish_display(delta.display,delta.reply);
    }
    /// A failed trial frame is not confirmation. Reapply the old known
    /// configuration only if the backend can safely retire outstanding work.
    pub(crate) fn failed_submit<B:DisplayBackend>(&mut self,backend:&mut B,state:&mut State,now:Instant)->bool{
        let Some(t)=self.machine.trial.take()else{return false;};
        if matches!(t.stage,Stage::Reverting{..})||(self.fixture.is_none()&&!backend.discard_unsubmitted_display_frame()){
            // A retained/queued native framebuffer must never be cleared or
            // reused speculatively. Existing backend teardown is the only
            // safe fallback when scanout ownership is uncertain.
            self.machine.status=DisplayStatus::Failed;
            return false;
        }
        let reply=match t.stage{Stage::Applying{seq,..}=>Some(ack(t.owner,seq,AckStatus::Failed)),_=>None};
        let mut target=BackendTarget{backend,fixture:&mut self.fixture,readonly:&self.readonly,persist:false};
        let (resize,ack)=self.machine.revert(&mut target,t,reply,DisplayStatus::Failed,now);
        if resize{state.resize_with_refresh(target.backend.size(),target.backend.scale(),target.backend.refresh_mhz());state.dirty=true;}
        state.publish_display(self.machine.state(&target,now),ack);
        self.machine.trial.is_some()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    struct Fake{c:DisplayCatalog,fail:bool}
    impl Target for Fake{
        fn catalog(&self)->Option<DisplayCatalog>{Some(self.c.clone())}
        fn configured(&self)->Option<DisplayConfig>{self.c.current}
        fn apply(&mut self,c:DisplayConfig)->Result<bool,()>{
            if self.fail||!self.c.accepts(c){return Err(());}
            self.c.current=Some(c);self.c.heads[0].current=Some(c.mode);Ok(true)
        }
    }
    fn apply()->DisplayRequest{DisplayRequest::Apply{topology:1,config:DisplayConfig{output:1,mode:3,scale_percent:150}}}
    #[test]fn unconfirmed_trial_restores_exact_prior_mode_and_scale(){
        let now=Instant::now();let mut f=Fake{c:fixture_catalog(),fail:false};let old=f.c.current;
        let mut m=Machine::default();let x=m.step(&mut f,Some(77),Some((77,1,apply())),now);assert!(x.resize);assert!(x.reply.is_none());
        let x=m.step(&mut f,Some(77),None,now);assert_eq!(x.display.trial.unwrap().seconds,15);
        let x=m.step(&mut f,Some(77),None,now+Duration::from_secs(15));assert!(x.resize);
        let x=m.step(&mut f,Some(77),None,now+Duration::from_secs(15));assert_eq!(x.display.status,DisplayStatus::Reverted);
        assert_eq!(f.c.current,old);assert_eq!(m.timeout(now),None);
    }
    #[test]fn wrong_owner_token_and_topology_do_not_commit(){
        let now=Instant::now();let mut f=Fake{c:fixture_catalog(),fail:false};let old=f.c.current;
        let mut m=Machine::default();
        let bad=DisplayRequest::Apply{topology:2,config:DisplayConfig{output:1,mode:3,scale_percent:100}};
        assert_eq!(m.step(&mut f,Some(77),Some((77,1,bad)),now).reply.unwrap().1.status,AckStatus::Rejected);
        m.step(&mut f,Some(77),Some((77,2,apply())),now);
        let token=m.step(&mut f,Some(77),None,now).display.trial.unwrap().token;
        let x=m.step(&mut f,Some(77),Some((77,3,DisplayRequest::Keep{token:token+1})),now);assert_eq!(x.reply.unwrap().1.status,AckStatus::Rejected);
        m.step(&mut f,Some(88),Some((88,1,DisplayRequest::Keep{token})),now);
        assert_eq!(f.c.current,old);
        assert_eq!(m.step(&mut f,Some(88),None,now).display.status,DisplayStatus::Reverted);
    }
    #[test]fn confirmed_trial_stays_and_failed_apply_is_not_reported_success(){
        let now=Instant::now();let mut f=Fake{c:fixture_catalog(),fail:true};let mut m=Machine::default();
        let x=m.step(&mut f,Some(77),Some((77,1,apply())),now);
        assert_eq!(x.display.status,DisplayStatus::Failed);assert_eq!(x.reply.unwrap().1.status,AckStatus::Failed);
        f.fail=false; m.step(&mut f,Some(77),Some((77,2,apply())),now);
        let token=m.step(&mut f,Some(77),None,now).display.trial.unwrap().token;
        let x=m.step(&mut f,Some(77),Some((77,3,DisplayRequest::Keep{token})),now);
        assert_eq!(x.display.status,DisplayStatus::Confirmed);assert_eq!(x.reply.unwrap().1.status,AckStatus::Confirmed);
        assert_eq!(f.c.current.unwrap().mode,3);assert!(m.timeout(now).is_none());
    }
    #[test]fn explicit_revert_requires_exact_token_and_confirmed_readback(){
        let now=Instant::now();let mut f=Fake{c:fixture_catalog(),fail:false};let old=f.c.current;
        let mut m=Machine::default();m.step(&mut f,Some(77),Some((77,1,apply())),now);
        let token=m.step(&mut f,Some(77),None,now).display.trial.unwrap().token;
        let x=m.step(&mut f,Some(77),Some((77,2,DisplayRequest::Revert{token})),now);assert!(x.resize);assert!(x.reply.is_none());
        let x=m.step(&mut f,Some(77),None,now);assert_eq!(x.display.status,DisplayStatus::Reverted);
        assert_eq!(x.reply.unwrap().1.status,AckStatus::Confirmed);assert_eq!(f.c.current,old);
    }
    fn full_catalog()->DisplayCatalog{
        let mut c=fixture_catalog();let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config:c.current.unwrap(),x:0,y:0});
        placements[1]=Some(DisplayPlacement{config:DisplayConfig{output:2,mode:1,scale_percent:100},x:1920,y:0});
        c.extended=true;c.layout=Some(DisplayLayout{primary:1,extended:true,placements});assert!(c.valid());c
    }
    fn desired(c:&DisplayCatalog)->DisplayLayout{
        let mut l=c.layout.unwrap();
        l.primary=2;l.placements[0]=Some(DisplayPlacement{config:DisplayConfig{output:1,mode:2,scale_percent:150},x:-1280,y:0});
        l.placements[1]=Some(DisplayPlacement{config:DisplayConfig{output:2,mode:1,scale_percent:125},x:0,y:0});
        assert!(c.accepts_layout(l));l
    }
    struct Full{c:DisplayCatalog,selected:DisplayLayout,saves:usize,fail_save:bool}
    impl Full{
        fn new()->Self{let c=full_catalog();Self{selected:c.layout.unwrap(),c,saves:0,fail_save:false}}
        fn flip(&mut self){
            let l=self.selected;
            self.c.layout=Some(l);self.c.extended=l.extended;self.c.current=l.get(l.primary).map(|p|p.config);
            for h in &mut self.c.heads{
                h.primary=h.id==l.primary;h.current=l.get(h.id).map(|p|p.config.mode);h.active=h.current.is_some();
            }
            assert!(self.c.valid());
        }
    }
    impl Target for Full{
        fn catalog(&self)->Option<DisplayCatalog>{Some(self.c.clone())}
        fn configured(&self)->Option<DisplayConfig>{self.selected.get(self.selected.primary).map(|p|p.config)}
        fn configured_layout(&self)->Option<DisplayLayout>{Some(self.selected)}
        fn apply(&mut self,_:DisplayConfig)->Result<bool,()>{Err(())}
        fn apply_layout(&mut self,l:DisplayLayout)->Result<bool,()>{
            if !self.c.accepts_layout(l){return Err(());}
            self.selected=l;Ok(true)
        }
        fn save_confirmed(&mut self)->Result<(),()>{if self.fail_save{Err(())}else{self.saves+=1;Ok(())}}
    }
    #[test]fn full_layout_trial_waits_for_exact_flip_and_timeout_restores_every_head(){
        let now=Instant::now();let mut f=Full::new();let old=f.selected;let target=desired(&f.c);let mut m=Machine::default();
        let request=DisplayRequest::ApplyLayout{topology:1,layout:target};
        assert!(m.step(&mut f,Some(7),Some((7,1,request)),now).resize);
        assert!(m.step(&mut f,Some(7),None,now).display.trial.is_none());
        f.flip();let d=m.step(&mut f,Some(7),None,now);
        assert_eq!(d.display.trial.unwrap().seconds,15);assert_eq!(f.saves,0);
        let d=m.step(&mut f,Some(7),None,now+Duration::from_secs(15));
        assert!(d.resize);assert!(same_layout(f.selected,old));assert_eq!(f.saves,0);
        f.flip();assert_eq!(m.step(&mut f,Some(7),None,now).display.status,DisplayStatus::Reverted);
        assert!(same_layout(f.c.layout.unwrap(),old));
    }
    #[test]fn full_keep_saves_only_exact_confirmed_layout_and_save_failure_reverts(){
        let now=Instant::now();let mut f=Full::new();let mut m=Machine::default();let old=f.selected;let new=desired(&f.c);
        m.step(&mut f,Some(7),Some((7,1,DisplayRequest::ApplyLayout{topology:1,layout:new})),now);
        f.flip();let token=m.step(&mut f,Some(7),None,now).display.trial.unwrap().token;
        f.fail_save=true;
        let d=m.step(&mut f,Some(7),Some((7,2,DisplayRequest::Keep{token})),now);assert!(d.resize);assert!(same_layout(f.selected,old));
        f.flip();let d=m.step(&mut f,Some(7),None,now);assert_eq!(d.display.status,DisplayStatus::Failed);assert_eq!(d.reply.unwrap().1.status,AckStatus::Failed);
        f.fail_save=false;
        m.step(&mut f,Some(7),Some((7,3,DisplayRequest::ApplyLayout{topology:1,layout:new})),now);
        f.flip();let token=m.step(&mut f,Some(7),None,now).display.trial.unwrap().token;
        let d=m.step(&mut f,Some(7),Some((7,4,DisplayRequest::Keep{token})),now);
        assert_eq!(d.display.status,DisplayStatus::Confirmed);assert_eq!(f.saves,1);
    }
    #[test]fn startup_saved_restore_waits_for_actual_flip_without_owner_and_never_resaves(){
        let now=Instant::now();let mut f=Full::new();let target=desired(&f.c);let mut m=Machine::default();
        assert!(m.start_saved(&mut f,target,now));assert!(m.step(&mut f,None,None,now).display.trial.is_none());
        f.flip();assert_eq!(m.step(&mut f,None,None,now).display.status,DisplayStatus::Confirmed);assert_eq!(f.saves,0);
    }
    #[test]fn slot_order_is_semantic_and_disconnect_repair_never_targets_removed_head(){
        let mut f=Full::new();let prior=f.selected;let mut permuted=prior;
        permuted.placements.swap(0,7);assert!(same_layout(prior,permuted));
        f.selected=desired(&f.c);f.flip();
        f.selected.placements[0]=None;f.selected.extended=false;f.c.topology+=1;f.flip();
        let repaired=repair_previous(prior,f.selected,&f.c).unwrap();
        assert_eq!(repaired.primary,2);assert_eq!(repaired.entries().count(),1);
        assert_eq!(repaired.get(2).unwrap().config.scale_percent,100);assert!(f.c.accepts_layout(repaired));
        assert!(repaired.get(1).is_none());
        f.c.current=None;f.c.layout=None;f.c.writable=false;
        assert_eq!(repair_previous(prior,f.selected,&f.c),Some(repaired));
    }

}
