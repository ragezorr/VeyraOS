//! UI integration for read-only recursive search, observed metadata and
//! preview-then-apply batch rename. Modal input, tokened worker results.
use super::*;
use crate::{
    file_operations::{batch_rename as rename, file_info as info, recursive_search as search, smart_folders as smart},
    workflow_panel::{self as ui, Card, Field, Row, Button, Hit as UiHit},
};

pub(super) struct Workflows {
    pub search_worker: Option<search::Worker>,
    pub info_worker: Option<info::Worker>,
    pub rename_worker: Option<rename::Worker>,
    pub active: Option<Active>,
    sequence: u64,
    pub executing: bool,
    search_filters: SearchFilters,
    basic_search_card: Option<Card>,
    smart_store: Option<smart::Store>,
    smart_edit: Option<smart::Saved>,
    smart_worker: Option<search::Worker>,
    smart_pending: Option<SmartPending>,
    smart_published: Option<SmartPublished>,
    smart_deferred: Option<(SmartPending,search::Reply)>,
    smart_due: Option<std::time::Instant>,
}
#[derive(Clone)]
struct SmartPublished {
    ticket:model::CollectionTicket,
    tab:u64,
    saved:smart::Saved,
    scope:search::SearchScope,
}
struct SmartPending {
    proof:SmartPublished,
    generation:u64,
}
const SMART_REFRESH_INTERVAL:std::time::Duration=std::time::Duration::from_secs(5);
pub(super) struct Active {
    pub card: Card,
    mode: Mode,
}
enum Mode {
    SmartManager { entries:Vec<smart::Saved>,tab:u64 },
    SmartSave {scope:search::SearchScope,query:search::Query,tab:u64,previous:Option<smart::Saved>},
    EmptyTrash {root:PathBuf, confirmed:Vec<TrashEntry>, tab:u64},
    Search {scope: search::SearchScope, tab: u64, generation: Option<u64>, hits: Vec<search::Hit>},
    Info {directory: file_operations::Directory, source: file_operations::Source, tab:u64, token:u64},
    Rename {directory:file_operations::Directory,sources:Vec<file_operations::Source>,tab:u64,
        token:Option<u64>,plan:Option<rename::Plan>},
}
impl Workflows {
    pub fn new(root:Option<&Path>)->Self {
        Self {
            search_worker: search::Worker::start().ok(),
            info_worker: info::Worker::start().ok(),
            rename_worker: rename::Worker::start().ok(),
            active:None,sequence:0,executing:false,
            search_filters:SearchFilters::default(),basic_search_card:None,
            smart_store:root.and_then(smart::Store::from_environment),smart_edit:None,
            smart_worker:search::Worker::start().ok(),smart_pending:None,smart_published:None,
            smart_deferred:None,smart_due:None,
        }
    }
    fn token(&mut self)->u64 { self.sequence=self.sequence.wrapping_add(1);self.sequence }
    pub fn fds(&self)->[i32;3] {
        [self.search_worker.as_ref().map_or(-1,search::Worker::fd),
         self.info_worker.as_ref().map_or(-1,info::Worker::fd),
         self.rename_worker.as_ref().map_or(-1,rename::Worker::fd)]
    }
    pub fn smart_fd(&self)->i32 {self.smart_worker.as_ref().map_or(-1,search::Worker::fd)}
    pub fn cancel(&mut self) {
        if self.executing { return; }
        if let Some(w)=&self.search_worker {w.cancel();}
        if let Some(w)=&self.info_worker {w.cancel();}
        self.active=None;
        self.search_filters=SearchFilters::default();self.basic_search_card=None;self.smart_edit=None;
    }
}
fn button(label:&str,enabled:bool)->Button {
    Button{title:label.into(),enabled,destructive:false}
}
fn field(label:&str,value:&str,placeholder:&str)->Field {
    Field{label:label.into(),value:value.into(),placeholder:placeholder.into()}
}
fn row(label:impl Into<String>,detail:impl Into<String>)->Row {
    Row{title:label.into(),detail:detail.into()}
}
fn shown(name:&std::ffi::OsStr)->String {view::escaped_copy_name(name)}
fn amount(bytes:u64)->String {
    if bytes<1024 {format!("{bytes} Б")}
    else if bytes<1024*1024 {format!("{:.1} КиБ ({bytes} Б)",bytes as f64/1024.)}
    else if bytes<1024*1024*1024 {format!("{:.1} МиБ ({bytes} Б)",bytes as f64/1048576.)}
    else {format!("{:.2} ГиБ ({bytes} Б)",bytes as f64/1073741824.)}
}
fn date(ts:Option<info::Timestamp>)->String {
    let Some(ts)=ts else{return "Недоступно".into()};
    let seconds=ts.seconds as libc::time_t;
    let mut tm:libc::tm=unsafe{std::mem::zeroed()};
    if unsafe{libc::localtime_r(&seconds,&mut tm)}.is_null(){return format!("{} UTC",ts.seconds);}
    format!("{:02}.{:02}.{} {:02}:{:02}:{:02}",tm.tm_mday,tm.tm_mon+1,tm.tm_year+1900,tm.tm_hour,tm.tm_min,tm.tm_sec)
}
fn access(a:info::Access)->&'static str {
    match a {info::Access::Allowed=>"разрешено",info::Access::Denied=>"запрещено",info::Access::Unknown=>"неизвестно"}
}
fn kind(value:&str)->Option<search::Kind> {
    use search::Kind::*;
    Some(match value.trim().to_lowercase().as_str() {
        ""|"все"|"any"=>Any, "файл"|"файлы"|"file"=>File, "папка"|"папки"|"folder"=>Folder,
        "фото"|"изображение"|"image"=>Image,"документ"|"документы"|"document"=>Document,
        "аудио"|"audio"=>Audio,"видео"|"video"=>Video,"архив"|"archive"=>Archive,
        "код"|"code"=>Code,"исполняемый"|"executable"=>Executable,_=>return None,
    })
}
#[derive(Clone,Default)]
struct SearchFilters {
    maximum:String,
    hidden:bool,
    after:String,
    before:String,
}
impl SearchFilters {
    fn from_card(card:&Card)->Self {
        Self {maximum:card.fields[0].value.clone(),hidden:card.fields[1].value=="Да",
            after:card.fields[2].value.clone(),before:card.fields[3].value.clone()}
    }
    fn fields(&self)->Vec<Field>{
        vec![field("Макс. МиБ",&self.maximum,"Необязательно"),
            field("Скрытые",if self.hidden{"Да"}else{"Нет"},""),
            field("Дата от",&self.after,"ГГГГ-ММ-ДД"),field("Дата до",&self.before,"ГГГГ-ММ-ДД")]
    }
    fn count(&self)->usize {
        usize::from(!self.maximum.trim().is_empty())+usize::from(self.hidden)
            +usize::from(!self.after.trim().is_empty())+usize::from(!self.before.trim().is_empty())
    }
}
fn query(card:&Card,filters:&SearchFilters)->Result<search::Query,&'static str> {
    let mut q=search::Query::named(card.fields[0].value.clone());
    q.kind=kind(&card.fields[1].value).ok_or("Неизвестный тип файла")?;
    q.min_size=search::mib_bound(&card.fields[2].value)?;
    q.max_size=search::mib_bound(&filters.maximum)?;
    q.modified_after=search::date_boundary(&filters.after,false)?;
    q.modified_before=search::date_boundary(&filters.before,true)?;
    q.include_hidden=filters.hidden;
    search::validate_bounds(&q)?;
    Ok(q)
}
fn query_kind_label(kind:search::Kind)->&'static str{
    use search::Kind::*;
    match kind{Any=>"Все",File=>"Файлы",Folder=>"Папки",Image=>"Фото",Document=>"Документ",
        Audio=>"Аудио",Video=>"Видео",Archive=>"Архив",Code=>"Код",Executable=>"Исполняемый"}
}
fn date_input(seconds:Option<i64>)->String{
    let Some(seconds)=seconds else{return String::new();};
    let time=seconds as libc::time_t;let mut tm:libc::tm=unsafe{std::mem::zeroed()};
    if unsafe{libc::gmtime_r(&time,&mut tm)}.is_null(){return String::new();}
    format!("{:04}-{:02}-{:02}",tm.tm_year+1900,tm.tm_mon+1,tm.tm_mday)
}
fn fields_from_query(q:&search::Query)->(Vec<Field>,SearchFilters){
    let mib=|v:Option<u64>|v.map_or_else(String::new,|n|(n/1048576).to_string());
    let fields=vec![field("Имя",&q.name,"Часть имени"),field("Тип",query_kind_label(q.kind),"фото / папка / документ"),
        field("Мин. МиБ",&mib(q.min_size),"Необязательно")];
    let filters=SearchFilters{maximum:mib(q.max_size),hidden:q.include_hidden,after:date_input(q.modified_after),before:date_input(q.modified_before)};
    (fields,filters)
}
fn pattern(card:&Card)->Option<rename::Pattern> {
    let mode=card.fields.first()?.value.trim().to_lowercase();
    let text=card.fields.get(1)?.value.clone();
    let last=card.fields.get(2)?.value.clone();
    Some(match mode.as_str() {
        "замена"|"replace"=>rename::Pattern::Replace{find:text,replacement:last},
        "до"|"before"=>rename::Pattern::Add{text,placement:rename::Placement::Before},
        "после"|"after"=>rename::Pattern::Add{text,placement:rename::Placement::After},
        "нумерация"|"number"=>rename::Pattern::Number{prefix:text,start:if last.trim().is_empty(){1}else{last.trim().parse().ok()?},width:3},
        _=>return None,
    })
}

