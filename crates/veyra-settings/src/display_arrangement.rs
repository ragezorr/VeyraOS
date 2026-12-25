//! Pure monitor arrangement transforms. Only validated compositor layouts are submitted.
use veyra_ui::{Box2,display_ipc::{DisplayCatalog,DisplayConfig,DisplayLayout,DisplayPlacement}};
pub const HEIGHT:f32=172.;
pub fn placements(l:DisplayLayout)->impl Iterator<Item=DisplayPlacement>{l.placements.into_iter().flatten()}
pub fn same_layout(a:DisplayLayout,b:DisplayLayout)->bool{
    a.primary==b.primary&&a.extended==b.extended
        &&a.entries().count()==b.entries().count()
        &&a.entries().all(|p|b.get(p.config.output)==Some(p))
}
pub fn size(c:&DisplayCatalog,p:DisplayPlacement)->Option<(i32,i32)>{
    let m=c.heads.iter().find(|h|h.id==p.config.output)?.modes.iter().find(|m|m.id==p.config.mode)?;
    let s=u32::from(p.config.scale_percent);
    Some(((u32::from(m.width)*100+s/2).checked_div(s)? as i32,
          (u32::from(m.height)*100+s/2).checked_div(s)? as i32))
}
fn change(l:&mut DisplayLayout,id:u32,f:impl FnOnce(&mut DisplayPlacement))->Option<()>{
    let p=l.placements.iter_mut().flatten().find(|p|p.config.output==id)?;
    f(p);Some(())
}
fn normalize(l:&mut DisplayLayout){
    if let Some(p)=placements(*l).find(|p|p.config.output==l.primary){
        for a in l.placements.iter_mut().flatten(){a.x-=p.x;a.y-=p.y;}
    }
}
pub fn selected(c:&DisplayCatalog,id:Option<u32>)->Option<DisplayPlacement>{
    let l=c.layout?;
    placements(l).find(|p|Some(p.config.output)==id).or_else(|| placements(l).find(|p|p.config.output==l.primary))
}
pub fn diagram(c:&DisplayCatalog,l:DisplayLayout,width:f32)->(f32,Vec<(u32,Box2)>){
    let mut rects=vec![];
    if !l.extended {
        // Stacked overlapping windows for mirror mode, with separate list
        // buttons below the diagram to select a covered mirrored monitor.
        let n=placements(l).count();
        let step=(width-40.)/(n.max(1) as f32);
        for (i,p) in placements(l).enumerate(){
            let w=step.min(126.).max(20.);let h=66.;
            rects.push((p.config.output,Box2::at(20.+step*i as f32+(step-w)/2.,(HEIGHT-h)/2.,w,h)));
        }
        return (0.,rects)
    }
    let mut raw=vec![];
    for p in placements(l){if let Some((w,h))=size(c,p){
        raw.push((p.config.output,p.x,p.y,w,h));
    }}
    let minx=raw.iter().map(|p|p.1).min().unwrap_or(0);
    let miny=raw.iter().map(|p|p.2).min().unwrap_or(0);
    let maxx=raw.iter().map(|p|p.1+p.3).max().unwrap_or(1);
    let maxy=raw.iter().map(|p|p.2+p.4).max().unwrap_or(1);
    let scale=((width-24.).max(2.)/(maxx-minx).max(1) as f32)
        .min((HEIGHT-30.)/(maxy-miny).max(1) as f32);
    let ox=(width-(maxx-minx) as f32*scale)/2.;
    let oy=(HEIGHT-(maxy-miny) as f32*scale)/2.;
    (scale,raw.into_iter().map(|(id,x,y,w,h)|(id,Box2::at(ox+(x-minx) as f32*scale,oy+(y-miny) as f32*scale,w as f32*scale,h as f32*scale))).collect())
}
fn linear(c:&DisplayCatalog,mut l:DisplayLayout)->Option<DisplayLayout>{
    let mut x=0;
    let extended=l.extended;
    let mut ids:Vec<_>=placements(l).map(|p|p.config.output).collect();
    ids.sort_by_key(|id|*id!=l.primary);
    for id in ids{
        let p=placements(l).find(|p|p.config.output==id)?;
        let(w,_)=size(c,p)?;
        change(&mut l,id,|p|{p.x=if extended{x}else{0};p.y=0;})?;
        x+=w;
    }
    c.accepts_layout(l).then_some(l)
}
pub fn set_extended(c:&DisplayCatalog,extended:bool)->Option<DisplayLayout>{
    let mut l=c.layout?;l.extended=extended;linear(c,l)
}
pub fn primary(c:&DisplayCatalog,id:u32)->Option<DisplayLayout>{
    let mut l=c.layout?;l.primary=id;normalize(&mut l);c.accepts_layout(l).then_some(l)
}
pub fn config(c:&DisplayCatalog,config:DisplayConfig)->Option<DisplayLayout>{
    let mut l=c.layout?;change(&mut l,config.output,|p|p.config=config)?;
    if c.accepts_layout(l){return Some(l);}
    // Preserve original edges wherever possible. If resolution causes a
    // gap/overlap, place the changed output against its closest neighbor.
    if let Some(p)=placements(l).find(|p|p.config.output==config.output){
        if let Some(s)=snap(c,l,config.output,p.x,p.y){return Some(s);}
    }
    linear(c,l)
}
pub fn snap(c:&DisplayCatalog,l:DisplayLayout,id:u32,x:i32,y:i32)->Option<DisplayLayout>{
    if !l.extended{return None;}
    let p=placements(l).find(|p|p.config.output==id)?;
    let(w,h)=size(c,p)?;
    let mut candidates=vec![];
    for a in placements(l).filter(|a|a.config.output!=id){
        let(aw,ah)=size(c,a)?;
        // Keep at least a small shared edge: no disconnected corner joins.
        let edge_y=32.min(h).min(ah);
        let min_y=a.y-h+edge_y;let max_y=a.y+ah-edge_y;
        let edge_x=32.min(w).min(aw);
        let min_x=a.x-w+edge_x;let max_x=a.x+aw-edge_x;
        for(nx,ny) in [(a.x-w,y.clamp(min_y,max_y)),(a.x+aw,y.clamp(min_y,max_y)),
                       (x.clamp(min_x,max_x),a.y-h),(x.clamp(min_x,max_x),a.y+ah),
                       (a.x-w,a.y),(a.x+aw,a.y),(a.x,a.y-h),(a.x,a.y+ah)]{
            let mut proposed=l;
            change(&mut proposed,id,|p|{p.x=nx;p.y=ny;})?;
            normalize(&mut proposed);
            if c.accepts_layout(proposed){
                let distance=(i64::from(nx)-i64::from(x)).pow(2)+(i64::from(ny)-i64::from(y)).pow(2);
                candidates.push((distance,proposed));
            }
        }
    }
    candidates.into_iter().min_by_key(|p|p.0).map(|p|p.1)
}

