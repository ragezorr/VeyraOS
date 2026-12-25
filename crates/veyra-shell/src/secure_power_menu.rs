//! Pure pre-login and secure-screen power-menu artwork/hit testing.
use crate::{Layout,LoginLanguage,Rect,SessionAction};
use veyra_ui::{Box2,Fonts,Icon,Painter,Pixmap,TextWeight,rgb};
use tiny_skia::{PixmapPaint,Transform};
pub const ACTIONS:[SessionAction;3]=[SessionAction::Sleep,SessionAction::Restart,SessionAction::Shutdown];
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Menu { #[default] Closed, List, Confirm(usize), Working, Failed }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Hit { Toggle, Row(usize), Cancel, Confirm, Dismiss }
fn rect(x:i32,y:i32,width:u32,height:u32)->Rect { Rect{x,y,width,height} }
pub fn trigger(l:&Layout)->Rect {crate::secure_power_cell(l)}
fn panel(l:&Layout,menu:Menu)->Rect {
    let w=if menu==Menu::List{205}else{280}.min(l.bar().width.saturating_sub(16));
    rect(l.bar().width as i32-w as i32-10,29,w,if menu==Menu::List{112}else{141})
}
pub fn bounds(l:&Layout,menu:Menu,hit:Hit)->Option<Rect>{
    if hit==Hit::Toggle{return Some(trigger(l))}
    let r=panel(l,menu);
    match (menu,hit){
        (Menu::List,Hit::Row(i)) if i<3=>Some(rect(r.x+5,r.y+6+(i as i32)*33,r.width-10,33)),
        (Menu::Confirm(_),Hit::Cancel)|(Menu::Failed,Hit::Cancel)=>Some(rect(r.x+11,r.y+103,(r.width-30)/2,28)),
        (Menu::Confirm(_),Hit::Confirm)=>Some(rect(r.x+19+((r.width-30)/2) as i32,r.y+103,(r.width-30)/2,28)),
        _=>None,
    }
}
pub fn hit(l:&Layout,menu:Menu,xy:(f64,f64))->Option<Hit>{
    [Hit::Toggle,Hit::Row(0),Hit::Row(1),Hit::Row(2),Hit::Cancel,Hit::Confirm].into_iter()
        .find(|h|bounds(l,menu,*h).is_some_and(|r|r.contains(xy.0,xy.1)))
        .or_else(||(menu!=Menu::Closed&&!panel(l,menu).contains(xy.0,xy.1)).then_some(Hit::Dismiss))
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct View {pub menu:Menu,pub available:[bool;3],pub hover:Option<Hit>,pub preview:bool}
/// No row selection alone can execute an action. Native callers recheck the
/// active session and permission after explicit confirmation.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Selection{Open,Close,Ask(usize),Execute(usize),Ignore}
pub fn selection(menu:Menu,hit:Hit,available:[bool;3])->Selection{
    match (menu,hit){
        (Menu::Working,_)=>Selection::Ignore,
        (Menu::Closed,Hit::Toggle)=>Selection::Open,
        (Menu::Closed,_)=>Selection::Ignore,
        (_,Hit::Toggle|Hit::Cancel|Hit::Dismiss)=>Selection::Close,
        (Menu::List,Hit::Row(i)) if available.get(i)==Some(&true)=>Selection::Ask(i),
        (Menu::Confirm(i),Hit::Confirm) if available.get(i)==Some(&true)=>Selection::Execute(i),
        _=>Selection::Ignore,
    }
}
#[cfg(test)]
mod transition_tests{
    use super::*;
    #[test]fn explicit_confirm_only_and_disabled_actions(){
        for i in 0..3{
            assert_eq!(selection(Menu::Closed,Hit::Row(i),[true;3]),Selection::Ignore);
            assert_eq!(selection(Menu::List,Hit::Row(i),[true;3]),Selection::Ask(i));
            assert_eq!(selection(Menu::List,Hit::Row(i),[false;3]),Selection::Ignore);
            assert_eq!(selection(Menu::Confirm(i),Hit::Confirm,[true;3]),Selection::Execute(i));
            assert_eq!(selection(Menu::Confirm(i),Hit::Confirm,[false;3]),Selection::Ignore);
            assert_eq!(selection(Menu::Confirm(i),Hit::Cancel,[true;3]),Selection::Close);
        }
        assert_eq!(selection(Menu::Working,Hit::Toggle,[true;3]),Selection::Ignore);
    }
}

fn label(l:LoginLanguage,i:usize)->&'static str {
    match i{0=>l.say("Режим сна","Sleep","Режим сну"),1=>l.say("Перезагрузка","Restart","Перезавантаження"),_=>l.say("Выключение","Shut down","Вимкнення")}
}
pub fn paint(image:&mut Pixmap,l:&Layout,scale:u32,fonts:&Fonts,language:LoginLanguage,menu:Menu,available:[bool;3],hover:Option<Hit>,preview:bool)->Option<()>{
    crate::paint_secure_power_status(image,l,scale,menu!=Menu::Closed||hover==Some(Hit::Toggle));
    if menu==Menu::Closed{return Some(())}
    let b=panel(l,menu);let w=b.width as f32;let h=b.height as f32;
    crate::glass_material::paint_secure_menu_glass(image,b,scale);
    let mut p=Painter::new(b.width,b.height,scale,fonts)?;
    // Outline and text on top of the shared CC optic, not an opaque plate.
    let mut path=tiny_skia::PathBuilder::new();let r=12.;
    path.move_to(r,0.);path.line_to(w-r,0.);path.quad_to(w,0.,w,r);path.line_to(w,h-r);path.quad_to(w,h,w-r,h);
    path.line_to(r,h);path.quad_to(0.,h,0.,h-r);path.line_to(0.,r);path.quad_to(0.,0.,r,0.);path.close();
    let path=path.finish()?;
    let mut paint=tiny_skia::Paint::default();paint.set_color_rgba8(42,43,47,224);
    let tf=Transform::from_scale(scale as f32,scale as f32);

    paint.set_color_rgba8(255,255,255,70);p.pixmap_mut().stroke_path(&path,&paint,&tiny_skia::Stroke{width:0.8,..Default::default()},tf,None);
    let white=rgb(0xf8f8f8);
    if menu==Menu::List {
        for i in 0..3{
            let y=6.+i as f32*33.;
            if available[i]&&hover==Some(Hit::Row(i)){p.fill(Box2::at(5.,y,w-10.,33.),7.,rgb(0x656975));}
            let ink=if available[i]{white}else{rgb(0xa1a1a4)};
            if i==1{
                // A distinct circular-arrow restart glyph, not two power symbols.
                let (cx,cy)=(22.,y+16.);
                let mut arc=tiny_skia::PathBuilder::new();
                arc.move_to(cx+4.8,cy-4.);arc.cubic_to(cx+8.,cy+0.5,cx+3.8,cy+6.7,cx-1.,cy+6.);
                arc.cubic_to(cx-7.3,cy+5.2,cx-7.8,cy-3.4,cx-1.5,cy-5.8);
                arc.cubic_to(cx+0.3,cy-6.4,cx+2.5,cy-6.1,cx+4.8,cy-4.);
                arc.move_to(cx+0.9,cy-3.5);arc.line_to(cx+5.5,cy-3.5);arc.line_to(cx+5.5,cy-8.);
                let mut pen=tiny_skia::Paint::default();pen.set_color_rgba8(ink[0],ink[1],ink[2],255);
                p.pixmap_mut().stroke_path(&arc.finish()?,&pen,&tiny_skia::Stroke{width:1.35,line_cap:tiny_skia::LineCap::Round,line_join:tiny_skia::LineJoin::Round,..Default::default()},tf,None);
            }else{p.icon(if i==0{Icon::Moon}else{Icon::Power},Box2::at(14.,y+8.,16.,16.),[ink[0],ink[1],ink[2],255]);}
            p.text_over(label(language,i),(41.,y+21.),13.,TextWeight::Medium,ink);
        }
    }else{
        let (title,notice)=match menu{
            Menu::Confirm(i)=>(label(language,i),if preview{language.say("Только демонстрация, не действие на ПК.","Preview only, no host action.","Лише демонстрація, без дії на ПК.")}else{language.say("Подтвердите действие для компьютера.","Confirm this action for the computer.","Підтвердіть дію для комп’ютера.")}),
            Menu::Working=>(language.say("Выполняется…","Working…","Виконується…"),""),
            _=>(language.say("Действие недоступно","Action unavailable","Дія недоступна"),language.say("Системная служба не разрешила действие.","The system service refused the action.","Системна служба не дозволила дію.")),
        };
        p.text_over(title,(13.,29.),15.,TextWeight::SemiBold,white);
        let size=12.;let mut line=String::new();let mut n=0;
        for word in notice.split_whitespace(){let next=if line.is_empty(){word.to_owned()}else{format!("{line} {word}")};if p.measure_weight(&next,size,TextWeight::Regular)>w-26.&&!line.is_empty(){p.text_over(&line,(13.,52.+n as f32*15.),size,TextWeight::Regular,white);n+=1;line=word.into();}else{line=next;}}
        p.text_over(&line,(13.,52.+n as f32*15.),size,TextWeight::Regular,white);
        for (button,caption) in [(Hit::Cancel,language.say("Отмена","Cancel","Скасувати")),(Hit::Confirm,language.say("Подтвердить","Confirm","Підтвердити"))]{
            if let Some(r)=bounds(l,menu,button){
                let x=(r.x-b.x) as f32;let y=(r.y-b.y) as f32;let rw=r.width as f32;
                p.fill(Box2::at(x,y,rw,r.height as f32),7.,rgb(if hover==Some(button){0x727581}else if button==Hit::Confirm{0x535763}else{0x484b51}));
                let tw=p.measure_weight(caption,12.,TextWeight::Medium);
                p.text_over(caption,(x+(rw-tw)*0.5,y+18.),12.,TextWeight::Medium,white);
            }
        }
    }
    image.draw_pixmap(b.x*scale as i32,b.y*scale as i32,p.finish().as_ref(),&PixmapPaint::default(),Transform::identity(),None);Some(())
}