impl App {
    pub(super) fn close_workflow(&mut self) {
        if self.workflows.executing { return; }
        self.workflows.cancel();self.dirty=true;
    }
    fn workflow_can_open(&self)->bool {
        self.focused && self.configured && !self.session_quit_busy()
            && self.inline_name.is_none() && !self.drag_armed()
    }
    pub(super) fn smart_names(&self)->Vec<String>{
        self.workflows.smart_store.as_ref().map_or_else(Vec::new,|s|s.entries().iter().map(|v|v.name().into()).collect())
    }
    pub(super) fn smart_collection_sidebar_index(&self)->Option<usize>{
        let model::CollectionId::Smart(id)=self.browser.collection()?.id else{return None;};
        self.workflows.smart_store.as_ref()?.entries().iter().position(|saved|saved.id()==id)
    }
    pub(super) fn open_smart_manager(&mut self){
        if !self.workflow_can_open(){return;}
        self.close_panel();self.close_workflow();
        let Some(store)=self.workflows.smart_store.as_mut() else{
            self.set_mutation_notice("smart-unavailable","Умные папки недоступны",true);return;
        };
        if store.refresh().is_err(){self.set_mutation_notice("smart-refused","Не удалось прочитать умные папки",true);return;}
        let entries=store.entries().to_vec();
        let mut card=Card::new("Умные папки","Сохранённые запросы · данные не копируются");
        card.rows=entries.iter().map(|s|{
            let path=if s.parts().is_empty(){"Домой".into()}else{s.parts().iter().map(|p|shown(p)).collect::<Vec<_>>().join(" / ")};
            row(s.name(),format!("{path} · {}",s.query().name))
        }).collect();
        if !entries.is_empty(){card.selected=Some(0);}
        let ready=!entries.is_empty();
        card.buttons=vec![button("Открыть",ready),button("Изменить",ready),button("Удалить запрос",ready)];
        card.footer=if ready{"Открыть — выполнить поиск заново".into()}else{"Сохраните запрос в разделе «Фильтры» поиска".into()};
        self.workflows.active=Some(Active{card,mode:Mode::SmartManager{entries,tab:self.browser.active_tab_id()}});
        self.dirty=true;if self.trace{println!("files smart manager open");}
    }
    /// Restart the dedicated, bounded search for the currently selected
    /// virtual location. A tab switch/back/forward can never inherit an
    /// in-flight generation or a previous directory's mutation authority.
    pub(super) fn sync_smart_collection(&mut self){
        if let Some(w)=&self.workflows.smart_worker{w.cancel();}
        self.workflows.smart_pending=None;
        self.workflows.smart_published=None;
        self.workflows.smart_deferred=None;
        self.workflows.smart_due=None;
        if matches!(self.browser.collection().map(|loc|&loc.id),Some(model::CollectionId::Smart(_))){
            self.refresh_smart_collection();
        }
    }
    pub(super) fn refresh_smart_collection(&mut self)->bool{
        let Some(model::CollectionId::Smart(id))=self.browser.collection().map(|loc|loc.id) else{return false;};
        let active_ticket=self.browser.collection_ticket();
        let our_pending=self.workflows.smart_pending.as_ref().map(|p|p.proof.ticket)
            .or_else(||self.workflows.smart_deferred.as_ref().map(|(p,_)|p.proof.ticket));
        let ticket=if self.browser.collection_loading()||our_pending==active_ticket&&active_ticket.is_some(){active_ticket}
            else{self.browser.begin_collection_update()};
        let Some(ticket)=ticket else{return true;};
        let previous_names=self.smart_names();
        let resolved=self.workflows.smart_store.as_mut().ok_or(Outcome::Unsupported)
            .and_then(|store|{
                store.refresh()?;
                let saved=store.entries().iter().find(|e|e.id()==id).cloned().ok_or(Outcome::SourceChanged)?;
                let scope=store.resolve(&saved)?;
                Ok((saved,scope))
            });
        if previous_names!=self.smart_names(){self.dirty=true;}
        let (saved,scope)=match resolved{
            Ok(pair)=>pair,
            Err(_)=>{
                if let Some(w)=&self.workflows.smart_worker{w.cancel();}
                self.workflows.smart_pending=None;self.workflows.smart_deferred=None;
                self.workflows.smart_published=None;
                self.smart_apply_rows(ticket,Vec::new(),true,Some("Область или сохранённый запрос недоступны".into()));
                self.workflows.smart_due=Some(std::time::Instant::now()+SMART_REFRESH_INTERVAL);
                if self.trace{println!("files smart refused");}
                return true;
            }
        };
        let result=self.workflows.smart_worker.as_ref().ok_or(Outcome::Unsupported)
            .and_then(|w|w.request(scope.clone(),saved.query().clone()));
        self.workflows.smart_deferred=None;self.workflows.smart_due=None;
        match result{
            Ok(generation)=>{
                self.workflows.smart_pending=Some(SmartPending{proof:SmartPublished{ticket,tab:self.browser.active_tab_id(),saved,scope},generation});
                if self.trace{println!("files smart collection requested");}
            }
            Err(_)=>{
                self.workflows.smart_pending=None;self.workflows.smart_published=None;
                self.smart_apply_rows(ticket,Vec::new(),true,Some("Поиск недоступен".into()));
            }
        }
        true
    }
    /// Never refresh an ordinary folder, an inactive/unfocused tab or a
    /// closed native window. While interacting with a row, hold the result
    /// until input is idle: geometry cannot change under a pressed pointer.
    fn smart_visible(&self)->bool{
        self.focused&&self.configured&&!self.lifecycle.is_closed()
            &&matches!(self.browser.collection().map(|l|&l.id),Some(model::CollectionId::Smart(_)))
    }
    fn smart_can_publish(&self)->bool{
        self.smart_visible()&&!self.session_quit_busy()&&!self.drag_armed()
            &&self.context.is_none()&&self.pressed.is_none()&&self.pressed_entry.is_none()&&!self.blank_pressed
            &&self.inline_name.is_none()&&self.workflows.active.is_none()&&self.organizer.active.is_none()
            &&self.open_with.active.is_none()
    }
    pub(super) fn smart_collection_timeout(&self)->i32{
        if !self.smart_visible(){return -1;}
        if self.workflows.smart_deferred.is_some(){return if self.smart_can_publish(){0}else{-1};}
        if self.workflows.smart_pending.is_some(){return -1;}
        self.workflows.smart_due.map_or(-1,|due|
            if !self.smart_can_publish(){-1}else{
                due.saturating_duration_since(std::time::Instant::now()).as_millis().min(i32::MAX as u128) as i32
            })
    }
    pub(super) fn smart_collection_tick(&mut self){
        if !self.smart_can_publish(){return;}
        if let Some((pending,reply))=self.workflows.smart_deferred.take(){
            self.finish_smart_collection(pending,reply);
        }else if self.workflows.smart_pending.is_none()
            &&self.workflows.smart_due.is_some_and(|due|due<=std::time::Instant::now()){
            self.refresh_smart_collection();
        }
    }
    pub(super) fn smart_collection_ready(&mut self,broken:bool){
        if broken{
            self.workflows.smart_worker=None;self.workflows.smart_pending=None;
            self.workflows.smart_deferred=None;self.workflows.smart_published=None;self.workflows.smart_due=None;
            if matches!(self.browser.collection().map(|l|&l.id),Some(model::CollectionId::Smart(_))){
                let ticket=self.browser.begin_collection_update().or_else(||self.browser.collection_ticket());
                if let Some(ticket)=ticket{
                    self.smart_apply_rows(ticket,Vec::new(),true,Some("Поиск недоступен".into()));
                }
            }
            return;
        }
        let Some(reply)=self.workflows.smart_worker.as_mut().and_then(search::Worker::take) else{return;};
        let Some(pending)=self.workflows.smart_pending.take() else{return;};
        if pending.generation!=reply.generation||pending.proof.scope!=reply.scope
            ||pending.proof.saved.query()!=&reply.query||self.browser.collection_ticket()!=Some(pending.proof.ticket){
            return;
        }
        if !self.smart_can_publish(){self.workflows.smart_deferred=Some((pending,reply));return;}
        self.finish_smart_collection(pending,reply);
    }
    fn finish_smart_collection(&mut self,pending:SmartPending,reply:search::Reply){
        let proof=pending.proof;
        if self.browser.collection_ticket()!=Some(proof.ticket){return;}
        // The on-disk saved-record generation and directory birth identity
        // must still match the dispatched query, not merely its display name.
        if self.workflows.smart_store.as_ref().and_then(|s|s.resolve(&proof.saved).ok()).as_ref()!=Some(&proof.scope){
            self.workflows.smart_due=Some(std::time::Instant::now()+SMART_REFRESH_INTERVAL);
            self.workflows.smart_published=None;
            self.smart_apply_rows(proof.ticket,Vec::new(),true,Some("Сохранённый запрос изменён; обновите результаты".into()));
            return;
        }
        let partial=!matches!(reply.status,search::SearchStatus::Complete);
        let error=matches!(reply.status,search::SearchStatus::Failed(_)).then(||"Область поиска недоступна".into());
        let count=reply.hits.len();
        let rows=reply.hits.into_iter().map(|hit|model::CollectionProof::Smart{hit,scope:proof.scope.clone()}).collect();
        if self.browser.collection().is_some_and(|location|location.title!=proof.saved.name()){
            self.browser.update_collection_title(proof.saved.name().to_owned());self.dirty=true;
        }
        self.smart_apply_rows(proof.ticket,rows,partial,error);
        self.workflows.smart_published=Some(proof);
        self.workflows.smart_due=Some(std::time::Instant::now()+SMART_REFRESH_INTERVAL);
        if self.trace{println!("files smart collection results={count} partial={partial}");}
    }
    fn smart_apply_rows(&mut self,ticket:model::CollectionTicket,rows:Vec<model::CollectionProof>,partial:bool,error:Option<String>){
        if self.browser.collection_ticket()!=Some(ticket){return;}
        // Compare raw scoped proofs, not transient display indexes or
        // basenames. A background query with identical results preserves
        // its existing row tokens, scroll and selection, with zero repaint.
        if !self.browser.collection_loading()&&self.browser.error==error&&self.browser.listing_incomplete==partial
            &&self.browser.entries.len()==rows.len(){
            let old:std::collections::HashMap<_,_>=(0..self.browser.entries.len())
                .filter_map(|i|self.browser.collection_row(i))
                .map(|proof|((proof.parent_parts().to_vec(),proof.source().key().to_owned()),proof)).collect();
            if old.len()==rows.len()&&rows.iter().all(|proof|
                old.get(&(proof.parent_parts().to_vec(),proof.source().key().to_owned())).is_some_and(|old|*old==proof)){
                let _=self.browser.finish_collection_unchanged(ticket);
                return;
            }
        }
        if !self.browser.record_collection(ticket,rows,partial,error){return;}
        // New accepted generations use fresh row identities. An object at a
        // former result path must not acquire a previous selection.
        self.selection.clear();self.close_panel();self.last_click=None;self.hover=None;
        self.selection_changed();self.set_scroll(self.scroll);self.dirty=true;
    }
    pub(super) fn smart_collection_revalidate(&self,index:usize)->Result<(file_operations::Directory,file_operations::Source,Vec<OsString>),Outcome>{
        let published=self.workflows.smart_published.as_ref().ok_or(Outcome::SourceChanged)?;
        if self.browser.active_tab_id()!=published.tab
            ||!self.browser.collection().is_some_and(|loc|loc.id==model::CollectionId::Smart(published.saved.id())){
            return Err(Outcome::SourceChanged);
        }
        let Some(model::CollectionProof::Smart{hit,scope})=self.browser.collection_row(index)else{return Err(Outcome::Refused);};
        if *scope!=published.scope
            ||self.workflows.smart_store.as_ref().and_then(|s|s.resolve(&published.saved).ok()).as_ref()!=Some(scope){
            return Err(Outcome::SourceChanged);
        }
        let (directory,source)=hit.revalidate(scope)?;
        Ok((directory,source,hit.parent_parts().to_vec()))
    }
    pub(super) fn open_smart_index(&mut self,index:usize){
        if !self.workflow_can_open(){return;}
        let saved=self.workflows.smart_store.as_ref().and_then(|s|s.entries().get(index)).cloned();
        if let Some(saved)=saved{self.open_smart_saved(saved,false);}
    }
    fn smart_error(&mut self,text:&'static str){
        if let Some(a)=self.workflows.active.as_mut(){a.card.footer=text.into();a.card.warning=true;self.dirty=true;}
        else{self.set_mutation_notice("smart-refused",text,true);}
        if self.trace{println!("files smart refused");}
    }
    fn open_smart_saved(&mut self,saved:smart::Saved,editing:bool){
        let scope=self.workflows.smart_store.as_ref().and_then(|s|s.resolve(&saved).ok());
        let Some(scope)=scope else{self.smart_error("Область или сохранённый запрос изменены");return;};
        if !editing{
            self.close_workflow();
            self.browser.go_collection(model::CollectionLocation{id:model::CollectionId::Smart(saved.id()),title:saved.name().to_owned()});
            self.nav();
            if self.trace{println!("files smart open");}
            return;
        }
        let q=saved.query().clone();
        let (fields,filters)=fields_from_query(&q);
        let mut card=Card::new(format!("Умная папка: {}",saved.name()),"Живой поиск в сохранённой области");
        card.fields=fields;card.focus=Some(0);
        card.buttons=vec![button("Найти",true),button("Показать в папке",false),button("Фильтры",true)];
        card.leading_last_button=true;
        let count=filters.count();
        if count>0{card.buttons[2].title=format!("Фильтры · {count}");}
        // Do not silently round a crafted/custom query when exposing editing.
        if query(&card,&filters).as_ref()!=Ok(&q){self.smart_error("Формат сохранённых фильтров недоступен");return;}
        // Resolve first, then navigate to exact observed root; verify again
        // before starting the worker. A replaced pathname must not become
        // the authorized scope.
        let same_location=!self.browser.in_storage()&&!self.browser.in_trash()&&self.browser.collection().is_none()&&self.browser.path()==saved.parts();
        self.close_workflow();self.browser.go_home(saved.parts().to_vec());
        let exact=self.workflows.smart_store.as_ref().and_then(|s|s.resolve(&saved).ok());
        if self.browser.watch_dir()!=Some(scope.directory())||exact.as_ref()!=Some(&scope){
            if !same_location&&self.browser.back(){self.browser.step(-1);}
            self.nav();self.smart_error("Область поиска изменилась");return;
        }
        self.nav();
        self.workflows.search_filters=filters;
        self.workflows.smart_edit=Some(saved);
        card.footer=if editing{"Измените фильтры · Ctrl+Shift+S — сохранить".into()}
            else{"Выполняется текущий запрос · Ctrl+Shift+S — обновить".into()};
        self.workflows.active=Some(Active{card,mode:Mode::Search{scope,tab:self.browser.active_tab_id(),generation:None,hits:Vec::new()}});
        self.dirty=true;if self.trace{println!("files smart {} ",if editing{"edit"}else{"open"});}
        if !editing{self.workflow_button(0);}
    }
    pub(super) fn save_smart_search(&mut self){
        let Some(active)=self.workflows.active.as_ref()else{return;};
        let Mode::Search{scope,tab,..}=&active.mode else{return;};
        if scope.is_volume()||self.workflows.smart_store.is_none(){self.smart_error("Сохраняются только поиски в домашней области");return;}
        if *tab!=self.browser.active_tab_id()||self.browser.watch_dir()!=Some(scope.directory()){self.smart_error("Область поиска изменилась");return;}
        let (source,filters)=if let Some(basic)=&self.workflows.basic_search_card{
            (basic,SearchFilters::from_card(&active.card))
        }else{(&active.card,self.workflows.search_filters.clone())};
        let q=match query(source,&filters){
            Ok(q) if q.validate().is_ok()=>q,
            Ok(_)=>{self.smart_error("Введите имя, тип, размер или дату");return;}
            Err(reason)=>{self.smart_error(reason);return;}
        };
        let scope=scope.clone();let tab=*tab;let previous=self.workflows.smart_edit.clone();
        let initial=previous.as_ref().map_or("",|p|p.name()).to_owned();
        if let Some(w)=&self.workflows.search_worker{w.cancel();}
        self.workflows.basic_search_card=None;
        let mut card=Card::new(if previous.is_some(){"Изменить умную папку"}else{"Сохранить умную папку"},"Сохраняется только запрос и его область");
        card.fields=vec![field("Имя",&initial,"Название умной папки")];card.focus=Some(0);
        card.buttons=vec![button("Сохранить",true),button("Отмена",true)];
        card.footer="Файлы и папки останутся на месте.".into();
        self.workflows.active=Some(Active{card,mode:Mode::SmartSave{scope,query:q,tab,previous}});
        self.dirty=true;if self.trace{println!("files smart save open");}
    }
    pub(super) fn open_recursive_search(&mut self) {
        if !self.workflow_can_open(){return;}
        let scope=self.browser.watch_dir().cloned().and_then(|directory|
            search::SearchScope::observe(directory,self.browser.current_volume().cloned()).ok());
        let Some(scope)=scope else {
            self.set_mutation_notice("search-refused","Откройте домашнюю папку или доступный USB",true);return;
        };
        if self.workflows.search_worker.is_none(){
            self.set_mutation_notice("search-unavailable","Поиск недоступен",true);return;
        }
        let initial=self.search.take().unwrap_or_default();
        self.close_panel();self.close_workflow();
        let mut card=Card::new("Поиск в папках",format!("Область: {} · имена и метаданные",self.browser.title()));
        card.fields=vec![field("Имя",&initial,"Часть имени"),field("Тип","Все","фото / папка / документ"),field("Мин. МиБ","","Необязательно")];
        card.focus=Some(0);
        card.buttons=vec![button("Найти",true),button("Показать в папке",false),button("Фильтры",true)];
        card.leading_last_button=true;
        card.footer="Enter — найти · Ctrl+Shift+S — сохранить".into();
        self.workflows.active=Some(Active{card,mode:Mode::Search{scope,tab:self.browser.active_tab_id(),generation:None,hits:Vec::new()}});
        self.dirty=true;
        if self.trace{println!("files recursive search open");}
    }
    pub(super) fn open_workflow_info(&mut self,index:usize)->bool {
        if !self.workflow_can_open() {return false;}
        let Some(directory)=self.browser.watch_dir().cloned() else{return false;};
        let Some(source)=self.browser.entries.get(index).and_then(|e|e.source.clone()) else{return false;};
        if self.browser.current_volume().is_some_and(|v|!v.alive()){return false;}
        self.close_panel();self.close_workflow();
        let token=self.workflows.token();
        let Some(worker)=self.workflows.info_worker.as_ref() else{return false;};
        if !worker.request(token,directory.clone(),source.clone(),true){return false;}
        let mut card=Card::new("Сведения",shown(source.key()));
        card.footer="Получение реальных данных…".into();
        card.buttons=vec![button("Закрыть",true)];
        self.workflows.active=Some(Active{card,mode:Mode::Info{directory,source,tab:self.browser.active_tab_id(),token}});
        self.dirty=true;
        if self.trace{println!("details=metadata");}
        true
    }
    pub(super) fn open_batch_rename(&mut self) {
        if !self.workflow_can_open() {return;}
        let Some(directory)=self.browser.operation_dir.clone() else{
            self.set_mutation_notice("rename-refused","Здесь переименование недоступно",true);return;
        };
        let sources:Vec<_>=self.visible().into_iter().filter(|i|self.selection.contains(&self.browser.entries[*i].key))
            .filter_map(|i|self.browser.entries[i].source.clone()).collect();
        if !(2..=64).contains(&sources.len()) || sources.len()!=self.selection.len(){
            self.set_mutation_notice("rename-refused","Выберите от 2 до 64 файлов или папок",true);return;
        }
        if self.workflows.rename_worker.is_none(){return;}
        self.close_panel();self.close_workflow();
        let mut card=Card::new("Переименовать объекты",format!("{} объектов · расширения файлов сохраняются",sources.len()));
        card.fields=vec![field("Режим","замена","замена / до / после / нумерация"),
            field("Шаблон","","Текст, префикс"),field("Замена / старт","","Новый текст или номер")];
        card.focus=Some(1);
        card.buttons=vec![button("Предпросмотр",true),button("Применить",false)];
        card.footer="Сначала предпросмотр. Ничего не меняется до применения.".into();
        self.workflows.active=Some(Active{card,mode:Mode::Rename{directory,sources,tab:self.browser.active_tab_id(),token:None,plan:None}});
        self.dirty=true;
        if self.trace{println!("files batch rename open");}
    }

