//! Client for the root-owned, Live-only offline installation socket.
//! Never opens block devices, sudo or shell. Nested mode remains rehearsal.
use std::{io::{self,BufRead,BufReader,Write},os::unix::net::UnixStream,time::Duration};
use veyra_installer::{Choices,image::{Phase,Receipt}};
const SOCKET:&str="/run/veyra-install/worker.sock";

#[derive(Clone)]
pub struct Candidate {
    pub name:String,
    pub bytes:u64,
    token:String,
}
impl Candidate {
    pub fn discover()->Option<Self>{
        let mut stream=UnixStream::connect(SOCKET).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        stream.write_all(b"LIST\n").ok()?;
        let mut line=String::new();
        BufReader::new(stream).read_line(&mut line).ok()?;
        let parts:Vec<_>=line.split_whitespace().collect();
        if parts.len()!=4 || parts[0]!="DISK" || parts[1].len()>24 ||
           !parts[1].bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()) ||
           parts[3].len()!=64 || !parts[3].bytes().all(|b|b.is_ascii_hexdigit()) {return None;}
        let bytes=parts[2].parse().ok()?;
        if bytes<veyra_installer::MIN_DISK{return None;}
        Some(Self{name:parts[1].into(),bytes,token:parts[3].into()})
    }
    pub fn label(&self)->String {format!("{} · {:.1} GiB",self.name,self.bytes as f64/veyra_installer::GIB as f64)}
    pub fn install(&self,c:&Choices,password:&[u8],mut phase:impl FnMut(Phase))->io::Result<Receipt>{
        if !c.confirmed || c.disk!=Some(veyra_installer::Disk::Physical) || !c.valid_keyboards()
            || !veyra_installer::valid_username(&c.username) || !veyra_installer::valid_hostname(&c.hostname)
            || password.len()>256 {return Err(io::Error::other("Invalid installation plan"));}
        let mut stream=UnixStream::connect(SOCKET)?;
        write!(&mut stream,"INSTALL {} {} {} {} {} {} {}\n",self.token,c.username,c.hostname,
            c.language.locale(),c.zone.name(),c.keyboard_list(),password.len())?;
        stream.write_all(password)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut reader=BufReader::new(stream);
        loop {
            let mut line=String::new();
            if reader.read_line(&mut line)?==0{return Err(io::Error::other("Offline worker disconnected"));}
            match line.trim_end(){
                "PARTITION"=>phase(Phase::Partition),
                "FILESYSTEMS"=>phase(Phase::Filesystems),
                "FIXTURE"=>phase(Phase::Fixture),
                "VERIFY"=>phase(Phase::Verify),
                "DONE"=>return Ok(Receipt{gpt:true,efi:true,ext4:true,fixture:false,logical_bytes:self.bytes,allocated_bytes:0}),
                s if s.starts_with("ERROR ")=>return Err(io::Error::other(s[6..].to_owned())),
                _=>return Err(io::Error::other("Unexpected offline installer response")),
            }
        }
    }
}
