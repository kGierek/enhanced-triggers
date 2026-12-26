//! The pad's sound output. On USB a DualSense is also a sound card of four channels at 48 kHz: the first two are its
//! speaker, the third and the fourth its left and right actuator. It is found by the container ID that all parts of one
//! device share, and played on through WASAPI beside whatever else plays there.
//!
//! windows-sys has no COM interfaces, so the few used here are described by hand (`com!`).

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::{NonNull, null, null_mut};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::Properties::{DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID};
use windows_sys::Win32::Foundation::{
    CloseHandle, E_FAIL, E_NOINTERFACE, E_POINTER, FreeLibrary, HANDLE, HMODULE, PROPERTYKEY, RPC_E_CHANGED_MODE, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AudioSessionStateActive, AudioSessionStateExpired,
    DEVICE_STATE_ACTIVE, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole, eMultimedia, eRender,
};
use windows_sys::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows_sys::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, WaitForSingleObject};
use windows_sys::Win32::System::Variant::{VT_CLSID, VT_LPWSTR};
use windows_sys::core::{GUID, s, w};

/// A reference to a COM object, given back when it is dropped.
struct Com<T>(NonNull<c_void>, PhantomData<T>);

trait Interface {
    const ID: GUID;
}

impl<T> Com<T> {
    /// The method that stands at `place` in the object's table.
    unsafe fn method(&self, place: usize) -> *const c_void {
        unsafe { *(*self.0.as_ptr().cast::<*const *const c_void>()).add(place) }
    }
}

impl<T: Interface> Com<T> {
    /// What a call gives out through a pointer.
    fn out(call: impl FnOnce(*mut *mut c_void) -> i32) -> Result<Self, i32> {
        let mut at = null_mut();
        match call(&mut at) {
            told if told < 0 => Err(told),
            _ => NonNull::new(at).map(|at| Self(at, PhantomData)).ok_or(E_POINTER),
        }
    }

    /// The same object by another of its interfaces.
    fn ask<U: Interface>(&self) -> Result<Com<U>, i32> {
        type Ask = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
        // SAFETY: QueryInterface, the first of every table.
        Com::out(|to| unsafe { std::mem::transmute::<*const c_void, Ask>(self.method(0))(self.0.as_ptr(), &U::ID, to) })
    }
}

impl<T> Clone for Com<T> {
    fn clone(&self) -> Self {
        // SAFETY: AddRef, the second of every table; the copy is given back on its own.
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(self.method(1))(self.0.as_ptr()) };
        Self(self.0, PhantomData)
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // SAFETY: Release, the third of every table; this reference is not used again.
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(self.method(2))(self.0.as_ptr()) };
    }
}

/// COM interfaces: the ID, and of the methods those used here, by their names in Microsoft's headers and each with its
/// place in the table (0 to 2 are IUnknown's). A wrong place is a crash of the game.
macro_rules! com {
    ($($name:ident = $id:literal { $($place:literal $method:ident($($arg:ident: $type:ty),*);)* })*) => { $(
        #[derive(Clone, Copy)]
        struct $name;
        impl Interface for $name {
            const ID: GUID = GUID::from_u128($id);
        }
        impl Com<$name> { $(
            unsafe fn $method(&self, $($arg: $type),*) -> i32 {
                unsafe {
                    let method: unsafe extern "system" fn(*mut c_void, $($type),*) -> i32 = std::mem::transmute(self.method($place));
                    method(self.0.as_ptr(), $($arg),*)
                }
            }
        )* }
    )* };
}

com! {
    // mmdeviceapi.h
    IMMDeviceEnumerator = 0xa95664d2_9614_4f35_a746_de8db63617e6 {
        3 EnumAudioEndpoints(flow: i32, states: u32, list: *mut *mut c_void);
        4 GetDefaultAudioEndpoint(flow: i32, role: i32, device: *mut *mut c_void);
    }
    IMMDeviceCollection = 0x0bd7a1be_7a1a_44db_8397_cc5392387b5e {
        3 GetCount(count: *mut u32);
        4 Item(i: u32, device: *mut *mut c_void);
    }
    IMMDevice = 0xd666063f_1587_4e43_81f1_b948e807363f {
        3 Activate(id: *const GUID, context: u32, params: *mut PROPVARIANT, to: *mut *mut c_void);
        4 OpenPropertyStore(access: u32, store: *mut *mut c_void);
        5 GetId(id: *mut *mut u16);
    }
    // propsys.h
    IPropertyStore = 0x886d8eeb_8cf2_4446_8d02_cdba1dbdcf99 {
        5 GetValue(key: *const PROPERTYKEY, value: *mut PROPVARIANT);
    }
    // audioclient.h
    IAudioClient = 0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2 {
        3 Initialize(share: i32, flags: u32, buffer: i64, period: i64, format: *const WAVEFORMATEX, session: *const GUID);
        4 GetBufferSize(frames: *mut u32);
        6 GetCurrentPadding(frames: *mut u32);
        8 GetMixFormat(format: *mut *mut WAVEFORMATEX);
        9 GetDevicePeriod(usual: *mut i64, least: *mut i64);
        10 Start();
        11 Stop();
        13 SetEventHandle(event: HANDLE);
        14 GetService(id: *const GUID, to: *mut *mut c_void);
    }
    IAudioRenderClient = 0xf294acfc_3146_4483_a7bf_addca7c260e2 {
        3 GetBuffer(frames: u32, data: *mut *mut u8);
        4 ReleaseBuffer(frames: u32, flags: u32);
    }
    // endpointvolume.h
    IAudioEndpointVolume = 0x5cdf2c82_841e_4546_9722_0cf74078229a {
        5 GetChannelCount(count: *mut u32);
        7 SetMasterVolumeLevelScalar(level: f32, context: *const GUID);
        9 GetMasterVolumeLevelScalar(level: *mut f32);
        11 SetChannelVolumeLevelScalar(channel: u32, level: f32, context: *const GUID);
        13 GetChannelVolumeLevelScalar(channel: u32, level: *mut f32);
        14 SetMute(mute: i32, context: *const GUID);
        15 GetMute(mute: *mut i32);
        19 QueryHardwareSupport(what: *mut u32);
    }
    IAudioMeterInformation = 0xc02216f6_8c67_4b5b_9d00_d008e73e0064 {
        4 GetMeteringChannelCount(count: *mut u32);
        5 GetChannelsPeakValues(count: u32, peaks: *mut f32);
    }
    // audiopolicy.h
    IAudioSessionManager2 = 0x77aa99a0_1bd6_484f_8bc7_2c654c9a9b6f {
        5 GetSessionEnumerator(list: *mut *mut c_void);
    }
    IAudioSessionEnumerator = 0xe2f5bb11_0570_40ca_acdd_3aa01277dee8 {
        3 GetCount(count: *mut i32);
        4 GetSession(i: i32, session: *mut *mut c_void);
    }
    IAudioSessionControl = 0xf4b1a599_7266_4319_a8ca_e70acb11e8cd {}
    IAudioSessionControl2 = 0xbfb7ff88_7239_4fc9_8fa2_07c950be9c6d {
        3 GetState(state: *mut i32);
        5 SetDisplayName(name: *const u16, context: *const GUID);
        8 GetGroupingParam(group: *mut GUID);
        9 SetGroupingParam(group: *const GUID, context: *const GUID);
        13 GetSessionInstanceIdentifier(id: *mut *mut u16);
        14 GetProcessId(id: *mut u32);
        15 IsSystemSoundsSession();
        16 SetDuckingPreference(out: i32);
    }
}