    pub(super) fn open_empty_trash(&mut self) {
        if !self.workflow_can_open() || !self.browser.in_trash() || self.trash_list_requested || self.trash_list_warning {return;}
        let Some(root)=self.browser.root_path().map(PathBuf::from) else{return;};
        let confirmed:Vec<_>=self.browser.entries.iter().filter_map(|e|e.trash.clone()).collect();
        if confirmed.is_empty(){return;}
        self.close_panel();self.close_workflow();
        let mut card=Card::new("Очистить корзину?",format!("Будут удалены {} проверенных записей.",confirmed.len()));
        card.rows=confirmed.iter().map(|entry|row(shown(entry.name()),amount(entry.size()))).collect();
        card.buttons=vec![button("Отмена",true),Button{title:"Удалить навсегда".into(),enabled:true,destructive:true}];
        card.footer="Действие необратимо. Новые записи не будут удалены.".into();
        self.workflows.active=Some(Active{card,mode:Mode::EmptyTrash{root,confirmed,tab:self.browser.active_tab_id()}});
        self.dirty=true;
        if self.trace{println!("files trash empty confirm");}
    }
    fn open_search_filters(&mut self) {
        let Some(active)=self.workflows.active.as_mut() else{return;};
        let Mode::Search{generation,hits,..}=&mut active.mode else{return;};
        if self.workflows.basic_search_card.is_some(){return;}
        *generation=None;hits.clear();
        if let Some(worker)=&self.workflows.search_worker{worker.cancel();}
        active.card.rows.clear();active.card.selected=None;active.card.offset=0;active.card.buttons[1].enabled=false;
        active.card.hover=None;active.card.pressed=None;
        let mut filters=Card::new("Фильтры поиска","Дата изменения в UTC · формат ГГГГ-ММ-ДД");
        filters.fields=self.workflows.search_filters.fields();
        filters.field_columns=2;filters.toggle_fields=vec![1];filters.focus=Some(0);
        filters.buttons=vec![button("Готово",true),button("Сбросить",true),button("Сохранить…",!matches!(&active.mode,Mode::Search{scope,..} if scope.is_volume()) && self.workflows.smart_store.is_some())];
        filters.leading_last_button=true;
        filters.footer="Tab — следующее поле · Пробел — переключить · Esc — отменить".into();
        self.workflows.basic_search_card=Some(std::mem::replace(&mut active.card,filters));
        self.dirty=true;
        if self.trace{println!("files recursive search filters open");}
    }
    fn finish_search_filters(&mut self,apply:bool) {
        let (Some(active),Some(basic))=(self.workflows.active.as_mut(),self.workflows.basic_search_card.as_ref()) else{return;};
        if apply {
            let filters=SearchFilters::from_card(&active.card);
            if let Err(reason)=query(basic,&filters) {
                active.card.warning=true;active.card.footer=reason.into();self.dirty=true;
                if self.trace{println!("files recursive search filters invalid");}
                return;
            }
            self.workflows.search_filters=filters;
        }
        let mut basic=self.workflows.basic_search_card.take().unwrap();
        let count=self.workflows.search_filters.count();
        basic.buttons[2].title=if count==0{"Фильтры".into()}else{format!("Фильтры · {count}")};
        basic.footer="Enter — найти · Esc — закрыть".into();basic.warning=false;
        active.card=basic;self.dirty=true;
        if self.trace{println!("files recursive search filters applied={} count={count}",apply);}
    }
    fn workflow_button(&mut self,index:usize) {
        let Some(active)=self.workflows.active.as_ref() else{return;};
        if active.card.busy || !active.card.buttons.get(index).is_some_and(|b|b.enabled) {return;}
        if let Mode::SmartManager{entries,tab}=&active.mode{
            if *tab!=self.browser.active_tab_id(){self.close_workflow();return;}
            let Some(saved)=active.card.selected.and_then(|i|entries.get(i)).cloned()else{return;};
            if index==0||index==1{self.open_smart_saved(saved,index==1);}
            else if index==2{
                if self.workflows.smart_store.as_mut().is_some_and(|store|store.remove(&saved).is_ok()){
                    if self.trace{println!("files smart removed");}
                    if self.browser.collection().is_some_and(|l|l.id==model::CollectionId::Smart(saved.id())){
                        self.workflows.smart_published=None;
                        self.workflows.smart_due=Some(std::time::Instant::now());
                    }
                    self.open_smart_manager();
                }else{self.smart_error("Запрос изменён или недоступен");}
            }
            return;
        }
        if let Mode::SmartSave{scope,query,tab,previous}=&active.mode{
            if index==1{self.close_workflow();return;}
            if *tab!=self.browser.active_tab_id()||self.browser.watch_dir()!=Some(scope.directory()){
                self.smart_error("Область поиска изменилась");return;
            }
            let name=active.card.fields[0].value.trim().to_owned();
            let scope=scope.clone();let query=query.clone();let previous=previous.clone();
            let result=self.workflows.smart_store.as_mut().ok_or(Outcome::Unsupported)
                .and_then(|store|store.save(&name,&scope,query,previous.as_ref()));
            match result{
                Ok(_)=>{if self.trace{println!("files smart saved");}self.open_smart_manager();}
                Err(Outcome::AlreadyExists)=>self.smart_error("Умная папка с таким именем уже существует"),
                Err(Outcome::InvalidName)=>self.smart_error("Введите имя до 80 байт без управляющих символов"),
                Err(_)=>self.smart_error("Не удалось сохранить запрос; проверьте область")
            }
            return;
        }
        if let Mode::EmptyTrash{root,confirmed,tab}=&active.mode {
            let root=root.clone();let confirmed=confirmed.clone();let valid=*tab==self.browser.active_tab_id() && self.browser.in_trash();
            self.close_workflow();
            if index==1 && valid{self.submit_empty_trash(root,confirmed);}
            return;
        }
        if matches!(active.mode,Mode::Search{..}) {
            if self.workflows.basic_search_card.is_some(){
                if index==0 {self.finish_search_filters(true);}
                else if index==2 {self.save_smart_search();}
                else if index==1 {
                    if let Some(active)=self.workflows.active.as_mut(){
                        active.card.fields=SearchFilters::default().fields();active.card.focus=Some(0);
                        active.card.footer="Фильтры сброшены. Нажмите «Готово».".into();active.card.warning=false;self.dirty=true;
                    }
                }
                return;
            }
            if index==2{self.open_search_filters();return;}
        }
        if matches!(active.mode,Mode::Info{..}) {self.close_workflow();return;}
        if index==0 && matches!(active.mode,Mode::Search{..}) {
            let q=query(&active.card,&self.workflows.search_filters);
            let Mode::Search{scope,tab,..}=&active.mode else{return;};
            if *tab!=self.browser.active_tab_id() || self.browser.watch_dir()!=Some(scope.directory()) {self.close_workflow();return;}
            let scope=scope.clone();
            let result=q.and_then(|q| {
                if q.is_empty(){return Err("Введите имя, тип, размер или дату");}
                self.workflows.search_worker.as_ref().ok_or("Поиск недоступен")?
                    .request(scope,q).map_err(|_|"Не удалось начать поиск")
            });
            if let Some(active)=self.workflows.active.as_mut() {
                if let Mode::Search{generation,hits,..}=&mut active.mode {
                    hits.clear();active.card.rows.clear();active.card.selected=None;active.card.offset=0;active.card.buttons[1].enabled=false;
                    match result {
                        Ok(g)=>{*generation=Some(g);active.card.footer="Поиск…".into();active.card.warning=false;}
                        Err(reason)=>{*generation=None;active.card.footer=reason.into();active.card.warning=true;
                            if self.trace{println!("files recursive search invalid query");}}
                    }
                }
            }
        } else if index==1 && matches!(active.mode,Mode::Search{..}) {
            let Mode::Search{scope,tab,hits,..}=&active.mode else{return;};
            let hit=active.card.selected.and_then(|i|hits.get(i)).cloned();
            let scope=scope.clone();
            if *tab!=self.browser.active_tab_id() || self.browser.watch_dir()!=Some(scope.directory()) {self.close_workflow();return;}
            if let Some(hit)=hit {
                match hit.revalidate(&scope) {
                    Ok((directory,source))=>{
                        let path=hit.parent_parts().to_vec();let key=source.key().to_os_string();
                        self.close_workflow();self.browser.go(path);self.nav();
                        if self.browser.watch_dir()==Some(&directory)
                            && !self.browser.entries.iter().any(|e|e.key==key && e.source.as_ref()==Some(&source)) {
                            self.browser.reveal_hidden_source(&directory,&source);
                        }
                        if self.browser.watch_dir()==Some(&directory) && self.browser.entries.iter().any(|e|e.key==key && e.source.as_ref()==Some(&source)) {
                            self.select_and_reveal_key(&key);
                            if self.trace{println!("files recursive search revealed");}
                        } else {self.set_mutation_notice("search-changed","Объект изменился или недоступен",true);}
                    }
                    Err(_)=>{if let Some(active)=self.workflows.active.as_mut(){active.card.footer="Объект изменился. Повторите поиск.".into();active.card.warning=true;active.card.buttons[1].enabled=false;}}
                }
            }
        } else if let Mode::Rename{directory,sources,tab,plan,..}=&active.mode {
            if *tab!=self.browser.active_tab_id() || self.browser.operation_dir.as_ref()!=Some(directory) {self.close_workflow();return;}
            if index==0 {
                let p=pattern(&active.card);
                let directory=directory.clone();let sources=sources.clone();
                let token=self.workflows.token();
                let accepted=p.is_some_and(|pattern|self.workflows.rename_worker.as_ref().is_some_and(|w|
                    w.request(rename::Request::Preview{token,directory,sources,pattern})));
                if let Some(active)=self.workflows.active.as_mut(){
                    if let Mode::Rename{token:pending,plan,..}=&mut active.mode{
                        *plan=None;
                        if accepted{*pending=Some(token);active.card.footer="Проверка имён…".into();active.card.warning=false;}
                        else{active.card.footer="Проверьте режим и поля или дождитесь предыдущего запроса".into();active.card.warning=true;}
                        active.card.buttons[1].enabled=false;
                    }
                }
            } else if index==1 {
                let Some(plan)=plan.clone().filter(|p|p.can_execute()) else{return;};
                let token=self.workflows.token();
                if self.workflows.rename_worker.as_ref().is_some_and(|w|w.request(rename::Request::Execute{token,plan})) {
                    self.workflows.executing=true;
                    if let Some(active)=self.workflows.active.as_mut(){
                        if let Mode::Rename{token:pending,plan,..}=&mut active.mode{*pending=Some(token);*plan=None;}
                        active.card.busy=true;active.card.footer="Переименование…".into();
                    }
                }
            }
        }
        self.dirty=true;
    }

