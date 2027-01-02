//! Windows x64 prefixes from VISE's host ABI 1.5 and game_ui.hpp.
//! Keep unused callbacks as pointer-sized slots. No link-time dependency on VISE.
use std::ffi::{c_char, c_void};
use std::mem::{offset_of, size_of};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::w;

pub type Id = u32;
pub type Status = i32;
pub const OK: Status = 0;
pub type Context = usize;
type Text = *const c_char;
#[repr(C)]
pub struct View(*const u8, usize);

impl From<&'static str> for View {
    fn from(s: &'static str) -> Self {
        Self(s.as_ptr(), s.len())
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Handle(u32, u32);

#[repr(C)]
pub struct Info {
    pub size: u32,
    pub major: u16,
    pub minor: u16,
    pub name: View,
    pub version: View,
    pub author: View,
}

#[repr(C)]
pub struct Entry {
    pub size: u32,
    pub flags: u32,
    pub label: View,
    pub select: extern "C" fn(Context, Handle) -> i32,
    pub command: Option<extern "C" fn(Context, Handle, *const c_void) -> i32>,
    pub user: Context,
}

type Tick = extern "C" fn(Context, f64);
#[repr(C)]
pub struct Host {
    pub size: u32,
    pub major: u16,
    pub minor: u16,
    pub ctx: Context,
    log: usize,
    pub register_tick: Option<extern "C" fn(Context, Tick, Context, *mut Handle) -> Status>,
    reserved: [usize; 19],
    pub register_pause: Option<extern "C" fn(Context, *const Entry, *mut Handle) -> Status>,
}

#[repr(C)]
#[derive(Default)]
pub struct Descriptor {
    pub size: u32,
    pub kind: u32,
    pub label: Text,
    pub help: Text,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    pub floats: [f32; 5],
    pub options: *const Text,
    pub count: u32,
    pub flags: u32,
}

type Add = extern "C" fn(Context, Id, Text, *mut Id) -> Status;
type Query = extern "C" fn(Context, Id, *mut i32) -> Status;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Ui {
    size: u32,
    version: u32,
    available: u32,
    reserved: u32,
    pub ctx: Context,
    prefix: [usize; 96],
    pub create: Option<extern "C" fn(Context, Text, *mut Id) -> Status>,
    pub destroy: Option<extern "C" fn(Context, Id) -> Status>,
    pub tab: Option<Add>,
    pub section: Option<Add>,
    pub row: Option<extern "C" fn(Context, Id, *const Descriptor, *mut Id) -> Status>,
    pub set: Option<extern "C" fn(Context, Id, i32) -> Status>,
    unused: [usize; 2],
    pub poll: Option<extern "C" fn(Context, Id, *mut i32, *mut f32, *mut i32) -> Status>,
    pub open: Option<extern "C" fn(Context, Id) -> Status>,
    pub is_open: Option<Query>,
    pub help: Option<extern "C" fn(Context, Id, Text) -> Status>,
    pub focus: Option<extern "C" fn(Context, Id, *mut Id) -> Status>,
}

const _: () = {
    assert!(offset_of!(Host, register_pause) == 184);
    assert!(size_of::<Entry>() == 48 && size_of::<Descriptor>() == 80);
    assert!(offset_of!(Ui, create) == 792 && offset_of!(Ui, focus) == 888);
};

impl Ui {
    pub fn get() -> Option<Self> {
        // SAFETY: the core owns the plugin session. Its export fills at most
        // the supplied byte count, and zero denotes absent callbacks.
        unsafe {
            let module = GetModuleHandleW(w!("vise_core.dll"));
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"vise_core_get_gameui_api".as_ptr().cast())?;
            let get: unsafe extern "C" fn(*mut Self, u32) -> i32 = std::mem::transmute(proc);
            let mut ui: Self = std::mem::zeroed();
            let size = size_of::<Self>() as u32;
            if get(&mut ui, size) == 0 || ui.available == 0 || ui.size < size {
                return None;
            }
            ui.create?;
            ui.destroy?;
            ui.tab?;
            ui.section?;
            ui.row?;
            ui.set?;
            ui.poll?;
            ui.open?;
            ui.is_open?;
            ui.help?;
            ui.focus?;
            Some(ui)
        }
    }
}
