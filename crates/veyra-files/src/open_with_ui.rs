//! The chooser uses only worker-enumerated trusted candidates. No commands,
//! MIME lookups, or file operations are performed from its renderer.
use super::*;
use crate::{file_operations::Source,workflow_panel::{self as ui,Card,Row,Button,Hit as UiHit}};
pub(super) struct OpenWithUi{pub pending:Option<(u64,u64,Source)>,pub active:Option<Active>}
pub(super) struct Active{pub card:Card,choices:open_file::Choices,tab:u64,source:Source}
impl OpenWithUi{pub fn new()->Self{Self{pending:None,active:None}}}
fn button(title:&str,enabled:bool)->Button{Button{title:title.into(),enabled,destructive:false}}
impl App{
    pub(super) fn close_open_with(&mut self){let was=self.open_with.active.take().is_some();self.open_with.pending=None;if was{self.dirty=true;}}
    pub(super) fn open_with_candidate(&self,index:usize)->Option<(PathBuf,Vec<OsString>,Source)>{
        if self.selection_is_multiple()||self.open_worker.is_none()||self.open_pending.is_some(){return None;}
        let (root,parts)=self.browser.regular_file_target(index)?;
        let source=self.browser.entries.get(index)?.source.clone()?;
        source.can_copy_file().then_some((root,parts,source))
    }
    pub(super) fn open_with_menu(&mut self,index:usize){
        if !self.focused||self.session_quit_busy()||self.workflows.active.is_some()||self.organizer.active.is_some(){return;}
        let Some((root,parts,source))=self.open_with_candidate(index)else{return;};
        self.close_panel();self.close_open_with();
        self.open_sequence=self.open_sequence.wrapping_add(1);let token=self.open_sequence;
        let result=self.open_worker.as_mut().ok_or(open_file::OpenStatus::Failed).and_then(|w|w.request_choices(token,root,parts,source.open_identity()));
        if result.is_ok(){self.open_pending=Some(token);self.open_with.pending=Some((token,self.browser.active_tab_id(),source));self.set_open_feedback(FileOpenFeedback::Opening);}
        else if let Err(status)=result{self.set_open_feedback(FileOpenFeedback::Done(status));}
    }
    pub(super) fn open_with_reply(&mut self,token:u64,result:Result<open_file::Choices,open_file::OpenStatus>){
        if self.open_pending!=Some(token){return;}
        self.open_pending=None;self.open_feedback=None;
        let Some((expected,tab,source))=self.open_with.pending.take()else{return;};
        if expected!=token||tab!=self.browser.active_tab_id()||!self.focused||
            self.selected_model().and_then(|i|self.browser.entries[i].source.as_ref())!=Some(&source){return;}
        match result{
            Ok(choices)=>{
                let mut card=Card::new("Открыть с помощью",format!("{} · {}",view::escaped_copy_name(source.key()),choices.mime));
                card.rows=choices.apps.iter().map(|app|Row{title:app.label().into(),detail:if choices.preferred==Some(*app){"По умолчанию в Veyra".into()}else{"Установлено".into()}}).collect();
                card.selected=choices.preferred.and_then(|p|choices.apps.iter().position(|a|*a==p)).or_else(||(!choices.apps.is_empty()).then_some(0));
                card.buttons=vec![button("Открыть",card.selected.is_some()),button("Всегда открывать",card.selected.is_some())];
                card.footer=if choices.apps.is_empty(){"Нет установленных совместимых приложений".into()}else{"Выбор по умолчанию сохраняется для этого типа файла только в Veyra.".into()};
                if self.trace{println!("files open-with choices={}",choices.apps.len());}
                self.open_with.active=Some(Active{card,choices,tab,source});self.dirty=true;
            }
            Err(error)=>self.set_open_feedback(FileOpenFeedback::Done(error))
        }
    }
    fn open_with_button(&mut self,index:usize){
        let Some(a)=self.open_with.active.as_ref()else{return;};
        if index>1||!a.card.buttons.get(index).is_some_and(|b|b.enabled)||a.tab!=self.browser.active_tab_id()||
            self.selected_model().and_then(|i|self.browser.entries[i].source.as_ref())!=Some(&a.source){return;}
        let Some(app)=a.card.selected.and_then(|i|a.choices.apps.get(i)).copied()else{return;};
        let choices=a.choices.clone();
        self.close_open_with();self.open_sequence=self.open_sequence.wrapping_add(1);let token=self.open_sequence;
        match self.open_worker.as_mut().ok_or(open_file::OpenStatus::Failed).and_then(|w|w.request_choice(token,choices,app,index==1)){
            Ok(())=>{self.open_pending=Some(token);self.set_open_feedback(FileOpenFeedback::Opening);if self.trace{println!("files open-with choice default={}",index==1);}}
            Err(e)=>self.set_open_feedback(FileOpenFeedback::Done(e))
        }
    }
    pub(super) fn open_with_key(&mut self,event:&KeyEvent)->bool{
        let Some(a)=self.open_with.active.as_mut()else{return false;};
        match event.keysym{
            Keysym::Escape=>self.close_open_with(),
            Keysym::Return|Keysym::KP_Enter=>self.open_with_button(0),
            Keysym::Up|Keysym::Down if !a.card.rows.is_empty()=>{let i=a.card.selected.unwrap_or(0).saturating_add_signed(if event.keysym==Keysym::Down{1}else{-1}).min(a.card.rows.len()-1);a.card.select(self.size,i);}
            _=>{}
        }
        self.dirty=true;true
    }
    pub(super) fn open_with_pointer(&mut self,event:&PointerEvent)->bool{
        let Some(a)=self.open_with.active.as_mut()else{return false;};
        let hit=ui::Layout::new(self.size,&a.card).hit(&a.card,event.position);
        let action=match event.kind{
            PointerEventKind::Enter{..}|PointerEventKind::Motion{..}=>{a.card.hover=hit;None}
            PointerEventKind::Leave{..}=>{a.card.hover=None;a.card.pressed=None;None}
            PointerEventKind::Press{button:0x110,..}=>{a.card.pressed=hit;None}
            PointerEventKind::Release{button:0x110,..}=>a.card.pressed.take().filter(|h|Some(*h)==hit),
            PointerEventKind::Axis{vertical,..}=>{let n=if vertical.absolute!=0.{vertical.absolute}else{f64::from(vertical.discrete)};
                if n!=0.{a.card.scroll(self.size,if n>0.{3}else{-3});}None}
            _=>None
        };
        match action{Some(UiHit::Close)=>self.close_open_with(),Some(UiHit::Button(i))=>self.open_with_button(i),
            Some(UiHit::Row(i))=>a.card.select(self.size,i),_=>{}}
        self.dirty=true;true
    }
}
