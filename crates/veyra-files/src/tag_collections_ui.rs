//! Tag sidebar navigation. Results are ordinary, inline Browser rows, not a
//! modal. A bounded worker delivers proofs against a specific location epoch;
//! a collected row never becomes an ordinary filesystem mutation target.
use super::*;
use crate::{file_operations::{self,tags},model::{CollectionId,CollectionLocation,CollectionProof,CollectionTicket}};
use std::time::{Duration,Instant};

const REFRESH_INTERVAL:Duration=Duration::from_secs(5);

struct Pending{
    color:tags::TagColor,
    ticket:CollectionTicket,
    generation:u64,
}
#[derive(PartialEq,Eq)]
struct Snapshot{
    hits:Vec<tags::TaggedHit>,
    partial:bool,
    outcome:Option<Outcome>,
}
pub(super) struct TagCollectionsUi {
    worker:Option<tags::CollectionWorker>,
    pending:Option<Pending>,
    snapshot:Option<Snapshot>,
    next_refresh:Option<Instant>,
}
impl TagCollectionsUi {
    pub fn new()->Self{
        Self{worker:tags::CollectionWorker::start().ok(),pending:None,snapshot:None,next_refresh:None}
    }
    pub fn fd(&self)->i32{self.worker.as_ref().map_or(-1,tags::CollectionWorker::fd)}
    pub fn available(&self)->bool{self.worker.is_some()}
}

