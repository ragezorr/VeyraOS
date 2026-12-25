//! Shared in-client workflow card for real search, metadata, rename and
//! destructive confirmations. Presentation only; no filesystem or IPC.
use veyra_ui::{Box2, ChromePalette, Fonts, Painter, Pixmap, rgb};
use crate::view::clip_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Close,
    Field(usize),
    Row(usize),
    Button(usize),
}
#[derive(Clone, Debug)]
pub struct Field {
    pub label: String,
    pub value: String,
    pub placeholder: String,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub detail: String,
}
#[derive(Clone, Debug)]
pub struct Button {
    pub title: String,
    pub enabled: bool,
    /// Only explicit confirmed destructive actions use this color.
    pub destructive: bool,
}
#[derive(Clone, Debug)]
pub struct Card {
    pub title: String,
    pub subtitle: String,
    pub fields: Vec<Field>,
    /// Compact forms can use two columns and toggle controls.
    pub field_columns: usize,
    pub toggle_fields: Vec<usize>,
    /// Keep primary button geometry unchanged, but place the last button at the left.
    pub leading_last_button: bool,
    pub focus: Option<usize>,
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
    pub offset: usize,
    pub footer: String,
    pub warning: bool,
    pub buttons: Vec<Button>,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub busy: bool,
}
impl Card {
    pub fn new(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            title: title.into(), subtitle: subtitle.into(), fields: Vec::new(), field_columns: 1, toggle_fields: Vec::new(), leading_last_button:false, focus: None,
            rows: Vec::new(), selected: None, offset: 0, footer: String::new(), warning: false,
            buttons: Vec::new(), hover: None, pressed: None, busy: false,
        }
    }
    pub fn scroll(&mut self, size: (u32,u32), delta: isize) {
        let layout=Layout::new(size,self);
        self.offset=self.offset.saturating_add_signed(delta).min(self.rows.len().saturating_sub(layout.capacity));
    }
    pub fn select(&mut self,size:(u32,u32),index:usize) {
        if index >= self.rows.len() {return;}
        self.selected=Some(index);
        let capacity=Layout::new(size,self).capacity;
        if index < self.offset {self.offset=index;}
        if index >= self.offset+capacity {self.offset=index+1-capacity;}
    }
}

pub struct Layout {
    panel: Box2,
    close: Box2,
    fields: Vec<Box2>,
    body: Box2,
    buttons: Vec<Box2>,
    capacity: usize,
    first: usize,
}
impl Layout {
    pub fn new((width,height):(u32,u32),card:&Card)->Self {
        let (w,h)=(width as f32,height as f32);
        let pw=(w-18.).clamp(100.,640.);
        let ph=(h-18.).clamp(100.,454.);
        let panel=Box2::at((w-pw)*0.5,(h-ph)*0.5,pw,ph);
        let close=Box2::at(panel.x+10.,panel.y+8.,24.,24.);
        let pad=12.;
        let field_pitch=if ph<280. {23.} else {37.};
        let field_top=panel.y+if ph<280. {45.} else {54.};
        let columns=card.field_columns.clamp(1,2);
        let field_gap=10.;
        let field_width=(pw-2.*pad-field_gap*(columns-1) as f32)/columns as f32;
        let fields=card.fields.iter().enumerate().map(|(i,_)|
            Box2::at(panel.x+pad+(i%columns) as f32*(field_width+field_gap),
                field_top+(i/columns) as f32*field_pitch,field_width,field_pitch-5.)
        ).collect::<Vec<_>>();
        let field_rows=fields.len().div_ceil(columns);
        let y=field_top+field_pitch*field_rows as f32;
        let button_y=panel.y+ph-39.;
        let bottom=button_y-23.;
        let body=Box2::at(panel.x+pad,y,pw-2.*pad,(bottom-y).max(1.));
        let capacity=(body.h/32.).floor().max(1.) as usize;
        let first=card.offset.min(card.rows.len().saturating_sub(capacity));
        let count=card.buttons.len().min(3);
        let gap=6.;
        let bw=if count==0 {0.}else{((pw-2.*pad-gap*(count-1) as f32)/(count as f32)).min(138.)};
        let bx=panel.x+pw-pad-count as f32*bw-(count.saturating_sub(1) as f32)*gap;
        let buttons=(0..count).map(|i|{
            let slot=if card.leading_last_button && count==3 {
                if i==2 {0} else {i+1}
            } else {i};
            let x=if card.leading_last_button && count==3 && i==2 {panel.x+pad}
                else{bx+slot as f32*(bw+gap)};
            Box2::at(x,button_y,bw,28.)
        }).collect();
        Self {panel,close,fields,body,buttons,capacity,first}
    }
    fn row(&self,index:usize)->Option<Box2> {
        if index<self.first || index>=self.first+self.capacity {return None;}
        let r=Box2::at(self.body.x,self.body.y+32.*(index-self.first) as f32,self.body.w,32.);
        (r.y+r.h<=self.body.y+self.body.h+0.5).then_some(r)
    }
    pub fn hit(&self,card:&Card,point:(f64,f64))->Option<Hit> {
        if self.close.contains(point) && !card.busy {return Some(Hit::Close);}
        if card.busy {return None;}
        for (index,field) in self.fields.iter().enumerate() {
            if field.contains(point) {return Some(Hit::Field(index));}
        }
        for (index,button) in self.buttons.iter().enumerate() {
            if card.buttons[index].enabled && button.contains(point) {return Some(Hit::Button(index));}
        }
        for index in self.first..(self.first+self.capacity).min(card.rows.len()) {
            if self.row(index).is_some_and(|r|r.contains(point)) {return Some(Hit::Row(index));}
        }
        None
    }
    pub fn visible_rows(&self)->std::ops::Range<usize> {self.first..self.first+self.capacity}
}

