//! Bounded private display catalog and configuration trial messages.
//! IDs identify only modes advertised by the owning compositor, not DRM paths.
pub const MAX_HEADS:usize=8;
pub const MAX_MODES:usize=64;
pub const MAX_LABEL:usize=64;
/// Maximum absolute logical endpoint in an explicit desktop arrangement.
pub const MAX_LAYOUT_COORD:i32=32768;
pub const TRIAL_SECONDS:u8=15;
pub const SCALES:[u16;5]=[100,125,150,175,200];

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DisplayMode {pub id:u32,pub width:u16,pub height:u16,pub refresh_mhz:u32,pub preferred:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DisplayHead {pub id:u32,pub label:String,pub primary:bool,pub active:bool,pub modes:Vec<DisplayMode>,pub current:Option<u32>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayConfig {pub output:u32,pub mode:u32,pub scale_percent:u16}
impl DisplayConfig{pub fn valid(self)->bool{self.output!=0&&self.mode!=0&&SCALES.contains(&self.scale_percent)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayPlacement {pub config:DisplayConfig,pub x:i32,pub y:i32}

/// Explicit per-head arrangement. Positions are logical pixels relative to
/// the selected primary; array slots are preserved exactly on the wire.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayLayout {
    pub primary:u32,
    pub extended:bool,
    pub placements:[Option<DisplayPlacement>;MAX_HEADS],
}
impl DisplayLayout {
    pub fn entries(&self)->impl Iterator<Item=DisplayPlacement>+'_ {
        self.placements.iter().copied().flatten()
    }
    pub fn get(&self,id:u32)->Option<DisplayPlacement>{
        self.entries().find(|p|p.config.output==id)
    }
    /// Structural validation, before consulting the authenticated catalog.
    /// Mode-dependent rectangle validation is performed by that catalog.
    pub fn valid(&self)->bool{
        if self.primary==0{return false;}
        let mut ids=std::collections::BTreeSet::new();
        for p in self.entries(){
            if !p.config.valid()||!ids.insert(p.config.output)
                ||!(-MAX_LAYOUT_COORD..=MAX_LAYOUT_COORD).contains(&p.x)
                ||!(-MAX_LAYOUT_COORD..=MAX_LAYOUT_COORD).contains(&p.y)
                ||((!self.extended||p.config.output==self.primary)&&(p.x!=0||p.y!=0)){
                return false;
            }
        }
        ids.contains(&self.primary)&&(!self.extended||ids.len()>=2)
    }
}

#[derive(Clone,Copy)]
struct LogicalRect {left:i64,top:i64,right:i64,bottom:i64}
impl LogicalRect {
    fn overlaps(self,other:Self)->bool{
        self.left<other.right&&other.left<self.right
            &&self.top<other.bottom&&other.top<self.bottom
    }
    fn shares_edge(self,other:Self)->bool{
        let l=self.left.max(other.left);let r=self.right.min(other.right);
        let t=self.top.max(other.top);let b=self.bottom.min(other.bottom);
        (l==r&&t<b)||(t==b&&l<r)
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DisplayCatalog {
    pub topology:u64,pub heads:Vec<DisplayHead>,pub current:Option<DisplayConfig>,
    pub writable:bool,pub extended:bool,pub layout:Option<DisplayLayout>,
}
impl DisplayCatalog {
    fn active_mode(&self,config:DisplayConfig)->Option<&DisplayMode>{
        if !config.valid(){return None;}
        self.heads.iter().find(|h|h.id==config.output&&h.active)?.modes.iter().find(|m|
            m.id==config.mode&&m.refresh_mhz>0
                &&u32::from(m.width)*100>=640*u32::from(config.scale_percent)
                &&u32::from(m.height)*100>=480*u32::from(config.scale_percent))
    }
    pub fn accepts(&self,config:DisplayConfig)->bool{
        self.writable&&self.heads.iter().any(|h|h.id==config.output&&h.primary&&h.active)
            &&self.active_mode(config).is_some()
    }
    /// A new arrangement may select another primary and mode/scale per head,
    /// but cannot address disconnected, inactive, missing or unknown heads.
    /// Legacy catalogs never confer authorization for full arrangements.
    pub fn accepts_layout(&self,layout:DisplayLayout)->bool{
        self.writable&&self.layout.is_some()&&self.valid()&&self.layout_matches_heads(layout)
    }
    fn layout_matches_heads(&self,layout:DisplayLayout)->bool{
        if !layout.valid(){return false;}
        if layout.entries().count()!=self.heads.iter().filter(|h|h.active).count(){return false;}
        if self.heads.iter().filter(|h|h.active).any(|h|layout.get(h.id).is_none()){return false;}
        let mut rects=Vec::with_capacity(MAX_HEADS);
        for p in layout.entries(){
            let Some(m)=self.active_mode(p.config)else{return false;};
            let scale=i64::from(p.config.scale_percent);
            let logical=|v:u16|(i64::from(v)*100+scale/2)/scale;
            let r=LogicalRect{left:i64::from(p.x),top:i64::from(p.y),
                right:i64::from(p.x)+logical(m.width),bottom:i64::from(p.y)+logical(m.height)};
            if r.right>i64::from(MAX_LAYOUT_COORD)||r.bottom>i64::from(MAX_LAYOUT_COORD){return false;}
            if layout.extended&&rects.iter().any(|old|r.overlaps(*old)){return false;}
            rects.push(r);
        }
        if !layout.extended{return true;}
        // Require a connected union of actual heads. Touching corners are
        // not navigable edges and isolated islands cannot receive relative
        // pointer motion. At most MAX_HEADS passes over a fixed small set.
        let mut reached=[false;MAX_HEADS];reached[0]=true;
        for _ in 0..rects.len(){
            let mut changed=false;
            for a in 0..rects.len(){
                if !reached[a]{continue;}
                for b in 0..rects.len(){
                    if !reached[b]&&rects[a].shares_edge(rects[b]){
                        reached[b]=true;changed=true;
                    }
                }
            }
            if !changed{break;}
        }
        reached[..rects.len()].iter().all(|r|*r)
    }
    pub fn valid(&self)->bool{
        if self.topology==0||self.heads.is_empty()||self.heads.len()>MAX_HEADS{return false;}
        let mut ids=std::collections::BTreeSet::new();
        let mut primary=0;
        for h in &self.heads{
            if h.id==0||!ids.insert(h.id)||h.label.is_empty()||h.label.len()>MAX_LABEL||h.label.chars().any(char::is_control)||h.modes.len()>MAX_MODES{return false;}
            if h.primary{primary+=1;}
            let mut modes=std::collections::BTreeSet::new();
            for m in &h.modes {
                if m.id==0||!modes.insert(m.id)||m.width==0||m.height==0||m.refresh_mhz>1_000_000{return false;}
            }
            if h.current.is_some_and(|id|!h.active||!modes.contains(&id)){return false;}
        }
        if primary>1{return false;}
        // Extended is authoritative only for independent, active scanouts
        // with current modes. Connected-but-unobserved inventory is not a layout.
        if self.extended && (self.current.is_none() || self.heads.iter().filter(|h|h.active&&h.current.is_some()).count()<2) {return false;}
        if let Some(c)=self.current {
            if !c.valid()||!self.heads.iter().any(|h|h.primary&&h.active&&h.id==c.output&&h.current==Some(c.mode)){return false;}
        }else if self.writable{return false;}
        if self.writable&&!self.current.is_some_and(|c|self.accepts(c)){return false;}
        if let Some(layout)=self.layout{
            if layout.extended!=self.extended||!self.layout_matches_heads(layout)
                ||self.current!=layout.get(layout.primary).map(|p|p.config)
                ||self.heads.iter().any(|h|h.primary!=(h.id==layout.primary))
                ||layout.entries().any(|p|!self.heads.iter().any(|h|
                    h.id==p.config.output&&h.active&&h.current==Some(p.config.mode))){
                return false;
            }
        }
        true
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayTrial {pub token:u64,pub seconds:u8}
#[derive(Clone,Copy,Default,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum DisplayStatus {Idle=0,Applied=1,Confirmed=2,Reverted=3,Failed=4,#[default]Unavailable=5}
#[derive(Clone,Default,Debug,PartialEq,Eq)]
pub struct DisplayState {pub catalog:Option<DisplayCatalog>,pub trial:Option<DisplayTrial>,pub status:DisplayStatus}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum DisplayRequest {Apply{topology:u64,config:DisplayConfig},Keep{token:u64},Revert{token:u64},ApplyLayout{topology:u64,layout:DisplayLayout}}

fn u16w(b:&mut Vec<u8>,n:u16){b.extend_from_slice(&n.to_le_bytes())}
fn u32w(b:&mut Vec<u8>,n:u32){b.extend_from_slice(&n.to_le_bytes())}
fn i32w(b:&mut Vec<u8>,n:i32){b.extend_from_slice(&n.to_le_bytes())}
fn u64w(b:&mut Vec<u8>,n:u64){b.extend_from_slice(&n.to_le_bytes())}
fn write_config(b:&mut Vec<u8>,c:DisplayConfig){u32w(b,c.output);u32w(b,c.mode);u16w(b,c.scale_percent)}
fn write_layout(b:&mut Vec<u8>,layout:DisplayLayout){
    u32w(b,layout.primary);b.push(u8::from(layout.extended));
    // Exactly MAX_HEADS=8 bounded slots on this protocol version.
    let mask=layout.placements.iter().enumerate().fold(0u8,|acc,(i,p)|acc|if p.is_some(){1<<i}else{0});
    b.push(mask);
    for p in layout.entries(){write_config(b,p.config);i32w(b,p.x);i32w(b,p.y);}
}
struct Cursor<'a>{b:&'a[u8],at:usize}
impl<'a> Cursor<'a>{
    fn new(b:&'a[u8])->Self{Self{b,at:0}}
    fn take(&mut self,n:usize)->Option<&'a[u8]>{let end=self.at.checked_add(n)?;let s=self.b.get(self.at..end)?;self.at=end;Some(s)}
    fn u8(&mut self)->Option<u8>{Some(*self.take(1)?.first()?)}
    fn boolean(&mut self)->Option<bool>{match self.u8()?{0=>Some(false),1=>Some(true),_=>None}}
    fn u16(&mut self)->Option<u16>{Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))}
    fn u32(&mut self)->Option<u32>{Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))}
    fn i32(&mut self)->Option<i32>{Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))}
    fn u64(&mut self)->Option<u64>{Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))}
    fn config(&mut self)->Option<DisplayConfig>{let c=DisplayConfig{output:self.u32()?,mode:self.u32()?,scale_percent:self.u16()?};c.valid().then_some(c)}
    fn layout(&mut self)->Option<DisplayLayout>{
        let primary=self.u32()?;let extended=self.boolean()?;let mask=self.u8()?;
        let mut placements=[None;MAX_HEADS];
        for (i,slot) in placements.iter_mut().enumerate(){
            if mask&(1<<i)!=0{
                *slot=Some(DisplayPlacement{config:self.config()?,x:self.i32()?,y:self.i32()?});
            }
        }
        let layout=DisplayLayout{primary,extended,placements};
        layout.valid().then_some(layout)
    }
    fn done(&self)->bool{self.at==self.b.len()}
}
impl DisplayRequest{
    pub(crate) fn encode(self)->Vec<u8>{
        let mut b=vec![];
        match self{
            Self::Apply{topology,config}=>{b.push(1);u64w(&mut b,topology);write_config(&mut b,config);}
            Self::Keep{token}=>{b.push(2);u64w(&mut b,token);}
            Self::Revert{token}=>{b.push(3);u64w(&mut b,token);}
            Self::ApplyLayout{topology,layout}=>{b.push(4);u64w(&mut b,topology);write_layout(&mut b,layout);}
        } b
    }
    pub(crate) fn decode(b:&[u8])->Option<Self>{
        let mut r=Cursor::new(b);
        let action=match r.u8()?{
            1=>{let topology=r.u64()?;if topology==0{return None;}Self::Apply{topology,config:r.config()?}},
            k@(2|3)=>{let token=r.u64()?;if token==0{return None;}if k==2{Self::Keep{token}}else{Self::Revert{token}}},
            4=>{let topology=r.u64()?;if topology==0{return None;}Self::ApplyLayout{topology,layout:r.layout()?}},
            _=>return None
        };r.done().then_some(action)
    }
}
impl DisplayState{
    fn valid(&self)->bool{
        if self.catalog.as_ref().is_some_and(|c|!c.valid()){return false;}
        match self.trial {
            Some(t)=>self.status==DisplayStatus::Applied&&t.token!=0&&(1..=TRIAL_SECONDS).contains(&t.seconds)&&self.catalog.as_ref().is_some_and(|c|c.writable),
            None=>self.status!=DisplayStatus::Applied
        }
    }
    pub(crate) fn encode(&self)->Option<Vec<u8>>{
        if !self.valid(){return None;}
        let mut b=vec![self.status as u8,u8::from(self.trial.is_some())];
        if let Some(t)=self.trial{u64w(&mut b,t.token);b.push(t.seconds);}
        b.push(u8::from(self.catalog.is_some()));
        if let Some(c)=&self.catalog{
            u64w(&mut b,c.topology);b.push(u8::from(c.writable));b.push(u8::from(c.extended));b.push(u8::from(c.current.is_some()));
            if let Some(c)=c.current{write_config(&mut b,c);}
            b.push(u8::from(c.layout.is_some()));
            if let Some(layout)=c.layout{write_layout(&mut b,layout);}
            b.push(u8::try_from(c.heads.len()).ok()?);
            for h in &c.heads {
                u32w(&mut b,h.id);b.push(u8::try_from(h.label.len()).ok()?);b.extend_from_slice(h.label.as_bytes());
                b.push(u8::from(h.primary));b.push(u8::from(h.active));u32w(&mut b,h.current.unwrap_or(0));
                b.push(u8::try_from(h.modes.len()).ok()?);
                for m in &h.modes{u32w(&mut b,m.id);u16w(&mut b,m.width);u16w(&mut b,m.height);u32w(&mut b,m.refresh_mhz);b.push(u8::from(m.preferred));}
            }
        }
        Some(b)
    }
    pub(crate) fn decode(b:&[u8])->Option<Self>{
        let mut r=Cursor::new(b);
        let status=match r.u8()?{0=>DisplayStatus::Idle,1=>DisplayStatus::Applied,2=>DisplayStatus::Confirmed,3=>DisplayStatus::Reverted,4=>DisplayStatus::Failed,5=>DisplayStatus::Unavailable,_=>return None};
        let trial=if r.boolean()?{Some(DisplayTrial{token:r.u64()?,seconds:r.u8()?})}else{None};
        let catalog=if r.boolean()?{
            let topology=r.u64()?;let writable=r.boolean()?;let extended=r.boolean()?;
            let current=if r.boolean()?{Some(r.config()?)}else{None};
            let layout=if r.boolean()?{Some(r.layout()?)}else{None};
            let n=usize::from(r.u8()?);if n==0||n>MAX_HEADS{return None;}
            let mut heads=Vec::with_capacity(n);
            for _ in 0..n{
                let id=r.u32()?;let len=usize::from(r.u8()?);if len==0||len>MAX_LABEL{return None;}
                let label=std::str::from_utf8(r.take(len)?).ok()?.to_owned();
                let primary=r.boolean()?;let active=r.boolean()?;let selected=r.u32()?;let current=(selected!=0).then_some(selected);
                let count=usize::from(r.u8()?);if count>MAX_MODES{return None;}
                let mut modes=Vec::with_capacity(count);
                for _ in 0..count{modes.push(DisplayMode{id:r.u32()?,width:r.u16()?,height:r.u16()?,refresh_mhz:r.u32()?,preferred:r.boolean()?});}
                heads.push(DisplayHead{id,label,primary,active,modes,current});
            }
            Some(DisplayCatalog{topology,heads,current,writable,extended,layout})
        }else{None};
        let state=Self{catalog,trial,status};(r.done()&&state.valid()).then_some(state)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn example()->DisplayCatalog{
        DisplayCatalog{topology:3,heads:vec![DisplayHead{id:1,label:"eDP-1".into(),primary:true,active:true,modes:vec![DisplayMode{id:2,width:1920,height:1080,refresh_mhz:60000,preferred:true},DisplayMode{id:3,width:1280,height:720,refresh_mhz:59940,preferred:false}],current:Some(2)},DisplayHead{id:4,label:"HDMI-A-1".into(),primary:false,active:true,modes:vec![DisplayMode{id:5,width:2560,height:1440,refresh_mhz:60000,preferred:true}],current:Some(5)}],current:Some(DisplayConfig{output:1,mode:2,scale_percent:100}),writable:true,extended:false,layout:None}
    }
    #[test]fn display_roundtrip_and_exact_primary_authority(){
        let c=example();assert!(c.valid());assert!(c.accepts(DisplayConfig{output:1,mode:3,scale_percent:150}));
        assert!(!c.accepts(DisplayConfig{output:4,mode:5,scale_percent:100}));
        assert!(!c.accepts(DisplayConfig{output:1,mode:5,scale_percent:100}));
        assert!(!c.accepts(DisplayConfig{output:1,mode:3,scale_percent:200}));
        let s=DisplayState{catalog:Some(c),trial:Some(DisplayTrial{token:8,seconds:15}),status:DisplayStatus::Applied};
        let wire=s.encode().unwrap();assert_eq!(DisplayState::decode(&wire),Some(s));
        for i in 0..wire.len(){assert!(DisplayState::decode(&wire[..i]).is_none());}
    }
    #[test]fn extended_is_authoritative_and_wire_roundtrips(){
        let mut c=example();c.extended=true;assert!(c.valid());
        let state=DisplayState{catalog:Some(c.clone()),trial:None,status:DisplayStatus::Idle};
        let wire=state.encode().unwrap();assert_eq!(DisplayState::decode(&wire),Some(state));
        c.heads[1].current=None;assert!(!c.valid());
        c.heads[1].active=false;assert!(!c.valid());
        c.current=None;c.writable=false;assert!(!c.valid());
    }
    fn placement(output:u32,mode:u32,scale_percent:u16,x:i32,y:i32)->DisplayPlacement{
        DisplayPlacement{config:DisplayConfig{output,mode,scale_percent},x,y}
    }
    fn layout(primary:u32,extended:bool,entries:&[DisplayPlacement])->DisplayLayout{
        let mut placements=[None;MAX_HEADS];
        for (slot,p) in placements.iter_mut().zip(entries){*slot=Some(*p);}
        DisplayLayout{primary,extended,placements}
    }
    fn full_catalog()->DisplayCatalog{
        let mut c=example();
        c.layout=Some(layout(1,false,&[placement(1,2,100,0,0),placement(4,5,100,0,0)]));
        assert!(c.valid());c
    }
    #[test]fn full_layout_mode_scale_primary_and_wire_roundtrip(){
        let c=full_catalog();
        let change=layout(4,true,&[placement(1,3,150,-853,0),placement(4,5,125,0,0)]);
        assert!(c.accepts_layout(change));
        assert_eq!(change.get(1),Some(placement(1,3,150,-853,0)));
        assert_eq!(change.entries().count(),2);
        let mut sparse=change;
        sparse.placements[7]=sparse.placements[0].take();
        assert!(c.accepts_layout(sparse));
        let request=DisplayRequest::ApplyLayout{topology:c.topology,layout:sparse};
        let bytes=request.encode();
        assert_eq!(DisplayRequest::decode(&bytes),Some(request));
        for i in 0..bytes.len(){assert!(DisplayRequest::decode(&bytes[..i]).is_none());}
        let mut trailing=bytes.clone();trailing.push(0);assert!(DisplayRequest::decode(&trailing).is_none());
        let mut bad_bool=bytes;bad_bool[13]=2;assert!(DisplayRequest::decode(&bad_bool).is_none());
        let mut next=c.clone();
        next.extended=true;next.layout=Some(change);next.current=Some(change.get(4).unwrap().config);
        next.heads[0].primary=false;next.heads[0].current=Some(3);
        next.heads[1].primary=true;assert!(next.valid());
        let state=DisplayState{catalog:Some(next),trial:None,status:DisplayStatus::Idle};
        let wire=state.encode().unwrap();
        assert_eq!(DisplayState::decode(&wire),Some(state));
        for i in 0..wire.len(){assert!(DisplayState::decode(&wire[..i]).is_none());}
    }
    #[test]fn rejects_uncovered_inactive_heads_unknown_mode_and_bad_geometry(){
        let c=full_catalog();
        let p=placement(1,2,100,0,0);
        let q=placement(4,5,100,1920,0);
        let good=layout(1,true,&[p,q]);
        assert!(c.accepts_layout(good));
        assert!(!example().accepts_layout(good));
        let mut ro=c.clone();ro.writable=false;assert!(ro.valid());assert!(!ro.accepts_layout(good));
        assert!(!c.accepts_layout(layout(1,false,&[p])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(3,5,100,1920,0)])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,2,100,1920,0)])));
        assert!(!c.accepts_layout(layout(1,true,&[placement(1,3,200,0,0),q])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,5,100,1919,0)])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,5,100,1921,0)])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,5,100,1920,1080)])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,5,100,32768,0)])));
        assert!(!c.accepts_layout(layout(1,false,&[p,q])));
        assert!(!c.accepts_layout(layout(4,true,&[p,q])));
        let mut inactive=c.clone();
        inactive.heads[1].active=false;inactive.heads[1].current=None;
        inactive.layout=Some(layout(1,false,&[p]));assert!(inactive.valid());
        assert!(!inactive.accepts_layout(good));assert!(inactive.accepts_layout(layout(1,false,&[p])));
        let mut stale=c.clone();stale.heads[1].current=None;assert!(!stale.valid());assert!(!stale.accepts_layout(good));
    }
    #[test]fn rejects_duplicate_slots_invalid_primary_and_truncated_layout_request(){
        let p=placement(1,2,100,0,0);let q=placement(4,5,100,1920,0);
        for l in [
            layout(1,true,&[p,p]), layout(8,true,&[p,q]),
            layout(1,true,&[p,placement(4,5,100,i32::MIN,0)]),
            layout(1,true,&[p,placement(4,5,99,1920,0)]),
            layout(1,false,&[p,q]),layout(4,true,&[p,q]),layout(1,true,&[p]),
        ] {
            let bad=DisplayRequest::ApplyLayout{topology:3,layout:l};
            assert!(DisplayRequest::decode(&bad.encode()).is_none());
        }
        let bad=DisplayRequest::ApplyLayout{topology:0,layout:layout(1,true,&[p,q])};
        assert!(DisplayRequest::decode(&bad.encode()).is_none());
    }
    #[test]fn three_head_extended_desktop_requires_connected_edges(){
        let mut c=full_catalog();
        c.heads.push(DisplayHead{id:7,label:"DP-2".into(),primary:false,active:true,
            modes:vec![DisplayMode{id:8,width:1920,height:1080,refresh_mhz:60000,preferred:true}],current:Some(8)});
        let p=placement(1,2,100,0,0);let q=placement(4,5,100,0,0);let r=placement(7,8,100,0,0);
        c.layout=Some(layout(1,false,&[p,q,r]));
        assert!(c.valid());
        // Third head touches the second, not the primary.
        assert!(c.accepts_layout(layout(1,true,&[p,placement(4,5,100,1920,0),placement(7,8,100,4480,200)])));
        assert!(!c.accepts_layout(layout(1,true,&[p,placement(4,5,100,1920,0),placement(7,8,100,4480,1440)])));
        assert!(c.accepts_layout(layout(1,true,&[p,placement(4,5,100,-2560,-900),placement(7,8,100,-4480,-900)])));
    }
    #[test]fn rejects_duplicate_ids_wrong_mode_and_forged_trial(){
        let mut c=example();c.heads[1].id=1;assert!(!c.valid());
        let mut c=example();c.current.as_mut().unwrap().mode=5;assert!(!c.valid());
        let mut c=example();c.writable=false;
        assert!(DisplayState{catalog:Some(c),trial:Some(DisplayTrial{token:8,seconds:4}),status:DisplayStatus::Applied}.encode().is_none());
        let bad=DisplayRequest::Apply{topology:0,config:DisplayConfig{output:1,mode:2,scale_percent:100}};
        assert!(DisplayRequest::decode(&bad.encode()).is_none());
        let bad=DisplayRequest::Apply{topology:1,config:DisplayConfig{output:1,mode:2,scale_percent:101}};
        assert!(DisplayRequest::decode(&bad.encode()).is_none());
        let good=DisplayRequest::Revert{token:7};assert_eq!(DisplayRequest::decode(&good.encode()),Some(good));
    }
}
