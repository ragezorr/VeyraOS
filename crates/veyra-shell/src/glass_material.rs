//! Native Control Center optical parameters and bounded CPU counterpart.
//! The greeter has no access to a compositor framebuffer; its source is
//! exclusively the already-rendered opaque wallpaper in the current pixmap.
//! CC's GPU fragment remains intact; the folds, color-transfer, directional
//! faces and pre-blur here are the equivalent Rust operations, fitted to
//! smaller masks by scaling the optical dimensions, not copying screenshots.
pub const CC_NATIVE_SIGMA:f32=4.0;
pub const CC_NATIVE_SHIFT:f32=48.0;
pub const CC_NATIVE_BAND:f32=13.0;

#[derive(Clone,Copy)]
pub(crate) struct CcOptics{pub sigma:f32,pub shift:f32,pub band:f32}
impl CcOptics{
    pub fn for_band(band:f32)->Self{
        let ratio=(band/CC_NATIVE_BAND).clamp(0.10,1.0);
        Self{sigma:CC_NATIVE_SIGMA*ratio,shift:CC_NATIVE_SHIFT*ratio,band:CC_NATIVE_BAND*ratio}
    }
    pub fn fold(self,depth:f32)->f32{
        self.shift*(1.-depth.max(0.)/self.band).max(0.).powf(1.8)
    }
    pub fn padding(self,scale:u32)->usize{
        ((self.shift*1.028+self.sigma*3.+2.)*scale as f32).ceil() as usize
    }
}
pub(crate) fn smooth(a:f32,b:f32,x:f32)->f32{
    let t=((x-a)/(b-a)).clamp(0.,1.);t*t*(3.-2.*t)
}
pub(crate) fn luma(c:[f32;3])->f32{0.213*c[0]+0.715*c[1]+0.072*c[2]}
/// CC_NATIVE_FRAGMENT light-mode core and signed directional bevel.
/// Color is linear arithmetic in normalized 8-bit scene RGB (same as shader).
pub(crate) fn light_core(c:[f32;3])->[f32;3]{
    let l=luma(c);
    std::array::from_fn(|i|0.095+0.662*l-0.064*l*l+(c[i]-l)*(1.078+0.008*l))
}
pub(crate) fn light_face(c:[f32;3],depth:f32,normal_y:f32)->[f32;3]{
    let e1=(-depth/1.8).exp();let e5=(-depth/5.).exp();
    let t=(depth-0.5)/0.65;
    let horizontal_face=0.159*(-t*t).exp()+0.115*e1+0.016*e5+(0.003*e1-0.009*e5)*normal_y;
    let a=(depth-0.45)/0.55;let b=(depth-1.45)/0.95;
    let side_face=0.025*(-a*a).exp()-0.060*(-b*b).exp()+0.004*e5;
    let facing=smooth(0.22,0.87,normal_y.abs());
    let edge=side_face+(horizontal_face-side_face)*facing;
    std::array::from_fn(|i|c[i]*edge)
}
/// CC's additional colored flat rim: depends on local source saturation,
/// normal orientation and local variation, not an unconditional white line.
pub(crate) fn light_reflection(c:[f32;3],depth:f32,normal_y:f32,variation:f32,plate:f32)->[f32;3]{
    let l=luma(c);
    let horizontal=smooth(0.60,0.96,normal_y.abs());
    let chroma=c.iter().copied().fold(0.,f32::max)-c.iter().copied().fold(1.,f32::min);
    if horizontal<=0.||chroma<=0.11||depth>=8.{return [0.;3]}
    let gate=horizontal*smooth(0.11,0.24,chroma)*(1.-smooth(0.75,0.97,l));
    let stable=1.-smooth(0.04,0.16,variation);
    let t=(depth-0.5)/0.7;
    let specular=0.15*(-t*t).exp()*(0.72+0.28*stable);
    let rolloff=0.075*(-depth/3.).exp()*(1.-smooth(5.,8.,depth))*(0.28+0.72*stable);
    let top=smooth(-0.2,0.2,normal_y);
    let direction=(0.30+0.10*top)*(1.-plate)+(0.72+0.28*top)*plate;
    let reflected=c.map(|v|1.-0.85*v);
    let norm=luma(reflected).max(0.1);
    reflected.map(|v|v/norm*gate*(specular+rolloff)*direction)
}
/// Separable normalized Gaussian with continuous dense taps, as in CC's
/// two regional passes. The finite patch already includes all warp margins.
pub(crate) fn gaussian_rgb(data:&[[u8;3]],w:usize,h:usize,sigma:f32)->Vec<[u8;3]>{
    if w==0||h==0||data.len()!=w*h||sigma<=0.01{return data.to_vec();}
    let radius=(sigma*3.).ceil() as i32;
    let mut kernel=(-radius..=radius).map(|d|(-0.5*(d as f32/sigma).powi(2)).exp()).collect::<Vec<_>>();
    let sum: f32=kernel.iter().sum();for k in &mut kernel{*k/=sum;}
    let mut tmp=vec![[0f32;3];w*h];
    for y in 0..h{for x in 0..w{
        let mut p=[0f32;3];
        for(d,k)in(-radius..=radius).zip(&kernel){
            let a=data[y*w+(x as i32+d).clamp(0,w as i32-1) as usize];
            for c in 0..3{p[c]+=*k*f32::from(a[c]);}
        }
        tmp[y*w+x]=p;
    }}
    let mut result=vec![[0u8;3];w*h];
    for y in 0..h{for x in 0..w{
        let mut p=[0f32;3];
        for(d,k)in(-radius..=radius).zip(&kernel){
            let a=tmp[(y as i32+d).clamp(0,h as i32-1) as usize*w+x];
            for c in 0..3{p[c]+=*k*a[c];}
        }
        result[y*w+x]=p.map(|v|v.round().clamp(0.,255.) as u8);
    }}
    result
}
pub(crate) fn sample(data:&[[u8;3]],w:usize,h:usize,x:f32,y:f32,c:usize)->f32{
    let x=x.clamp(0.,(w-1) as f32);let y=y.clamp(0.,(h-1) as f32);
    let (x0,y0)=(x.floor() as usize,y.floor() as usize);
    let (x1,y1)=((x0+1).min(w-1),(y0+1).min(h-1));
    let (u,v)=(x-x0 as f32,y-y0 as f32);
    let a=f32::from(data[y0*w+x0][c])*(1.-u)+f32::from(data[y0*w+x1][c])*u;
    let b=f32::from(data[y1*w+x0][c])*(1.-u)+f32::from(data[y1*w+x1][c])*u;
    a*(1.-v)+b*v
}
/// Compact rounded menu material on a secure, opaque scene. Bounded CPU
/// sample patch and the same Control Center transfer/edge optics. Nothing
/// outside the caller-owned login pixmap is ever read.
pub fn paint_secure_menu_glass(image:&mut veyra_ui::Pixmap,rect:crate::Rect,scale:u32){
    if scale==0||rect.x<0||rect.y<0||rect.width<24||rect.height<24{return}
    let s=scale as usize;let (ox,oy)=(rect.x as usize*s,rect.y as usize*s);
    let (w,h)=(rect.width as usize*s,rect.height as usize*s);
    let (dw,dh)=(image.width() as usize,image.height() as usize);
    if ox+w>dw||oy+h>dh{return}
    let optics=CcOptics::for_band(7.);let pad=optics.padding(scale);let(pw,ph)=(w+2*pad,h+2*pad);
    let dst=image.data_mut();let mut source=vec![[0u8;3];pw*ph];
    for y in 0..ph{for x in 0..pw{
        let px=(ox+x).saturating_sub(pad).min(dw-1);let py=(oy+y).saturating_sub(pad).min(dh-1);
        let i=(py*dw+px)*4;source[y*pw+x].copy_from_slice(&dst[i..i+3]);
    }}
    let backdrop=gaussian_rgb(&source,pw,ph,optics.sigma*scale as f32);
    let radius=12.*scale as f32;
    for y in 0..h{for x in 0..w{
        let dx=x as f32+0.5-w as f32*0.5;let dy=y as f32+0.5-h as f32*0.5;
        let qx=dx.abs()-(w as f32*0.5-radius);let qy=dy.abs()-(h as f32*0.5-radius);
        let length=(qx.max(0.).powi(2)+qy.max(0.).powi(2)).sqrt();
        let depth=radius-length-qx.max(qy).min(0.);let a=(depth+0.5).clamp(0.,1.);
        if a<=0.{continue}
        let (nx,ny)=if length>0.001{(qx.max(0.)*dx.signum()/length,qy.max(0.)*dy.signum()/length)}
            else if qx>qy{(dx.signum(),0.)}else{(0.,dy.signum())};
        let d=depth.max(0.)/scale as f32;let bend=optics.fold(d)*scale as f32;
        let (bx,by)=((x+pad) as f32,(y+pad) as f32);let(wx,wy)=(-nx*bend,-ny*bend);
        let c=[sample(&backdrop,pw,ph,bx+wx*1.028,by+wy*1.028,0)/255.,
            sample(&backdrop,pw,ph,bx+wx,by+wy,1)/255.,sample(&backdrop,pw,ph,bx+wx*0.972,by+wy*0.972,2)/255.];
        let core=light_core(c);let edge=light_face(c,d,-ny);
        let i=((oy+y)*dw+ox+x)*4;
        for k in 0..3{
            // Dark-tinted glass, high contrast for small white labels.
            let g=(0.075+core[k]*0.39+edge[k]*0.72).clamp(0.,0.68)*255.;
            dst[i+k]=(dst[i+k] as f32+(g-dst[i+k] as f32)*a).round().clamp(0.,255.) as u8;
        }
    }}
}
#[cfg(test)] mod tests{
    use super::*;
    #[test]fn cc_constants_and_small_mask_fold(){
        let a=CcOptics::for_band(CC_NATIVE_BAND);
        assert_eq!((a.sigma,a.shift,a.band),(4.,48.,13.));
        assert_eq!(a.fold(0.),48.);assert_eq!(a.fold(a.band),0.);
        let b=CcOptics::for_band(4.);
        assert!(b.fold(0.)>b.fold(1.)&&b.fold(4.)==0.);
        assert!(b.padding(2)>b.padding(1));
    }
    #[test]fn cc_bevel_is_not_uniform_white_ring(){
        let c=[0.36,0.30,0.25];
        let horizontal=light_face(c,0.6,1.);
        let lateral=light_face(c,0.6,0.);
        assert!(horizontal[0]>lateral[0]);
        assert!(light_face(c,1.45,0.)[0]<0.);
        let out=gaussian_rgb(&[[71,50,33];35],7,5,2.);
        assert!(out.iter().all(|p|*p==[71,50,33]));
    }
}