/// The session our own stream plays in, to tell it from the launcher's in the same process.
const SESSION: u128 = 0xcb8cd124_5b7b_435e_ba62_30bd793a2c6b;

/// PKEY_Device_FriendlyName, and the container's key as an output has it.
const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
const CONTAINER: PROPERTYKEY = PROPERTYKEY { fmtid: DEVPKEY_Device_ContainerId.fmtid, pid: DEVPKEY_Device_ContainerId.pid };

/// `WAVEFORMATEX.wFormatTag`, and the sub-format of a `WAVEFORMATEXTENSIBLE` with floats.
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;
const FLOATS: u128 = 0x00000003_0000_0010_8000_00aa00389b71;

/// More channels than any output here has.
const MOST: usize = 32;

/// What we play is made at.
const RATE: u32 = 48_000;

fn done(told: i32) -> Result<(), i32> {
    if told < 0 { Err(told) } else { Ok(()) }
}

fn number(id: &GUID) -> u128 {
    u128::from(id.data1) << 96 | u128::from(id.data2) << 80 | u128::from(id.data3) << 64 | u128::from(u64::from_be_bytes(id.data4))
}

/// The device a part belongs to; what is built into the computer, or belongs to none, tells one of these.
fn container(id: &GUID) -> Option<u128> {
    Some(number(id)).filter(|id| ![0, 0xFFFF_FFFF_FFFF_FFFF, !0].contains(id))
}

/// A text of Windows', to its zero.
unsafe fn text(at: *const u16) -> String {
    if at.is_null() {
        return String::new();
    }
    let text: Vec<u16> = (0..4096).map(|i| unsafe { *at.add(i) }).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&text)
}

/// A text a call gives out, and its memory back to COM.
fn given(call: impl FnOnce(*mut *mut u16) -> i32) -> Option<String> {
    let mut at = null_mut();
    let told = call(&mut at);
    if at.is_null() {
        return None;
    }
    // SAFETY: a text the call has just made for us.
    let text = unsafe { text(at) };
    unsafe { CoTaskMemFree(at.cast()) };
    (told >= 0).then_some(text)
}

fn id(device: &Com<IMMDevice>) -> Option<String> {
    // SAFETY: room for what is given out.
    given(|to| unsafe { device.GetId(to) })
}

/// A DualSense as a HID device: its model, and the container it is in.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pad {
    pid: u16,
    container: Option<u128>,
}

/// The DualSense a HID device's path is of: `vid_054c&pid_0ce6` on USB, `vid&0002054c_pid&0ce6` over Bluetooth.
fn model(path: &str) -> Option<u16> {
    let path = path.to_ascii_lowercase();
    [0x0CE6, 0x0DF2].into_iter().find(|pid| ["vid_054c&pid_", "054c_pid&"].iter().any(|start| path.contains(&format!("{start}{pid:04x}"))))
}

/// The DualSenses that are plugged in or paired and on. None is opened.
fn pads() -> Vec<Pad> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
    let mut pads = Vec::new();
    // SAFETY: plain Win32 calls with buffers of their sizes.
    unsafe {
        let mut hid = GUID::default();
        HidD_GetHidGuid(&mut hid);
        let set = SetupDiGetClassDevsW(&hid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == -1 {
            return pads;
        }
        for i in 0..512 {
            let mut one = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, null(), &hid, i, &mut one) == 0 {
                break;
            }
            // Room for a long path, aligned for the struct.
            let mut room = [0u64; 256];
            let detail = room.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut device = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiGetDeviceInterfaceDetailW(set, &one, detail, size_of_val(&room) as u32, null_mut(), &mut device) == 0 {
                continue;
            }
            // The last words of the room are left free, so a zero ends the path.
            let Some(pid) = model(&text((&raw const (*detail).DevicePath).cast())) else { continue };
            let (mut kind, mut id) = (0, GUID::default());
            let size = size_of::<GUID>() as u32;
            let ok = SetupDiGetDevicePropertyW(set, &device, &DEVPKEY_Device_ContainerId, &mut kind, (&raw mut id).cast(), size, null_mut(), 0);
            pads.push(Pad { pid, container: if ok != 0 && kind == DEVPROP_TYPE_GUID { container(&id) } else { None } });
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    pads
}

/// How an output was known as the pad's.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum By {
    Name,
    Container,
}

/// Whether an output is a pad's, and of the model asked for (0: any). By its name only where Windows does not tell which
/// device the output or a pad is of, or shows no pad at all.
fn known(pads: &[Pad], pid: u16, name: &str, container: Option<u128>) -> Option<(By, bool)> {
    if let Some(pad) = pads.iter().find(|p| container.is_some() && p.container == container) {
        return Some((By::Container, pid == 0 || pid == pad.pid));
    }
    let untold = container.is_none() || pads.is_empty() || pads.iter().any(|p| p.container.is_none());
    let named = name.contains("DualSense") || name.contains("Wireless Controller");
    (untold && named).then(|| (By::Name, pid == 0 || name.contains("Edge") == (pid == 0x0DF2)))
}

