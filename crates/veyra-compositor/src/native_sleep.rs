//! Native logind sleep delay. The worker owns its system-bus connection and
//! inhibitor FD. Only a matching freshly presented secure frame may release
//! early; a short independent deadline always bounds the delay.
use crate::{native_session::Policy, network_bus::Bus};
use std::{
    collections::VecDeque, ffi::{CStr, CString, c_char, c_int, c_void},
    io, os::fd::{AsRawFd, FromRawFd, OwnedFd}, os::unix::net::UnixDatagram,
    ptr, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}},
    time::{Duration, Instant},
};

const LOGIN: &str = "org.freedesktop.login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const PATH: &str = "/org/freedesktop/login1";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const IO_LIMIT: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_millis(1200);
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event { Prepare, Resume, Unavailable }
#[derive(Default)]
pub(crate) struct Shared {
    event: AtomicU64,
    ack: AtomicU64,
    stop: AtomicBool,
}
impl Shared {
    fn publish(&self, event: Event, wake: &UnixDatagram) -> u64 {
        let seq = self.event.load(Ordering::Relaxed) / 4 + 1;
        let code = match event {Event::Prepare=>1,Event::Resume=>2,Event::Unavailable=>3};
        self.event.store(seq*4+code, Ordering::Release);
        let _ = wake.send(&[1]);
        seq
    }
    #[cfg(test)]
    pub(crate) fn fixture_event(&self,event:Event)->u64{
        let (wake,_)=UnixDatagram::pair().unwrap();self.publish(event,&wake)
    }
    pub(crate) fn observed(&self) -> Option<(u64, Event)> {
        let n=self.event.load(Ordering::Acquire);
        let event=match n%4 {1=>Event::Prepare,2=>Event::Resume,3=>Event::Unavailable,_=>return None};
        Some((n/4,event))
    }
}

pub(crate) struct Guard {
    shared: Arc<Shared>,
    wake: UnixDatagram,
}
impl Guard {
    pub(crate) fn start(policy: Policy) -> io::Result<Self> {
        // Not even opening the system bus is permissible for a developer
        // binary or a forged policy. Callers also check the native backend.
        if Policy::load()?.as_ref()!=Some(&policy) {return Err(invalid());}
        let (wake,peer)=UnixDatagram::pair()?;
        wake.set_nonblocking(true)?;peer.set_nonblocking(true)?;
        let shared=Arc::new(Shared::default());
        let work=shared.clone();
        std::thread::Builder::new().name("veyra-logind-sleep".into())
            .spawn(move || worker(policy,&work,&peer))?;
        Ok(Self{shared,wake})
    }
    pub(crate) fn shared(&self)->Arc<Shared>{self.shared.clone()}
    pub(crate) fn watch(&self)->io::Result<UnixDatagram>{self.wake.try_clone()}
    pub(crate) fn acknowledge(&self, token:u64){self.shared.ack.store(token,Ordering::Release);let _=self.wake.send(&[1]);}
}
impl Drop for Guard {
    fn drop(&mut self){self.shared.stop.store(true,Ordering::Release);let _=self.wake.send(&[1]);}
}
pub(crate) fn drain(wake:&UnixDatagram){let mut byte=[0u8;8];while wake.recv(&mut byte).is_ok(){}}

struct Delay { _fd:OwnedFd, waiting:Option<(u64,Instant)> }
impl Delay {
    fn new(fd:OwnedFd)->Self{Self{_fd:fd,waiting:None}}
    fn prepare(&mut self,token:u64,now:Instant,bound:Duration){self.waiting=Some((token,now+bound));}
    fn release(&self,ack:u64,now:Instant)->Option<bool>{
        self.waiting.and_then(|(token,deadline)|if ack==token{Some(true)}else if now>=deadline{Some(false)}else{None})
    }
    fn deadline(&self)->Option<Instant>{self.waiting.map(|(_,at)|at)}
}