#[cfg(test)]
mod tests{
    use super::*;
    use veyra_ui::display_ipc::*;
    fn catalog()->DisplayCatalog{
        let p=DisplayConfig{output:1,mode:1,scale_percent:100};
        let q=DisplayConfig{output:2,mode:1,scale_percent:100};
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config:p,x:0,y:0});
        placements[1]=Some(DisplayPlacement{config:q,x:1920,y:0});
        let modes=vec![
            DisplayMode{id:1,width:1920,height:1080,refresh_mhz:60000,preferred:true},
            DisplayMode{id:2,width:1280,height:720,refresh_mhz:75000,preferred:false}];
        DisplayCatalog{topology:1,heads:vec![
            DisplayHead{id:1,label:"A".into(),primary:true,active:true,current:Some(1),modes:modes.clone()},
            DisplayHead{id:2,label:"B".into(),primary:false,active:true,current:Some(1),modes}
        ],current:Some(p),writable:true,extended:true,layout:Some(DisplayLayout{primary:1,extended:true,placements})}
    }
    #[test]fn snaps_left_above_and_rebases_primary(){
        let c=catalog();assert!(c.valid());
        let l=c.layout.unwrap();
        let left=snap(&c,l,2,-2200,70).unwrap();
        assert_eq!(left.get(2).unwrap().x,-1920);assert!(c.accepts_layout(left));
        let up=snap(&c,l,2,70,-1400).unwrap();
        assert_eq!(up.get(2).unwrap().y,-1080);
        let p=primary(&c,2).unwrap();assert_eq!(p.primary,2);
        assert_eq!(p.get(2).unwrap().x,0);assert_eq!(p.get(1).unwrap().x,-1920);
        let m=set_extended(&c,false).unwrap();assert!(!m.extended);
        assert!(placements(m).all(|p|p.x==0&&p.y==0));
    }
    #[test]fn independent_scale_and_mode_preserve_valid_edges(){
        let c=catalog();
        let p=config(&c,DisplayConfig{output:2,mode:2,scale_percent:125}).unwrap();
        assert_eq!(p.get(2).unwrap().config.mode,2);
        assert_eq!(p.get(2).unwrap().config.scale_percent,125);
        assert_eq!(p.get(1).unwrap().config,c.current.unwrap());
        let p=config(&c,DisplayConfig{output:1,mode:2,scale_percent:125}).unwrap();
        assert!(c.accepts_layout(p));assert!(p.get(2).unwrap().x!=1920);
        for width in [250.,500.]{
            let (_,rects)=diagram(&c,p,width);
            assert_eq!(rects.len(),2);assert!(rects.iter().all(|(_,b)|b.x>=0.&&b.x+b.w<=width&&b.y>=0.&&b.y+b.h<=HEIGHT));
        }
    }
}
