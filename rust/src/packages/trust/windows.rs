//! Win32 bindings limited to our own generic, non-roaming decision records.
use super::{Consent, Result};
use std::{ffi::c_void, io, ptr};

#[repr(C)]
struct Credential {
    flags: u32,
    kind: u32,
    target: *mut u16,
    comment: *mut u16,
    written: [u32; 2],
    size: u32,
    blob: *mut u8,
    persist: u32,
    count: u32,
    attributes: *mut c_void,
    alias: *mut u16,
    user: *mut u16,
}
#[link(name = "advapi32")]
extern "system" {
    fn CredReadW(target: *const u16, kind: u32, flags: u32, result: *mut *mut Credential) -> i32;
    fn CredFree(block: *mut c_void);
    fn CredWriteW(value: *const Credential, flags: u32) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(owner: *mut c_void, text: *const u16, title: *const u16, style: u32) -> i32;
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
fn target(key: &str) -> Vec<u16> {
    wide(&format!("Sourceform/permission/v1/{key}"))
}
const GENERIC: u32 = 1;
const LOCAL_MACHINE: u32 = 2;

pub(super) struct User;
impl Consent for User {
    fn read(&self, key: &str) -> Result<Option<String>> {
        let mut item = ptr::null_mut();
        let name = target(key);
        // The successful call owns a single buffer, released after copying its bounded payload.
        unsafe {
            if CredReadW(name.as_ptr(), GENERIC, 0, &mut item) == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(1168) {
                    return Ok(None);
                }
                return Err(e.into());
            }
            let c = &*item;
            let value = if c.persist == LOCAL_MACHINE && !c.blob.is_null() && c.size <= 70 {
                std::str::from_utf8(std::slice::from_raw_parts(c.blob, c.size as usize))
                    .ok()
                    .map(str::to_owned)
            } else {
                None
            };
            CredFree(item.cast());
            Ok(value)
        }
    }
    fn confirm(&self, question: &str) -> bool {
        // MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2. Failures and dismissal are never consent.
        unsafe {
            MessageBoxW(
                ptr::null_mut(),
                wide(question).as_ptr(),
                wide("Sourceform FX").as_ptr(),
                4 | 0x30 | 0x100,
            ) == 6
        }
    }
    fn save(&mut self, key: &str, value: &str) -> Result<()> {
        let mut name = target(key);
        // All unused C fields are nullable pointers or integer zeros.
        let mut c: Credential = unsafe { std::mem::zeroed() };
        c.kind = GENERIC;
        c.persist = LOCAL_MACHINE;
        c.target = name.as_mut_ptr();
        c.size = value.len() as u32;
        c.blob = value.as_ptr().cast_mut();
        // CredWriteW copies both buffers before returning.
        if unsafe { CredWriteW(&c, 0) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}