    pub(super) fn workflow_key(&mut self,event:&KeyEvent)->bool {
        if self.ctrl&&self.shift&&matches!(event.keysym,Keysym::s|Keysym::S)
            && self.workflows.active.as_ref().is_some_and(|a|matches!(&a.mode,Mode::Search{..})){
            self.save_smart_search();return true;
        }
        let Some(active)=self.workflows.active.as_mut() else{return false;};
        if active.card.busy{return true;}
        let key=event.keysym;
        match key {
            Keysym::Escape=>{
                if self.workflows.basic_search_card.is_some(){self.finish_search_filters(false);}
                else{self.close_workflow();}
            },
            Keysym::Return|Keysym::KP_Enter=>self.workflow_button(0),
            Keysym::Tab|Keysym::ISO_Left_Tab=>{
                let count=active.card.fields.len();
                if count>0 {let i=active.card.focus.unwrap_or(0);active.card.focus=Some(if self.shift || key==Keysym::ISO_Left_Tab{(i+count-1)%count}else{(i+1)%count});}
            }
            Keysym::Down|Keysym::Up=>{
                if !active.card.rows.is_empty(){let index=active.card.selected.map_or(0,|n|n.saturating_add_signed(if key==Keysym::Down{1}else{-1})).min(active.card.rows.len()-1);
                    active.card.select(self.size,index);if matches!(active.mode,Mode::Search{..}){active.card.buttons[1].enabled=true;}}
            }
            _=>{
                let mut changed=false;
                let toggle=active.card.focus.is_some_and(|i|active.card.toggle_fields.contains(&i));
                if let Some(field)=active.card.focus.and_then(|i|active.card.fields.get_mut(i)){
                    if toggle {
                        if key==Keysym::space && !self.ctrl&&!self.alt&&!self.logo {
                            field.value=if field.value=="Да"{"Нет".into()}else{"Да".into()};changed=true;
                        }
                    }
                    else if key==Keysym::BackSpace {changed=field.value.pop().is_some();}
                    else if !self.ctrl&&!self.logo&&!self.alt {
                        if let Some(text)=event.utf8.as_deref().filter(|t|!t.chars().any(char::is_control)){
                            if field.value.len()+text.len()<=255{field.value.push_str(text);changed=true;}
                        }
                    }
                }
                if changed {
                    match &mut active.mode {
                        Mode::Search{generation,hits,..}=>{*generation=None;hits.clear();if let Some(w)=&self.workflows.search_worker{w.cancel();}}
                        Mode::Rename{token,plan,..}=>{*token=None;*plan=None;}
                        Mode::Info{..}|Mode::EmptyTrash{..}|Mode::SmartManager{..}|Mode::SmartSave{..}=>{}
                    }
                    active.card.rows.clear();active.card.selected=None;active.card.offset=0;active.card.warning=false;
                    let filters=self.workflows.basic_search_card.is_some();
                    if active.card.buttons.len()>1 && !filters && matches!(&active.mode,Mode::Search{..}|Mode::Rename{..}){active.card.buttons[1].enabled=false;}
                    active.card.footer=if filters{"Нажмите «Готово» для применения фильтров.".into()}
                        else{"Ввод изменён. Нажмите Enter для проверки.".into()};
                }
            }
        }
        self.dirty=true;true
    }