pub fn paint(image:&mut Pixmap,size:(u32,u32),scale:u32,dark:bool,fonts:&Fonts,card:&Card) {
    let l=Layout::new(size,card);
    let Some(mut p)=Painter::new(size.0,size.1,scale,fonts) else {return;};
    let pal=ChromePalette::new(dark);
    let (x,y,w,h)=(l.panel.x,l.panel.y,l.panel.w,l.panel.h);
    p.fill(Box2::at(x-2.,y+3.,w+4.,h+2.),15.,rgb(if dark {0x15161a}else{0xd9dbe0}));
    p.fill(l.panel,14.,pal.rail_edge);
    p.fill(l.panel.inset(1.),13.,pal.surface);
    p.fill(Box2::at(x+1.,y+1.,w-2.,50.),13.,pal.toolbar);
    p.fill(l.close,12.,if card.hover==Some(Hit::Close) && !card.busy {pal.selection}else{pal.rail_edge});
    p.center("×",l.close.x+12.,l.close.y+17.,16.,true,if card.busy{pal.muted}else{pal.ink});
    let title=clip_text(&p,&card.title,15.,w-51.,true);
    p.text(&title,x+43.,y+23.,15.,true,pal.ink);
    let subtitle=clip_text(&p,&card.subtitle,10.5,w-50.,false);
    p.text(&subtitle,x+43.,y+40.,10.5,false,pal.muted);
    for (i,r) in l.fields.iter().enumerate() {
        let field=&card.fields[i];
        let label=clip_text(&p,&field.label,11.,r.w*0.29,true);
        p.text(&label,r.x+1.,r.y+16.,11.,true,pal.muted);
        let lx=(r.w*0.29).clamp(48.,146.).min(r.w*0.45);
        let entry=Box2::at(r.x+lx,r.y,r.w-lx,r.h);
        let focused=card.focus==Some(i);
        if card.toggle_fields.contains(&i) {
            let checked=field.value=="Да";
            let side=entry.h.min(18.);
            let box_=Box2::at(entry.x+2.,entry.y+(entry.h-side)*0.5,side,side);
            p.fill(box_,4.,if focused||checked{pal.accent}else{pal.rail_edge});
            p.fill(box_.inset(1.),3.,if checked{pal.accent}else{pal.surface});
            if checked {p.center("✓",box_.x+side*0.5,box_.y+side*0.74,side*0.85,true,rgb(0xffffff));}
            let text=clip_text(&p,if checked{"Да"}else{"Нет"},11.,entry.w-side-8.,false);
            p.text(&text,box_.x+side+5.,entry.y+entry.h*0.5+4.,11.,false,pal.ink);
            continue;
        }
        p.fill(entry,7.,if focused{pal.accent}else{pal.rail_edge});
        p.fill(entry.inset(if focused{1.5}else{1.}),6.,pal.surface);
        let empty=field.value.is_empty();
        let text=clip_text(&p,if empty{&field.placeholder}else{&field.value},12.,entry.w-16.,false);
        p.text(&text,entry.x+7.,entry.y+entry.h*0.5+4.,12.,false,if empty{pal.muted}else{pal.ink});
        if focused && !empty && !card.busy {
            let caret=(entry.x+7.+p.measure(&text,12.,false)+1.).min(entry.x+entry.w-4.);
            p.fill(Box2::at(caret,entry.y+5.,1.,(entry.h-10.).max(1.)),0.,pal.accent);
        }
    }
    for i in l.first..(l.first+l.capacity).min(card.rows.len()) {
        let Some(r)=l.row(i) else {continue;};
        let row=&card.rows[i];
        let selected=card.selected==Some(i);
        if selected || card.hover==Some(Hit::Row(i)) {
            p.fill(r.inset(1.),6.,if selected{pal.accent}else{pal.selection});
        }
        let title=clip_text(&p,&row.title,12.,r.w-14.,false);
        let detail=clip_text(&p,&row.detail,10.5,r.w-14.,false);
        p.text(&title,r.x+7.,r.y+13.,12.,false,if selected{rgb(0xffffff)}else{pal.ink});
        p.text(&detail,r.x+7.,r.y+27.,10.5,false,if selected{rgb(0xe8f1ff)}else{pal.muted});
    }
    if card.rows.len()>l.capacity {
        let progress=l.first as f32/(card.rows.len()-l.capacity).max(1) as f32;
        let thumb=(l.body.h*l.capacity as f32/card.rows.len() as f32).max(8.).min(l.body.h);
        p.fill(Box2::at(l.body.x+l.body.w-3.,l.body.y+progress*(l.body.h-thumb),2.5,thumb),1.,pal.muted);
    }
    let footer=clip_text(&p,&card.footer,11.,w-25.,false);
    p.text(&footer,x+12.,y+h-48.,11.,false,if card.warning{rgb(if dark{0xffb3a9}else{0x9b3028})}else{pal.muted});
    for (i,r) in l.buttons.iter().enumerate() {
        let b=&card.buttons[i];
        let active=b.enabled&&!card.busy;
        let hovered=active && card.hover==Some(Hit::Button(i));
        let pressed=active && card.pressed==Some(Hit::Button(i));
        let fill=if !active{pal.rail_edge}else if b.destructive{rgb(if pressed{0xa12628}else{0xce383c})}
            else if hovered||pressed{pal.accent}else{pal.selection};
        p.fill(*r,8.,fill);
        let ink=if !active{pal.muted}else if b.destructive||hovered||pressed{rgb(0xffffff)}else{pal.ink};
        let text=clip_text(&p,&b.title,11.5,r.w-10.,true);
        p.center(&text,r.x+r.w*0.5,r.y+19.,11.5,true,ink);
    }
    image.draw_pixmap(0,0,p.finish().as_ref(),&tiny_skia::PixmapPaint::default(),tiny_skia::Transform::identity(),None);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advanced_controls_hit_at_normal_and_min_size_without_overlap() {
        let mut card=Card::new("Filters","UTC");
        card.fields=(0..4).map(|i|Field{label:format!("Field {i}"),value:"".into(),placeholder:"".into()}).collect();
        card.field_columns=2;card.toggle_fields=vec![1];
        card.buttons=vec![Button{title:"Done".into(),enabled:true,destructive:false},Button{title:"Reset".into(),enabled:true,destructive:false}];
        let center=|r:Box2|(f64::from(r.x+r.w*0.5),f64::from(r.y+r.h*0.5));
        for size in [(380,230),(708,413),(1000,600)] {
            let l=Layout::new(size,&card);
            assert_eq!(l.fields.len(),4);
            for (i,r) in l.fields.iter().enumerate(){
                assert_eq!(l.hit(&card,center(*r)),Some(Hit::Field(i)));
                assert!(r.y+r.h<=l.buttons[0].y);
            }
            for (i,r) in l.buttons.iter().enumerate(){
                assert_eq!(l.hit(&card,center(*r)),Some(Hit::Button(i)));
            }
            card.buttons.push(Button{title:"Filters".into(),enabled:true,destructive:false});
            card.leading_last_button=true;
            let l=Layout::new(size,&card);
            assert!(l.buttons[2].x+l.buttons[2].w<=l.buttons[0].x);
            assert_eq!(l.hit(&card,center(l.buttons[2])),Some(Hit::Button(2)));
            card.buttons.pop();card.leading_last_button=false;
        }
    }

    #[test]
    fn geometry_scroll_and_button_state_share_hit_regions() {
        let mut c=Card::new("Search", "scope");
        c.fields.push(Field{label:"Name".into(),value:"".into(),placeholder:"query".into()});
        c.rows=(0..30).map(|i|Row{title:format!("Result {i}"),detail:"fixture".into()}).collect();
        c.buttons.push(Button{title:"Apply".into(),enabled:false,destructive:false});
        c.buttons.push(Button{title:"Close".into(),enabled:true,destructive:false});
        let l=Layout::new((708,413),&c);
        let center=|r:Box2|(f64::from(r.x+r.w*0.5),f64::from(r.y+r.h*0.5));
        assert_eq!(l.hit(&c,center(l.fields[0])),Some(Hit::Field(0)));
        assert_eq!(l.hit(&c,center(l.buttons[0])),None);
        assert_eq!(l.hit(&c,center(l.buttons[1])),Some(Hit::Button(1)));
        c.select((708,413),29);
        let l=Layout::new((708,413),&c);
        assert!(l.visible_rows().contains(&29));
        assert_eq!(l.hit(&c,center(l.row(29).unwrap())),Some(Hit::Row(29)));
        c.busy=true;
        assert_eq!(l.hit(&c,center(l.close)),None);
        assert_eq!(l.hit(&c,center(l.buttons[1])),None);
    }
}