impl App {
    /// Cancel stale work on navigation/tab switch or destruction only.
    /// Losing keyboard focus must not destroy a normal Finder location.
    pub(super) fn close_tag_collection(&mut self){
        if self.tag_collections.pending.take().is_some(){
            if let Some(worker)=&self.tag_collections.worker{worker.cancel();}
        }
        self.tag_collections.snapshot=None;
        self.tag_collections.next_refresh=None;
    }
    fn selected_tag_collection(&self)->Option<tags::TagColor>{
        let location=self.browser.collection()?;
        let CollectionId::Tag(color)=location.id else{return None;};
        tags::TagColor::ALL.get(color as usize).copied()
    }
    pub(super) fn open_tag_collection(&mut self,color:u8){
        if !self.focused||!self.configured||self.session_quit_busy()||self.inline_name.is_some()||self.drag_armed()
            ||self.workflows.active.is_some()||self.organizer.active.is_some()||self.open_with.active.is_some(){return;}
        let Some(color)=tags::TagColor::ALL.get(color as usize).copied()else{return;};
        self.browser.go_collection(CollectionLocation{id:CollectionId::Tag(color as u8),title:color.label().into()});
        self.nav();
        if self.trace{println!("files tag collection open color={}",color as u8);}
    }
    /// Called exactly once after nav()/tab restoration, including Back/Forward.
    pub(super) fn resume_tag_collection(&mut self){
        if self.selected_tag_collection().is_some(){
            self.start_tag_collection_request(true);
        }
    }
    pub(super) fn refresh_tag_collection(&mut self)->bool{
        if self.selected_tag_collection().is_none(){return false;}
        self.browser.refresh();
        self.nav();
        true
    }
    fn start_tag_collection_request(&mut self,initial:bool){
        let Some(color)=self.selected_tag_collection()else{return;};
        let ticket=if initial{self.browser.collection_ticket()}else{self.browser.begin_collection_update()};
        let Some(ticket)=ticket else{self.tag_collections.next_refresh=None;return;};
        let request=self.tag_collections.worker.as_ref().ok_or(Outcome::Unsupported)
            .and_then(|w|w.request(&self.organizer.tags,color));
        self.tag_collections.next_refresh=None;
        match request{
            Ok(generation)=>{
                self.tag_collections.pending=Some(Pending{color,ticket,generation});
                if initial{self.set_mutation_notice("tag-collection-loading","Поиск объектов с выбранным тегом…",false);}
            },
            Err(outcome)=>{
                self.tag_collections.pending=None;
                self.tag_collections.snapshot=None;
                if self.browser.record_collection(ticket,vec![],false,Some("Коллекция тегов недоступна".into())){
                    self.clear_selection();
                    self.set_mutation_notice("tag-collection-refused","Не удалось начать поиск по тегу",true);
                    if self.trace{println!("files tag collection ready color={} count=0 partial=false visited=0 outcome={:?}",color as u8,outcome);}
                }
                if self.tag_collections.worker.is_some(){self.tag_collections.next_refresh=Some(Instant::now()+REFRESH_INTERVAL);}
            }
        }
    }
    fn tag_refresh_allowed(&self)->bool{
        self.focused&&self.configured&&!self.lifecycle.is_closed()
            &&!self.session_quit_busy()&&!self.drag_armed()&&self.context.is_none()
            &&self.preview.is_none()&&!self.more_open&&self.inline_name.is_none()&&self.pressed.is_none()&&self.pressed_entry.is_none()
            &&self.open_with.active.is_none()&&self.organizer.active.is_none()&&self.workflows.active.is_none()
            &&self.tag_collections.pending.is_none()&&self.selected_tag_collection().is_some()
    }
    /// The event loop must include this in its minimum timeout; there is no
    /// periodic wake while browsing normal folders, while unfocused, or while
    /// a worker scan is running.
    pub(super) fn tag_collection_timeout(&self)->i32{
        if !self.tag_refresh_allowed(){return -1;}
        self.tag_collections.next_refresh.map_or(-1,|at|at.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as i32)
    }
    /// Call before the dirty draw step (once per event loop). A focus enter
    /// after a long pause can immediately perform the deferred refresh.
    pub(super) fn tag_collection_tick(&mut self){
        if self.tag_collection_timeout()==0{
            self.start_tag_collection_request(false);
        }
    }
    pub(super) fn tag_collection_ready(&mut self){
        let Some(reply)=self.tag_collections.worker.as_mut().and_then(tags::CollectionWorker::take)else{return;};
        let Some(pending)=self.tag_collections.pending.take()else{return;};
        // take() also filters generation; explicitly verify both the worker
        // generation and the browser location ticket at the UI boundary.
        if pending.generation!=reply.generation||pending.color!=reply.color
            ||self.browser.collection_ticket().as_ref()!=Some(&pending.ticket){return;}
        self.tag_collections.next_refresh=Some(Instant::now()+REFRESH_INTERVAL);
        let snapshot=Snapshot{hits:reply.hits,partial:reply.partial,outcome:reply.outcome};
        if self.tag_collections.snapshot.as_ref()==Some(&snapshot)&&self.browser.finish_collection_unchanged(pending.ticket){
            return; // No changed pixels, selection or report on an unchanged scan.
        }
        let count=snapshot.hits.len();
        let error=snapshot.outcome.is_some().then(||"Не удалось прочитать коллекцию тегов".into());
        let rows=snapshot.hits.iter().cloned().map(CollectionProof::Tag).collect();
        if self.browser.record_collection(pending.ticket,rows,snapshot.partial,error){
            self.close_panel();
            self.dismiss_context();
            self.last_click=None;
            self.clear_selection();
            self.set_scroll(self.scroll);
            // Use standard Finder status area instead of a modal footer.
            if snapshot.outcome.is_some(){
                self.set_mutation_notice("tag-collection-refused","Не удалось прочитать коллекцию тегов",true);
            }else if snapshot.partial{
                self.set_mutation_notice("tag-collection-partial","Результаты неполные (лимит или недоступные папки)",true);
            }else if count==0{
                self.set_mutation_notice("tag-collection-empty","Объекты с этим тегом не найдены",false);
            }else{
                // The existing item-count footer is authoritative.
                self.mutation_notice=None;
                self.dirty=true;
            }
            if self.trace{println!("files tag collection ready color={} count={} partial={} visited={} outcome={:?}",reply.color as u8,count,snapshot.partial,reply.visited,snapshot.outcome);}
            self.tag_collections.snapshot=Some(snapshot);
        }
    }
    pub(super) fn tag_collection_failed(&mut self){
        self.tag_collections.worker=None;
        self.close_tag_collection();
        if self.selected_tag_collection().is_some(){
            let error=Some("Поиск по тегам недоступен".into());
            let published=self.browser.collection_ticket().is_some_and(|ticket|self.browser.record_collection(ticket,vec![],false,error));
            if !published{
                if let Some(ticket)=self.browser.begin_collection_update(){
                    let _=self.browser.record_collection(ticket,vec![],false,Some("Поиск по тегам недоступен".into()));
                }
            }
            self.clear_selection();
            self.set_mutation_notice("tag-collection-refused","Поиск по тегам недоступен",true);
        }
    }
    pub(super) fn revalidate_tag_hit(&self,hit:&tags::TaggedHit,color:u8)->Result<(file_operations::Directory,file_operations::Source),Outcome>{
        let Some(color)=tags::TagColor::ALL.get(color as usize).copied()else{return Err(Outcome::Refused);};
        if self.selected_tag_collection()!=Some(color){return Err(Outcome::Refused);}
        hit.revalidate(&self.organizer.tags,color)
    }
}
