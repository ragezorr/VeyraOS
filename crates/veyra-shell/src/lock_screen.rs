//! Nested Veyra session presentation, NOT a host authentication boundary.
//! Date/time and optional device status are supplied by the compositor.
//! Password mode consumes only bounded masked length and typed feedback; no
//! plaintext credentials, account enumeration, verification or system calls.
use crate::{Layer, Layout, Rect, filled, linear, outlined, rgba, stop, svg_rect};
use crate::glass_material as cc;
use std::sync::OnceLock;
use tiny_skia::{FilterQuality, PathBuilder, PixmapPaint, Transform};
use veyra_ui::{Fonts, Painter, Pixmap, TextWeight, rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionScreen {
    #[default]
    Desktop,
    Locked,
    Sleeping,
    Login,
    Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAction {
    Lock,
    Sleep,
    Logout,
    Restart,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionAuthMode {
    #[default]
    Demo,
    Password,
    Unavailable,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionAuthFeedback {
    #[default]
    Ready,
    Verifying,
    Invalid,
    RateLimited,
    ConfigurationError,
}
/// The shell receives no plaintext password or editable text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionAuthView {
    pub mode: SessionAuthMode,
    pub native: bool,
    pub masked_len: u8,
    pub field_focused: bool,
    pub feedback: SessionAuthFeedback,
    pub retry_seconds: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginLanguage {
    #[default] Russian, English, Ukrainian,
}
impl LoginLanguage {
    pub fn from_locale(locale:&str)->Self {
        if locale.starts_with("uk") {Self::Ukrainian} else if locale.starts_with("en") {Self::English} else {Self::Russian}
    }
    pub fn say<'a>(self, ru:&'a str,en:&'a str,ua:&'a str)->&'a str {
        match self {Self::Russian=>ru,Self::English=>en,Self::Ukrainian=>ua}
    }
    pub fn date(self,weekday:usize,month:usize,day:i32)->Option<String>{
        let days=match self {
            Self::Russian=>["Воскресенье","Понедельник","Вторник","Среда","Четверг","Пятница","Суббота"],
            Self::English=>["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"],
            Self::Ukrainian=>["Неділя","Понеділок","Вівторок","Середа","Четвер","П’ятниця","Субота"],
        };
        let months=match self {
            Self::Russian=>["января","февраля","марта","апреля","мая","июня","июля","августа","сентября","октября","ноября","декабря"],
            Self::English=>["January","February","March","April","May","June","July","August","September","October","November","December"],
            Self::Ukrainian=>["січня","лютого","березня","квітня","травня","червня","липня","серпня","вересня","жовтня","листопада","грудня"],
        };
        (1..=31).contains(&day).then_some(())?;
        Some(format!("{}, {} {}",days.get(weekday)?,day,months.get(month)?))
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockScreenView {
    pub language:LoginLanguage,
    pub screen: SessionScreen,
    /// Localized date and clock from the real wall-clock source.
    pub date: String,
    pub time: String,
    /// Unknown device state is omitted, never invented.
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
    pub network_connected: Option<bool>,
    /// Read-only actual configured keyboard source on the secure screen.
    pub input_source: Option<veyra_ui::input_sources::Source>,
    /// Actual keyboard modifier, never inferred from password text.
    pub caps_lock: bool,
    /// Actual help action for the empty password field, not account recovery.
    pub password_help_open:bool,
    /// Modal input feedback; no implicit focus ring on entry.
    pub primary_hovered: bool,
    pub primary_pressed: bool,
    pub primary_focused: bool,
    pub auth: SessionAuthView,
    pub power_notice: Option<&'static str>,
    /// Only supplied by the standalone greeter with a real power menu.
    pub login_power: bool,
    /// Clearly marked only in the separate windowed QA preview.
    pub preview_notice: Option<&'static str>,
    pub account_name: Option<String>,
}

#[derive(Clone, Copy, Debug)]
struct LockGeometry {
    center_x: f32,
    date_baseline: f32,
    date_size: f32,
    time_baseline: f32,
    time_size: f32,
    avatar_y: f32,
    avatar_size: f32,
    name_baseline: f32,
    name_size: f32,
    button: Rect,
    disclaimer_baseline: f32,
}

fn geometry(l: &Layout) -> LockGeometry {
    let (w, h) = (l.width as f32, l.height as f32);
    let center_x = w * 0.5;
    // The 27 Golden Gate Login Window source is 2816x1762 at 2x.
    // Its date ends at ~12% of the height and the clock at ~24%.
    // Relative proportions preserve the abundant central negative space.
    let date_size = (h * 0.026).clamp(11., 35.).min(w * 0.07);
    let time_size = (h * 0.133).clamp(28., 170.).min(w * 0.23);
    let date_baseline = (h * 0.118).max(date_size + 5.);
    let time_baseline = (h * 0.236).max(date_baseline + time_size * 0.88);

    // A single clearly identified demo user, with a distinct action
    // button rather than a lookalike password entry. Compact output
    // proportionally compresses the group but keeps its hit bounds.
    let k = (h / 500.).clamp(0.45, 1.);
    let avatar_size = (h * 0.052).clamp(30., 54.).min(w * 0.18);
    let button_width = (164. * k).max(126.).min((w - 20.).max(1.));
    let button_height = (33. * k).max(26.).min(h * 0.18);
    let footer_margin = (h * 0.057).max(10.);
    let disclaimer_baseline = h - footer_margin;
    let button_bottom = disclaimer_baseline - 12. * k;
    let button_y = (button_bottom - button_height).max(0.);
    let name_size = (14. * k * (h/800.).clamp(1.,1.35)).max(10.).min(w * 0.06);
    let name_baseline = button_y - 9. * k;
    let avatar_y = name_baseline - name_size - 6. * k - avatar_size;
    let button_x = (center_x - button_width * 0.5).round() as i32;
    LockGeometry {
        center_x,
        date_baseline,
        date_size,
        time_baseline,
        time_size,
        avatar_y,
        avatar_size,
        name_baseline,
        name_size,
        button: Rect {
            x: button_x.max(0),
            y: button_y.round() as i32,
            width: button_width.round().max(1.) as u32,
            height: button_height.round().max(1.) as u32,
        },
        disclaimer_baseline,
    }
}

/// Exact button bounds shared by input and painting. Sleeping, ending,
/// and ordinary desktop have no implicit credential/unlock hit target.
pub fn session_primary_button(l: &Layout, screen: SessionScreen) -> Option<Rect> {
    if !matches!(screen, SessionScreen::Locked | SessionScreen::Login)
        || l.width < 120
        || l.height < 220
    {
        return None;
    }
    Some(geometry(l).button)
}

/// The official Golden Gate single-user reference has an approximately
/// 140×24 logical capsule on a 1280×800 screen, with no form title.
pub fn session_password_field(l: &Layout, screen: SessionScreen) -> Option<Rect> {
    session_primary_button(l, screen)?;
    let width = ((l.height as f32 * 0.175).clamp(96.,216.) as u32)
        .min(l.width.saturating_sub(68));
    let height = (l.height as f32 * 0.030).round().clamp(22.,36.) as u32;
    let x = (l.width - width) as i32 / 2;
    let y = ((l.height as f32 * 0.890).round() as i32).min(l.height as i32-height as i32-20);
    Some(Rect {x,y,width,height})
}
/// Shared paint/hit target for password mode. The small arrow is adjacent to
/// the field; the passwordless mode retains its explicit independent button.
pub fn session_submit_button(l:&Layout,screen:SessionScreen,mode:SessionAuthMode)->Option<Rect>{
    match mode {
        SessionAuthMode::Password=>{
            let f=session_password_field(l,screen)?;
            Some(Rect{x:f.x+f.width as i32+7,y:f.y,width:f.height,height:f.height})
        }
        SessionAuthMode::Demo=>session_primary_button(l,screen),
        SessionAuthMode::Unavailable=>None,
    }
}

fn wallpaper(dark: bool) -> Option<&'static Pixmap> {
    static LIGHT: OnceLock<Option<Pixmap>> = OnceLock::new();
    static DARK: OnceLock<Option<Pixmap>> = OnceLock::new();
    if dark {
        DARK.get_or_init(|| {
            Pixmap::decode_png(include_bytes!(
                "../../../design/reference/v41/wallpaper-dark.png"
            ))
            .ok()
        })
        .as_ref()
    } else {
        LIGHT
            .get_or_init(|| {
                Pixmap::decode_png(include_bytes!(
                    "../../../design/reference/v41/wallpaper-light.png"
                ))
                .ok()
            })
            .as_ref()
    }
}

/// Original Veyra login-only ribbon composition. The desktop and existing
/// locked-session wallpaper stay untouched. Wide warm-to-neutral ambient
/// bands place the light source *behind* the glass clock, instead of a flat
/// mid-grey patch. No reference capture pixels or assets are used here.
fn build_login_ribbons(dark:bool)->Option<Pixmap>{
    // Generate one reusable high-resolution native image per theme.
    let mut pixmap=Pixmap::new(2560,1600)?;
    let tf=Transform::from_scale(2560.,1600.);
    let canvas=svg_rect(0.,0.,1.,1.,0.)?;
    let tint=|c:u32|->u32{if dark{c}else{
        let v=rgb(c);let lift=|n:u8|u32::from(n)+(255-u32::from(n))/5;
        (lift(v[0])<<16)|(lift(v[1])<<8)|lift(v[2])
    }};
    let coat=|at,c|stop(at,tint(c),255);
    // Far neutral/light ribbon.
    linear(&mut pixmap,&canvas,(0.8,0.),(0.58,1.),
        vec![coat(0.,0x81766c),coat(0.40,0xa29b94),coat(1.,0x697784)],tf);
    let region=|start:f32,top:(f32,f32,f32,f32,f32,f32),lower:(f32,f32,f32,f32,f32,f32)|{
        let mut b=PathBuilder::new();b.move_to(0.,0.);b.line_to(start,0.);
        b.cubic_to(top.0,top.1,top.2,top.3,top.4,top.5);
        b.cubic_to(lower.0,lower.1,lower.2,lower.3,lower.4,lower.5);
        b.line_to(0.,1.);b.close();b.finish()
    };
    let mut draw=|start,top,lower,from,to,stops:Vec<tiny_skia::GradientStop>|->Option<()>{
        let shape=region(start,top,lower)?;
        linear(&mut pixmap,&shape,from,to,stops,tf);
        Some(())
    };
    // Cool body behind the profile and a pale outer panel on the right.
    draw(1.00,(1.00,0.24,0.78,0.38,0.74,0.58),(0.70,0.73,0.68,0.90,0.67,1.),
        (0.37,0.18),(0.93,0.83),vec![coat(0.,0x504a4e),coat(0.47,0x575966),coat(1.,0x83929e)])?;
    // Silver-gray curved surface crossing toward the lower left.
    draw(0.99,(1.02,0.18,0.73,0.37,0.53,0.55),(0.38,0.67,0.29,0.83,0.26,1.),
        (0.89,-0.01),(0.15,0.97),vec![coat(0.,0x514640),coat(0.34,0x8b8179),coat(0.65,0xb1a69a),coat(1.,0x76695f)])?;
    // Amber/cream band: a directional environment for the clock glass.
    draw(0.685,(0.79,0.10,0.74,0.26,0.53,0.45),(0.33,0.62,0.14,0.79,0.065,1.),
        (0.30,0.14),(0.72,0.28),vec![coat(0.,0x4c382c),coat(0.28,0x604633),coat(0.58,0x8b735e),coat(0.82,0xb0a295),coat(1.,0xc1b7a9)])?;
    // Foreground amber ribbon, with its own asymmetrical curve.
    draw(0.323,(0.423,0.14,0.359,0.35,0.215,0.56),(0.10,0.72,0.027,0.84,0.006,1.),
        (0.10,0.04),(0.32,0.86),vec![coat(0.,0x664a32),coat(0.38,0x927149),coat(0.78,0xc6a365),coat(1.,0xd1b17c)])?;
    // Sculpt the cross section across each curved ribbon with smooth
    // reflected light and cast shade. A bounded 2-pass fill is rendered once,
    // not on every input event. Per-row curve intersections let the lighting
    // follow the actual shape instead of laying a flat diagonal gradient.
    type Segment=(f32,f32,f32,f32,f32,f32);
    let curves:[(f32,Segment,Segment);4]=[
        (0.323,(0.423,0.14,0.359,0.35,0.215,0.56),(0.10,0.72,0.027,0.84,0.006,1.)),
        (0.685,(0.79,0.10,0.74,0.26,0.53,0.45),(0.33,0.62,0.14,0.79,0.065,1.)),
        (0.99,(1.02,0.18,0.73,0.37,0.53,0.55),(0.38,0.67,0.29,0.83,0.26,1.)),
        (1.00,(1.00,0.24,0.78,0.38,0.74,0.58),(0.70,0.73,0.68,0.90,0.67,1.)),
    ];
    fn point_at(start:(f32,f32),seg:Segment,y:f32)->(f32,f32){
        let (mut lo,mut hi)=(0.,1.);
        let eval=|t:f32,p0:f32,p1:f32,p2:f32,p3:f32|{
            let r=1.-t;r*r*r*p0+3.*r*r*t*p1+3.*r*t*t*p2+t*t*t*p3
        };
        for _ in 0..15{
            let t=(lo+hi)*0.5;
            if eval(t,start.1,seg.1,seg.3,seg.5)<y{lo=t;}else{hi=t;}
        }
        let t=(lo+hi)*0.5;let r=1.-t;
        let dx=3.*r*r*(seg.0-start.0)+6.*r*t*(seg.2-seg.0)+3.*t*t*(seg.4-seg.2);
        let dy=3.*r*r*(seg.1-start.1)+6.*r*t*(seg.3-seg.1)+3.*t*t*(seg.5-seg.3);
        let slope=dx/dy.max(0.002);
        (eval(t,start.0,seg.0,seg.2,seg.4),(1.+slope*slope).sqrt())
    }
    let smooth=|a:f32|{let t=a.clamp(0.,1.);t*t*(3.-2.*t)};
    let (w,h)=(pixmap.width() as usize,pixmap.height() as usize);
    let pixels=pixmap.data_mut();
    for y in 0..h{
        let yy=(y as f32+0.5)/h as f32;
        let edges=curves.map(|(start,a,b)|if yy<=a.5{point_at((start,0.),a,yy)}else{point_at((a.4,a.5),b,yy)});
        for x in 0..w{
            let xx=(x as f32+0.5)/w as f32;
            let mut shade=0f32;let mut shine=0f32;
            // Light catches the left face as it turns toward the edge;
            // the opposite face falls into a dark soft crease.
            for (edge,normal) in edges{
                let d=(xx-edge)/normal;
                if d<0.{
                    let distance=-d;
                    let broad=smooth(1.-((distance-0.055).abs()/0.13));
                    shine=shine.max(0.17*broad+0.22*smooth(1.-distance/0.0045));
                }else{
                    shade=shade.max(0.24*smooth(1.-d/0.095)+0.04*smooth(1.-d/0.007));
                }
            }
            let idx=(y*w+x)*4;
            for c in 0..3{
                let base=f32::from(pixels[idx+c])*(1.-shade);
                let light=[245.,234.,219.][c];
                pixels[idx+c]=(base+(light-base)*shine).round().clamp(0.,255.) as u8;
            }
        }
    }
    Some(pixmap)
}
fn login_wallpaper(dark:bool)->Option<&'static Pixmap>{
    static LIGHT:OnceLock<Option<Pixmap>>=OnceLock::new();
    static DARK:OnceLock<Option<Pixmap>>=OnceLock::new();
    if dark{DARK.get_or_init(||build_login_ribbons(true)).as_ref()}
    else{LIGHT.get_or_init(||build_login_ribbons(false)).as_ref()}
}

fn center_text(
    p: &mut Painter<'_>,
    text: &str,
    cx: f32,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    max_width: f32,
    color: [u8; 3],
    shadow: bool,
) {
    if text.is_empty() || size <= 0. || max_width <= 0. {
        return;
    }
    let width = p.measure_weight(text, size, weight);
    let size = if width > max_width {
        size * max_width / width
    } else {
        size
    };
    let left = cx - p.measure_weight(text, size, weight) * 0.5;
    if shadow {
        p.text_over(text, (left, baseline + 1.), size, weight, rgb(0x272633));
    }
    p.text_over(text, (left, baseline), size, weight, color);
}

/// Render an antialiased text coverage mask only around the glyphs, then
/// composite a translucent, smoothly shaded ink into the actual wallpaper
/// pixels. This preserves the original Veyra wallpaper's spatial color in
/// the numerals. No capture/blur of a desktop, and no black drop shadow.
#[allow(clippy::too_many_arguments)]
fn glass_text(
    p: &mut Painter<'_>,
    fonts: &Fonts,
    text: &str,
    cx: f32,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    max_width: f32,
    scale: u32,
    _dark: bool,
    clock: bool,
) -> Option<()> {
    if text.is_empty() || size <= 0. || max_width <= 0. {
        return Some(());
    }
    // Keep digits on a stable grid so a changing time does not jump
    // side-to-side: a narrow "1" still occupies its digit advance.
    let tabular = clock && text.chars().all(|c| c.is_ascii_digit() || c == ':');
    let measure = |size| {
        if tabular {
            let advance = ('0'..='9')
                .map(|c| p.measure_weight(&c.to_string(), size, weight))
                .fold(0_f32, f32::max)*0.906;
            let colon = p.measure_weight(":", size, weight)*0.88;
            (
                text.chars()
                    .map(|c| if c == ':' { colon } else if c=='1'{advance*0.73}else{ advance })
                    .sum::<f32>(),
                advance,
                colon,
            )
        } else {
            (p.measure_weight(text, size, weight), 0., 0.)
        }
    };
    let (width, _, _) = measure(size);
    let size = if width > max_width {
        size * max_width / width
    } else {
        size
    };
    let (width, advance, colon) = measure(size);
    let origin_x = (cx - width * 0.5).floor() as i32 - 3;
    let origin_y = (baseline - size - 3.).floor() as i32;
    let mw = (width.ceil() as u32).saturating_add(8).max(1);
    let mh = (size * 1.25).ceil() as u32 + 8;
    let mut mask = Painter::new(mw, mh, scale, fonts)?;
    let mut pen = cx - width * 0.5 - origin_x as f32;
    let base = baseline - origin_y as f32;
    if tabular {
        for c in text.chars() {
            let slot = if c == ':' { colon } else if c=='1'{advance*0.73}else{advance};
            if c==':'{
                // Clock-specific dots: reference centers sit ~58 and
                // 19 logical pixels ABOVE the digit baseline (at 800 high).
                // Text-font colons sit ~11 px too low and are too heavy.
                // Use our own two circular, antialiased glass elements.
                let d=size*0.145;
                let tf=Transform::from_scale(scale as f32,scale as f32);
                let x=pen+(slot-d)*0.5;
                for offset in [0.55,0.18]{
                    let y=base-size*offset-d*0.5;
                    if let Some(dot)=svg_rect(x,y,d,d,d*0.5){
                        filled(mask.pixmap_mut(),&dot,rgba(0xffffff,255),tf);
                    }
                }
            }else{
                let glyph=c.to_string();
                let ink=mask.measure_weight(&glyph,size,weight);
                mask.text_over(&glyph,(pen+(slot-ink)*0.5,base),size,weight,rgb(0xffffff));
            }
            pen+=slot;
        }
    } else {
        mask.text_over(text, (pen, base), size, weight, rgb(0xffffff));
    }
    let mask = mask.finish();
    let sw = mask.width() as usize;
    let sh = mask.height() as usize;
    let (dw, dh) = (
        p.pixmap_mut().width() as i32,
        p.pixmap_mut().height() as i32,
    );
    let dest = p.pixmap_mut().data_mut();
    let src = mask.data();
    let ox = origin_x.saturating_mul(scale as i32);
    let oy = origin_y.saturating_mul(scale as i32);
    // Bounded background patch. A bevel's small normal samples never read
    // a previous client frame, and never sample our already painted glyph.
    let optics=cc::CcOptics::for_band(4.0);
    let pad=if clock{optics.padding(scale)}else{scale as usize*2+1};
    let bw = sw + 2 * pad;
    let bh = sh + 2 * pad;
    let mut backdrop = vec![[0_u8; 3]; bw * bh];
    for y in 0..bh {
        let py = (oy + y as i32 - pad as i32).clamp(0, dh - 1);
        for x in 0..bw {
            let px = (ox + x as i32 - pad as i32).clamp(0, dw - 1);
            let idx = (py as usize * dw as usize + px as usize) * 4;
            backdrop[y * bw + x].copy_from_slice(&dest[idx..idx + 3]);
        }
    }
    // CC preblurs the safe scene before the optical fold; use the
    // same separable kernel with a scaled narrow-glyph bevel.
    let backdrop=if clock{cc::gaussian_rgb(&backdrop,bw,bh,optics.sigma*scale as f32)}else{backdrop};
    let sample=|x:f32,y:f32,c:usize|cc::sample(&backdrop,bw,bh,x,y,c);
    let raw_coverage = |x:usize,y:usize| f32::from(src[(y*sw+x)*4+3])/255.;
    // A small signed-distance field derived solely from our bundled glyph
    // mask. Chamfer passes preserve softly antialiased curves at 1×/2×,
    // unlike the prior overlapping dilated outline. This also gives the
    // glass edge an actual local normal and calibrated optical thickness.
    fn distance(mask:&[u8],w:usize,h:usize,inside:bool)->Vec<f32>{
        let mut d=(0..w*h).map(|i|if (mask[i*4+3]>=128)==inside{0.}else{1.0e6}).collect::<Vec<f32>>();
        let diag=std::f32::consts::SQRT_2;
        for y in 0..h{for x in 0..w{let i=y*w+x;
            if x>0{d[i]=d[i].min(d[i-1]+1.);}
            if y>0{d[i]=d[i].min(d[i-w]+1.);
                if x>0{d[i]=d[i].min(d[i-w-1]+diag);}
                if x+1<w{d[i]=d[i].min(d[i-w+1]+diag);}
            }
        }}
        for y in (0..h).rev(){for x in (0..w).rev(){let i=y*w+x;
            if x+1<w{d[i]=d[i].min(d[i+1]+1.);}
            if y+1<h{d[i]=d[i].min(d[i+w]+1.);
                if x>0{d[i]=d[i].min(d[i+w-1]+diag);}
                if x+1<w{d[i]=d[i].min(d[i+w+1]+diag);}
            }
        }}
        d
    }
    let signed=if clock{
        let in_d=distance(src,sw,sh,true);let out_d=distance(src,sw,sh,false);
        Some((0..sw*sh).map(|i|{
            let a=f32::from(src[i*4+3])/255.;
            let d=if a>0.&&a<1.{a-0.5}else if a>=0.5{out_d[i]-0.5}else{0.5-in_d[i]};
            d+scale as f32*0.95
        }).collect::<Vec<_>>())
    }else{None};
    let coverage=|x:usize,y:usize|{
        let a=raw_coverage(x,y);
        if !clock{return a;}
        // Keep fontdue's original subpixel coverage; thresholding the
        // distance field itself produces octagonal colons at 1×. A soft
        // circular expansion affects only the bevel's optical stroke.
        let r=scale as usize;
        let near=[
            raw_coverage(x.saturating_sub(r),y),raw_coverage((x+r).min(sw-1),y),
            raw_coverage(x,y.saturating_sub(r)),raw_coverage(x,(y+r).min(sh-1)),
        ].into_iter().fold(0_f32,f32::max);
        let diagonal=[
            raw_coverage(x.saturating_sub(r),y.saturating_sub(r)),
            raw_coverage((x+r).min(sw-1),y.saturating_sub(r)),
            raw_coverage(x.saturating_sub(r),(y+r).min(sh-1)),
            raw_coverage((x+r).min(sw-1),(y+r).min(sh-1)),
        ].into_iter().fold(0_f32,f32::max);
        let a=a.max(near*0.80).max(diagonal*0.46);
        a*a*(3.-2.*a)
    };
    let step = scale as usize;
    for y in 0..sh {
        let py = oy + y as i32;
        if py < 0 || py >= dh {
            continue;
        }
        // Inter glyph ink occupies approx. the central 0.7 em. Use actual
        // vertical position rather than a uniform colour for every digit.
        let t = ((y as f32 / scale as f32 - size * 0.18) / (size * 0.74)).clamp(0., 1.);
        for x in 0..sw {
            let a = coverage(x, y);
            if a <= 0. {
                continue;
            }
            let px = ox + x as i32;
            if px < 0 || px >= dw {
                continue;
            }
            // A broad transmitted light field across the complete clock
            // is a principal difference in the real material. The original
            // 8:52 image lifts luminance by ~0.46 on the first glyph and
            // ~0.65 on the final glyph. Do not just outline flat ink.
            let u=(x as f32/(sw.saturating_sub(1).max(1) as f32)).clamp(0.,1.);
            let alpha=if clock{(0.455+0.255*u*u+0.018*t).min(0.74)}else{0.82};
            let index=(py as usize*dw as usize+px as usize)*4;
            // Actual surface normal from the signed glyph field, with a
            // smoothly decaying inner bevel; refraction takes its colour
            // from the already rendered wallpaper, never a client layer.
            let (nx,ny,depth)=if let Some(d)=&signed{
                let dx=d[y*sw+(x+step).min(sw-1)]-d[y*sw+x.saturating_sub(step)];
                let dy=d[(y+step).min(sh-1)*sw+x]-d[y.saturating_sub(step)*sw+x];
                let length=(dx*dx+dy*dy).sqrt().max(0.001);
                let q=d[y*sw+x]/scale as f32;
                (-dx/length,-dy/length,q.max(0.))
            }else{(0.,0.,0.)};
            let bend=if clock{optics.fold(depth)*scale as f32}else{0.};
            let bx=x as f32+pad as f32;let by=y as f32+pad as f32;
            let warp=(-nx*bend,-ny*bend);
            let refracted=if clock&&bend>0.6{
                [sample(bx+warp.0*1.028,by+warp.1*1.028,0),
                 sample(bx+warp.0,by+warp.1,1),
                 sample(bx+warp.0*0.972,by+warp.1*0.972,2)]
            }else{[sample(bx+warp.0,by+warp.1,0),sample(bx+warp.0,by+warp.1,1),sample(bx+warp.0,by+warp.1,2)]};
            let luma=0.2126*refracted[0]+0.7152*refracted[1]+0.0722*refracted[2];
            let raised=luma+(255.-luma)*alpha;
            let chroma=if clock{1.40}else{1.12};
            // Directional reflected highlights, not an equally bright
            // white stroke surrounding every edge. Broad right-side glow is
            // carried by the glass face; its thin lit bevel is localized.
            // Same signed bright-horizontal / darker-lateral CC bevel.
            // Clock face has its own measured transmitted luminance; the
            // surrounding highlights are the reused Control Center optics.
            let normalized=refracted.map(|v|v/255.);
            let edge=if clock{cc::light_face(normalized,depth,-ny)}else{[0.;3]};
            let reflection=if clock{
                let shifted=[sample(bx+warp.0*0.75,by+warp.1*0.75,0),sample(bx+warp.0*0.75,by+warp.1*0.75,1),sample(bx+warp.0*0.75,by+warp.1*0.75,2)];
                let variation=(0..3).map(|c|(shifted[c]-refracted[c]).abs()/255.).fold(0.,f32::max);
                cc::light_reflection(normalized,depth,-ny,variation,0.35)
            }else{[0.;3]};
            for c in 0..3{
                let bg=f32::from(dest[index+c]);
                let body=(raised+(refracted[c]-luma)*chroma).clamp(0.,255.);
                let glass=(body+(edge[c]*0.87+reflection[c])*255.).clamp(0.,255.);
                dest[index+c]=(bg+(glass-bg)*a).round().clamp(0.,255.) as u8;
            }
            // Scene is guaranteed opaque before glyph rendering.
        }
    }
    Some(())
}

fn draw_status(p:&mut Painter<'_>,l:&Layout,view:&LockScreenView,scale:u32){
    use veyra_ui::{Box2,Icon};
    // Only actual device states. Reuse the audited Veyra topbar glyphs
    // instead of drawing unrelated arcs and battery outlines by hand.
    let bar=l.bar();let cy=bar.height as f32*0.5;
    let power=crate::menubar::secure_power_cell(l);
    let mut cx=power.x as f32+power.width as f32*0.5;
    if view.login_power {cx-=29.;}
    if let Some(connected)=view.network_connected{
        if connected{crate::menubar::paint_secure_wifi(p.pixmap_mut(),(cx,cy),scale);}
        else{p.icon(Icon::WifiOff,Box2::at(cx-8.,cy-6.25,16.,12.5),[255,255,255,255]);}
        cx-=30.;
    }
    if let Some(percent)=view.battery_percent{
        crate::menubar::paint_secure_battery(p.pixmap_mut(),(cx,cy),scale,
            crate::BarBattery{percent,charging:view.battery_charging});
        cx-=30.;
    }
    if let Some(source)=view.input_source{
        let label=if source==veyra_ui::input_sources::Source::Us{"U.S."}else{source.short_label()};
        let size=if l.width<420{10.}else{11.};
        let w=p.measure_weight(label,size,TextWeight::Medium);
        let kx=cx-7.25;
        if kx-w>8. {
            // All glyph boxes share the exact 12.5 px status axis.
            // The keyboard path contains internal margins, so use a taller
            // envelope than its visible 12 px optical contour.
            let bounds=Box2::at(kx,cy-7.25,14.5,14.5);
            crate::control_popup::paint_secure_keyboard(p.pixmap_mut(),bounds,scale);
            p.text_over(label,(kx-w-5.,cy+3.5),size,TextWeight::Medium,rgb(0xf7f8fa));
        }
    }
}

fn draw_avatar(p: &mut Painter<'_>, g: LockGeometry, scale: u32, dark: bool) -> Option<()> {
    if g.avatar_y < g.time_baseline + 10. {
        return Some(());
    }
    let s = g.avatar_size;
    let x = g.center_x - s * 0.5;
    let y = g.avatar_y;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let circle = svg_rect(x, y, s, s, s * 0.5)?;
    linear(
        p.pixmap_mut(),
        &circle,
        (x, y),
        (x + s, y + s),
        vec![
            stop(0., if dark { 0x8192a9 } else { 0xc1c9d8 }, 255),
            stop(1., if dark { 0x414e68 } else { 0x75869e }, 255),
        ],
        tf,
    );
    outlined(p.pixmap_mut(), &circle, rgba(0xffffff, 92), 0.8, tf);
    // Actual user-account glyph rather than a brand logo pretending to
    // be a profile photo. No fabricated name or avatar.
    p.icon(veyra_ui::Icon::User,veyra_ui::Box2::at(x+s*0.18,y+s*0.15,s*0.64,s*0.70),[255,255,255,240]);
    Some(())
}

fn auth_enabled(auth: SessionAuthView) -> bool {
    auth.mode != SessionAuthMode::Unavailable
        && !matches!(
            auth.feedback,
            SessionAuthFeedback::Verifying
                | SessionAuthFeedback::RateLimited
                | SessionAuthFeedback::ConfigurationError
        )
}

/// A compact Control Center material capsule, composed from only the
/// wallpaper patch. Same Gaussian, thick folded rim and spectral split as
/// CC Native. Password entry adds a neutral veil for text legibility.
fn cc_password_capsule(p:&mut Painter<'_>,field:Rect,scale:u32,focused:bool){
    let s=scale as usize;
    let (ox,oy)=(field.x.max(0) as usize*s,field.y.max(0) as usize*s);
    let (w,h)=(field.width as usize*s,field.height as usize*s);
    let (dw,dh)=(p.pixmap_mut().width() as usize,p.pixmap_mut().height() as usize);
    if w==0||h==0||dw==0||dh==0{return;}
    let optics=cc::CcOptics::for_band(field.height as f32*0.42);
    let pad=optics.padding(scale);
    let (pw,ph)=(w+2*pad,h+2*pad);
    let dest=p.pixmap_mut().data_mut();
    let mut backdrop=vec![[0u8;3];pw*ph];
    for y in 0..ph{for x in 0..pw{
        let px=(ox+x).saturating_sub(pad).min(dw-1);
        let py=(oy+y).saturating_sub(pad).min(dh-1);
        let i=(py*dw+px)*4;backdrop[y*pw+x].copy_from_slice(&dest[i..i+3]);
    }}
    let backdrop=cc::gaussian_rgb(&backdrop,pw,ph,optics.sigma*scale as f32);
    let radius=h as f32*0.5;
    for y in 0..h.min(dh.saturating_sub(oy)){for x in 0..w.min(dw.saturating_sub(ox)){
        let dx=x as f32+0.5-w as f32*0.5;
        let qx=(dx.abs()-(w as f32*0.5-radius)).max(0.)*dx.signum();
        let qy=y as f32+0.5-radius;
        let length=(qx*qx+qy*qy).sqrt();
        let depth=radius-length;
        let a=(depth+0.5).clamp(0.,1.);
        if a<=0.{continue;}
        let d=depth.max(0.)/scale as f32;
        let length=length.max(0.001);let (nx,ny)=(qx/length,qy/length);
        let shift=optics.fold(d)*scale as f32;
        let (bx,by)=((x+pad) as f32,(y+pad) as f32);
        let (wx,wy)=(-nx*shift,-ny*shift);
        let c=[
            cc::sample(&backdrop,pw,ph,bx+wx*1.028,by+wy*1.028,0)/255.,
            cc::sample(&backdrop,pw,ph,bx+wx,by+wy,1)/255.,
            cc::sample(&backdrop,pw,ph,bx+wx*0.972,by+wy*0.972,2)/255.,
        ];
        let core=cc::light_core(c);
        let edge=cc::light_face(c,d,-ny);
        let variation=(0..3).map(|k|(cc::sample(&backdrop,pw,ph,bx+wx*0.75,by+wy*0.75,k)/255.-c[k]).abs()).fold(0.,f32::max);
        let reflected=cc::light_reflection(c,d,-ny,variation,1.);
        let i=((oy+y)*dw+ox+x)*4;
        let veil=if focused{0.25}else{0.20};
        let luminance=0.2126*c[0]+0.7152*c[1]+0.0722*c[2];
        let contrast=((luminance-0.44)/0.46).clamp(0.,1.)*0.27;
        for k in 0..3{
            let transmission=(core[k]+edge[k]*0.83+reflected[k]).clamp(0.,1.)*(1.-veil)+[0.79,0.78,0.79][k]*veil;
            let glass=transmission*(1.-contrast)*255.;
            let bg=f32::from(dest[i+k]);dest[i+k]=(bg+(glass-bg)*a).round().clamp(0.,255.) as u8;
        }
    }}
}
fn password_caret_visible(auth:SessionAuthView)->bool{
    auth.field_focused&&auth_enabled(auth)&&auth.masked_len>0
}
fn draw_password_field(
    p:&mut Painter<'_>,field:Rect,auth:SessionAuthView,scale:u32,language:LoginLanguage,caps:bool,
)->Option<()>{
    let tf=Transform::from_scale(scale as f32,scale as f32);
    let (x,y,w,h)=(field.x as f32,field.y as f32,field.width as f32,field.height as f32);
    let shape=svg_rect(x,y,w,h,h*0.5)?;
    cc_password_capsule(p,field,scale,auth.field_focused&&auth_enabled(auth));
    if auth.feedback==SessionAuthFeedback::Invalid{
        outlined(p.pixmap_mut(),&shape,rgba(0xffc3c3,210),0.9,tf);
    }
    let right_pad=if caps{26.}else{10.};
    let size=(h*0.54).clamp(10.,14.);
    let ink=if auth.masked_len==0{rgb(0xe5e1e0)}else{rgb(0xffffff)};
    let text=if auth.masked_len==0 {
        language.say("Введите пароль","Enter Password","Введіть пароль").to_owned()
    }else{
        // Keep a stable, readable mask size; long credentials are still
        // accepted by the input model, only the visible tail is bounded.
        let slots=((w-15.-right_pad)/(size*0.68)).floor().max(1.) as u8;
        "•".repeat(usize::from(auth.masked_len.min(20).min(slots)))
    };
    let max_width=(w-15.-right_pad).max(1.);
    let measured=p.measure_weight(&text,size,TextWeight::Medium);
    let size=if measured>max_width{size*max_width/measured}else{size};
    let text_x=x+13.;
    p.text_over(&text,(text_x,y+h*0.5+size*0.34),size,TextWeight::Medium,ink);
    if password_caret_visible(auth){
        let caret_x=(text_x+p.measure_weight(&text,size,TextWeight::Medium)+2.).min(x+w-right_pad+2.);
        if let Some(caret)=svg_rect(caret_x,y+h*0.23,1.15,h*0.54,0.45){filled(p.pixmap_mut(),&caret,rgba(0xffffff,230),tf);}
    }
    if caps {
        // Shift arrow + underline, like the real Caps Lock keyboard state.
        let cx=x+w-13.;let cy=y+h*0.5;
        let mut path=PathBuilder::new();
        path.move_to(cx-5.,cy);path.line_to(cx,cy-6.);path.line_to(cx+5.,cy);
        path.line_to(cx+2.2,cy);path.line_to(cx+2.2,cy+3.);path.line_to(cx-2.2,cy+3.);
        path.line_to(cx-2.2,cy);path.close();
        filled(p.pixmap_mut(),&path.finish()?,rgba(0xffffff,220),tf);
        if let Some(line)=svg_rect(cx-3.,cy+4.3,6.,1.4,0.5){filled(p.pixmap_mut(),&line,rgba(0xffffff,220),tf);}
    }
    Some(())
}
pub fn session_password_help_available(auth:SessionAuthView)->bool{
    auth.mode==SessionAuthMode::Password&&auth.masked_len==0&&auth_enabled(auth)
}
fn draw_password_submit(p:&mut Painter<'_>,button:Rect,view:&LockScreenView,scale:u32)->Option<()>{
    let tf=Transform::from_scale(scale as f32,scale as f32);
    let (x,y,w,h)=(button.x as f32,button.y as f32,button.width as f32,button.height as f32);
    let help=session_password_help_available(view.auth);
    let enabled=auth_enabled(view.auth)&&view.auth.masked_len>0;
    if !enabled&&!help&&view.auth.feedback==SessionAuthFeedback::Ready{return Some(());}
    let circle=svg_rect(x+3.,y+3.,w-6.,h-6.,(h-6.)*0.5)?;
    let alpha=if !enabled&&!help{65}else if view.primary_pressed{125}else if view.primary_hovered||view.primary_focused||view.password_help_open{235}else{184};
    if enabled||view.password_help_open{filled(p.pixmap_mut(),&circle,rgba(0xffffff,if view.primary_pressed{55}else{22}),tf);}
    outlined(p.pixmap_mut(),&circle,rgba(0xffffff,alpha),1.15,tf);
    let (cx,cy)=(x+w*0.5,y+h*0.5);
    if help {
        center_text(p,"?",cx,cy+4.2,(h*0.53).clamp(10.,15.),TextWeight::SemiBold,w-7.,rgb(0xf6f6f6),false);
        return Some(())
    }
    let mut arrow=PathBuilder::new();
    arrow.move_to(cx-4.,cy);arrow.line_to(cx+4.,cy);
    arrow.move_to(cx+0.4,cy-3.6);arrow.line_to(cx+4.,cy);arrow.line_to(cx+0.4,cy+3.6);
    outlined(p.pixmap_mut(),&arrow.finish()?,rgba(0xffffff,alpha),1.4,tf);
    Some(())
}

fn auth_notice(auth: SessionAuthView,language:LoginLanguage) -> (String, [u8; 3]) {
    if auth.mode == SessionAuthMode::Demo {
        return (if auth.native {language.say("Пароль учётной записи не задан","No account password is set","Пароль облікового запису не задано")} else {"Системный сеанс не защищён"}.into(), rgb(0xe0e3eb));
    }
    if auth.mode == SessionAuthMode::Unavailable {
        return (language.say("Авторизация Veyra недоступна","Veyra authentication unavailable","Авторизація Veyra недоступна").into(), rgb(0xffc3c3));
    }
    match auth.feedback {
        SessionAuthFeedback::Ready => {
            (if auth.native {language.say("Для входа в систему\nтребуется пароль","Your password is required to\nlog in","Для входу в систему\nпотрібен пароль")} else {"Только сеанс Veyra · не пароль Linux"}.into(), rgb(0xe0e3eb))
        }
        SessionAuthFeedback::Verifying => (if auth.native {language.say("Проверка пароля…","Checking password…","Перевірка пароля…")} else {"Проверка пароля Veyra…"}.into(), rgb(0xe0e3eb)),
        SessionAuthFeedback::Invalid => (if auth.native {language.say("Неверный пароль","Incorrect password","Неправильний пароль")} else {"Неверный пароль Veyra"}.into(), rgb(0xffc3c3)),
        SessionAuthFeedback::RateLimited => (
            format!("{} {} {}", language.say("Повторите через","Try again in","Спробуйте через"),auth.retry_seconds.max(1),language.say("с","s","с")),
            rgb(0xffd5b1),
        ),
        SessionAuthFeedback::ConfigurationError => {
            (language.say("Авторизация Veyra недоступна","Veyra authentication unavailable","Авторизація Veyra недоступна").into(), rgb(0xffc3c3))
        }
    }
}

/// An independent, fully opaque full-screen scene. The renderer must still
/// fail closed (black) on allocation/upload errors and omit client layers.
/// Background uses Veyra's existing wallpaper, never the reference image.
pub fn render_lock_screen(
    l: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &LockScreenView,
) -> Option<Layer> {
    if view.screen == SessionScreen::Desktop || scale == 0 {
        return None;
    }
    let mut p = Painter::new(l.width, l.height, scale, fonts)?;
    p.pixmap_mut().fill(rgba(0, 255));
    if view.screen == SessionScreen::Sleeping {
        return Some(Layer {
            pixmap: p.finish(),
            x: 0,
            y: 0,
        });
    }
    // Fill the full physical output by crop-to-cover (never stretch the
    // wallpaper aspect or read a previous client/desktop framebuffer).
    if let Some(source)=if view.screen==SessionScreen::Login{login_wallpaper(dark)}else{wallpaper(dark)} {
        let (w, h) = (
            p.pixmap_mut().width() as f32,
            p.pixmap_mut().height() as f32,
        );
        let k = (w / source.width() as f32).max(h / source.height() as f32);
        let transform = Transform::from_row(
            k,
            0.,
            0.,
            k,
            (w - source.width() as f32 * k) * 0.5,
            (h - source.height() as f32 * k) * 0.5,
        );
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        p.pixmap_mut()
            .draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    }
    // Gentle top and bottom quieting preserves the centered clock and user
    // over either wallpaper, without a modal card or heavy global blur.
    let (w, h) = (l.width as f32, l.height as f32);
    let tf = Transform::from_scale(scale as f32, scale as f32);
    if let Some(canvas) = svg_rect(0., 0., w, h, 0.) {
        linear(
            p.pixmap_mut(),
            &canvas,
            (0., 0.),
            (0., h),
            vec![
                stop(0.,0x10111b,if view.screen==SessionScreen::Login{18}else{74}),
                stop(0.26,0x10111b,if view.screen==SessionScreen::Login{12}else{48}),
                stop(0.52,0x10111b,8),
                stop(0.78,0x10111b,if view.screen==SessionScreen::Login{17}else{34}),
                stop(1.,0x10111b,if view.screen==SessionScreen::Login{46}else{84}),
            ],
            tf,
        );
    }
    let g = geometry(l);
    let white = rgb(if dark { 0xe9edf7 } else { 0xffe9d5 });
    if view.screen == SessionScreen::Ending {
        center_text(
            &mut p,
            "Завершение сеанса Veyra",
            g.center_x,
            h * 0.5,
            22.,
            TextWeight::Medium,
            (w - 20.).max(1.),
            white,
            true,
        );
        return Some(Layer {
            pixmap: p.finish(),
            x: 0,
            y: 0,
        });
    }
    draw_status(&mut p, l, view, scale);
    glass_text(
        &mut p,
        fonts,
        &view.date,
        g.center_x,
        g.date_baseline,
        g.date_size,
        TextWeight::SemiBold,
        (w - 20.).max(1.),
        scale,
        dark,
        false,
    )?;
    glass_text(
        &mut p,
        fonts,
        &view.time,
        g.center_x+1.,
        g.time_baseline,
        g.time_size,
        TextWeight::SemiBold,
        (w - 20.).max(1.),
        scale,
        dark,
        true,
    )?;
    let demo = view.auth.mode == SessionAuthMode::Demo;
    let identity = view.account_name.as_deref().unwrap_or(if demo && !view.auth.native {
        "Демо-сеанс Veyra"
    } else {
        "Сеанс Veyra"
    });
    if let Some(button) = session_primary_button(l, view.screen) {
        let mut group = g;
        let field = if view.auth.mode == SessionAuthMode::Password {
            session_password_field(l, view.screen)
        } else {
            None
        };
        if let Some(field) = field {
            group.avatar_size=(h*0.047).clamp(26.,65.).min(w*0.18);
            group.name_baseline = field.y as f32 - 15.;
            group.avatar_y = group.name_baseline - group.name_size - 13. - group.avatar_size;
        }
        if let Some(field)=field{
            draw_password_field(&mut p,field,view.auth,scale,view.language,view.caps_lock)?;
        }
        draw_avatar(&mut p, group, scale, dark)?;
        center_text(
            &mut p,
            identity,
            group.center_x,
            group.name_baseline,
            group.name_size,
            TextWeight::SemiBold,
            (w - 16.).max(1.),
            rgb(0xffffff),
            true,
        );
        if let Some(field) = field {
            if let Some(submit)=session_submit_button(l,view.screen,view.auth.mode){
                draw_password_submit(&mut p,submit,view,scale)?;
            }
            let (mut notice,mut color)=auth_notice(view.auth,view.language);
            if view.password_help_open&&session_password_help_available(view.auth){
                notice=view.language.say("Проверьте раскладку и Caps Lock.\nВведите пароль учётной записи.",
                    "Check keyboard layout and Caps Lock.\nEnter your account password.",
                    "Перевірте розкладку та Caps Lock.\nВведіть пароль облікового запису.").into();
                color=rgb(0xf4f2f0);
            }
            if let Some(message)=view.power_notice.filter(|_|view.auth.feedback==SessionAuthFeedback::Ready){notice=message.into();color=rgb(0xffd5b1);}
            for (i,line) in notice.lines().take(2).enumerate(){
                center_text(&mut p,line,g.center_x,(field.y as f32+field.height as f32+15.+i as f32*12.).min(h-5.),
                    (g.name_size-2.).clamp(9.,13.),TextWeight::Medium,(w-12.).max(1.),color,true);
            }
            if let Some(message)=view.preview_notice{
                center_text(&mut p,message,g.center_x,h-9.,10.,TextWeight::Regular,(w-12.).max(1.),rgb(0xffd5b1),true);
            }
            return Some(Layer{pixmap:p.finish(),x:0,y:0});
        }
        if view.auth.mode == SessionAuthMode::Unavailable {
            // Invalid/unavailable configuration is fail-closed, not a
            // deceptive fallback to the unauthenticated demo button.
            let (notice, color) = auth_notice(view.auth,view.language);
            center_text(
                &mut p,
                &notice,
                g.center_x,
                button.y as f32 + button.height as f32 * 0.5 + 4.,
                g.name_size,
                TextWeight::Medium,
                (w - 12.).max(1.),
                color,
                true,
            );
            center_text(
                &mut p,
                view.language.say("Проверьте конфигурацию Veyra","Check Veyra configuration","Перевірте конфігурацію Veyra"),
                g.center_x,
                g.disclaimer_baseline,
                (g.name_size - 2.).max(9.),
                TextWeight::Regular,
                (w - 12.).max(1.),
                rgb(0xe0e3eb),
                true,
            );
            return Some(Layer {
                pixmap: p.finish(),
                x: 0,
                y: 0,
            });
        }
        let r = button.height as f32 * 0.5;
        let shape = svg_rect(
            button.x as f32,
            button.y as f32,
            button.width as f32,
            button.height as f32,
            r,
        )?;
        let enabled = auth_enabled(view.auth);
        let (coat_top, coat_bottom, stroke) = if !enabled {
            (24, 18, 65)
        } else if view.primary_pressed {
            (39, 31, 92)
        } else if view.primary_hovered || view.primary_focused {
            (86, 65, 145)
        } else {
            (61, 45, 104)
        };
        linear(
            p.pixmap_mut(),
            &shape,
            (button.x as f32, button.y as f32),
            (button.x as f32, button.y as f32 + button.height as f32),
            vec![
                stop(0., 0xffffff, coat_top),
                stop(1., 0x9aaac6, coat_bottom),
            ],
            tf,
        );
        outlined(p.pixmap_mut(), &shape, rgba(0xffffff, stroke), 0.8, tf);
        if view.primary_focused && enabled {
            // Keyboard focus is explicit: ring outside the same hit bounds,
            // without resizing or shifting the action.
            if let Some(ring) = svg_rect(
                button.x as f32 - 2.5,
                button.y as f32 - 2.5,
                button.width as f32 + 5.,
                button.height as f32 + 5.,
                r + 2.5,
            ) {
                outlined(p.pixmap_mut(), &ring, rgba(0xc5e1ff, 230), 1.5, tf);
            }
        }
        let label = if view.auth.feedback == SessionAuthFeedback::Verifying {
            view.language.say("Проверка…","Checking…","Перевірка…")
        } else if view.auth.feedback == SessionAuthFeedback::RateLimited {
            view.language.say("Подождите","Please wait","Зачекайте")
        } else if view.screen == SessionScreen::Login {
            view.language.say("Войти","Sign in","Увійти")
        } else {
            view.language.say("Разблокировать","Unlock","Розблокувати")
        };
        center_text(
            &mut p,
            label,
            g.center_x,
            button.y as f32 + button.height as f32 * 0.5 + 4.,
            (g.name_size + 1.).min(15.),
            TextWeight::Medium,
            button.width as f32 - 10.,
            rgb(if enabled { 0xffffff } else { 0xb1b6c2 }),
            true,
        );
        let (mut notice, mut color) = auth_notice(view.auth,view.language);
        if let Some(message)=view.power_notice.filter(|_| view.auth.feedback==SessionAuthFeedback::Ready) {notice=message.into();color=rgb(0xffd5b1);}
        center_text(
            &mut p,
            &notice,
            g.center_x,
            g.disclaimer_baseline,
            (g.name_size - 2.).max(9.),
            TextWeight::Regular,
            (w - 12.).max(1.),
            color,
            true,
        );
    } else {
        // Tiny outputs still identify the correct session mode.
        center_text(
            &mut p,
            identity,
            g.center_x,
            h * 0.82,
            g.name_size,
            TextWeight::Medium,
            (w - 8.).max(1.),
            rgb(0xffffff),
            true,
        );
    }
    if let Some(message)=view.preview_notice{
        center_text(&mut p,message,g.center_x,h-9.,10.,TextWeight::Regular,(w-12.).max(1.),rgb(0xffd5b1),true);
    }
    Some(Layer {
        pixmap: p.finish(),
        x: 0,
        y: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(screen: SessionScreen) -> LockScreenView {
        LockScreenView {
            screen,
            date: "Среда, 23 декабря".into(),
            time: "14:44".into(),
            battery_percent: Some(78),
            network_connected: Some(true),
            ..LockScreenView::default()
        }
    }
    #[test]
    fn login_button_geometry_shared_and_in_bounds() {
        for (w, h) in [(390, 300), (500, 500), (1000, 670), (1408, 881)] {
            let l = Layout::new(w, h);
            let g = geometry(&l);
            let b = session_primary_button(&l, SessionScreen::Locked).unwrap();
            assert_eq!(b, session_primary_button(&l, SessionScreen::Login).unwrap());
            assert!(
                b.x >= 0
                    && b.y >= 0
                    && b.x + b.width as i32 <= w as i32
                    && b.y + b.height as i32 <= h as i32
            );
            assert!(b.contains(
                f64::from(b.x) + f64::from(b.width) * 0.5,
                f64::from(b.y) + f64::from(b.height) * 0.5
            ));
            assert!(g.date_baseline < g.time_baseline && g.time_baseline < g.name_baseline);
            assert!(
                g.name_baseline < b.y as f32
                    && g.disclaimer_baseline > (b.y + b.height as i32) as f32
            );
            for screen in [
                SessionScreen::Desktop,
                SessionScreen::Sleeping,
                SessionScreen::Ending,
            ] {
                assert!(session_primary_button(&l, screen).is_none());
            }
        }
    }
    #[test]
    fn translucent_clock_retains_backdrop_and_is_not_flat_opaque_ink() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            let draw = |bg: u32| {
                let mut p = Painter::new(300, 140, scale, &fonts).unwrap();
                p.pixmap_mut().fill(rgba(bg, 255));
                glass_text(
                    &mut p,
                    &fonts,
                    "14:49",
                    150.,
                    100.,
                    90.,
                    TextWeight::SemiBold,
                    280.,
                    scale,
                    false,
                    true,
                )
                .unwrap();
                p.finish()
            };
            let a = draw(0x64584a);
            let b = draw(0x998772);
            let mut samples = std::collections::BTreeSet::new();
            let mut influenced = 0;
            for (p, q) in a.data().chunks_exact(4).zip(b.data().chunks_exact(4)) {
                assert_eq!(p[3], 255);
                if p[0] > 150 && p[1] > 140 {
                    samples.insert((p[0], p[1], p[2]));
                    if q[0] > p[0] {
                        influenced += 1;
                    }
                }
            }
            assert!(samples.len() > 16, "clock was flat opaque ink");
            assert!(
                influenced > 100,
                "wallpaper no longer contributes to numeral colour"
            );
        }
    }

    #[test]
    fn empty_password_has_no_caret_or_stripe_but_typed_mask_does(){
        let mut auth=SessionAuthView{mode:SessionAuthMode::Password,native:true,field_focused:true,..Default::default()};
        assert!(!password_caret_visible(auth));
        auth.masked_len=4;assert!(password_caret_visible(auth));
        auth.field_focused=false;assert!(!password_caret_visible(auth));
        auth.field_focused=true;auth.feedback=SessionAuthFeedback::Verifying;
        assert!(!password_caret_visible(auth));
        let fonts=Fonts::load().unwrap();
        for scale in [1,2]{
            let mut p=Painter::new(174,30,scale,&fonts).unwrap();
            p.pixmap_mut().fill(rgba(0x686b74,255));
            let empty=SessionAuthView{mode:SessionAuthMode::Password,field_focused:true,..Default::default()};
            draw_password_field(&mut p,Rect{x:0,y:0,width:174,height:30},empty,scale,LoginLanguage::Russian,false).unwrap();
            let im=p.finish();
            for y in 8*scale..22*scale {for x in 8*scale..11*scale{
                let idx=((y*im.width()+x)*4) as usize;
                assert!(im.data()[idx]<210,"unexpected leading stripe {x},{y}");
            }}
        }
    }
    #[test]
    fn primary_feedback_changes_only_button_neighborhood() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        let bounds = session_primary_button(&l, SessionScreen::Locked).unwrap();
        for scale in [1, 2] {
            let base = view(SessionScreen::Locked);
            let a = render_lock_screen(&l, scale, false, &fonts, &base).unwrap();
            for (hover, press, focus) in [
                (true, false, false),
                (true, true, false),
                (false, false, true),
            ] {
                let mut updated = base.clone();
                updated.primary_hovered = hover;
                updated.primary_pressed = press;
                updated.primary_focused = focus;
                let b = render_lock_screen(&l, scale, false, &fonts, &updated).unwrap();
                let mut changed = 0;
                let w = a.pixmap.width() as usize;
                for (i, (p, q)) in a
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .zip(b.pixmap.data().chunks_exact(4))
                    .enumerate()
                {
                    if p != q {
                        changed += 1;
                        let x = (i % w) as i32 / scale as i32;
                        let y = (i / w) as i32 / scale as i32;
                        assert!(x >= bounds.x - 5 && x <= bounds.x + bounds.width as i32 + 5);
                        assert!(y >= bounds.y - 5 && y <= bounds.y + bounds.height as i32 + 5);
                    }
                }
                assert!(changed > 20);
                assert_eq!(session_primary_button(&l, updated.screen), Some(bounds));
            }
        }
    }

    #[test]
    fn lock_source_indicator_changes_only_status_pixels() {
        use veyra_ui::input_sources::Source;
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        for scale in [1, 2] {
            let mut v = view(SessionScreen::Locked);
            v.input_source = Some(Source::Us);
            let a = render_lock_screen(&l, scale, false, &fonts, &v).unwrap();
            v.input_source = Some(Source::Ru);
            let b = render_lock_screen(&l, scale, false, &fonts, &v).unwrap();
            let mut changed = 0;
            for (i, (p, q)) in a
                .pixmap
                .data()
                .chunks_exact(4)
                .zip(b.pixmap.data().chunks_exact(4))
                .enumerate()
            {
                if p != q {
                    changed += 1;
                    let y = i / a.pixmap.width() as usize;
                    assert!(y < 22 * scale as usize);
                }
            }
            assert!(changed > 0);
        }
    }

    #[test]
    fn clock_colon_height_and_cached_login_background(){
        let fonts=Fonts::load().unwrap();
        let layout=Layout::new(1280,800);let g=geometry(&layout);
        for scale in [1,2]{
            let mut p=Painter::new(400,150,scale,&fonts).unwrap();
            p.pixmap_mut().fill(rgba(0x584336,255));
            glass_text(&mut p,&fonts,"8:52",201.,g.time_baseline-65.,g.time_size,
                TextWeight::SemiBold,380.,scale,true,true).unwrap();
            let img=p.finish();let mut rows=Vec::new();
            for y in 40*scale as usize..130*scale as usize{
                let mut n=0;
                for x in 161*scale as usize..178*scale as usize{
                    let i=(y*img.width() as usize+x)*4;
                    let p=&img.data()[i..i+4];n+=usize::from(p[0]>125&&p[1]>100);
                }
                if n>2*scale as usize{rows.push(y as f32/scale as f32);}
            }
            let top=rows.iter().copied().filter(|y|*y<90.).collect::<Vec<_>>();
            let bottom=rows.iter().copied().filter(|y|*y>=90.).collect::<Vec<_>>();
            assert!(!top.is_empty()&&!bottom.is_empty());
            let a=(top[0]+top[top.len()-1])*0.5;
            let b=(bottom[0]+bottom[bottom.len()-1])*0.5;
            assert!((63. ..=69.).contains(&a),"upper dot center {a}");
            assert!((102. ..=109.).contains(&b),"lower dot center {b}");
        }
        let a=login_wallpaper(true).unwrap();let b=login_wallpaper(true).unwrap();
        assert!(std::ptr::eq(a,b));assert_eq!((a.width(),a.height()),(2560,1600));
        assert!(a.data().chunks_exact(4).all(|p|p[3]==255));
        assert!(!std::ptr::eq(a,wallpaper(true).unwrap()));
    }

    #[test]
    fn measured_golden_gate_clock_span_and_ambient_hue(){
        let fonts=Fonts::load().unwrap();
        let layout=Layout::new(1280,800);let g=geometry(&layout);
        for scale in [1,2] {
            let mut painter=Painter::new(400,150,scale,&fonts).unwrap();
            painter.pixmap_mut().fill(rgba(0x584336,255));
            glass_text(&mut painter,&fonts,"8:52",201.,g.time_baseline-65.,g.time_size,
                TextWeight::SemiBold,380.,scale,false,true).unwrap();
            let image=painter.finish();
            let mut xmin=usize::MAX;let mut xmax=0;let mut ymin=usize::MAX;let mut ymax=0;
            let mut warm_pixels=0usize;
            for (i,p) in image.data().chunks_exact(4).enumerate(){
                assert_eq!(p[3],255);
                if p[0]>130&&p[1]>110&&p[2]>95{
                    let x=i%image.width() as usize;let y=i/image.width() as usize;
                    xmin=xmin.min(x);xmax=xmax.max(x);ymin=ymin.min(y);ymax=ymax.max(y);
                    if p[0].saturating_sub(p[2])>32{warm_pixels+=1;}
                }
            }
            let width=(xmax-xmin+1) as f32/scale as f32;
            let height=(ymax-ymin+1) as f32/scale as f32;
            // Measured original mask 216×82 at 1280×800. Allow for
            // original freely licensed Inter outlines and rasterization.
            assert!((211. ..=221.).contains(&width),"clock width {width}");
            assert!((78. ..=85.).contains(&height),"clock height {height}");
            assert!(warm_pixels>100*scale as usize*scale as usize);
        }
    }

    #[test]
    fn help_is_available_only_for_editable_empty_password(){
        let fonts=Fonts::load().unwrap();
        let l=Layout::new(390,300);
        let mut v=view(SessionScreen::Login);
        assert!(!session_password_help_available(v.auth));
        v.auth=SessionAuthView{mode:SessionAuthMode::Password,native:true,field_focused:true,..Default::default()};
        assert!(session_password_help_available(v.auth));
        for scale in [1,2]{
            let normal=render_lock_screen(&l,scale,true,&fonts,&v).unwrap();
            let mut help=v.clone();help.password_help_open=true;
            let open=render_lock_screen(&l,scale,true,&fonts,&help).unwrap();
            assert_ne!(normal.pixmap.data(),open.pixmap.data());
            let mut typed=v.clone();typed.auth.masked_len=5;
            assert!(!session_password_help_available(typed.auth));
            typed.auth.feedback=SessionAuthFeedback::Verifying;typed.auth.masked_len=0;
            assert!(!session_password_help_available(typed.auth));
        }
    }
    #[test]
    fn golden_gate_password_geometry_caps_and_arrow_follow_real_state(){
        let fonts=Fonts::load().unwrap();
        let layout=Layout::new(1280,800);
        let field=session_password_field(&layout,SessionScreen::Login).unwrap();
        assert_eq!((field.width,field.height,field.y),(140,24,712));
        let submit=session_submit_button(&layout,SessionScreen::Login,SessionAuthMode::Password).unwrap();
        assert_eq!((submit.width,submit.height),(24,24));
        assert!(!field.contains((submit.x+12) as f64,(submit.y+12) as f64));
        assert!(session_submit_button(&layout,SessionScreen::Login,SessionAuthMode::Unavailable).is_none());
        for scale in [1,2] {
            let mut v=view(SessionScreen::Login);
            v.auth=SessionAuthView{mode:SessionAuthMode::Password,native:true,field_focused:true,..Default::default()};
            let empty=render_lock_screen(&layout,scale,true,&fonts,&v).unwrap();
            v.auth.masked_len=6;
            let filled=render_lock_screen(&layout,scale,true,&fonts,&v).unwrap();
            let mut arrow_pixels=0;
            let stride=empty.pixmap.width() as usize;
            for y in submit.y as usize*scale as usize..(submit.y as usize+submit.height as usize)*scale as usize {
                for x in submit.x as usize*scale as usize..(submit.x as usize+submit.width as usize)*scale as usize {
                    let i=(y*stride+x)*4;
                    arrow_pixels+=usize::from(empty.pixmap.data()[i..i+4]!=filled.pixmap.data()[i..i+4]);
                }
            }
            assert!(arrow_pixels>25);
            v.caps_lock=true;
            let caps=render_lock_screen(&layout,scale,true,&fonts,&v).unwrap();
            let mut changed=0;
            for (i,(a,b)) in filled.pixmap.data().chunks_exact(4).zip(caps.pixmap.data().chunks_exact(4)).enumerate(){
                if a!=b{changed+=1;let x=(i%stride)/scale as usize;let y=(i/stride)/scale as usize;
                    assert!(field.contains(x as f64,y as f64));}
            }
            assert!(changed>15);
            assert!(caps.pixmap.data().chunks_exact(4).all(|p|p[3]==255));
        }
    }

    #[test]
    fn secure_field_and_submit_are_distinct_fail_closed_states() {
        let fonts = Fonts::load().unwrap();
        for (width, height) in [(390, 300), (500, 500), (1000, 670)] {
            let layout = Layout::new(width, height);
            let button = session_submit_button(&layout, SessionScreen::Locked,SessionAuthMode::Password).unwrap();
            let field = session_password_field(&layout, SessionScreen::Locked).unwrap();
            assert!(field.x >= 0 && field.y >= 0 && field.x + field.width as i32 <= width as i32);
            assert!(field.x + (field.width as i32) < button.x);
            assert_eq!(field.y,button.y);
            assert!(button.x+button.width as i32<=width as i32);
            assert!(session_password_field(&layout, SessionScreen::Sleeping).is_none());
        }
        let layout = Layout::new(390, 300);
        for scale in [1, 2] {
            let mut auth = view(SessionScreen::Locked);
            let demo = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            auth.auth = SessionAuthView {
                mode: SessionAuthMode::Password,
                field_focused: true,
                ..Default::default()
            };
            let ready = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(ready.pixmap.data(), demo.pixmap.data());
            auth.auth.masked_len = 8;
            let masked = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(masked.pixmap.data(), ready.pixmap.data());
            auth.auth.feedback = SessionAuthFeedback::Invalid;
            let invalid = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(invalid.pixmap.data(), masked.pixmap.data());
            auth.auth.feedback = SessionAuthFeedback::Verifying;
            assert!(!auth_enabled(auth.auth));
            let verifying = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(verifying.pixmap.data(), invalid.pixmap.data());
            auth.auth.mode = SessionAuthMode::Unavailable;
            let unavailable = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert!(!auth_enabled(auth.auth));
            assert_ne!(unavailable.pixmap.data(), demo.pixmap.data());
            assert!(
                unavailable
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[3] == 255)
            );
        }
    }

    #[test]
    fn lock_pixels_are_opaque_wallpaper_and_sleep_is_black() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        for dark in [false, true] {
            for scale in [1, 2] {
                let a = render_lock_screen(&l, scale, dark, &fonts, &view(SessionScreen::Locked))
                    .unwrap();
                assert_eq!(
                    (a.pixmap.width(), a.pixmap.height()),
                    (390 * scale, 300 * scale)
                );
                assert!(a.pixmap.data().chunks_exact(4).all(|p| p[3] == 255));
                assert!(a.pixmap.data().chunks_exact(4).any(|p| p[0] > 100));
                let mut changed = view(SessionScreen::Locked);
                changed.time = "14:45".into();
                let b = render_lock_screen(&l, scale, dark, &fonts, &changed).unwrap();
                assert_ne!(a.pixmap.data(), b.pixmap.data());
                let sleep =
                    render_lock_screen(&l, scale, dark, &fonts, &view(SessionScreen::Sleeping))
                        .unwrap();
                assert!(
                    sleep
                        .pixmap
                        .data()
                        .chunks_exact(4)
                        .all(|p| p == [0, 0, 0, 255])
                );
            }
        }
        assert!(render_lock_screen(&l, 1, false, &fonts, &view(SessionScreen::Desktop)).is_none());
    }
}
