//! Native local unlock checks the current Linux password via PAM. There is
//! no external command, password in argv/env, secondary verifier or root helper.
use std::{ffi::{CString,c_char,c_int,c_void},io,ptr};
#[repr(C)] struct PamMessage { style:c_int, message:*const c_char }
#[repr(C)] struct PamResponse { response:*mut c_char, code:c_int }
#[repr(C)] struct PamConv { callback: unsafe extern "C" fn(c_int,*const *const PamMessage,*mut *mut PamResponse,*mut c_void)->c_int, data:*mut c_void }
#[link(name="pam")]
unsafe extern "C" {
 fn pam_start(service:*const c_char,user:*const c_char,conv:*const PamConv,handle:*mut *mut c_void)->c_int;
 fn pam_set_item(handle:*mut c_void,item:c_int,value:*const c_void)->c_int;
 fn pam_authenticate(handle:*mut c_void,flags:c_int)->c_int;
 fn pam_acct_mgmt(handle:*mut c_void,flags:c_int)->c_int;
 fn pam_end(handle:*mut c_void,result:c_int)->c_int;
}
const SUCCESS:c_int=0; const CONV_ERR:c_int=19;
struct Input<'a>{bytes:&'a [u8],used:bool}
unsafe extern "C" fn conv(n:c_int,messages:*const *const PamMessage,out:*mut *mut PamResponse,data:*mut c_void)->c_int {
 if !(1..=16).contains(&n)||messages.is_null()||out.is_null()||data.is_null(){return CONV_ERR;}
 // SAFETY: PAM passes these pointers only during pam_authenticate; validate
 // every record and allow precisely one non-echo password prompt.
 unsafe {
  *out=ptr::null_mut();let input=&mut *data.cast::<Input<'_>>();
  let responses=libc::calloc(n as usize,std::mem::size_of::<PamResponse>()).cast::<PamResponse>();
  if responses.is_null(){return CONV_ERR;}
  let mut ok=true;
  for i in 0..n as usize {
   let msg=*messages.add(i);
   if msg.is_null(){ok=false;break;}
   match (*msg).style {
    1 if !input.used && !input.bytes.is_empty() && input.bytes.len()<=256 && !input.bytes.contains(&0)=>{
     let dest=libc::calloc(input.bytes.len()+1,1).cast::<c_char>();
     if dest.is_null(){ok=false;break;}
     ptr::copy_nonoverlapping(input.bytes.as_ptr(),dest.cast(),input.bytes.len());
     (*responses.add(i)).response=dest;input.used=true;
    }
    3|4=>(),
    _=>{ok=false;break;}
   }
  }
  if !ok {for i in 0..n as usize{let dest=(*responses.add(i)).response;if !dest.is_null(){for k in 0..input.bytes.len(){ptr::write_volatile(dest.add(k),0);}libc::free(dest.cast());}}libc::free(responses.cast());return CONV_ERR;}
  *out=responses;SUCCESS // PAM owns and releases successful conversations.
 }
}
pub(crate) fn verify(user:&str, password:&[u8])->io::Result<bool> {
 if password.is_empty()||password.len()>256||password.contains(&0){return Ok(false);}
 let user=CString::new(user).map_err(|_|io::Error::other("invalid user"))?;
 let mut input=Input{bytes:password,used:false};
 let conv=PamConv{callback:conv,data:(&mut input as *mut Input<'_>).cast()};
 let mut handle=ptr::null_mut();
 // SAFETY: PAM handle and conversation are confined to this synchronous worker;
 // both user and borrowed secret live through pam_end. The service is fixed.
 unsafe {
  let rc=pam_start(c"veyra-unlock".as_ptr(),user.as_ptr(),&conv,&mut handle);
  if rc!=SUCCESS||handle.is_null(){return Err(io::Error::other("PAM unavailable"));}
  let mut rc=pam_set_item(handle,3,c"/dev/tty1".as_ptr().cast());
  if rc==SUCCESS{rc=pam_authenticate(handle,0x8001);}
  if rc==SUCCESS{rc=pam_acct_mgmt(handle,0x8000);}
  let end=pam_end(handle,rc);
  if end!=SUCCESS{return Err(io::Error::other("PAM unavailable"));}
  match rc {SUCCESS if input.used=>Ok(true),6|7|10|11=>Ok(false),_=>Err(io::Error::other("PAM unavailable"))}
 }
}
#[cfg(test)] mod tests {use super::*;
 #[test] fn empty_secret_never_calls_pam(){assert_eq!(verify("fixture",b"").unwrap(),false);assert_eq!(verify("fixture",b"a\0b").unwrap(),false);}
 #[test] fn conversation_never_echoes_or_uses_secret_twice(){
  let message=PamMessage{style:1,message:c"Password".as_ptr()};let messages=[&message as *const PamMessage];let mut result=ptr::null_mut();let mut input=Input{bytes:b"fixture-only",used:false};
  unsafe{assert_eq!(conv(1,messages.as_ptr(),&mut result,(&mut input as *mut Input<'_>).cast()),SUCCESS);assert!(!result.is_null());assert_eq!(std::ffi::CStr::from_ptr((*result).response).to_bytes(),b"fixture-only");libc::free((*result).response.cast());libc::free(result.cast());
    result=ptr::null_mut();assert_eq!(conv(1,messages.as_ptr(),&mut result,(&mut input as *mut Input<'_>).cast()),CONV_ERR);assert!(result.is_null());
    let echo=PamMessage{style:2,message:c"Username".as_ptr()};let echo=[&echo as *const PamMessage];input.used=false;assert_eq!(conv(1,echo.as_ptr(),&mut result,(&mut input as *mut Input<'_>).cast()),CONV_ERR);assert!(result.is_null());}
 }
}