/// A sound format, whichever of its two shapes Windows tells it in.
#[derive(Clone, Copy)]
struct Format(WAVEFORMATEXTENSIBLE);

impl Format {
    /// # Safety
    /// `at` is a whole format: as long as it says itself.
    unsafe fn read(at: *const WAVEFORMATEX) -> Self {
        let mut format = WAVEFORMATEXTENSIBLE { Format: unsafe { at.read_unaligned() }, ..Default::default() };
        let more = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
        if format.Format.wFormatTag == EXTENSIBLE && usize::from(format.Format.cbSize) >= more {
            format = unsafe { at.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            format.Format.cbSize = more as u16;
        }
        Self(format)
    }

    /// The format Windows mixes in.
    fn mixed(client: &Com<IAudioClient>) -> Result<Self, i32> {
        let mut at = null_mut();
        // SAFETY: a format made for us, read and given back.
        unsafe {
            done(client.GetMixFormat(&mut at))?;
            if at.is_null() {
                return Err(E_POINTER);
            }
            let format = Self::read(at);
            CoTaskMemFree(at.cast());
            Ok(format)
        }
    }

    /// What to play in where Windows mixes in this one: the same if it is floats at our rate, else such a one with as many
    /// channels at the same places, which Windows converts (true).
    fn ours(self) -> (Self, bool) {
        if self.floats() && self.rate() == RATE {
            return (self, false);
        }
        let mut format = self.0;
        let frame = format.Format.nChannels.saturating_mul(4);
        format.Format = WAVEFORMATEX {
            wFormatTag: EXTENSIBLE,
            nChannels: format.Format.nChannels,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(frame),
            nBlockAlign: frame,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        };
        format.Samples = WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 };
        format.SubFormat = GUID::from_u128(FLOATS);
        (Self(format), true)
    }

    fn channels(&self) -> u16 {
        self.0.Format.nChannels
    }

    fn rate(&self) -> u32 {
        self.0.Format.nSamplesPerSec
    }

    /// Samples of 32 bits, floats.
    fn floats(&self) -> bool {
        let tag = self.0.Format.wFormatTag;
        self.0.Format.wBitsPerSample == 32 && (tag == FLOAT || tag == EXTENSIBLE && number(&{ self.0.SubFormat }) == FLOATS)
    }
}

/// How loud each channel is now, by a meter; how many it has.
fn levels(meter: &Com<IAudioMeterInformation>) -> Option<([f32; MOST], usize)> {
    let (mut count, mut peaks) = (0, [0.0; MOST]);
    // SAFETY: room for as many as are asked for. It wants to be asked for all of them.
    let ok = unsafe { meter.GetMeteringChannelCount(&mut count) >= 0 && count as usize <= MOST && meter.GetChannelsPeakValues(count, peaks.as_mut_ptr()) >= 0 };
    ok.then_some((peaks, count as usize))
}

fn activate<T: Interface>(device: &Com<IMMDevice>) -> Result<Com<T>, i32> {
    // SAFETY: made for that interface, or an error.
    Com::out(|to| unsafe { device.Activate(&T::ID, CLSCTX_ALL, null_mut(), to) })
}

/// An output's name and the container it is in.
fn told(device: &Com<IMMDevice>) -> (String, Option<u128>) {
    // SAFETY: 0 is to read only.
    let Ok(store) = Com::<IPropertyStore>::out(|to| unsafe { device.OpenPropertyStore(0, to) }) else { return (String::new(), None) };
    let get = |key: &PROPERTYKEY| {
        let mut value = PROPVARIANT::default();
        // SAFETY: an empty value, filled by the call and emptied again with what it holds; each kind has its own pointer.
        unsafe {
            let ok = store.GetValue(key, &mut value) >= 0;
            let inside = value.Anonymous.Anonymous;
            let name = if ok && inside.vt == VT_LPWSTR { text(inside.Anonymous.pwszVal) } else { String::new() };
            let id = if ok && inside.vt == VT_CLSID { inside.Anonymous.puuid.as_ref().and_then(container) } else { None };
            PropVariantClear(&mut value);
            (name, id)
        }
    };
    (get(&NAME).0, get(&CONTAINER).1)
}

/// COM on this thread; ended when the last that needs it is gone.
struct Started(bool);

impl Drop for Started {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: once for the start that was ours, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// One thread's way to Windows' sound. Made, used and dropped on one thread, with all that comes from it (which may
/// outlive it).
pub(super) struct Sounds {
    all: Com<IMMDeviceEnumerator>,
    com: Rc<Started>,
}

/// Why there is no output of the pad's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Missing {
    /// No DualSense about.
    NoPad,
    /// One is, but it is no sound output of Windows': over Bluetooth, or it is switched off there.
    NoOutput,
    /// It has this many channels only: none for the actuators.
    Channels(u16),
    /// Windows' error; after one a new `Sounds` may do better.
    Failed(i32),
}

impl Sounds {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: COM for this thread, as any program starts it.
        let hr = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) };
        // Somebody started it here another way: it does as well, but is not ours to end.
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
            return None;
        }
        let com = Rc::new(Started(hr >= 0));
        // SAFETY: made for that interface, or an error.
        let all = Com::out(|to| unsafe { CoCreateInstance(&MMDeviceEnumerator, null_mut(), CLSCTX_ALL, &IMMDeviceEnumerator::ID, to) }).ok()?;
        Some(Self { all, com })
    }

    /// The pad's sound output: the active one with the container ID that the pad has as a HID device; where Windows tells
    /// none, by its name. `pid` is the model wanted first (0: any).
    pub(super) fn find(&self, pid: u16) -> Result<Output, Missing> {
        let pads = pads();
        // SAFETY (all here): each call gets room for what it gives out.
        let list = Com::<IMMDeviceCollection>::out(|to| unsafe { self.all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, to) });
        let list = list.map_err(Missing::Failed)?;
        let mut count = 0;
        done(unsafe { list.GetCount(&mut count) }).map_err(Missing::Failed)?;
        let (mut best, mut failed) = (None::<((By, bool, bool), Output)>, None);
        for i in 0..count {
            let Ok(device) = Com::<IMMDevice>::out(|to| unsafe { list.Item(i, to) }) else { continue };
            let (name, container) = told(&device);
            let Some((by, wanted)) = known(&pads, pid, &name, container) else { continue };
            match Output::new(self, device, name, by) {
                Ok(output) => {
                    let worth = (by, wanted, output.format.channels() >= 4);
                    if best.as_ref().is_none_or(|(w, _)| worth > *w) {
                        best = Some((worth, output));
                    }
                }
                Err(hr) => failed = Some(hr),
            }
        }
        match (best, failed) {
            (Some((_, output)), _) if output.format.channels() >= 4 => Ok(output),
            (Some((_, output)), _) => Err(Missing::Channels(output.format.channels())),
            (None, Some(hr)) => Err(Missing::Failed(hr)),
            (None, None) => Err(if pads.is_empty() { Missing::NoPad } else { Missing::NoOutput }),
        }
    }
}

