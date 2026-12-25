//! Finder sidebar interaction state: collapsing sections and an overlay
//! scrollbar that fades away on a short bounded render cadence, then sleeps.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Section { Favorites=0, Locations=1, Pinned=2, Tags=3, SmartFolders=4 }
impl Section { pub const fn bit(self)->u8{1<<self as u8} }

// Roughly one second from the last wheel event to fully transparent.
// Render intermediate opacity only during the fade, not during idle hold.
const HOLD:Duration=Duration::from_millis(700);
const FADE:Duration=Duration::from_millis(250);
const FRAME:Duration=Duration::from_millis(16);
#[derive(Default)]
pub struct State {
    collapsed:u8,
    fade_start:Option<Instant>,
    opacity:u8,
}
impl State{
    pub fn collapsed_mask(&self)->u8{self.collapsed}
    pub fn toggle(&mut self,section:Section)->bool{
        self.collapsed^=section.bit();self.collapsed&section.bit()!=0
    }
    pub fn show(&mut self,now:Instant){
        self.fade_start=Some(now+HOLD);self.opacity=255;
    }
    pub fn indicator_alpha(&self)->u8{self.opacity}
    pub fn indicator_visible(&self)->bool{self.opacity!=0}
    /// True only if a quantized opacity pixel can actually change.
    pub fn tick(&mut self,now:Instant)->bool{
        let Some(start)=self.fade_start else{return false;};
        let elapsed=now.saturating_duration_since(start);
        if now<start{return false;}
        let next=if elapsed>=FADE{
            self.fade_start=None;0
        }else{
            let t=elapsed.as_secs_f64()/FADE.as_secs_f64();
            let eased=t*t*(3.-2.*t);
            (255.*(1.-eased)).round().clamp(1.,255.) as u8
        };
        let changed=next!=self.opacity;self.opacity=next;changed
    }
    /// No periodic wakeups outside a finite active fade.
    pub fn timeout(&self,now:Instant)->i32{
        let Some(start)=self.fade_start else{return -1;};
        let deadline=if now<start{start}else{
            let elapsed=now.saturating_duration_since(start);
            if elapsed>=FADE{return 0;}
            now+FRAME.min(FADE-elapsed)
        };
        deadline.saturating_duration_since(now).as_micros().div_ceil(1000).min(i32::MAX as u128) as i32
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn monotone_fade_restart_and_sleep(){
        let now=Instant::now();let mut state=State::default();
        assert_eq!(state.timeout(now),-1);assert_eq!(state.indicator_alpha(),0);
        state.show(now);assert_eq!(state.indicator_alpha(),255);assert_eq!(state.timeout(now),700);
        assert!(!state.tick(now+Duration::from_millis(699)));
        assert!(!state.tick(now+HOLD));assert_eq!(state.timeout(now+HOLD),16);
        let mut last=255;let mut intermediate=0;
        for ms in (716..950).step_by(16){
            let t=now+Duration::from_millis(ms);let changed=state.tick(t);let a=state.indicator_alpha();
            assert!(a<=last&&a>0);if changed&&a<255{intermediate+=1;}
            last=a;assert!(state.timeout(t)>0&&state.timeout(t)<=16);
        }
        assert!(intermediate>=9);
        assert!(state.tick(now+HOLD+FADE));assert_eq!(state.timeout(now+HOLD+FADE),-1);
        // Independently exercise new scroll interrupting an active fade.
        let mut state=State::default();state.show(now);
        let t=now+Duration::from_millis(850);
        assert!(state.tick(t));assert!(state.indicator_alpha()<255);
        state.show(t);assert_eq!(state.indicator_alpha(),255);assert_eq!(state.timeout(t),700);
        assert!(!state.tick(t+Duration::from_millis(699)));
        assert!(state.tick(t+HOLD+FADE));assert!(!state.indicator_visible());
        assert_eq!(state.timeout(t+HOLD+FADE),-1);assert!(!state.tick(t+Duration::from_secs(30)));
    }
    #[test]
    fn collapse_is_independent_of_fade(){
        let now=Instant::now();let mut s=State::default();
        assert!(s.toggle(Section::Tags));assert_eq!(s.collapsed_mask(),Section::Tags.bit());
        s.show(now);assert!(s.toggle(Section::Favorites));
        assert_eq!(s.collapsed_mask(),Section::Tags.bit()|Section::Favorites.bit());
        assert!(!s.toggle(Section::Tags));assert_eq!(s.collapsed_mask(),Section::Favorites.bit());
        assert_eq!(s.indicator_alpha(),255);
    }
}