    pub(super) fn workflow_pointer(&mut self,event:&PointerEvent)->bool {
        let Some(active)=self.workflows.active.as_mut() else{return false;};
        let layout=ui::Layout::new(self.size,&active.card);
        let hit=layout.hit(&active.card,event.position);
        let action=match event.kind {
            PointerEventKind::Enter{..}|PointerEventKind::Motion{..}=>{active.card.hover=hit;None}
            PointerEventKind::Leave{..}=>{active.card.hover=None;active.card.pressed=None;None}
            PointerEventKind::Press{button:0x110,..}=>{active.card.pressed=hit;None}
            PointerEventKind::Release{button:0x110,..}=>active.card.pressed.take().filter(|armed|Some(*armed)==hit),
            PointerEventKind::Axis{vertical,..}=>{let n=if vertical.absolute!=0.{vertical.absolute}else{f64::from(vertical.discrete)};
                if n!=0.{active.card.scroll(self.size,if n>0.{3}else{-3});}None}
            _=>None,
        };
        match action {
            Some(UiHit::Close)=>self.close_workflow(),
            Some(UiHit::Button(index))=>self.workflow_button(index),
            Some(UiHit::Field(i))=>{
                active.card.focus=Some(i);
                if active.card.toggle_fields.contains(&i) {
                    let field=&mut active.card.fields[i];
                    field.value=if field.value=="Да"{"Нет".into()}else{"Да".into()};
                    active.card.warning=false;active.card.footer="Нажмите «Готово» для применения фильтров.".into();
                }
            }
            Some(UiHit::Row(i))=>{active.card.select(self.size,i);if matches!(active.mode,Mode::Search{..}){active.card.buttons[1].enabled=true;}}
            None=>{}
        }
        self.dirty=true;true
    }