/// The sound sessions on an output but our own.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(super) struct Others {
    /// Sessions of this process (the launcher's), those that have ended aside, and how many of them play.
    pub ours: u32,
    pub active: u32,
    /// The loudest of those on the actuators (channels 3 and 4; 0 where one has fewer than 4), and on the speaker (1 and 2).
    pub peak: f32,
    pub speaker: f32,
    /// Playing sessions of other programs, Windows' own sounds aside.
    pub foreign: u32,
}

/// An error of our own: the pad has one volume for all its channels, so the actuators cannot be opened with the speaker shut.
pub(super) const ONE_FOR_ALL: i32 = 0xA004_0001_u32 as i32;

/// An output's volume in Windows (0 to 1): muted or not, the master's and each channel's (none where they are not told).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Volume {
    pub mute: bool,
    pub master: f32,
    pub channels: usize,
    pub levels: [f32; 8],
}

/// What `open_up` did: the volume as it was, and as it left it (the same where nothing was to be done).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Opened {
    pub was: Volume,
    pub left: Volume,
}

impl Volume {
    /// As good as all the way open, or the same: a pad may have small steps.
    const STEP: f32 = 0.02;

    fn read(control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        let (mut mute, mut master, mut count, mut levels) = (0, 0.0, 0, [0.0; 8]);
        // SAFETY: each call gets room for what it gives out.
        unsafe {
            done(control.GetMute(&mut mute))?;
            done(control.GetMasterVolumeLevelScalar(&mut master))?;
            let told = control.GetChannelCount(&mut count) >= 0
                && (0..).zip(&mut levels).take(count as usize).all(|(channel, level)| control.GetChannelVolumeLevelScalar(channel, level) >= 0);
            if !told {
                (count, levels) = (0, [0.0; 8]);
            }
        }
        Ok(Self { mute: mute != 0, master, channels: (count as usize).min(levels.len()), levels })
    }

    fn levels(&self) -> &[f32] {
        &self.levels[..self.channels.min(8)]
    }

    /// How loud the actuators are: the lower of the two, 0 where all is muted.
    fn felt(&self) -> f32 {
        match self.levels() {
            _ if self.mute => 0.0,
            [_, _, left, right, ..] => left.min(*right),
            _ => self.master,
        }
    }

    /// The actuators open and nothing muted; the other channels no louder than they are now with the mute.
    fn opened(&self) -> Option<Self> {
        let mut open = Self { mute: false, master: 1.0, ..*self };
        if self.mute {
            open.levels = [0.0; 8];
        }
        open.levels[2..4].fill(1.0);
        (self.channels >= 4).then_some(open)
    }

    /// The master does not count where there are channels.
    fn is_like(&self, other: &Self) -> bool {
        let near = |a: &f32, b: &f32| (a - b).abs() < Self::STEP;
        let same = self.levels().iter().zip(other.levels()).all(|(a, b)| near(a, b));
        self.mute == other.mute && self.channels == other.channels && if self.channels > 0 { same } else { near(&self.master, &other.master) }
    }

    /// Opens the actuators from this on, and leaves the other channels as loud as they are.
    fn open_apart(&self, control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        let open = self.opened().ok_or(ONE_FOR_ALL)?;
        // All under the mute, until it is sure that only the actuators went up: with one volume for all, what somebody hears
        // on the speaker or on headphones in the pad would be at its loudest.
        // SAFETY (all here): numbers, and no name of who it was.
        done(unsafe { control.SetMute(1, null()) })?;
        for (channel, (is, level)) in (0..).zip(self.levels().iter().zip(open.levels())) {
            if is != level {
                done(unsafe { control.SetChannelVolumeLevelScalar(channel, *level, null()) })?;
            }
        }
        if !Self::read(control)?.is_like(&Self { mute: true, ..open }) {
            return Err(ONE_FOR_ALL);
        }
        done(unsafe { control.SetMute(0, null()) })?;
        Some(Self::read(control)?).filter(|now| now.is_like(&open)).ok_or(ONE_FOR_ALL)
    }

    /// Opens all channels from this on.
    fn open_all(&self, control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        // What a call says does not matter, only what comes of them all: a pad may have only the master, or only channels.
        // SAFETY: numbers, and no name of who it was.
        unsafe {
            control.SetMasterVolumeLevelScalar(1.0, null());
            for (channel, level) in (0..).zip(Self::read(control)?.levels()) {
                if *level < 1.0 {
                    control.SetChannelVolumeLevelScalar(channel, 1.0, null());
                }
            }
            control.SetMute(0, null());
        }
        Some(Self::read(control)?).filter(|now| now.felt() > 1.0 - Self::STEP).ok_or(E_FAIL)
    }

    /// Makes it like this again: a mute comes before the levels, or goes after them. What does not go is left.
    fn restore(&self, control: &Com<IAudioEndpointVolume>) {
        // SAFETY: numbers, and no name of who it was.
        unsafe {
            if self.mute {
                control.SetMute(1, null());
            }
            let mut all = self.channels > 0;
            for (channel, level) in (0..).zip(self.levels()) {
                all &= control.SetChannelVolumeLevelScalar(channel, *level, null()) >= 0;
            }
            if !all {
                control.SetMasterVolumeLevelScalar(self.master, null());
            }
            if !self.mute {
                control.SetMute(0, null());
            }
        }
    }
}

