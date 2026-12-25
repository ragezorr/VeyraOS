//! Read-only collection listings are not ordinary directory mutation targets.
//! Open/reveal/preview are resolved by the typed original proof immediately
//! before using the normal scoped worker or verified directory navigation.
use super::*;
use crate::model::{CollectionId,CollectionProof};

impl App {
    pub(super) fn resolve_collection_row(&self,index:usize)->Result<(file_operations::Directory,file_operations::Source,Vec<OsString>),Outcome>{
        let location=self.browser.collection().ok_or(Outcome::Refused)?;
        let proof=self.browser.collection_row(index).ok_or(Outcome::SourceChanged)?;
        match (&location.id,proof){
            (CollectionId::Tag(color),CollectionProof::Tag(hit))=>{
                let (directory,source)=self.revalidate_tag_hit(hit,*color)?;
                Ok((directory,source,hit.parent_parts().to_vec()))
            }
            (CollectionId::Smart(_),CollectionProof::Smart{..})=>self.smart_collection_revalidate(index),
            _=>Err(Outcome::Refused)
        }
    }
    fn collection_refused(&mut self){
        self.set_mutation_notice("collection-refused","Объект изменился или больше не соответствует коллекции",true);
        if self.trace{println!("files collection action refused");}
    }
    pub(super) fn open_collection_entry(&mut self,index:usize,reveal:bool){
        if !self.focused||self.session_quit_busy()||self.selected_model()!=Some(index){return;}
        let Ok((directory,source,parts))=self.resolve_collection_row(index)else{self.collection_refused();return;};
        if reveal{
            let key=source.key().to_os_string();
            if self.browser.reveal_collection_parent_checked(&directory,&parts,&source){
                self.nav();
                self.select_and_reveal_key(&key);
                if self.trace{println!("files collection action revealed");}
            }else{self.collection_refused();}
            return;
        }
        if source.can_copy_folder(){
            if self.browser.open_collection_folder_checked(&parts,&source){
                self.nav();if self.trace{println!("files collection action folder-open");}
            }else{self.collection_refused();}
            return;
        }
        let Some(root)=self.browser.root_path().map(PathBuf::from)else{self.collection_refused();return;};
        if !source.can_copy_file(){self.collection_refused();return;}
        let mut raw=parts;raw.push(source.key().to_os_string());
        self.open_sequence=self.open_sequence.wrapping_add(1);
        let token=self.open_sequence;
        match self.open_worker.as_mut().ok_or(open_file::OpenStatus::Failed).and_then(|w|w.request_observed(token,root,raw,source.open_identity())){
            Ok(())=>{self.open_pending=Some(token);self.set_open_feedback(FileOpenFeedback::Opening);if self.trace{println!("files collection action file-open");}}
            Err(s)=>self.set_open_feedback(FileOpenFeedback::Done(s))
        }
    }
    pub(super) fn collection_preview(&mut self,index:usize){
        let Ok((directory,source,parts))=self.resolve_collection_row(index)else{self.collection_refused();return;};
        self.stop_video_preview();self.more_open=false;self.preview=Some(index);self.details=false;
        self.preview_generation=self.preview_generation.wrapping_add(1);self.quicklook=None;
        if let Some(worker)=self.preview_worker.as_ref(){worker.cancel_pending();}
        if let (Some(root),Some(worker))=(self.browser.root_path().map(PathBuf::from),self.preview_worker.as_ref()){
            if source.can_copy_file(){let mut path=parts;path.push(source.key().to_os_string());
                worker.request(self.preview_generation,root,path,Some((directory,source)));self.set_preview_content(preview::PreviewContent::Loading);}
            else{self.set_preview_content(preview::PreviewContent::Metadata);}
        }else{self.set_preview_content(preview::PreviewContent::Metadata);}
        self.last_click=None;self.dirty=true;
        if self.trace{println!("files collection action quicklook");}
    }
    pub(super) fn collection_note(&self)->Option<String>{
        if !self.browser.in_collection(){return None;}
        if let Some(error)=self.browser.error.as_ref(){return Some(error.clone());}
        if let Some(path)=self.selected_model().and_then(|i|self.browser.entries[i].collection_parent_label()){
            return Some(if self.browser.listing_incomplete{format!("Расположение: {path} · результаты неполные")}else{format!("Расположение: {path}")});
        }
        if self.browser.collection_loading(){return Some("Поиск объектов…".into());}
        Some(if self.browser.listing_incomplete{"Результаты неполные · F5 — обновить".into()}else{"Коллекция · F5 — обновить".into()})
    }
}