    pub(super) fn workflow_ready(&mut self,index:usize,broken:bool) {
        if broken {
            match index {0=>self.workflows.search_worker=None,1=>self.workflows.info_worker=None,_=>self.workflows.rename_worker=None}
            if index==2 && self.workflows.executing {self.workflows.executing=false;self.refresh_requested=true;}
            if let Some(active)=self.workflows.active.as_mut(){active.card.busy=false;active.card.footer="Служба недоступна; проверьте результат".into();active.card.warning=true;}
            self.dirty=true;return;
        }
        match index {
            0=>{
                let Some(reply)=self.workflows.search_worker.as_mut().and_then(search::Worker::take) else{return;};
                let Some(active)=self.workflows.active.as_mut() else{return;};
                let Mode::Search{scope,tab,generation,hits}=&mut active.mode else{return;};
                if *generation!=Some(reply.generation)||*scope!=reply.scope||*tab!=self.browser.active_tab_id()
                    ||self.browser.watch_dir()!=Some(scope.directory()){return;}
                *generation=None;*hits=reply.hits;
                active.card.rows=hits.iter().map(|hit|row(shown(hit.source.key()),shown(hit.relative_path().as_os_str()))).collect();
                active.card.selected=None;active.card.offset=0;active.card.buttons[1].enabled=false;
                active.card.warning=!matches!(reply.status,search::SearchStatus::Complete);
                active.card.footer=match reply.status {search::SearchStatus::Complete=>format!("Найдено: {} · проверено: {}",hits.len(),reply.stats.visited),
                    search::SearchStatus::Partial(_)=>format!("Частичный результат: {} · проверено: {}",hits.len(),reply.stats.visited),
                    search::SearchStatus::Failed(_)=>"Папка или том недоступны".into()};
                if self.trace{println!("files recursive search results={} partial={}",hits.len(),active.card.warning);}
            }
            1=>{
                let Some(reply)=self.workflows.info_worker.as_mut().and_then(info::Worker::take) else{return;};
                let Some(active)=self.workflows.active.as_mut() else{return;};
                let Mode::Info{directory,source,tab,token}=&active.mode else{return;};
                if reply.token!=*token||*tab!=self.browser.active_tab_id()||self.browser.watch_dir()!=Some(directory)
                    ||!self.browser.entries.iter().any(|e|e.source.as_ref()==Some(source)){active.card.footer="Объект изменился".into();active.card.warning=true;self.dirty=true;return;}
                match reply.info {
                    Ok(i)=>{
                        let mut rows=vec![row("Путь",shown(i.path.as_os_str())),row("Тип",if i.kind==info::Kind::Directory{"Папка"}else{"Файл"}),
                            row(if i.kind==info::Kind::Directory{"Размер записи каталога"}else{"Размер"},amount(i.byte_size)),
                            row("Занято на диске",i.allocated_bytes.map(amount).unwrap_or_else(||"Недоступно".into())),
                            row("Изменён",date(i.modified)),row("Создан",date(i.created)),row("Доступ",date(i.accessed)),row("Метаданные изменены",date(i.changed)),
                            row("Права",format!("{} ({:04o})",i.permission_string(),i.mode)),row("Владелец / группа",format!("UID {} · GID {}",i.uid,i.gid)),
                            row("Права текущего процесса",format!("Чтение: {} · запись: {} · запуск: {}",access(i.access.read),access(i.access.write),access(i.access.execute))),
                            row("Файловая система",match i.filesystem_read_only{Some(true)=>"Только чтение",Some(false)=>"Не только чтение",None=>"Неизвестно"}),
                            row("Inode / жёсткие ссылки",format!("{} / {}",i.inode,i.hard_links))];
                        if let Some(Ok(total))=reply.directory_total {
                            rows.insert(3,row(if total.complete(){"Суммарный размер файлов"}else{"Неполный подсчёт"},
                                format!("{} · {} файлов · {} папок",amount(total.bytes),total.files,total.folders)));
                        }
                        active.card.rows=rows;active.card.footer="Данные наблюдаемого объекта; права Files не изменялись".into();
                        if self.trace{println!("files info ready rows={}",active.card.rows.len());}
                    }
                    Err(_)=>{active.card.footer="Не удалось прочитать сведения".into();active.card.warning=true;}
                }
            }
            _=>{
                let Some(reply)=self.workflows.rename_worker.as_mut().and_then(rename::Worker::take) else{return;};
                if let rename::Reply::Executed{report,..}=&reply {
                    self.workflows.executing=false;self.refresh_requested=true;
                    if self.trace {println!("files batch rename applied={}/{} outcome={:?}",report.renamed.len(),report.total,report.outcome);}
                }
                let Some(active)=self.workflows.active.as_mut() else{return;};
                let Mode::Rename{token,plan,tab,..}=&mut active.mode else{return;};
                if *tab!=self.browser.active_tab_id(){return;}
                match reply {
                    rename::Reply::Preview{token:done,result} if *token==Some(done)=>{
                        *token=None;
                        match result {
                            Ok(p)=>{
                                active.card.rows=p.rows().iter().map(|r|row(format!("{} → {}",shown(r.old_name()),r.new_name.as_deref().unwrap_or("—")),
                                    match r.state {rename::RowState::Ready=>"Готово",rename::RowState::Unchanged=>"Без изменений",rename::RowState::Blocked(_)=>"Конфликт или недопустимое имя"})).collect();
                                let ready=p.can_execute();
                                active.card.buttons[1].enabled=ready;active.card.footer=if ready{"Проверьте имена, затем нажмите Применить".into()}else{"Конфликт или нет изменений".into()};
                                active.card.warning=!ready;*plan=Some(p);
                                if self.trace{println!("files batch rename preview ready={ready}");}
                            }
                            Err(_)=>{active.card.footer="Не удалось подготовить имена".into();active.card.warning=true;}
                        }
                    }
                    rename::Reply::Executed{token:done,report} if *token==Some(done)=>{
                        *token=None;*plan=None;active.card.busy=false;active.card.buttons[1].enabled=false;
                        active.card.footer=format!("Переименовано {}/{} · {:?}",report.renamed.len(),report.total,report.outcome);
                        active.card.warning=report.stopped_at.is_some();
                    }
                    _=>{}
                }
            }
        }
        self.dirty=true;
    }
}