/// The pad's sound output.
pub(super) struct Output {
    device: Com<IMMDevice>,
    meter: Option<Com<IAudioMeterInformation>>,
    volume: Option<Com<IAudioEndpointVolume>>,
    all: Com<IMMDeviceEnumerator>,
    name: String,
    format: Format,
    by: By,
    /// The last to go.
    _com: Rc<Started>,
}

impl Output {
    fn new(from: &Sounds, device: Com<IMMDevice>, name: String, by: By) -> Result<Self, i32> {
        let format = Format::mixed(&activate(&device)?)?;
        let (meter, volume) = (activate(&device).ok(), activate(&device).ok());
        Ok(Self { device, meter, volume, all: from.all.clone(), name, format, by, _com: from.com.clone() })
    }

    /// One line for the log.
    pub(super) fn about(&self) -> String {
        let f = &self.format;
        let volume = self.volume.as_ref().and_then(|v| Some((v, Volume::read(v).ok()?))).map_or("volume not told".to_owned(), |(control, now)| {
            // One number where all are the same.
            let all = if now.levels().iter().all(|level| *level == now.levels[0]) { &[now.master] } else { now.levels() };
            let each: Vec<String> = all.iter().map(|level| format!("{:.0}", level * 100.0)).collect();
            let mut own = 0;
            // SAFETY: room for what is asked. 1: the volume, 2: the mute.
            let own = match unsafe { control.QueryHardwareSupport(&mut own) } {
                told if told < 0 => "not told whose",
                _ => ["by Windows", "the volume by the pad", "the mute by the pad", "by the pad"][own as usize & 3],
            };
            format!("volume {}%{} ({own})", each.join(", "), if now.mute { ", muted" } else { "" })
        });
        format!(
            "{}: {} channels, {} Hz, {} bits{}, speakers {:#x}, {volume}, {}Windows' default output, found by its {}, {}",
            self.name,
            f.channels(),
            f.rate(),
            { f.0.Format.wBitsPerSample },
            if f.floats() { " float" } else { "" },
            { f.0.dwChannelMask },
            if self.is_default() { "" } else { "not " },
            if self.by == By::Container { "container" } else { "name" },
            self.meter.as_ref().and_then(levels).map_or("no level meter".to_owned(), |(_, n)| format!("a level meter of {n} channels")),
        )
    }

    /// How loud Windows has the actuators (0 to 1): the lower of the two, 0 where the output is muted.
    pub(super) fn felt(&self) -> Option<f32> {
        Volume::read(self.volume.as_ref()?).ok().map(|now| now.felt())
    }

    /// Opens the actuators' volume in Windows all the way and takes the mute off. The speaker stays as loud as it was, silent
    /// where it was muted (`ONE_FOR_ALL`: this pad cannot). Or, where the speaker is shut another way, all channels are opened:
    /// headphones in the pad too, so only where nobody listens to it (muted, or at 0). What is open already is not touched, and
    /// after an error all is as before.
    pub(super) fn open_up(&self, speaker_shut: bool) -> Result<Opened, i32> {
        let control = self.volume.as_ref().ok_or(E_NOINTERFACE)?;
        let was = Volume::read(control)?;
        if was.felt() > 1.0 - Volume::STEP {
            return Ok(Opened { was, left: was });
        }
        match if speaker_shut { was.open_all(control) } else { was.open_apart(control) } {
            Ok(left) => Ok(Opened { was, left }),
            Err(error) => {
                was.restore(control);
                Err(error)
            }
        }
    }

    /// Restores the volume from before `open_up`, if it is still as that call left it: it may have been changed
    /// manually since. This may be another `Output` of the same pad, plugged in again.
    pub(super) fn put_back(&self, opened: &Opened) {
        let Some(control) = &self.volume else { return };
        let Some(now) = Volume::read(control).ok().filter(|_| opened.was != opened.left) else { return };
        if now.is_like(&opened.left) {
            opened.was.restore(control);
        } else if now.is_like(&Volume { mute: true, ..opened.left }) {
            // Only muted manually since: the mute is kept, with the previous volume restored beneath it.
            Volume { mute: true, ..opened.was }.restore(control);
        }
    }

    /// Whether Windows plays on it what is not sent elsewhere.
    pub(super) fn is_default(&self) -> bool {
        let own = id(&self.device);
        own.is_some()
            && [eConsole, eMultimedia].into_iter().any(|role| {
                // SAFETY: room for what is given out.
                Com::out(|to| unsafe { self.all.GetDefaultAudioEndpoint(eRender, role, to) }).is_ok_and(|device| id(&device) == own)
            })
    }

    /// What Windows knows it by, also when it is plugged in again.
    pub(super) fn id(&self) -> Option<String> {
        id(&self.device)
    }

    /// The sound sessions on this output but our own.
    pub(super) fn others(&self) -> Others {
        let mut others = Others::default();
        // SAFETY (all here): each call gets room for what it gives out.
        // A manager of its own each time: an older one may not show the sessions that came later.
        let list = activate::<IAudioSessionManager2>(&self.device)
            .and_then(|manager| Com::<IAudioSessionEnumerator>::out(|to| unsafe { manager.GetSessionEnumerator(to) }));
        let Ok(list) = list else { return others };
        let (mut count, process) = (0, unsafe { GetCurrentProcessId() });
        if unsafe { list.GetCount(&mut count) } < 0 {
            return others;
        }
        for i in 0..count {
            let session = Com::<IAudioSessionControl>::out(|to| unsafe { list.GetSession(i, to) });
            let Ok(session) = session.and_then(|s| s.ask::<IAudioSessionControl2>()) else { continue };
            let (mut state, mut owner) = (0, 0);
            if unsafe { session.GetState(&mut state) < 0 || session.GetProcessId(&mut owner) < 0 } || state == AudioSessionStateExpired {
                continue;
            }
            let active = state == AudioSessionStateActive;
            if owner != process {
                // S_OK (0): they are the system's.
                others.foreign += u32::from(active && unsafe { session.IsSystemSoundsSession() } != 0);
            } else if !own(&session) {
                others.ours += 1;
                others.active += u32::from(active);
                // Not in the documentation, but a session has a meter too.
                let Some((peaks, count)) = session.ask().ok().as_ref().and_then(levels) else { continue };
                others.speaker = peaks[..count.min(2)].iter().fold(others.speaker, |loud, &p| loud.max(p));
                if count >= 4 {
                    others.peak = others.peak.max(peaks[2]).max(peaks[3]);
                }
            }
        }
        others
    }
}

