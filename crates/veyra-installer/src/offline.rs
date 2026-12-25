//! Client for the root-owned, Live-only offline installation socket.
//! Never opens block devices, sudo or shell. Nested mode remains rehearsal.
use std::{io::{self,BufRead,BufReader,Read,Write},os::fd::AsRawFd,os::unix::net::UnixStream,path::Path,time::Duration};
use veyra_installer::{Choices,image::{Phase,Receipt}};
const SOCKET:&str="/run/veyra-install/worker.sock";
pub const MAX_DISKS:usize=64;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct InstallFailure { pub message:String, pub possibly_changed:bool }
impl InstallFailure {
    pub fn safe(message:impl ToString)->Self{Self{message:message.to_string(),possibly_changed:false}}
    pub fn unknown(message:impl ToString)->Self{Self{message:message.to_string(),possibly_changed:true}}
    fn from_response(line:&str,saw_write:bool)->Self{
        if !saw_write && let Some(msg)=line.strip_prefix("ERROR SAFE "){return Self::safe(msg);}
        Self::unknown(line.trim_start_matches("ERROR ").trim_start_matches("CHANGED ").trim_start_matches("SAFE "))
    }
}
impl From<io::Error> for InstallFailure {fn from(error:io::Error)->Self{Self::unknown(error)}}


pub fn live_context()->bool {
    Path::new("/opt/veyra/LIVE-PREVIEW.txt").is_file()
        && std::fs::read_to_string("/proc/cmdline").is_ok_and(|s|s.split_whitespace().any(|x|x=="archisobasedir=veyra"))
}
/// Only the root-installed Live installer after a successful receipt may
/// ask logind for an actual reboot. Noninteractive; inhibitors stay honored.
pub fn restart_after_install()->io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if !live_context() || std::fs::read_link("/proc/self/exe")?!=Path::new("/opt/veyra/bin/veyra-installer") || unsafe{libc::geteuid()}!=1000 {return Err(io::Error::other("Restart unavailable outside Veyra Live"));}
    let meta=std::fs::symlink_metadata("/opt/veyra/bin/veyra-installer")?;
    if !meta.is_file()||meta.uid()!=0||meta.mode()&0o022!=0{return Err(io::Error::other("Untrusted installer"));}
    let status=std::process::Command::new("/usr/bin/busctl").env_clear().env("LC_ALL","C")
      .args(["--system","--no-pager","--allow-interactive-authorization=no","--timeout=5s","call","org.freedesktop.login1","/org/freedesktop/login1","org.freedesktop.login1.Manager","Reboot","b","false"])
      .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status()?;
    if status.success(){Ok(())}else{Err(io::Error::other("Restart request refused"))}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Network { Connected, Offline, NoAdapter, Unavailable }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Readiness { pub worker:bool,pub network:Network,pub audio:bool }
fn parse_network(text:&str)->Network {
    let mut present=false;
    for line in text.lines(){
        let Some((kind,state))=line.split_once(':')else{continue;};
        if matches!(kind,"wifi"|"ethernet"|"wwan") {present=true;if state=="connected"{return Network::Connected;}}
    }
    if present {Network::Offline}else{Network::NoAdapter}
}
fn worker_ready()->io::Result<()> {
    let mut stream=connect()?;stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"READY5\n")?;
    let reply=bounded_line(&mut BufReader::new(stream))?;
    if reply.trim_end()=="READY"{Ok(())}else{Err(io::Error::other("Live installer service unavailable"))}
}
pub fn readiness()->Readiness {
    // No actual Live marker means never query a development host device.
    if !live_context(){return Readiness{worker:false,network:Network::Unavailable,audio:false};}
    let mut worker=false;
    for _ in 0..4{if worker_ready().is_ok(){worker=true;break;}std::thread::sleep(Duration::from_millis(250));}
    let network=std::process::Command::new("/usr/bin/timeout").args(["2","/usr/bin/nmcli","-t","--escape","no","-f","TYPE,STATE","device","status"])
        .env_clear().env("LC_ALL","C").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()
        .filter(|o|o.status.success()&&o.stdout.len()<=16384).and_then(|o|String::from_utf8(o.stdout).ok()).map_or(Network::Unavailable,|s|parse_network(&s));
    let audio=std::process::Command::new("/usr/bin/timeout").args(["1","/usr/bin/wpctl","get-volume","@DEFAULT_AUDIO_SINK@"])
        .env("LC_ALL","C").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s|s.success());
    Readiness{worker,network,audio}
}

