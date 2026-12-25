//! Explicit per-item cross-volume conflict card. The worker owns the opaque
//! decision token and all filesystem authority. Closing the card is Stop,
//! never a request to overwrite or a choice for some later conflict.
use super::*;
use crate::{file_operations::volume_transfer::{Conflict,ConflictChoice},
    workflow_panel::{self as ui,Button,Card,Hit as UiHit,Row}};

pub(super) struct Panel {
    pub card:Card,
    id:u64,
}
impl Panel {
    pub(super) fn new(conflict:&Conflict)->Self{
        let operation=if conflict.moving{"Перенос"}else{"Копирование"};
        let mut card=Card::new("Имя уже занято",format!("{operation} · {} из {}",conflict.position,conflict.total));
        card.rows=vec![
            Row{title:view::escaped_copy_name(&conflict.name),detail:"В папке назначения уже есть объект с таким именем.".into()},
            Row{title:"Сохранить оба".into(),detail:"Публикует новый объект под свободным именем.".into()},
            Row{title:"Пропустить".into(),detail:"Оставляет оба существующих объекта без изменений.".into()},
        ];
        card.buttons=vec![
            Button{title:"Остановить".into(),enabled:true,destructive:false},
            Button{title:"Пропустить".into(),enabled:true,destructive:false},
            Button{title:"Сохранить оба".into(),enabled:true,destructive:false},
        ];
        card.footer="Существующие файлы не заменяются. Enter и Esc — остановить.".into();
        Self{card,id:conflict.id}
    }
}

impl App {
    pub(super) fn present_cross_conflict(&mut self,conflict:Conflict){
        if !self.cross_pending{
            if let Some(worker)=&self.cross_worker{worker.cancel();}
            return;
        }
        if let Some(old)=&self.cross_conflict{
            // The worker should never present a different unresolved token.
            // An inconsistent queue must fail closed instead of retargeting
            // a pointer press that is already armed for another item.
            if old.id==conflict.id{return;}
            if let Some(worker)=&self.cross_worker{worker.cancel();}
            self.clear_cross_conflict();
            return;
        }
        self.close_panel();
        self.dismiss_context();
        self.pressed=None;self.pressed_entry=None;self.blank_pressed=false;
        if self.trace{println!("files volume conflict id={} position={} total={} moving={}",conflict.id,conflict.position,conflict.total,conflict.moving);}
        self.cross_conflict=Some(Panel::new(&conflict));
        self.dirty=true;
    }
    pub(super) fn clear_cross_conflict(&mut self){
        if self.cross_conflict.take().is_some(){self.dirty=true;}
    }
    fn choose_cross_conflict(&mut self,choice:ConflictChoice){
        let Some(panel)=self.cross_conflict.take()else{return;};
        let success=self.cross_pending&&self.cross_worker.as_ref().is_some_and(|w|w.resolve(panel.id,choice));
        if success{
            if self.trace{println!("files volume conflict choice={choice:?} id={}",panel.id);}
        }else{
            if let Some(worker)=&self.cross_worker{worker.cancel();}
            if self.trace{println!("files volume conflict stale id={}",panel.id);}
        }
        self.dirty=true;
    }
    pub(super) fn cross_conflict_key(&mut self,event:&KeyEvent)->bool{
        if self.cross_conflict.is_none(){return false;}
        match event.keysym{
            Keysym::Return|Keysym::KP_Enter|Keysym::Escape=>self.choose_cross_conflict(ConflictChoice::Stop),
            _=>{},
        }
        true
    }
    pub(super) fn cross_conflict_pointer(&mut self,event:&PointerEvent)->bool{
        let Some(panel)=self.cross_conflict.as_mut()else{return false;};
        let hit=ui::Layout::new(self.size,&panel.card).hit(&panel.card,event.position);
        let action=match event.kind{
            PointerEventKind::Enter{..}|PointerEventKind::Motion{..}=>{panel.card.hover=hit;None}
            PointerEventKind::Leave{..}=>{panel.card.hover=None;panel.card.pressed=None;None}
            PointerEventKind::Press{button:0x110,..}=>{panel.card.pressed=hit;None}
            PointerEventKind::Release{button:0x110,..}=>panel.card.pressed.take().filter(|armed|Some(*armed)==hit),
            PointerEventKind::Axis{vertical,..}=>{let n=if vertical.absolute!=0.{vertical.absolute}else{f64::from(vertical.discrete)};
                if n!=0.{panel.card.scroll(self.size,if n>0.{3}else{-3});}None}
            _=>None,
        };
        match action{
            Some(UiHit::Close|UiHit::Button(0))=>self.choose_cross_conflict(ConflictChoice::Stop),
            Some(UiHit::Button(1))=>self.choose_cross_conflict(ConflictChoice::Skip),
            Some(UiHit::Button(2))=>self.choose_cross_conflict(ConflictChoice::KeepBoth),
            _=>{},
        }
        self.dirty=true;
        true
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn card_three_actions_share_exact_hit_geometry_even_at_minimum(){
        let panel=Panel::new(&Conflict{id:42,name:"sample".into(),position:1,total:2,moving:true});
        assert_eq!(panel.card.buttons.iter().map(|b|b.title.as_str()).collect::<Vec<_>>(),
            vec!["Остановить","Пропустить","Сохранить оба"]);
        for size in [(708,413),(380,230)]{
            // Actual hit map for each button. Their order can't reverse.
            let layout=ui::Layout::new(size,&panel.card);
            let mut first=[None;3];
            let y=f64::from(size.1)-34.;
            for x in 0..size.0{
                if let Some(UiHit::Button(i))=layout.hit(&panel.card,(f64::from(x),y)){
                    first[i].get_or_insert(x);
                }
            }
            assert!(first[0].is_some()&&first[0]<first[1]&&first[1]<first[2]);
        }
    }
}