impl Output {
    /// Opens it to play on, and starts it with silence.
    pub(super) fn open(&self) -> Result<Stream, i32> {
        let client = activate::<IAudioClient>(&self.device)?;
        // Asked again: it may have changed since the output was found.
        let (format, converts) = Format::mixed(&client)?.ours();
        let channels = usize::from(format.channels());
        if channels < 4 {
            return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
        }
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | if converts { AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY } else { 0 };
        let session = GUID::from_u128(SESSION);
        let (mut period, mut least, mut buffer) = (0, 0, 0);
        // SAFETY: each call gets room for what it gives out, and what it reads lives until it is back.
        unsafe {
            done(client.GetDevicePeriod(&mut period, &mut least))?;
            // 0 and 0: the shortest buffer that goes with the engine's period.
            done(client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, (&raw const format.0).cast(), &session))?;
            done(client.GetBufferSize(&mut buffer))?;
            let event = Event(CreateEventW(null(), 0, 0, null()));
            if event.0.is_null() {
                return Err(E_FAIL);
            }
            done(client.SetEventHandle(event.0))?;
            let writer = Com::<IAudioRenderClient>::out(|to| client.GetService(&IAudioRenderClient::ID, to))?;
            // It plays without these as well: its name in Windows' mixer, a slider of its own there, and no quieter for a call.
            let control = Com::<IAudioSessionControl>::out(|to| client.GetService(&IAudioSessionControl::ID, to));
            if let Ok(control) = control.and_then(|c| c.ask::<IAudioSessionControl2>()) {
                control.SetDisplayName(w!("Enhanced Triggers"), null());
                control.SetGroupingParam(&session, null());
                control.SetDuckingPreference(1);
            }
            let period = u32::try_from(period * i64::from(RATE) / 10_000_000).unwrap_or(0);
            let ready = if period == 0 { buffer } else { (period + period / 4).min(buffer) };
            let made = vec![[0.0; 2]; buffer as usize];
            let stream = Stream { writer, client, event, made, channels, period, buffer, ready, fed: Instant::now(), converts, _com: self._com.clone() };
            // Silence first: otherwise the first period would begin with a gap.
            let mut at = null_mut();
            done(stream.writer.GetBuffer(ready, &mut at))?;
            done(stream.writer.ReleaseBuffer(ready, AUDCLNT_BUFFERFLAGS_SILENT as u32))?;
            done(stream.client.Start())?;
            Ok(stream)
        }
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: our own, and nobody signals it any more.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Our sound on the pad.
///
/// Windows takes one period at a time (10 ms), and has room for a little more than two (22 ms). Whatever stands ready there
/// delays what comes after it, so only a period and a quarter is kept ready: what is made now is on its way to the pad
/// 12.5 ms later. That is enough as long as this thread is less than a period late. Once it was later, and there was a gap,
/// a period more is kept ready from then on, as far as there is room: then it is 22 ms.
pub(super) struct Stream {
    writer: Com<IAudioRenderClient>,
    client: Com<IAudioClient>,
    event: Event,
    /// Room for what `turn` has made.
    made: Vec<[f32; 2]>,
    channels: usize,
    /// In frames: how many Windows takes at a time, how many it has room for, and how many are kept ready there.
    period: u32,
    buffer: u32,
    ready: u32,
    /// When it last got some.
    fed: Instant,
    converts: bool,
    /// The last to go.
    _com: Rc<Started>,
}

impl Stream {
    /// Waits until Windows wants more (200 ms at most) and lets `fill` make it: the left and the right actuator's samples at
    /// 48 kHz, -1 to 1. Gives how many frames were made (0: none were wanted in that time). An error: the output is gone or
    /// has changed; find it and open it again.
    pub(super) fn turn(&mut self, fill: impl FnOnce(&mut [[f32; 2]])) -> Result<usize, i32> {
        let until = Instant::now() + Duration::from_millis(200);
        let mut left = 0;
        loop {
            let ms = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            // SAFETY: our own event.
            let waited = unsafe { WaitForSingleObject(self.event.0, ms) };
            if waited == WAIT_FAILED {
                return Err(E_FAIL);
            }
            // An output that is gone signals nothing any more, but says so here.
            done(unsafe { self.client.GetCurrentPadding(&mut left) })?;
            if left < self.ready {
                break;
            }
            if waited != WAIT_OBJECT_0 {
                return Ok(0);
            }
        }
        // There was a gap: nothing is left, or by the clock a whole period more should be gone than there was.
        let lasts = Duration::from_micros(u64::from(self.ready + self.period / 2) * 1_000_000 / u64::from(RATE));
        if left == 0 || self.fed.elapsed() > lasts {
            self.ready = (self.ready + self.period).min(self.buffer);
        }
        let wanted = self.ready.saturating_sub(left);
        let Some(made) = self.made.get_mut(..wanted as usize) else { return Err(E_FAIL) };
        made.fill([0.0; 2]);
        fill(made);
        let mut at = null_mut();
        // SAFETY: room for as many frames as asked for, ours until it is given back.
        unsafe {
            done(self.writer.GetBuffer(wanted, &mut at))?;
            if at.is_null() {
                return Err(E_POINTER);
            }
            let room = std::slice::from_raw_parts_mut(at.cast::<f32>(), made.len() * self.channels);
            for (frame, sample) in room.chunks_exact_mut(self.channels).zip(made.iter()) {
                // The speaker stays silent.
                frame.fill(0.0);
                if let [_, _, left, right, ..] = frame {
                    [*left, *right] = sample.map(clean);
                }
            }
            done(self.writer.ReleaseBuffer(wanted, 0))?;
        }
        self.fed = Instant::now();
        Ok(wanted as usize)
    }

    /// One line for the log.
    pub(super) fn info(&self) -> String {
        let ms = |frames: u32| f64::from(frames) * 1000.0 / f64::from(RATE);
        format!(
            "{:.1} ms at a time, {:.1} ms kept ready, room for {:.1} ms, {}",
            ms(self.period),
            ms(self.ready),
            ms(self.buffer),
            if self.converts { "Windows converts the format" } else { "in Windows' own format" },
        )
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: an error (the output is gone) does not matter here.
        unsafe { self.client.Stop() };
    }
}

/// What may go to the pad: from -1 to 1, and what is no number is silence.
fn clean(sample: f32) -> f32 {
    if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 }
}