fn connect()->io::Result<UnixStream>{
    let stream=UnixStream::connect(SOCKET)?;
    let mut cred:libc::ucred=unsafe{std::mem::zeroed()};
    let mut len=std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc=unsafe{libc::getsockopt(stream.as_raw_fd(),libc::SOL_SOCKET,libc::SO_PEERCRED,(&mut cred as *mut libc::ucred).cast(),&mut len)};
    if rc!=0 || len as usize!=std::mem::size_of::<libc::ucred>() || cred.uid!=0 {return Err(io::Error::other("Untrusted installer worker"));}
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(stream)
}
fn bounded_line(reader:&mut impl BufRead)->io::Result<String>{
    let mut line=String::new();
    (&mut *reader).take(1024).read_line(&mut line)?;
    if !line.ends_with('\n'){return Err(io::Error::other("Incomplete installer response"));}
    Ok(line)
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Candidate {
    pub name:String,
    pub bytes:u64,
    pub partitions:u16,
    pub model:String,
    pub status:String,
    token:Option<String>,
}
impl Candidate {
    pub fn eligible(&self)->bool{self.token.is_some()}
    pub(crate) fn parse(line:&str)->io::Result<Self>{
        let bad=||io::Error::other("Invalid disk inventory response");
        let parts:Vec<_>=line.split_whitespace().collect();
        if parts.len()!=7 || parts[0]!="DISK" || parts[1].len()>24 || parts[1].is_empty() ||
           !parts[1].bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()) ||
           !matches!(parts[4],"ready"|"usb"|"active"|"size"|"identity"|"unsupported"|"signature"|"protected") {return Err(bad());}
        let bytes:u64=parts[2].parse().map_err(|_|bad())?;
        let partitions:u16=parts[3].parse().map_err(|_|bad())?;
        if partitions>256 || parts[5].len()>480 || parts[5].is_empty() || parts[5].len()%2!=0 || !parts[5].is_ascii(){return Err(bad());}
        let model_bytes=(0..parts[5].len()).step_by(2).map(|i|u8::from_str_radix(&parts[5][i..i+2],16)).collect::<Result<Vec<_>,_>>().map_err(|_|bad())?;
        let model=String::from_utf8(model_bytes).map_err(|_|bad())?;
        if model.chars().count()>60 || model.chars().any(char::is_control){return Err(bad());}
        let token=if parts[4]=="ready" {
            if bytes<veyra_installer::MIN_DISK || parts[6].len()!=64 || !parts[6].bytes().all(|b|b.is_ascii_hexdigit()){return Err(bad());}
            Some(parts[6].into())
        }else{if parts[6]!="-"{return Err(bad());}None};
        Ok(Self{name:parts[1].into(),bytes,partitions,model,status:parts[4].into(),token})
    }
    pub fn discover()->io::Result<Vec<Self>>{
        let mut stream=connect()?;
        stream.set_read_timeout(Some(Duration::from_secs(45)))?;
        stream.write_all(b"LIST2\n")?;
        let mut reader=BufReader::new(stream);
        let mut disks:Vec<Self>=Vec::new();
        loop {
            let line=bounded_line(&mut reader)?;
            if line.trim_end()=="END" {return Ok(disks);}
            if line.starts_with("ERROR ") || disks.len()>=MAX_DISKS{return Err(io::Error::other("Disk inventory unavailable"));}
            let disk=Self::parse(&line)?;
            if disks.iter().any(|d|d.name==disk.name || (disk.token.is_some() && d.token==disk.token)){return Err(io::Error::other("Duplicate disk identity"));}
            disks.push(disk);
        }
    }
    pub fn label(&self)->String {format!("{} · {:.1} GiB",self.name,self.bytes as f64/veyra_installer::GIB as f64)}
    pub fn preflight(&self,c:&Choices)->io::Result<String> {
        if !self.eligible() || !c.valid_keyboards() || !veyra_installer::valid_username(&c.username)||!veyra_installer::valid_hostname(&c.hostname){return Err(io::Error::other("Invalid installation plan"));}
        let mut stream=connect()?;
        stream.set_read_timeout(Some(Duration::from_secs(650)))?;
        writeln!(&mut stream,"CHECK4 {} {} {} {} {} {} {}",self.token.as_deref().ok_or_else(||io::Error::other("No reviewed disk"))?,c.username,c.hostname,c.language.locale(),c.zone.name(),c.keyboard_list(),c.login_keyboard().id())?;
        let line=bounded_line(&mut BufReader::new(stream))?;
        if let Some(encoded)=line.trim_end().strip_prefix("CHECK_OK ") {
            if encoded.is_empty()||encoded.len()>512||encoded.len()%2!=0||!encoded.is_ascii(){return Err(io::Error::other("Invalid preflight details"));}
            let bytes=(0..encoded.len()).step_by(2).map(|i|u8::from_str_radix(&encoded[i..i+2],16)).collect::<Result<Vec<_>,_>>().map_err(|_|io::Error::other("Invalid preflight details"))?;
            let detail=String::from_utf8(bytes).map_err(|_|io::Error::other("Invalid preflight details"))?;
            if detail.chars().any(char::is_control){return Err(io::Error::other("Invalid preflight details"));}
            Ok(detail)
        } else {Err(io::Error::other(line.trim_end().trim_start_matches("ERROR SAFE ").to_owned()))}
    }
    pub fn install(&self,c:&Choices,password:&[u8],mut phase:impl FnMut(Phase),mut boot_status:impl FnMut(bool))->Result<Receipt,InstallFailure>{
        if !self.eligible() || !c.confirmed || c.disk!=Some(veyra_installer::Disk::Physical) || !c.valid_keyboards()
            || !veyra_installer::valid_username(&c.username) || !veyra_installer::valid_hostname(&c.hostname)
            || password.len()>256 {return Err(InstallFailure::safe("Invalid installation plan"));}
        let mut stream=connect().map_err(InstallFailure::safe)?;
        stream.set_read_timeout(Some(Duration::from_secs(1900))).map_err(InstallFailure::safe)?;
        write!(&mut stream,"ERASE_INSTALL {} CONFIRM_ALL_DATA {} {} {} {} {} {} {}\n",self.token.as_deref().ok_or_else(||InstallFailure::safe("No reviewed disk"))?,c.username,c.hostname,
            c.language.locale(),c.zone.name(),c.keyboard_list(),c.login_keyboard().id(),password.len())?;
        stream.write_all(password)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut reader=BufReader::new(stream);
        let mut saw_write=false;let mut verified=false;
        loop {
            let line=bounded_line(&mut reader)?;
            match line.trim_end(){
                "PREFLIGHT"=>phase(Phase::Preflight),
                "PARTITION"=>phase(Phase::Partition),
                "WRITE_BEGIN"=>saw_write=true,
                "FILESYSTEMS"=>phase(Phase::Filesystems),
                "COPY"=>phase(Phase::Copy),
                "CONFIGURE"=>phase(Phase::Configure),
                "VERIFY"=>{verified=true;phase(Phase::Verify)},
                "EFI_ENTRY" if verified=>boot_status(true),
                "EFI_FALLBACK" if verified=>boot_status(false),
                "DONE" if saw_write&&verified=>return Ok(Receipt{gpt:true,efi:true,ext4:true,fixture:false,logical_bytes:self.bytes,allocated_bytes:0}),
                s if s.starts_with("ERROR ")=>return Err(InstallFailure::from_response(s,saw_write)),
                _=>return Err(InstallFailure::unknown("Unexpected offline installer response")),
            }
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_readiness_distinguishes_offline_from_no_adapter(){assert_eq!(parse_network("wifi:disconnected\nloopback:connected (externally)"),Network::Offline);assert_eq!(parse_network("ethernet:connected"),Network::Connected);assert_eq!(parse_network("loopback:connected"),Network::NoAdapter);}
    #[test]
    fn error_reports_never_claim_safety_after_boundary_or_disconnect(){
        assert!(!InstallFailure::from_response("ERROR SAFE changed selection",false).possibly_changed);
        assert!(InstallFailure::from_response("ERROR CHANGED filesystem error",false).possibly_changed);
        assert!(InstallFailure::from_response("ERROR SAFE contradictory",true).possibly_changed);
        assert!(InstallFailure::from_response("ERROR legacy unknown",false).possibly_changed);
        assert!(InstallFailure::from(io::Error::other("closed socket")).possibly_changed);
    }
    #[test]
    fn inventory_protected_and_existing_disks() {
        let ready=Candidate::parse(&format!("DISK nvme0n1 25769803776 3 ready 535344 {}", "a".repeat(64))).unwrap();
        assert!(ready.eligible());assert_eq!(ready.partitions,3);assert_eq!(ready.model,"SSD");
        let usb=Candidate::parse("DISK sda 8039464960 2 usb 555342 -").unwrap();
        assert!(!usb.eligible());assert_eq!(usb.model,"USB");
        assert!(Candidate::parse(&format!("DISK sda 25769803776 2 usb 555342 {}", "a".repeat(64))).is_err());
        assert!(Candidate::parse("DISK sda 8039464960 0 ready 555342 -").is_err());
        assert!(Candidate::parse("DISK sda 8039464960 0 protected 00 -").is_err());
        assert!(Candidate::parse("DISK ../../sda 8039464960 0 protected 55 -").is_err());
    }
}
