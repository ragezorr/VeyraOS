//! Translate the same physical key with the explicitly chosen installer
//! layout, not the unrelated current host/Live compositor layout.
use veyra_installer::Keyboard;
use xkbcommon::xkb;

pub struct LayoutInput { state:xkb::State, map:xkb::Keymap }
impl LayoutInput {
    pub fn new(layout:Keyboard)->Option<Self>{
        let context=xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map=xkb::Keymap::new_from_names(&context,"evdev","pc105",layout.id(),"",Some(String::new()),xkb::KEYMAP_COMPILE_NO_FLAGS)?;
        let state=xkb::State::new(&map);Some(Self{state,map})
    }
    fn bit(&self,name:&str)->u32 {let i=self.map.mod_get_index(name);if i<32 {1u32<<i}else{0}}
    pub fn text(&mut self, code:u32, shift:bool,caps:bool,num:bool,altgr:bool)->String {
        if code>KEY_MAX{return String::new();}
        let depressed=(if shift{self.bit(xkb::MOD_NAME_SHIFT)}else{0})|(if altgr{self.bit(xkb::MOD_NAME_ISO_LEVEL3_SHIFT)}else{0});
        let locked=(if caps{self.bit(xkb::MOD_NAME_CAPS)}else{0})|(if num{self.bit(xkb::MOD_NAME_NUM)}else{0});
        self.state.update_mask(depressed,0,locked,0,0,0);
        self.state.key_get_utf8(xkb::Keycode::new(code+8))
    }
}
const KEY_MAX:u32=0x2ff;
#[cfg(test)]mod tests{use super::*;#[test]fn physical_s_uses_selected_layout(){for (layout,expected) in [(Keyboard::Us,"s"),(Keyboard::Ru,"ы"),(Keyboard::Ua,"і")]{let mut state=LayoutInput::new(layout).unwrap();assert_eq!(state.text(31,false,false,false,false),expected);assert_eq!(state.text(31,true,false,false,false),expected.to_uppercase());}for k in Keyboard::ALL{assert!(LayoutInput::new(k).is_some());}}}