/// While it is held, this thread runs as Windows' "Pro Audio" (MMCSS): a busy game does not keep it waiting. avrt.dll is
/// looked up, not imported, so that the mod loads without it.
pub(super) struct Hurry {
    avrt: HMODULE,
    task: HANDLE,
}

impl Hurry {
    pub(super) fn new() -> Option<Self> {
        type Set = unsafe extern "system" fn(*const u16, *mut u32) -> HANDLE;
        // SAFETY: Windows' own library, and its function with these arguments.
        unsafe {
            let avrt = LoadLibraryExW(w!("avrt.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if avrt.is_null() {
                return None;
            }
            let mut index = 0;
            let task = GetProcAddress(avrt, s!("AvSetMmThreadCharacteristicsW"))
                .map_or(null_mut(), |set| std::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(set)(w!("Pro Audio"), &mut index));
            if task.is_null() {
                FreeLibrary(avrt);
                return None;
            }
            Some(Self { avrt, task })
        }
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        type Revert = unsafe extern "system" fn(HANDLE) -> i32;
        // SAFETY: what `new` got, given back once, by the same thread (it cannot be sent to another).
        unsafe {
            if let Some(revert) = GetProcAddress(self.avrt, s!("AvRevertMmThreadCharacteristics")) {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Revert>(revert)(self.task);
            }
            FreeLibrary(self.avrt);
        }
    }
}

/// Whether a session is that of our own stream: its group is ours, or its name in Windows has our number.
fn own(session: &Com<IAudioSessionControl2>) -> bool {
    let mut group = GUID::default();
    // SAFETY: room for what is given out.
    if unsafe { session.GetGroupingParam(&mut group) } >= 0 && number(&group) == SESSION {
        return true;
    }
    let digits = format!("{SESSION:032x}");
    given(|to| unsafe { session.GetSessionInstanceIdentifier(to) }).is_some_and(|name| name.to_ascii_lowercase().replace('-', "").contains(&digits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_is_known_by_its_path() {
        let usb = r"\\?\HID#VID_054C&PID_0DF2&MI_03#8&2a1b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let bluetooth = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#9&1a2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!([usb, bluetooth].map(model), [Some(0x0DF2), Some(0x0CE6)]);
        // A DualShock 4, and another maker's.
        assert_eq!([r"\\?\hid#vid_054c&pid_09cc&mi_03#8&1", r"\\?\hid#vid_045e&pid_0ce6#7&1", ""].map(model), [None; 3]);
    }

    #[test]
    fn no_container_is_none() {
        for none in [0, 0x00000000_0000_0000_FFFF_FFFFFFFFFFFF, !0] {
            assert_eq!(container(&GUID::from_u128(none)), None);
        }
        assert_eq!(container(&DEVPKEY_Device_ContainerId.fmtid), Some(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c));
    }

    #[test]
    fn an_output_is_a_pads_by_its_container_or_by_its_name() {
        let pad = |pid, container| Pad { pid, container };
        let (edge, plain) = (pad(0x0DF2, Some(7)), pad(0x0CE6, Some(8)));
        let name = "Speakers (DualSense Wireless Controller)";
        assert_eq!(known(&[plain, edge], 0, "Speakers", Some(7)), Some((By::Container, true)));
        assert_eq!(known(&[plain, edge], 0x0CE6, "Speakers", Some(7)), Some((By::Container, false)), "the other model");
        assert_eq!(known(&[edge], 0, name, Some(9)), None, "another device");
        assert_eq!(known(&[edge], 0, "Speakers", Some(9)), None);
        assert_eq!(known(&[edge], 0, name, None), Some((By::Name, true)));
        assert_eq!(known(&[pad(0x0DF2, None)], 0x0DF2, name, Some(9)), Some((By::Name, false)));
        assert_eq!(known(&[], 0x0DF2, "DualSense Edge Wireless Controller", None), Some((By::Name, true)));
        assert_eq!(known(&[], 0x0CE6, "Speakers (Wireless Controller)", None), Some((By::Name, true)));
        assert_eq!(known(&[], 0, "Speakers", None), None);
        assert!((By::Container, false, false) > (By::Name, true, true));
    }

    #[test]
    fn what_is_no_sound_is_silence_and_the_rest_is_kept_in_bounds() {
        assert_eq!([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.7, -3.0, 0.25].map(clean), [0.0, 0.0, 0.0, 1.0, -1.0, 0.25]);
    }

    fn format(tag: u16, channels: u16, rate: u32, bits: u16, kind: u128) -> Format {
        let frame = channels * bits / 8;
        let plain = WAVEFORMATEX {
            wFormatTag: tag,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(frame),
            nBlockAlign: frame,
            wBitsPerSample: bits,
            cbSize: if tag == EXTENSIBLE { 22 } else { 0 },
        };
        let samples = WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: bits };
        let whole = WAVEFORMATEXTENSIBLE { Format: plain, Samples: samples, dwChannelMask: 0x33, SubFormat: GUID::from_u128(kind) };
        // SAFETY: it is whole.
        unsafe { Format::read((&raw const whole).cast()) }
    }

    fn bytes(of: &Format) -> [u8; 40] {
        // SAFETY: packed, and any bytes will do.
        unsafe { std::mem::transmute::<WAVEFORMATEXTENSIBLE, [u8; 40]>(of.0) }
    }

    #[test]
    fn windows_own_format_is_played_in_where_it_will_do() {
        const WHOLES: u128 = 0x00000001_0000_0010_8000_00aa00389b71;
        for own in [format(EXTENSIBLE, 4, 48_000, 32, FLOATS), format(FLOAT, 6, 48_000, 32, 0)] {
            let (played, converted) = own.ours();
            assert!(!converted && bytes(&played) == bytes(&own));
        }
        for other in [format(EXTENSIBLE, 4, 44_100, 32, FLOATS), format(EXTENSIBLE, 4, 48_000, 32, WHOLES), format(EXTENSIBLE, 4, 48_000, 16, WHOLES)] {
            let (played, converted) = other.ours();
            assert!(converted && bytes(&played) == bytes(&format(EXTENSIBLE, 4, 48_000, 32, FLOATS)));
        }
        // 1 is a plain format of whole numbers: no places are told, and none are made up.
        assert_eq!({ format(1, 4, 48_000, 16, 0).ours().0.0.dwChannelMask }, 0);
    }

    /// The made-up card of narzedzia/pad-audio. An ordinary run has none and does not look for one: the tests with it pass.
    fn card() -> Option<(Sounds, Output)> {
        std::env::var_os("PULSE_SERVER")?;
        let sounds = Sounds::new()?;
        let output = sounds.find(0x0DF2).ok()?;
        Some((sounds, output))
    }

    /// Plays a tone (Hz, loudness) on each actuator for so long; how many turns it took.
    fn play(stream: &mut Stream, ms: usize, tones: [(f32, f32); 2]) -> Result<usize, i32> {
        let (mut at, mut turns) = (0, 0);
        while at < ms * 48 {
            at += stream.turn(|room| {
                for (i, sample) in room.iter_mut().enumerate() {
                    *sample = tones.map(|(hz, loud)| loud * (std::f32::consts::TAU * hz * ((at + i) as f32 / 48_000.0)).sin());
                }
            })?;
            turns += 1;
        }
        Ok(turns)
    }

    #[test]
    fn the_pads_output_is_found() {
        let Some((sounds, output)) = card() else { return };
        let about = output.about();
        println!("{about}\n{:?}, felt {:?}", output.others(), output.felt());
        assert!(about.contains(": 4 channels, ") && about.contains(" 32 bits float, speakers 0x33, volume "), "{about}");
        assert!(about.contains(", not Windows' default output, found by its name, "), "{about}");
        assert!(!output.is_default());
        assert_eq!(output.others(), Others::default());
        drop(sounds);
        assert_eq!(output.about(), about, "it outlives the way to it");
    }

    fn volume(mute: bool, levels: &[f32]) -> Volume {
        let mut all = [0.0; 8];
        all[..levels.len()].copy_from_slice(levels);
        Volume { mute, master: levels.iter().copied().fold(0.0, f32::max), channels: levels.len(), levels: all }
    }

    #[test]
    fn the_actuators_open_and_the_speaker_stays_as_it_is() {
        for (is, open) in [
            (volume(true, &[0.0; 4]), Some(volume(false, &[0.0, 0.0, 1.0, 1.0]))),
            (volume(true, &[0.5; 4]), Some(volume(false, &[0.0, 0.0, 1.0, 1.0]))),
            (volume(false, &[0.5, 0.25, 0.5, 0.25]), Some(volume(false, &[0.5, 0.25, 1.0, 1.0]))),
            (volume(true, &[0.5; 6]), Some(volume(false, &[0.0, 0.0, 1.0, 1.0, 0.0, 0.0]))),
            (volume(false, &[0.5; 6]), Some(volume(false, &[0.5, 0.5, 1.0, 1.0, 0.5, 0.5]))),
            (volume(false, &[1.0; 4]), Some(volume(false, &[1.0; 4]))),
            (volume(true, &[0.5]), None),
        ] {
            assert_eq!(is.opened(), open);
        }
    }

    #[test]
    fn what_is_felt_is_the_lower_of_the_two_actuators() {
        let felt = [volume(false, &[0.1, 0.2, 0.4, 0.3]), volume(true, &[1.0; 4]), volume(false, &[0.7]), Volume { master: 0.6, ..volume(false, &[]) }].map(|v| v.felt());
        assert_eq!(felt, [0.3, 0.0, 0.7, 0.6]);
    }

    #[test]
    fn a_volume_is_the_same_but_for_a_small_step() {
        let open = volume(false, &[0.0, 0.0, 1.0, 1.0]);
        assert!(volume(false, &[0.0, 0.01, 0.99, 1.0]).is_like(&open) && Volume { master: 0.3, ..open }.is_like(&open));
        for other in [volume(true, &[0.0, 0.0, 1.0, 1.0]), volume(false, &[1.0; 4]), volume(false, &[0.0, 0.0, 1.0]), volume(false, &[0.0, 0.0, 0.9, 1.0])] {
            assert!(!other.is_like(&open), "{other:?}");
        }
        assert!(!volume(false, &[]).is_like(&Volume { master: 0.3, ..volume(false, &[]) }), "only the master is told");
    }

    /// Wine tells the mute and the master, always open, and sets neither.
    #[test]
    fn a_volume_that_is_open_is_left_alone() {
        let Some((_, output)) = card() else { return };
        for speaker_shut in [false, true] {
            let opened = output.open_up(speaker_shut).unwrap();
            assert_eq!(opened.was, opened.left);
            output.put_back(&opened);
            assert_eq!(output.felt(), Some(1.0));
        }
    }

    /// Recorded by pad-audio.sh, which tells what each channel played.
    #[test]
    fn a_tone_is_played_on_each_actuator() {
        let Some((_, output)) = card() else { return };
        let _hurry = Hurry::new();
        let mut stream = output.open().unwrap();
        println!("{}, hurry: {}", stream.info(), _hurry.is_some());
        let turns = play(&mut stream, 2000, [(160.0, 0.5), (60.0, 0.25)]).unwrap();
        println!("{turns} turns; {}", stream.info());
        assert!(turns >= 2000 / 30, "in small parts");
    }

    /// Wine does not count a program's handles, but gives a new one the first free number: it grows with each left open.
    #[test]
    fn opened_and_closed_200_times_nothing_is_left() {
        let Some((sounds, _)) = card() else { return };
        let in_use = || (Event(unsafe { CreateEventW(null(), 0, 0, null()) }).0 as usize, crate::heap::LIVE.load(std::sync::atomic::Ordering::Relaxed));
        let mut first = None;
        for round in 0..200 {
            let output = sounds.find(0).unwrap();
            let mut stream = output.open().unwrap();
            for _ in 0..round % 3 {
                assert!(stream.turn(|room| room.fill([0.0; 2])).unwrap() > 0);
            }
            drop(output);
            drop(stream);
            // The first ones make what stays for all.
            if round == 9 {
                first = Some(in_use());
            }
        }
        assert_eq!(Some(in_use()), first, "handles, bytes");
    }
}
