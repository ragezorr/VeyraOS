//! Presentation-only grouping derived exclusively from observed entry metadata.
//! A bucket never carries a path, operation source, or mutation authority.
use super::Entry;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupKey {
    #[default]
    None,
    Name,
    Kind,
    Modified,
    Size,
}
impl GroupKey {
    pub const ALL: [Self;5] = [Self::None,Self::Name,Self::Kind,Self::Modified,Self::Size];
    pub const fn label(self)->&'static str {
        match self {
            Self::None=>"Нет",Self::Name=>"По имени",Self::Kind=>"По типу",
            Self::Modified=>"По дате изменения",Self::Size=>"По размеру",
        }
    }
    pub(super) const fn token(self)->&'static str {
        match self{Self::None=>"-",Self::Name=>"n",Self::Kind=>"k",Self::Modified=>"m",Self::Size=>"s"}
    }
    pub(super) fn from_token(token:&str)->Option<Self>{
        Self::ALL.into_iter().find(|key|key.token()==token)
    }

    // Stable tuple sorting keeps sections in their natural order independent
    // of the user's selected intra-section sort direction.
    pub(super) fn bucket(self,e:&Entry,today:Option<i64>)->(u8,String) {
        let named = |rank,label:&str| (rank,label.to_owned());
        match self {
            Self::None=>named(0,""),
            Self::Name=>{
                match e.name.chars().next() {
                    Some(c) if c.is_alphabetic()=>(1,c.to_uppercase().collect()),
                    Some(c) if c.is_numeric()=>named(0,"0–9"),
                    _=>named(2,"Прочее"),
                }
            }
            Self::Kind=>if e.folder {named(0,"Папки")} else {
                named(1,match e.kind(){
                    "Файл"=>"Прочие файлы","Текст"=>"Текстовые файлы","Код"=>"Исходный код",
                    "Изображение"=>"Изображения","PDF"=>"PDF-документы","Архив"=>"Архивы",
                    "Пакет"=>"Пакеты","Документ"=>"Документы","Таблица"=>"Таблицы",
                    "Презентация"=>"Презентации","Программа"=>"Программы","Ярлык"=>"Ярлыки",
                    "Шрифт"=>"Шрифты","Образ диска"=>"Образы дисков",kind=>kind,
                })
            },
            Self::Modified=>{
                let age=today.zip(e.timestamp().and_then(|(sec,_)|local_day(sec)))
                    .map(|(today,date)| today-date);
                match age {
                    Some(d) if d<0=>named(0,"Будущие даты"),
                    Some(0)=>named(1,"Сегодня"),
                    Some(1)=>named(2,"Вчера"),
                    Some(2..=7)=>named(3,"Предыдущие 7 дней"),
                    Some(8..=30)=>named(4,"Предыдущие 30 дней"),
                    Some(_)=>named(5,"Ранее"),
                    None=>named(6,"Дата неизвестна"),
                }
            }
            Self::Size=>{
                if e.folder {return named(0,"Папки");}
                let Some(bytes)=e.byte_size() else{return named(8,"Размер неизвестен")};
                const K:u64=1024;
                const M:u64=1024*K;
                const G:u64=1024*M;
                if bytes==0 {named(1,"Пустые (0 Б)")}
                else if bytes<10*K {named(2,"До 10 КиБ")}
                else if bytes<100*K {named(3,"10–100 КиБ")}
                else if bytes<M {named(4,"100 КиБ–1 МиБ")}
                else if bytes<100*M {named(5,"1–100 МиБ")}
                else if bytes<G {named(6,"100 МиБ–1 ГиБ")}
                else {named(7,"От 1 ГиБ")}
            }
        }
    }
}

/// Half-open presentation range in the exact ordered entries (or visible
/// indices after filtering). Headers are not entries and cannot be selected.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct GroupSection {
    pub start:usize,
    pub end:usize,
    pub label:String,
}
fn local_day(seconds:i64)->Option<i64>{
    let stamp:libc::time_t=seconds.try_into().ok()?;
    let mut tm=std::mem::MaybeUninit::<libc::tm>::uninit();
    if unsafe{libc::localtime_r(&stamp,tm.as_mut_ptr())}.is_null(){return None;}
    let tm=unsafe{tm.assume_init()};
    // A proleptic-Gregorian ordinal converts calendar dates into exact
    // day distances, including DST switches and leap years.
    let year=i64::from(tm.tm_year)+1900;
    let prev=year-1;
    Some(365*prev+prev.div_euclid(4)-prev.div_euclid(100)+prev.div_euclid(400)+i64::from(tm.tm_yday))
}
pub(super) fn today()->Option<i64>{
    let seconds=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    local_day(seconds.try_into().ok()?)
}
pub(super) fn sections(entries:&[Entry],group:GroupKey,today:Option<i64>)->Vec<GroupSection>{
    if group==GroupKey::None{return Vec::new();}
    let mut result:Vec<GroupSection>=Vec::new();
    let mut last=None;
    for (i,e) in entries.iter().enumerate(){
        let bucket=group.bucket(e,today);
        if last.as_ref()==Some(&bucket){
            result.last_mut().expect("first section exists").end=i+1;
        }else{
            result.push(GroupSection{start:i,end:i+1,label:bucket.1.clone()});
            last=Some(bucket);
        }
    }
    result
}
