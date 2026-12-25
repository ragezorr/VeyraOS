//! Native organizer cards and bounded per-listing tag cache; never perform
//! filesystem access in paint/hit testing.
use super::*;
use crate::{file_operations::{favorites, tags, Directory, Source},workflow_panel::{self as ui,Card,Row,Button,Hit as UiHit}};
pub(super) struct Organizer {
    pub favorites:Option<favorites::Store>,
    pub(super) tags:tags::Tags,
    colors:std::collections::HashMap<OsString,Vec<tags::TagColor>>,
    pub active:Option<Active>,
}
pub(super) struct Active { pub card:Card, mode:Mode }
enum Mode {
    Tags {directory:Directory,sources:Vec<Source>,tab:u64},
    Favorites { paths:Vec<favorites::Favorite>, candidate:Option<(Directory,Source)>, tab:u64 },
}
fn button(title:&str,enabled:bool)->Button{Button{title:title.into(),enabled,destructive:false}}
fn name(x:&OsStr)->String{view::escaped_copy_name(x)}
impl Organizer {
    pub fn new(root:Option<&Path>)->Self{
        Self{favorites:root.map(favorites::Store::from_environment),tags:tags::Tags::from_environment(),colors:Default::default(),active:None}
    }
    pub fn refresh(&mut self){if let Some(f)=self.favorites.as_mut(){let _=f.refresh();}}
    pub fn refresh_tags(&mut self,browser:&model::Browser){
        self.colors.clear();
        if !self.tags.enabled()||browser.in_storage()||browser.in_trash(){return;}
        let Some(directory)=browser.watch_dir()else{return;};
        if self.tags.reload().is_err(){return;}
        let sources:Vec<_>=browser.entries.iter().filter_map(|e|e.source.clone()).collect();
        if let Ok(values)=self.tags.colors(directory,&sources){
            for (source,colors) in sources.iter().zip(values){if !colors.is_empty(){self.colors.insert(source.key().to_os_string(),colors);}}
        }
    }
    pub fn tag_mask(&self,key:&OsStr)->u8{
        self.colors.get(key).map_or(0,|colors|colors.iter().fold(0,|mask,color|mask|(1<<(*color as u8))))
    }
    pub fn dots(&self,key:&OsStr)->Vec<u32>{
        self.colors.get(key).map_or_else(Vec::new,|cs|cs.iter().map(|c|{let [r,g,b]=c.rgb();(u32::from(r)<<16)|(u32::from(g)<<8)|u32::from(b)}).collect())
    }
    pub fn favorites_enabled(&self)->bool{self.favorites.as_ref().is_some_and(favorites::Store::enabled)}
    pub fn sidebar(&self,current:&[OsString])->Vec<(String,bool)>{
        self.favorites.as_ref().map_or_else(Vec::new,|s|s.entries().iter().map(|f|(name(f.name()),f.parts()==current)).collect())
    }
}
impl App {
    pub(super) fn close_organizer(&mut self){if self.organizer.active.take().is_some(){self.dirty=true;}}
    fn organizer_can_open(&self)->bool{
        self.focused && self.configured && !self.session_quit_busy() && self.inline_name.is_none() && !self.drag_armed()
            && self.workflows.active.is_none()
    }
    pub(super) fn tag_selection(&self)->Option<(Directory,Vec<Source>)>{
        if !self.organizer.tags.enabled()||self.browser.in_storage()||self.browser.in_trash()||!(1..=64).contains(&self.selection.len()){return None;}
        let directory=self.browser.operation_dir.clone()?;
        let sources:Vec<_>=self.visible().into_iter().filter(|i|self.selection.contains(&self.browser.entries[*i].key))
            .filter_map(|i|self.browser.entries[i].source.clone()).collect();
        (sources.len()==self.selection.len()&&sources.iter().all(|s|s.can_copy_file()||s.can_copy_folder())).then_some((directory,sources))
    }
    pub(super) fn apply_tag_snapshot(&mut self,snapshot:(Directory,Vec<Source>),color:u8,enabled:bool){
        if !self.organizer_can_open()||self.tag_selection().as_ref()!=Some(&snapshot){return;}
        let (directory,sources)=snapshot;
        let Some(color)=tags::TagColor::ALL.get(color as usize).copied()else{return;};
        let result=self.organizer.tags.set(&directory,&sources,color,enabled);
        self.organizer.refresh_tags(&self.browser);
        self.set_mutation_notice(if result.is_ok(){"tags-updated"}else{"tags-refused"},if result.is_ok(){"Теги сохранены"}else if result==Err(Outcome::NeedsVerification){"Проверьте сведения о тегах"}else{"Теги не изменены"},result.is_err());
        if self.trace{println!("files tags {} count={}",if result.is_ok(){if enabled{"set"}else{"remove"}}else{"refused"},sources.len());}
        self.dirty=true;
    }
    pub(super) fn open_tags(&mut self,_index:usize){if let Some(snapshot)=self.tag_selection(){self.open_tags_snapshot(snapshot);}}
    pub(super) fn open_tags_snapshot(&mut self,snapshot:(Directory,Vec<Source>)){
        if !self.organizer_can_open()||self.tag_selection().as_ref()!=Some(&snapshot){return;}
        let (directory,sources)=snapshot;
        self.close_panel();self.organizer.refresh_tags(&self.browser);
        let (all,any)=match self.organizer.tags.selection_masks(&directory,&sources){
            Ok(v)=>v,Err(_)=>{self.set_mutation_notice("tags-refused","Теги недоступны для объектов",true);return;}
        };
        let mut card=Card::new("Теги",if sources.len()==1{name(sources[0].key())}else{format!("{} объектов",sources.len())});
        card.rows=tags::TagColor::ALL.iter().map(|color|{
            let bit=1<<(*color as u8);
            let (mark,detail)=if all&bit!=0{("✓","Назначен всем")}else if any&bit!=0{("−","Назначен части")}else{("○","Не назначен")};
            Row{title:format!("{} {}",mark,color.label()),detail:detail.into()}
        }).collect();
        card.selected=Some(0);
        card.buttons=vec![button("Назначить",true),button("Снять",true)];
        card.footer="Метки сохраняются для точных объектов.".into();
        self.organizer.active=Some(Active{card,mode:Mode::Tags{directory,sources,tab:self.browser.active_tab_id()}});
        self.dirty=true;if self.trace{println!("files tags open");}
    }
    pub(super) fn favorite_candidate(&self,index:usize)->Option<(Directory,Source)>{
        if !self.organizer.favorites_enabled() || self.browser.in_storage() || self.browser.in_trash() || self.selection_is_multiple(){return None;}
        let d=self.browser.operation_dir.clone()?;
        let s=self.browser.entries.get(index)?.source.clone()?;
        s.can_copy_folder().then_some((d,s))
    }
    pub(super) fn open_favorites(&mut self,index:Option<usize>){
        if !self.organizer_can_open() || !self.organizer.favorites_enabled(){return;}
        self.close_panel();self.organizer.refresh();
        let candidate=index.and_then(|i|self.favorite_candidate(i));
        let mut card=Card::new("Избранные папки","Закрепите папку или откройте сохранённую.");
        let entries=self.organizer.favorites.as_ref().unwrap().entries();
        let paths=entries.to_vec();
        card.rows=entries.iter().map(|f|Row{title:name(f.name()),detail:f.parts().iter().map(|n|name(n)).collect::<Vec<_>>().join(" / ")}).collect();
        let selected=if card.rows.is_empty(){None}else{Some(0)};
        card.selected=selected;
        card.buttons=vec![button("Закрепить",candidate.is_some()),button("Открыть",selected.is_some()),button("Убрать",selected.is_some())];
        card.footer=if candidate.is_some(){"Закрепляется точно выбранная папка.".into()}else{"До восьми папок. Изменённые пути не открываются.".into()};
        self.organizer.active=Some(Active{card,mode:Mode::Favorites{paths,candidate,tab:self.browser.active_tab_id()}});
        self.dirty=true;if self.trace{println!("files favorites open");}
    }
    pub(super) fn open_favorite_index(&mut self,index:usize){
        if !self.organizer_can_open(){return;}
        let path=self.organizer.favorites.as_ref().and_then(|s|s.entries().get(index)).cloned();
        if let Some(path)=path{self.open_favorite_path(path);}
    }
    fn open_favorite_path(&mut self,favorite:favorites::Favorite){
        let path=favorite.parts().to_vec();
        let observed=self.organizer.favorites.as_ref().and_then(|s|s.resolve_favorite_observed(&favorite).ok());
        let Some(observed)=observed else{
            if let Some(active)=self.organizer.active.as_mut(){active.card.footer="Папка изменилась или недоступна".into();active.card.warning=true;self.dirty=true;}
            self.set_mutation_notice("favorite-refused","Папка изменилась или недоступна",true);
            if self.trace{println!("files favorite refused");}return;
        };
        self.close_organizer();
        let previous=self.browser.path().to_vec();
        let was_storage=self.browser.in_storage()||self.browser.in_trash();
        self.browser.go_home(path);
        if self.browser.watch_dir()!=Some(&observed){
            if was_storage{self.browser.step(-1);}else{self.browser.go_home(previous);}
            self.nav();self.set_mutation_notice("favorite-refused","Папка изменилась или недоступна",true);
            if self.trace{println!("files favorite refused");}return;
        }
        self.nav();if self.trace{println!("files favorite open");}
    }
    fn organizer_button(&mut self,index:usize){
        let Some(active)=self.organizer.active.as_ref()else{return;};
        if !active.card.buttons.get(index).is_some_and(|b|b.enabled){return;}
        match &active.mode{
            Mode::Tags{directory,sources,tab}=>{
                if *tab!=self.browser.active_tab_id()||self.browser.operation_dir.as_ref()!=Some(directory){self.close_organizer();return;}
                let Some(color)=active.card.selected.and_then(|i|tags::TagColor::ALL.get(i)).copied()else{return;};
                let snapshot=(directory.clone(),sources.clone());
                let color=color as u8;
                self.close_organizer();self.apply_tag_snapshot(snapshot,color,index==0);
                return;

            }
            Mode::Favorites{paths,candidate,tab}=>{
                if *tab!=self.browser.active_tab_id(){self.close_organizer();return;}
                let selected=active.card.selected.and_then(|i|paths.get(i)).cloned();
                let candidate=candidate.clone();
                if index==1 {if let Some(path)=selected{self.open_favorite_path(path);}return;}
                let Some(store)=self.organizer.favorites.as_mut() else{return;};
                let result=if index==0{
                    if let Some((d,s))=candidate.as_ref().filter(|(d,_)|self.browser.operation_dir.as_ref()==Some(d)){store.pin(d,s)}else{Err(Outcome::Refused)}
                }else if let Some(path)=selected {store.unpin_observed(&path)}else{Err(Outcome::Refused)};
                let success=result.is_ok();
                self.close_organizer();
                self.set_mutation_notice(if success{"favorite-updated"}else{"favorite-refused"},
                    if success {if index==0{"Папка закреплена"}else{"Папка убрана из избранного"}}else{"Избранное не изменено"},!success);
                if self.trace {println!("files favorite {}",if success{if index==0{"pin"}else{"unpin"}}else{"refused"});}
            }
        }
    }
    pub(super) fn organizer_key(&mut self,event:&KeyEvent)->bool{
        let Some(active)=self.organizer.active.as_mut()else{return false;};
        match event.keysym{
            Keysym::Escape=>self.close_organizer(),
            Keysym::Return|Keysym::KP_Enter=>self.organizer_button(0),
            Keysym::Up|Keysym::Down=>{
                if !active.card.rows.is_empty(){let index=active.card.selected.map_or(0,|n|n.saturating_add_signed(if event.keysym==Keysym::Down{1}else{-1})).min(active.card.rows.len()-1);
                    active.card.select(self.size,index);}
            }
            _=>{}
        }
        self.dirty=true;true
    }
    pub(super) fn organizer_pointer(&mut self,event:&PointerEvent)->bool{
        let Some(active)=self.organizer.active.as_mut()else{return false;};
        let hit=ui::Layout::new(self.size,&active.card).hit(&active.card,event.position);
        let action=match event.kind{
            PointerEventKind::Enter{..}|PointerEventKind::Motion{..}=>{active.card.hover=hit;None}
            PointerEventKind::Leave{..}=>{active.card.hover=None;active.card.pressed=None;None}
            PointerEventKind::Press{button:0x110,..}=>{active.card.pressed=hit;None}
            PointerEventKind::Release{button:0x110,..}=>active.card.pressed.take().filter(|armed|Some(*armed)==hit),
            PointerEventKind::Axis{vertical,..}=>{let n=if vertical.absolute!=0.{vertical.absolute}else{f64::from(vertical.discrete)};
                if n!=0.{active.card.scroll(self.size,if n>0.{3}else{-3});}None}
            _=>None
        };
        match action{
            Some(UiHit::Close)=>self.close_organizer(),
            Some(UiHit::Row(i))=>active.card.select(self.size,i),
            Some(UiHit::Button(i))=>self.organizer_button(i),
            _=>{}
        }
        self.dirty=true;true
    }
}