type Handler=unsafe extern "C" fn(*mut c_void,*mut c_void,*mut c_void)->c_int;
#[link(name="systemd")]
unsafe extern "C" {
    fn sd_bus_add_match(bus:*mut c_void,slot:*mut *mut c_void,rule:*const c_char,callback:Handler,userdata:*mut c_void)->c_int;
    fn sd_bus_slot_unref(slot:*mut c_void)->*mut c_void;
    fn sd_bus_process(bus:*mut c_void,message:*mut *mut c_void)->c_int;
    fn sd_bus_get_fd(bus:*mut c_void)->c_int;
    fn sd_bus_get_events(bus:*mut c_void)->c_int;
    fn sd_bus_message_get_sender(message:*mut c_void)->*const c_char;
    fn sd_bus_message_get_path(message:*mut c_void)->*const c_char;
    fn sd_bus_message_get_interface(message:*mut c_void)->*const c_char;
    fn sd_bus_message_get_member(message:*mut c_void)->*const c_char;
    fn sd_bus_message_get_signature(message:*mut c_void,complete:c_int)->*const c_char;
    fn sd_bus_message_read_basic(message:*mut c_void,kind:c_char,ret:*mut c_void)->c_int;
    fn sd_bus_message_at_end(message:*mut c_void,complete:c_int)->c_int;
    #[cfg(test)] fn sd_bus_message_new_signal(bus:*mut c_void,ret:*mut *mut c_void,path:*const c_char,interface:*const c_char,member:*const c_char)->c_int;
    #[cfg(test)] fn sd_bus_message_set_sender(message:*mut c_void,sender:*const c_char)->c_int;
}
fn valid(code:c_int)->io::Result<c_int>{if code<0{Err(io::Error::from_raw_os_error(-code))}else{Ok(code)}}
fn invalid()->io::Error{io::Error::other("native sleep guard unavailable")}
struct Slot(*mut c_void);
impl Drop for Slot{fn drop(&mut self){unsafe{sd_bus_slot_unref(self.0);}}}
struct Signals{owner:String,events:VecDeque<bool>,lost:bool}
unsafe fn same(value:*const c_char,expected:&str)->bool{
    !value.is_null() && unsafe{CStr::from_ptr(value)}.to_bytes()==expected.as_bytes()
}
unsafe extern "C" fn signal(message:*mut c_void,data:*mut c_void,_:*mut c_void)->c_int {
    if message.is_null()||data.is_null(){return 0;}
    // SAFETY: one worker exclusively owns the bus; userdata is initialized,
    // stable until every matching slot is removed, and callbacks are serial.
    let state=unsafe{&mut *data.cast::<Signals>()};
    let verified=unsafe{
        same(sd_bus_message_get_sender(message),&state.owner)
            &&same(sd_bus_message_get_path(message),PATH)
            &&same(sd_bus_message_get_interface(message),MANAGER)
            &&same(sd_bus_message_get_member(message),"PrepareForSleep")
            &&same(sd_bus_message_get_signature(message,1),"b")
    };
    if !verified{return 0;}
    let mut b:c_int=0;
    if unsafe{sd_bus_message_read_basic(message,b'b' as c_char,(&mut b as *mut c_int).cast())}>0
        &&matches!(b,0|1)&&unsafe{sd_bus_message_at_end(message,1)}>0{
        if state.events.len()==16{state.lost=true;}else{state.events.push_back(b==1);}
    }
    0
}
unsafe extern "C" fn owner_changed(message:*mut c_void,data:*mut c_void,_:*mut c_void)->c_int{
    if !message.is_null() && !data.is_null() && unsafe{
        same(sd_bus_message_get_sender(message),"org.freedesktop.DBus")
        &&same(sd_bus_message_get_path(message),"/org/freedesktop/DBus")
        &&same(sd_bus_message_get_interface(message),"org.freedesktop.DBus")
        &&same(sd_bus_message_get_member(message),"NameOwnerChanged")
    }{
        // The match rule already fixes arg0 to login1. Fail closed on
        // either disappearance or replacement; never reuse an old owner FD.
        unsafe{(*data.cast::<Signals>()).lost=true;}
    }
    0
}
fn subscribe(bus:&Bus,signals:&mut Signals,rule:&str,callback:Handler)->io::Result<Slot>{
    let rule=CString::new(rule).map_err(|_|invalid())?;
    let mut raw=ptr::null_mut();
    valid(unsafe{sd_bus_add_match(bus.raw(),&mut raw,rule.as_ptr(),callback,(signals as *mut Signals).cast())})?;
    if raw.is_null(){return Err(invalid());}
    Ok(Slot(raw))
}
fn preparing(bus:&Bus,owner:&str)->io::Result<bool>{
    let mut m=bus.call(owner,PATH,PROPS,"Get",IO_LIMIT,|m|{m.append_str(MANAGER)?;m.append_str("PreparingForSleep")})?;
    if !m.enter(b'v',"b")?{return Err(invalid());}
    let b=m.read_bool()?;
    if !m.end()?{return Err(invalid());}
    m.exit()?;if !m.end()?{return Err(invalid());}Ok(b)
}
fn delay_limit(bus:&Bus,owner:&str)->Duration{
    let result=(||->io::Result<Duration>{
        let mut m=bus.call(owner,PATH,PROPS,"Get",IO_LIMIT,|m|{m.append_str(MANAGER)?;m.append_str("InhibitDelayMaxUSec")})?;
        if !m.enter(b'v',"t")?{return Err(invalid());}
        let us=m.read_u64()?;if !m.end()?{return Err(invalid());}m.exit()?;if !m.end()?{return Err(invalid());}
        Ok(Duration::from_micros(us).saturating_sub(Duration::from_millis(100)).min(MAX_DELAY))
    })();
    result.unwrap_or(MAX_DELAY)
}
fn inhibit(bus:&Bus,owner:&str)->io::Result<Delay>{
    let mut m=bus.call(owner,PATH,MANAGER,"Inhibit",IO_LIMIT,|m|{
        m.append_str("sleep")?;m.append_str("Veyra")?;m.append_str("Present a secure screen before sleep")?;m.append_str("delay")
    })?;
    let mut fd:c_int=-1;
    if valid(unsafe{sd_bus_message_read_basic(m.raw(),b'h' as c_char,(&mut fd as *mut c_int).cast())})?==0
        ||fd<0||!m.end()?{return Err(invalid());}
    // The received FD belongs to the reply. Duplicate exactly once before
    // dropping the reply, never leak the inhibitor into a child process.
    let own=valid(unsafe{libc::fcntl(fd,libc::F_DUPFD_CLOEXEC,3)})?;
    Ok(Delay::new(unsafe{OwnedFd::from_raw_fd(own)}))
}
fn until(at:Option<Instant>)->c_int{at.map_or(-1,|at|at.saturating_duration_since(Instant::now()).as_millis().max(1).min(i32::MAX as u128) as c_int)}
fn wait(bus:Option<&Bus>,wake:&UnixDatagram,deadline:Option<Instant>)->io::Result<()>{
    let (fd,events)=match bus {Some(b)=>(valid(unsafe{sd_bus_get_fd(b.raw())})?,valid(unsafe{sd_bus_get_events(b.raw())})? as i16),None=>(-1,0)};
    let mut fds=[libc::pollfd{fd:wake.as_raw_fd(),events:libc::POLLIN,revents:0},libc::pollfd{fd,events,revents:0}];
    // SAFETY: two valid pollfd records, deadline converted to finite ms.
    let rc=unsafe{libc::poll(fds.as_mut_ptr(),fds.len() as libc::nfds_t,until(deadline))};
    if rc<0{let e=io::Error::last_os_error();if e.kind()!=io::ErrorKind::Interrupted{return Err(e);}}
    drain(wake);
    if fds.iter().any(|f|f.revents&(libc::POLLERR|libc::POLLHUP|libc::POLLNVAL)!=0){return Err(invalid());}
    Ok(())
}
fn connection(policy:&Policy,shared:&Shared,wake:&UnixDatagram)->io::Result<()>{
    if Policy::load()?.as_ref()!=Some(policy){return Err(invalid());}
    let bus=Bus::open()?;
    let owner=bus.owner(LOGIN)?.ok_or_else(invalid)?;
    if !crate::audio_brightness::active_local_session(&bus){return Err(invalid());}
    let mut signals=Box::new(Signals{owner:owner.clone(),events:VecDeque::with_capacity(16),lost:false});
    // Exact service unique owner and signal identity, plus an independently
    // authenticated D-Bus NameOwnerChanged filter. Slots outlive callbacks.
    let _sleep=subscribe(&bus,&mut signals,&format!("type='signal',sender='{owner}',path='{PATH}',interface='{MANAGER}',member='PrepareForSleep'"),signal)?;
    let _owner=subscribe(&bus,&mut signals,"type='signal',sender='org.freedesktop.DBus',path='/org/freedesktop/DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.login1'",owner_changed)?;
    if bus.owner(LOGIN)?.as_deref()!=Some(owner.as_str()){return Err(invalid());}
    let limit=delay_limit(&bus,&owner);
    let mut delay:Option<Delay>=None;
    let mut in_sleep=false;
    // Catch already-started sleep even if it raced the initial match.
    if preparing(&bus,&owner)? && signals.events.is_empty(){signals.events.push_back(true);}
    let mut retry_at=Instant::now();
    // Signal delivery is primary. After releasing the delay, verify the
    // PreparingForSleep property periodically until the matching false edge.
    // A missing resume signal must never leave the user on permanent black.
    let mut sleep_check:Option<Instant>=None;
    while !shared.stop.load(Ordering::Acquire){
        // Drain a bounded batch; deadlines are checked between batches.
        let mut exhausted=false;
        for _ in 0..64{
            if valid(unsafe{sd_bus_process(bus.raw(),ptr::null_mut())})?==0{exhausted=true;break;}
        }
        if signals.lost{return Err(invalid());}
        while let Some(prep)=signals.events.pop_front(){
            if prep{
                if in_sleep{continue;}
                in_sleep=true;
                let token=shared.publish(Event::Prepare,wake);
                if let Some(lock)=delay.as_mut(){lock.prepare(token,Instant::now(),limit);}
                else{sleep_check=Some(Instant::now()+IO_LIMIT);}
                eprintln!("native sleep prepare inhibitor={}",delay.is_some());
            }else{
                // Always lock on a verified resume, even if a true edge was
                // missed. Never retain an old delay FD across sleep.
                in_sleep=false;delay=None;sleep_check=None;
                shared.publish(Event::Resume,wake);
                retry_at=Instant::now();
                eprintln!("native sleep resumed");
            }
        }
        if let Some(confirmed)=delay.as_ref().and_then(|lock|lock.release(shared.ack.load(Ordering::Acquire),Instant::now())){
            delay=None;sleep_check=Some(Instant::now()+IO_LIMIT);
            eprintln!("native sleep delay released frame_confirmed={confirmed}");
        }
        if in_sleep && delay.is_none() && sleep_check.is_some_and(|at|Instant::now()>=at){
            sleep_check=Some(Instant::now()+IO_LIMIT);
            if !preparing(&bus,&owner)? && signals.events.is_empty(){signals.events.push_back(false);}
            continue;
        }
        if !in_sleep && delay.is_none() && Instant::now()>=retry_at{
            if shared.stop.load(Ordering::Acquire){break;}
            if Policy::load()?.as_ref()!=Some(policy)||bus.owner(LOGIN)?.as_deref()!=Some(owner.as_str()){return Err(invalid());}
            let active=crate::audio_brightness::active_local_session(&bus);
            let prep=preparing(&bus,&owner)?;
            if !signals.lost && signals.events.is_empty(){
                if prep{signals.events.push_back(true);}
                else if active{
                    delay=inhibit(&bus,&owner).ok();
                    if delay.is_some(){eprintln!("native sleep delay armed");}
                }
            }
            retry_at=Instant::now()+RETRY;
            // Handle events queued by sync calls before sleeping in poll.
            continue;
        }
        if !exhausted{continue;}
        let deadline=delay.as_ref().and_then(Delay::deadline)
            .or(sleep_check)
            .or_else(||(!in_sleep&&delay.is_none()).then_some(retry_at));
        wait(Some(&bus),wake,deadline)?;
    }
    Ok(())
}
fn worker(policy:Policy,shared:&Shared,wake:&UnixDatagram){
    while !shared.stop.load(Ordering::Acquire){
        let result=connection(&policy,shared,wake);
        if shared.stop.load(Ordering::Acquire){break;}
        if result.is_err(){
            shared.publish(Event::Unavailable,wake);
            eprintln!("native sleep delay unavailable; resume fallback retained");
        }
        let _=wait(None,wake,Some(Instant::now()+RETRY));
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn only_exact_fresh_frame_releases_delay_or_bounded_timeout(){
        use std::io::Read;
        let(a,mut b)=std::os::unix::net::UnixStream::pair().unwrap();let fd:OwnedFd=a.into();
        let mut delay=Delay::new(fd);
        let start=Instant::now();
        assert_eq!(delay.release(1,start),None);
        delay.prepare(3,start,MAX_DELAY);
        assert_eq!(delay.release(2,start),None);assert_eq!(delay.release(4,start),None);
        assert_eq!(delay.release(3,start),Some(true));
        assert_eq!(delay.release(2,start+MAX_DELAY),Some(false));
        b.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert!(b.read(&mut [0u8;1]).is_err());
        drop(delay);assert_eq!(b.read(&mut [0u8;1]).unwrap(),0);
    }
    #[test]fn exact_typed_signals_reject_untrusted_sender_and_body(){
        let (bus,_peer)=Bus::isolated().unwrap();
        let mut state=Signals{owner:":1.42".into(),events:VecDeque::new(),lost:false};
        let mut emit=|sender:&str,member:&str,extra:bool,prepare:bool|{
            let sender=CString::new(sender).unwrap();let member=CString::new(member).unwrap();
            let mut raw=ptr::null_mut();
            valid(unsafe{sd_bus_message_new_signal(bus.raw(),&mut raw,c"/org/freedesktop/login1".as_ptr(),c"org.freedesktop.login1.Manager".as_ptr(),member.as_ptr())}).unwrap();
            let mut msg=unsafe{crate::network_bus::Message::from_owned(raw).unwrap()};
            valid(unsafe{sd_bus_message_set_sender(msg.raw(),sender.as_ptr())}).unwrap();
            msg.append_bool(prepare).unwrap();if extra{msg.append_bool(true).unwrap();}
            msg.seal_for_test().unwrap();
            unsafe{signal(msg.raw(),(&mut state as *mut Signals).cast(),ptr::null_mut());}
        };
        emit(":1.99","PrepareForSleep",false,true);
        emit(":1.42","Other",false,true);
        emit(":1.42","PrepareForSleep",true,true);
        emit(":1.42","PrepareForSleep",false,true);
        emit(":1.42","PrepareForSleep",false,false);
        assert_eq!(state.events.into_iter().collect::<Vec<_>>(),vec![true,false]);
    }
    #[test]fn developer_executable_cannot_start_real_inhibitor(){
        let policy=Policy{user:"fixture".into(),password:true,live:false};
        assert!(Guard::start(policy).is_err());
    }
    #[test]fn event_snapshot_monotonic_and_distinct_ack(){
        let (a,b)=UnixDatagram::pair().unwrap();a.set_nonblocking(true).unwrap();b.set_nonblocking(true).unwrap();
        let shared=Shared::default();assert_eq!(shared.observed(),None);
        let first=shared.publish(Event::Prepare,&a);assert_eq!(shared.observed(),Some((first,Event::Prepare)));
        let resume=shared.publish(Event::Resume,&a);assert!(resume>first);assert_eq!(shared.observed(),Some((resume,Event::Resume)));
        let next=shared.publish(Event::Prepare,&a);assert!(next>resume);drain(&b);
        assert_eq!(shared.observed(),Some((next,Event::Prepare)));assert_eq!(shared.ack.load(Ordering::Acquire),0);
    }
}
