//! Audio output of the controller. Connected via USB, a DualSense is also an audio device with four channels at 48 kHz:
//! channels 1 and 2 are its speaker, channels 3 and 4 its left and right actuator. The output is identified by the
//! container ID that all functions of one physical device share, and opened through WASAPI: in shared mode together
//! with other streams, or in exclusive mode.
//!
//! windows-sys has no COM interfaces, so the few used here are declared by hand (`com!`).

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
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_BUFFER_TOO_LARGE, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AudioSessionStateActive, AudioSessionStateExpired,
    DEVICE_STATE_ACTIVE, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eCommunications,
    eConsole, eMultimedia, eRender,
};
use windows_sys::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows_sys::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, WaitForSingleObject};
use windows_sys::Win32::System::Variant::{VT_CLSID, VT_LPWSTR};
use windows_sys::core::{GUID, s, w};

use super::route::{AudioSession, DeviceUse, program_name};

/// A reference to a COM object, released when dropped.
struct Com<T>(NonNull<c_void>, PhantomData<T>);

trait Interface {
    const ID: GUID;
}

impl<T> Com<T> {
    /// The method at index `place` of the object's vtable.
    unsafe fn method(&self, place: usize) -> *const c_void {
        unsafe { *(*self.0.as_ptr().cast::<*const *const c_void>()).add(place) }
    }
}

impl<T: Interface> Com<T> {
    /// Wraps a call that returns an interface through an out pointer.
    fn out(call: impl FnOnce(*mut *mut c_void) -> i32) -> Result<Self, i32> {
        let mut at = null_mut();
        match call(&mut at) {
            told if told < 0 => Err(told),
            _ => NonNull::new(at).map(|at| Self(at, PhantomData)).ok_or(E_POINTER),
        }
    }

    /// The same object through another of its interfaces.
    fn ask<U: Interface>(&self) -> Result<Com<U>, i32> {
        type Ask = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
        // SAFETY: QueryInterface, entry 0 of every vtable.
        Com::out(|to| unsafe { std::mem::transmute::<*const c_void, Ask>(self.method(0))(self.0.as_ptr(), &U::ID, to) })
    }
}

impl<T> Clone for Com<T> {
    fn clone(&self) -> Self {
        // SAFETY: AddRef, entry 1 of every vtable; the copy is released separately.
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(self.method(1))(self.0.as_ptr()) };
        Self(self.0, PhantomData)
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // SAFETY: Release, entry 2 of every vtable; this reference is not used again.
        unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(self.method(2))(self.0.as_ptr()) };
    }
}

/// COM interfaces: the ID, and those methods that are used here, under their names in Microsoft's headers and each with
/// its vtable index (0 to 2 belong to IUnknown). A wrong index crashes the game.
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
        5 GetDevice(id: *const u16, device: *mut *mut c_void);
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
        7 IsFormatSupported(share: i32, format: *const WAVEFORMATEX, nearest: *mut *mut WAVEFORMATEX);
        8 GetMixFormat(format: *mut *mut WAVEFORMATEX);
        9 GetDevicePeriod(usual: *mut i64, least: *mut i64);
        10 Start();
        11 Stop();
        13 SetEventHandle(event: HANDLE);
        14 GetService(id: *const GUID, to: *mut *mut c_void);
    }
    IAudioClient3 = 0x7ed4ee07_8e67_4cd4_8c1a_2b7a5987ad42 {
        18 GetSharedModeEnginePeriod(format: *const WAVEFORMATEX, usual: *mut u32, step: *mut u32, least: *mut u32, most: *mut u32);
    }
    IAudioRenderClient = 0xf294acfc_3146_4483_a7bf_addca7c260e2 {
        3 GetBuffer(frames: u32, data: *mut *mut u8);
        4 ReleaseBuffer(frames: u32, flags: u32);
    }
    // Applies to a whole audio session with all its streams.
    IChannelAudioVolume = 0x1c158861_b533_4b30_b1cf_e853e51c59b8 {
        3 GetChannelCount(count: *mut u32);
        4 SetChannelVolume(channel: u32, level: f32, context: *const GUID);
        5 GetChannelVolume(channel: u32, level: *mut f32);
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
        12 GetSessionIdentifier(id: *mut *mut u16);
        13 GetSessionInstanceIdentifier(id: *mut *mut u16);
        14 GetProcessId(id: *mut u32);
        15 IsSystemSoundsSession();
        16 SetDuckingPreference(out: i32);
    }
}

/// The device is in use: by an exclusive stream, or by shared ones if exclusive mode is requested.
pub(super) const IN_USE: i32 = AUDCLNT_E_DEVICE_IN_USE;
/// Audio session of the mod's own stream, which distinguishes it from the launcher's sessions in the same process.
const SESSION: u128 = 0xcb8cd124_5b7b_435e_ba62_30bd793a2c6b;

/// PKEY_Device_FriendlyName, and the property key of the container ID as used by audio endpoints.
const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
const CONTAINER: PROPERTYKEY = PROPERTYKEY { fmtid: DEVPKEY_Device_ContainerId.fmtid, pid: DEVPKEY_Device_ContainerId.pid };

/// `WAVEFORMATEX.wFormatTag` values, and the sub-formats of a `WAVEFORMATEXTENSIBLE` for float and integer samples.
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;
const FLOATS: u128 = 0x00000003_0000_0010_8000_00aa00389b71;
const WHOLES: u128 = 0x00000001_0000_0010_8000_00aa00389b71;

/// Upper limit for the number of channels of an output.
const MOST: usize = 32;

/// Sample rate of the output (Hz).
const RATE: u32 = 48_000;

fn done(told: i32) -> Result<(), i32> {
    if told < 0 { Err(told) } else { Ok(()) }
}

fn number(id: &GUID) -> u128 {
    u128::from(id.data1) << 96 | u128::from(id.data2) << 80 | u128::from(id.data3) << 64 | u128::from(u64::from_be_bytes(id.data4))
}

/// The container ID. None for the values that stand for built-in devices and for devices without a container.
fn container(id: &GUID) -> Option<u128> {
    Some(number(id)).filter(|id| ![0, 0xFFFF_FFFF_FFFF_FFFF, !0].contains(id))
}

/// Reads a null-terminated UTF-16 string.
unsafe fn text(at: *const u16) -> String {
    if at.is_null() {
        return String::new();
    }
    let text: Vec<u16> = (0..4096).map(|i| unsafe { *at.add(i) }).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&text)
}

/// The string that a call returns through an out pointer; its memory is freed.
fn given(call: impl FnOnce(*mut *mut u16) -> i32) -> Option<String> {
    let mut at = null_mut();
    let told = call(&mut at);
    if at.is_null() {
        return None;
    }
    // SAFETY: a string allocated by the call.
    let text = unsafe { text(at) };
    unsafe { CoTaskMemFree(at.cast()) };
    (told >= 0).then_some(text)
}

fn id(device: &Com<IMMDevice>) -> Option<String> {
    // SAFETY: a valid out pointer.
    given(|to| unsafe { device.GetId(to) })
}

/// A DualSense as a HID device: product ID and container ID.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pad {
    pid: u16,
    container: Option<u128>,
}

/// The product ID of a DualSense from the path of its HID device: `vid_054c&pid_0ce6` via USB, `vid&0002054c_pid&0ce6`
/// via Bluetooth.
fn model(path: &str) -> Option<u16> {
    let path = path.to_ascii_lowercase();
    [0x0CE6, 0x0DF2].into_iter().find(|pid| ["vid_054c&pid_", "054c_pid&"].iter().any(|start| path.contains(&format!("{start}{pid:04x}"))))
}

/// All DualSense controllers that are present, via USB or Bluetooth. None of the devices is opened.
fn pads() -> Vec<Pad> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
    let mut pads = Vec::new();
    // SAFETY: Win32 calls with buffers of the stated sizes.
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
            // Buffer for a long path, aligned for the struct.
            let mut room = [0u64; 256];
            let detail = room.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut device = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiGetDeviceInterfaceDetailW(set, &one, detail, size_of_val(&room) as u32, null_mut(), &mut device) == 0 {
                continue;
            }
            // The call null-terminates the path.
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

/// How an output was identified as the controller's, in ascending order of reliability.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum By {
    Name,
    Container,
}

/// Whether an output belongs to a controller, and whether that is the requested model (`pid`, 0: any). The name is used
/// only if Windows does not report the container of the output or of a controller, or reports no controller at all.
fn known(pads: &[Pad], pid: u16, name: &str, container: Option<u128>) -> Option<(By, bool)> {
    if let Some(pad) = pads.iter().find(|p| container.is_some() && p.container == container) {
        return Some((By::Container, pid == 0 || pid == pad.pid));
    }
    let untold = container.is_none() || pads.is_empty() || pads.iter().any(|p| p.container.is_none());
    let named = name.contains("DualSense") || name.contains("Wireless Controller");
    (untold && named).then(|| (By::Name, pid == 0 || name.contains("Edge") == (pid == 0x0DF2)))
}

/// An audio format, always stored as `WAVEFORMATEXTENSIBLE`; Windows also returns the shorter `WAVEFORMATEX`.
#[derive(Clone, Copy)]
struct Format(WAVEFORMATEXTENSIBLE);

impl Format {
    /// # Safety
    ///
    /// `at` points to a complete format, of the length stated in it.
    unsafe fn read(at: *const WAVEFORMATEX) -> Self {
        let mut format = WAVEFORMATEXTENSIBLE { Format: unsafe { at.read_unaligned() }, ..Default::default() };
        let more = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
        if format.Format.wFormatTag == EXTENSIBLE && usize::from(format.Format.cbSize) >= more {
            format = unsafe { at.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            format.Format.cbSize = more as u16;
        }
        Self(format)
    }

    /// The mix format of the shared-mode engine.
    fn mixed(client: &Com<IAudioClient>) -> Result<Self, i32> {
        let mut at = null_mut();
        // SAFETY: a format allocated by the call, read and then freed.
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

    /// The format to play in, given this mix format: the same if it has 32-bit float samples at 48 kHz, otherwise one
    /// that has them, with the same channels, which Windows converts (true).
    fn ours(self) -> (Self, bool) {
        if self.floats() && self.rate() == RATE { (self, false) } else { (self.like(32, FLOATS), true) }
    }

    /// The same channels at 48 kHz with another sample type.
    fn like(self, bits: u16, kind: u128) -> Self {
        let mut format = self.0;
        let frame = format.Format.nChannels.saturating_mul(bits / 8);
        format.Format = WAVEFORMATEX {
            wFormatTag: EXTENSIBLE,
            nChannels: format.Format.nChannels,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(frame),
            nBlockAlign: frame,
            wBitsPerSample: bits,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        };
        format.Samples = WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: bits };
        format.SubFormat = GUID::from_u128(kind);
        Self(format)
    }

    fn channels(&self) -> u16 {
        self.0.Format.nChannels
    }

    fn rate(&self) -> u32 {
        self.0.Format.nSamplesPerSec
    }

    /// Whether the samples are 32-bit floats.
    fn floats(&self) -> bool {
        let tag = self.0.Format.wFormatTag;
        self.0.Format.wBitsPerSample == 32 && (tag == FLOAT || tag == EXTENSIBLE && number(&{ self.0.SubFormat }) == FLOATS)
    }
}

/// Peak level of each channel from a meter, and the number of channels.
fn levels(meter: &Com<IAudioMeterInformation>) -> Option<([f32; MOST], usize)> {
    let (mut count, mut peaks) = (0, [0.0; MOST]);
    // SAFETY: a buffer for the requested number of channels. The call requires the full channel count.
    let ok = unsafe { meter.GetMeteringChannelCount(&mut count) >= 0 && count as usize <= MOST && meter.GetChannelsPeakValues(count, peaks.as_mut_ptr()) >= 0 };
    ok.then_some((peaks, count as usize))
}

fn activate<T: Interface>(device: &Com<IMMDevice>) -> Result<Com<T>, i32> {
    // SAFETY: activates the requested interface, or returns an error.
    Com::out(|to| unsafe { device.Activate(&T::ID, CLSCTX_ALL, null_mut(), to) })
}

/// Friendly name and container ID of an output.
fn told(device: &Com<IMMDevice>) -> (String, Option<u128>) {
    // SAFETY: 0 is STGM_READ.
    let Ok(store) = Com::<IPropertyStore>::out(|to| unsafe { device.OpenPropertyStore(0, to) }) else { return (String::new(), None) };
    let get = |key: &PROPERTYKEY| {
        let mut value = PROPVARIANT::default();
        // SAFETY: an empty value, filled by the call and cleared afterwards; the pointer read matches the type in `vt`.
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

/// COM initialization of this thread, ended when the last object that depends on it is dropped.
struct Started(bool);

impl Drop for Started {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful initialization, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Access to the audio devices for one thread. Created, used and dropped on that thread, as is everything obtained from
/// it (which may outlive it).
pub(super) struct Sounds {
    all: Com<IMMDeviceEnumerator>,
    com: Rc<Started>,
}

/// Why no output of the controller is available.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Missing {
    /// No DualSense is connected.
    NoPad,
    /// A DualSense is connected, but has no audio output: it uses Bluetooth, or the output is disabled in Windows.
    NoOutput,
    /// The output has only this many channels, and so none for the actuators.
    Channels(u16),
    /// Error code from Windows; a new `Sounds` may resolve it.
    Failed(i32),
}

impl Sounds {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: initializes COM for this thread.
        let hr = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) };
        // COM may be initialized already with another threading model. That is sufficient, but must not be undone here.
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
            return None;
        }
        let com = Rc::new(Started(hr >= 0));
        // SAFETY: creates the requested interface, or returns an error.
        let all = Com::out(|to| unsafe { CoCreateInstance(&MMDeviceEnumerator, null_mut(), CLSCTX_ALL, &IMMDeviceEnumerator::ID, to) }).ok()?;
        Some(Self { all, com })
    }

    /// The controller's audio output: the active one with the same container ID as the controller's HID device or, if
    /// Windows reports none, by its name. `pid`: the preferred model (0: any).
    pub(super) fn find(&self, pid: u16) -> Result<Output, Missing> {
        let pads = pads();
        // SAFETY (entire function): each call receives valid out pointers.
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

/// Identifies an output for another thread, which opens an instance of its own.
pub(super) struct Same {
    id: String,
    name: String,
    by: By,
}

impl Sounds {
    /// Opens the output that another thread has found.
    pub(super) fn again(&self, same: &Same) -> Result<Output, i32> {
        let id: Vec<u16> = same.id.encode_utf16().chain([0]).collect();
        // SAFETY: a null-terminated string and a valid out pointer.
        let device = Com::<IMMDevice>::out(|to| unsafe { self.all.GetDevice(id.as_ptr(), to) })?;
        Output::new(self, device, same.name.clone(), same.by)
    }
}

/// Error code of the mod: the controller has one volume for all channels, so the actuators cannot be raised without the
/// speaker.
pub(super) const ONE_FOR_ALL: i32 = 0xA004_0001_u32 as i32;

/// Volume of an output in Windows (0 to 1): mute, master and each channel (`channels` is 0 if they are not reported).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Volume {
    pub mute: bool,
    pub master: f32,
    pub channels: usize,
    pub levels: [f32; 8],
}

/// Result of `open_up`: the volume before and after (equal if no change was necessary).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Opened {
    pub was: Volume,
    pub left: Volume,
}

impl Volume {
    /// Tolerance for comparing levels: some controllers have small volume steps.
    const STEP: f32 = 0.02;

    fn read(control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        let (mut mute, mut master, mut count, mut levels) = (0, 0.0, 0, [0.0; 8]);
        // SAFETY: each call receives valid out pointers.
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

    /// Volume of the actuators: the lower of the two, 0 when muted.
    fn felt(&self) -> f32 {
        match self.levels() {
            _ if self.mute => 0.0,
            [_, _, left, right, ..] => left.min(*right),
            _ => self.master,
        }
    }

    /// The target volume: actuators at 100%, not muted, and the other channels as audible as before (0 if the output
    /// was muted). None: fewer than four channels.
    fn opened(&self) -> Option<Self> {
        let mut open = Self { mute: false, master: 1.0, ..*self };
        if self.mute {
            open.levels = [0.0; 8];
        }
        open.levels[2..4].fill(1.0);
        (self.channels >= 4).then_some(open)
    }

    /// Compares two volumes. The master is ignored if channels are reported.
    fn is_like(&self, other: &Self) -> bool {
        let near = |a: &f32, b: &f32| (a - b).abs() < Self::STEP;
        let same = self.levels().iter().zip(other.levels()).all(|(a, b)| near(a, b));
        self.mute == other.mute && self.channels == other.channels && if self.channels > 0 { same } else { near(&self.master, &other.master) }
    }

    /// Raises the actuators, starting from this volume, and keeps the level of the other channels.
    fn open_apart(&self, control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        let open = self.opened().ok_or(ONE_FOR_ALL)?;
        // The output stays muted until it is verified that only the actuators were raised. With one volume for all
        // channels, the speaker or connected headphones would otherwise play at full volume. SAFETY (entire function):
        // plain values, and no event context.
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

    /// Raises all channels, starting from this volume.
    fn open_all(&self, control: &Com<IAudioEndpointVolume>) -> Result<Self, i32> {
        // Only the outcome is checked, not the individual calls: some controllers have only a master volume, others
        // only channel volumes. SAFETY: plain values, and no event context.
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

    /// Restores this volume. A mute is set before the levels and removed after them. Values that cannot be set are
    /// skipped.
    fn restore(&self, control: &Com<IAudioEndpointVolume>) {
        // SAFETY: plain values, and no event context.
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

/// The controller's audio output.
pub(super) struct Output {
    device: Com<IMMDevice>,
    meter: Option<Com<IAudioMeterInformation>>,
    volume: Option<Com<IAudioEndpointVolume>>,
    all: Com<IMMDeviceEnumerator>,
    name: String,
    format: Format,
    by: By,
    /// Declared last, so that it is dropped last.
    _com: Rc<Started>,
}

impl Output {
    fn new(from: &Sounds, device: Com<IMMDevice>, name: String, by: By) -> Result<Self, i32> {
        let format = Format::mixed(&activate(&device)?)?;
        let (meter, volume) = (activate(&device).ok(), activate(&device).ok());
        Ok(Self { device, meter, volume, all: from.all.clone(), name, format, by, _com: from.com.clone() })
    }

    /// Description for the log.
    pub(super) fn about(&self) -> String {
        let f = &self.format;
        let volume = self.volume.as_ref().and_then(|v| Some((v, Volume::read(v).ok()?))).map_or("volume not told".to_owned(), |(control, now)| {
            // A single number if all channels are equal.
            let all = if now.levels().iter().all(|level| *level == now.levels[0]) { &[now.master] } else { now.levels() };
            let each: Vec<String> = all.iter().map(|level| format!("{:.0}", level * 100.0)).collect();
            let mut own = 0;
            // SAFETY: a valid out pointer. Bit 0: volume, bit 1: mute.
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

    /// Volume of the actuators in Windows (0 to 1): the lower of the two, 0 when muted.
    pub(super) fn felt(&self) -> Option<f32> {
        Volume::read(self.volume.as_ref()?).ok().map(|now| now.felt())
    }

    /// Raises the actuators to 100% in Windows and removes the mute. The speaker keeps its level, and stays silent if
    /// the output was muted; if the controller does not support this, the result is `ONE_FOR_ALL`.
    ///
    /// With `speaker_shut` the speaker is switched off by other means and all channels are raised, including connected
    /// headphones. This is permitted only while the output is muted or at 0.
    ///
    /// An output that is open already is not changed. After an error the previous volume is restored.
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
    /// manually since. This may be another `Output` of the same controller, reconnected in the meantime.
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

    /// Whether this is Windows' default output.
    pub(super) fn is_default(&self) -> bool {
        self.has_default_role(&[eConsole, eMultimedia])
    }

    /// Whether Windows uses this output by default for one of the `roles`.
    fn has_default_role(&self, roles: &[i32]) -> bool {
        let own = id(&self.device);
        own.is_some()
            && roles.iter().any(|&role| {
                // SAFETY: a valid out pointer.
                Com::out(|to| unsafe { self.all.GetDefaultAudioEndpoint(eRender, role, to) }).is_ok_and(|device| id(&device) == own)
            })
    }

    /// How the output is used apart from the haptics. `headphones`: they are connected to the controller's jack.
    pub(super) fn device_use(&self, headphones: bool) -> DeviceUse {
        DeviceUse {
            default_output: self.is_default(),
            communications_output: self.has_default_role(&[eCommunications]),
            headphones,
            sessions: self.other_sessions(),
        }
    }

    /// Windows' ID of the endpoint, which is the same after the controller is reconnected.
    pub(super) fn id(&self) -> Option<String> {
        id(&self.device)
    }

    pub(super) fn same(&self) -> Same {
        Same { id: self.id().unwrap_or_default(), name: self.name.clone(), by: self.by }
    }

    /// Audio sessions of this process on this output that have not expired, except the mod's own: those of the
    /// launcher.
    fn sessions(&self) -> Vec<Com<IAudioSessionControl2>> {
        // SAFETY (entire function): each call receives valid out pointers. A new session manager each time: an existing
        // one may not list sessions that were created later.
        let list = activate::<IAudioSessionManager2>(&self.device)
            .and_then(|manager| Com::<IAudioSessionEnumerator>::out(|to| unsafe { manager.GetSessionEnumerator(to) }));
        let Ok(list) = list else { return Vec::new() };
        let (mut count, process) = (0, unsafe { GetCurrentProcessId() });
        if unsafe { list.GetCount(&mut count) } < 0 {
            return Vec::new();
        }
        let one = |i| {
            let session = Com::<IAudioSessionControl>::out(|to| unsafe { list.GetSession(i, to) });
            let session = session.and_then(|s| s.ask::<IAudioSessionControl2>()).ok()?;
            let (mut state, mut owner) = (0, 0);
            let told = unsafe { session.GetState(&mut state) >= 0 && session.GetProcessId(&mut owner) >= 0 };
            (told && state != AudioSessionStateExpired && owner == process && !own(&session)).then_some(session)
        };
        (0..count).filter_map(one).collect()
    }
}

/// An audio session of the launcher on this output, with the volume of each of its channels: channels 3 and 4 carry its
/// own haptics, channels 1 and 2 the controller's speaker.
pub(super) struct Theirs {
    /// Windows' identifier of the session, valid across restarts: endpoint, program and session GUID.
    pub id: String,
    /// Current peak level: speaker channels, actuator channels.
    pub loud: [f32; 2],
    volume: Com<IChannelAudioVolume>,
    /// A stream of the mod in this session, if one was needed for access to its volume. It is never started.
    _joined: Option<Com<IAudioClient>>,
}

/// The GUID of a session from its identifier `output|program%b{GUID}`. Without one it is the process's default session,
/// 0.
fn session_of(id: &str) -> GUID {
    let digits = id.rsplit_once("%b{").and_then(|(_, rest)| rest.split_once('}')).map(|(number, _)| number.replace('-', ""));
    GUID::from_u128(digits.filter(|d| d.len() == 32).and_then(|d| u128::from_str_radix(&d, 16).ok()).unwrap_or(0))
}

impl Theirs {
    /// Volume of its channels.
    pub(super) fn now(&self) -> Result<Volume, i32> {
        let (mut count, mut levels) = (0, [0.0; 8]);
        // SAFETY: each call receives valid out pointers.
        unsafe {
            done(self.volume.GetChannelCount(&mut count))?;
            for (channel, level) in (0..count).zip(&mut levels) {
                done(self.volume.GetChannelVolume(channel, level))?;
            }
        }
        Ok(Volume { mute: false, master: 1.0, channels: (count as usize).min(8), levels })
    }

    /// Sets its two actuator channels to the levels in `to` and leaves the speaker unchanged. Returns the resulting
    /// volume.
    pub(super) fn set(&self, to: &Volume) -> Result<Volume, i32> {
        let us = GUID::from_u128(SESSION);
        for channel in 2..4 {
            // SAFETY: plain values, and a valid event context.
            done(unsafe { self.volume.SetChannelVolume(channel, to.levels[channel as usize], &us) })?;
        }
        self.now()
    }

    /// Sets its two actuator channels to 0. Returns the volume before and after.
    pub(super) fn shut(&self) -> Result<Opened, i32> {
        let was = self.now()?;
        if was.levels[2..4] == [0.0; 2] {
            return Ok(Opened { was, left: was });
        }
        let mut shut = was;
        shut.levels[2..4].fill(0.0);
        let left = self.set(&shut)?;
        if left.levels[2..4] == [0.0; 2] { Ok(Opened { was, left }) } else { Err(E_FAIL) }
    }
}

impl Output {
    /// The launcher's sessions on this output that have actuator channels, each with access to its volume, or the
    /// error.
    pub(super) fn theirs(&self) -> Vec<Result<Theirs, i32>> {
        let of = |session: Com<IAudioSessionControl2>| {
            // Undocumented: a session control provides a meter as well.
            let loud = session.ask().ok().as_ref().and_then(levels).map_or([0.0; 2], |(p, _)| [p[0].max(p[1]), p[2].max(p[3])]);
            // SAFETY (both): valid out pointers.
            let id = given(|to| unsafe { session.GetSessionIdentifier(to) }).unwrap_or_default();
            // Undocumented as well. The documented alternative is a stream that joins the session.
            let theirs = match session.ask() {
                Ok(volume) => Ok(Theirs { id, loud, volume, _joined: None }),
                Err(_) => self.join(id).map(|t| Theirs { loud, ..t }),
            };
            let mut count = 0;
            match &theirs {
                Ok(t) if unsafe { t.volume.GetChannelCount(&mut count) } >= 0 && count < 4 => None,
                _ => Some(theirs),
            }
        };
        self.sessions().into_iter().filter_map(of).collect()
    }

    /// Access to the volume of session `id` through a stream that joins it and is never started. If the session does
    /// not exist, it is created with the volume that Windows has stored for it. Fails if it belongs to another program
    /// or output.
    pub(super) fn join(&self, id: String) -> Result<Theirs, i32> {
        let client = activate::<IAudioClient>(&self.device)?;
        let format = Format::mixed(&client)?;
        // SAFETY: each call receives valid out pointers; everything it reads outlives the call.
        unsafe {
            done(client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 0, 0, (&raw const format.0).cast(), &session_of(&id)))?;
            let control = Com::<IAudioSessionControl>::out(|to| client.GetService(&IAudioSessionControl::ID, to))?;
            let is = control.ask::<IAudioSessionControl2>().ok().and_then(|c| given(|to| c.GetSessionIdentifier(to)));
            if is.is_some_and(|is| !is.eq_ignore_ascii_case(&id)) {
                return Err(E_NOINTERFACE);
            }
            let volume = Com::out(|to| client.GetService(&IChannelAudioVolume::ID, to))?;
            Ok(Theirs { id, loud: [0.0; 2], volume, _joined: Some(client) })
        }
    }

    /// Current peak level of the actuator channels from all streams together, by the output's meter.
    pub(super) fn heard(&self) -> Option<f32> {
        self.meter.as_ref().and_then(levels).filter(|(_, n)| *n >= 4).map(|(peaks, _)| peaks[2].max(peaks[3]))
    }
}

impl Output {
    /// Opens the output in shared mode. The stream starts with the first `turn`.
    pub(super) fn open(&self) -> Result<Stream, i32> {
        let client = activate::<IAudioClient>(&self.device)?;
        // Queried again: it may have changed since the output was found.
        let (format, converts) = Format::mixed(&client)?.ours();
        let channels = usize::from(format.channels());
        if channels < 4 {
            return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
        }
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | if converts { AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY } else { 0 };
        let session = GUID::from_u128(SESSION);
        let (mut period, mut least, mut buffer) = (0, 0, 0);
        // SAFETY: each call receives valid out pointers; everything it reads outlives the call.
        unsafe {
            done(client.GetDevicePeriod(&mut period, &mut least))?;
            // 0 and 0: the shortest buffer for the engine's period.
            done(client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, (&raw const format.0).cast(), &session))?;
            done(client.GetBufferSize(&mut buffer))?;
            // For the log only: whether the driver supports shorter periods.
            let (mut usual, mut step, mut offers) = (0, 0, [0; 2]);
            let [shortest, longest] = &mut offers;
            let offers = activate::<IAudioClient3>(&self.device)
                .and_then(|c| done(c.GetSharedModeEnginePeriod((&raw const format.0).cast(), &mut usual, &mut step, shortest, longest)))
                .map(|()| offers);
            let event = Event(CreateEventW(null(), 0, 0, null()));
            if event.0.is_null() {
                return Err(E_FAIL);
            }
            done(client.SetEventHandle(event.0))?;
            let writer = Com::<IAudioRenderClient>::out(|to| client.GetService(&IAudioRenderClient::ID, to))?;
            set_session_properties(&client, &session);
            let period = u32::try_from(period * i64::from(RATE) / 10_000_000).unwrap_or(0);
            let ready = Reserve::new(period, buffer);
            let made = vec![[0.0; 2]; buffer as usize];
            Ok(Stream {
                writer, client, event, made, channels, buffer, runs: false, fed: None, loud: Instant::now(),
                lates: Lates::default(), ready, offers, converts, _com: self._com.clone(),
            })
        }
    }
}

/// Optional session properties: display name in the Windows volume mixer, a separate slider there, and no attenuation
/// during calls. The stream works without them as well.
///
/// # Safety
///
/// `client` is an initialized stream.
unsafe fn set_session_properties(client: &Com<IAudioClient>, session: &GUID) {
    // SAFETY: each call receives valid pointers that outlive it.
    unsafe {
        let control = Com::<IAudioSessionControl>::out(|to| client.GetService(&IAudioSessionControl::ID, to));
        if let Ok(control) = control.and_then(|c| c.ask::<IAudioSessionControl2>()) {
            control.SetDisplayName(w!("Enhanced DualSense"), null());
            control.SetGroupingParam(session, null());
            control.SetDuckingPreference(1);
        }
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle is owned here and no longer in use.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Number of frames kept queued in Windows' buffer.
struct Reserve {
    /// Frames that Windows takes per period, and the capacity of the buffer.
    period: u32,
    room: u32,
    /// Minimum target, and current target.
    least: u32,
    now: u32,
    /// Frames since the last underrun, and the number after which the target decreases again: doubled with each
    /// underrun that follows soon.
    calm: u32,
    waits: u32,
    /// Number of underruns, for the log.
    gaps: u32,
}

impl Reserve {
    /// Initial and maximum value of `waits` in frames (5 s, 10 min). Queued frames add to the latency, and most
    /// underruns are stalls of the whole PC, minutes apart (measured).
    const WAITS: [u32; 2] = [5 * RATE, 600 * RATE];
    /// Without an underrun for this long (frames, 120 s) after the target has decreased, the next one starts from the
    /// initial value again.
    const APART: u32 = 120 * RATE;
    /// Decrease of the target per turn: 1 ms.
    const DOWN: u32 = RATE / 1000;

    fn new(period: u32, room: u32) -> Self {
        let least = if period == 0 { room } else { (period + period / 4).min(room) };
        Self { period, room, least, now: least, calm: 0, waits: Self::WAITS[0], gaps: 0 }
    }

    /// Whether an underrun has occurred, with `left` frames remaining of those that were handed over `since` ago:
    /// nothing remains, or more periods have elapsed than the queued frames cover. A slight delay is not an underrun.
    fn gap(&self, left: u32, since: Duration) -> bool {
        let served = if self.period == 0 { self.now } else { (self.now / self.period + 1) * self.period };
        left == 0 || since > Duration::from_micros(u64::from(served) * 1_000_000 / u64::from(RATE))
    }

    /// To be called before the next `frames` are handed over. `gap`: an underrun preceded them.
    fn turn(&mut self, gap: bool, frames: u32) {
        if gap {
            let waits = if self.calm >= Self::APART + self.waits { Self::WAITS[0] } else { self.waits };
            (self.now, self.calm, self.waits) = ((self.now + self.period).min(self.room), 0, (waits * 2).min(Self::WAITS[1]));
            self.gaps += 1;
        } else {
            self.calm = self.calm.saturating_add(frames);
            if self.calm > self.waits {
                self.now = self.now.saturating_sub(Self::DOWN).max(self.least);
            }
        }
    }
}

/// The haptics stream in shared mode.
///
/// Windows takes 10 ms per period and its buffer holds 22 ms. Queued frames delay all following ones, so only one and a
/// quarter periods (12.5 ms) are kept queued. This is sufficient while the playback thread is less than one period
/// late. After an underrun one more period is queued for a while, limited by the buffer to 22 ms ([`Reserve`]).
pub(super) struct Stream {
    writer: Com<IAudioRenderClient>,
    client: Com<IAudioClient>,
    event: Event,
    /// Buffer for the frames generated in `turn`.
    made: Vec<[f32; 2]>,
    channels: usize,
    /// Capacity of Windows' buffer in frames, and the number kept queued.
    buffer: u32,
    ready: Reserve,
    /// The stream starts with the first turn: a delay between opening and that turn would otherwise be an underrun.
    runs: bool,
    /// When frames were last handed over (None: not yet), and when the last non-silent ones were.
    fed: Option<Instant>,
    loud: Instant,
    lates: Lates,
    /// Shortest and longest period that the driver supports (frames), or the error.
    offers: Result<[u32; 2], i32>,
    converts: bool,
    /// Declared last, so that it is dropped last.
    _com: Rc<Started>,
}

impl Stream {
    /// Waits until Windows needs more frames (at most 200 ms) and lets `fill` generate them: left and right actuator at
    /// 48 kHz, -1 to 1. Returns their number (0: none were needed in that time). After an error the output is gone or
    /// has changed, and has to be found and opened again.
    pub(super) fn turn(&mut self, fill: impl FnOnce(&mut [[f32; 2]])) -> Result<usize, i32> {
        if !self.runs {
            self.start()?;
        }
        let until = Instant::now() + Duration::from_millis(200);
        let mut left = 0;
        loop {
            let ms = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            // SAFETY: an event owned by this stream.
            let waited = unsafe { WaitForSingleObject(self.event.0, ms) };
            if waited == WAIT_FAILED {
                return Err(E_FAIL);
            }
            // A removed device no longer signals the event; this call reports it.
            done(unsafe { self.client.GetCurrentPadding(&mut left) })?;
            if left < self.ready.now {
                break;
            }
            if waited != WAIT_OBJECT_0 {
                return Ok(0);
            }
        }
        // None in the first period, which is not evaluated.
        let since = self.fed.map(|at| at.elapsed());
        if let Some(since) = since {
            self.lates.add(since, self.ready.period);
        }
        self.ready.turn(since.is_some_and(|since| self.ready.gap(left, since)), self.ready.period);
        let wanted = self.ready.now.saturating_sub(left);
        let Some(made) = self.made.get_mut(..wanted as usize) else { return Err(E_FAIL) };
        made.fill([0.0; 2]);
        fill(made);
        let mut at = null_mut();
        // SAFETY: the buffer holds the requested number of frames and is owned until it is released.
        unsafe {
            done(self.writer.GetBuffer(wanted, &mut at))?;
            if at.is_null() {
                return Err(E_POINTER);
            }
            let room = std::slice::from_raw_parts_mut(at.cast::<f32>(), made.len() * self.channels);
            for (frame, sample) in room.chunks_exact_mut(self.channels).zip(made.iter()) {
                // The speaker channels stay silent.
                frame.fill(0.0);
                if let [_, _, left, right, ..] = frame {
                    [*left, *right] = sample.map(clean);
                }
            }
            done(self.writer.ReleaseBuffer(wanted, 0))?;
        }
        let now = Instant::now();
        self.fed = Some(now);
        if self.made[..wanted as usize].iter().flatten().any(|x| x.abs() > 0.0005) {
            self.loud = now;
        }
        Ok(wanted as usize)
    }

    /// Starts with silence, otherwise the first period would be an underrun.
    fn start(&mut self) -> Result<(), i32> {
        let mut at = null_mut();
        // SAFETY: the buffer holds as many frames as are marked silent and is owned until it is released.
        unsafe {
            done(self.writer.GetBuffer(self.ready.now, &mut at))?;
            done(self.writer.ReleaseBuffer(self.ready.now, AUDCLNT_BUFFERFLAGS_SILENT as u32))?;
            done(self.client.Start())?;
        }
        self.runs = true;
        Ok(())
    }

    /// Statistics for the log since the previous call. They do not include the total latency, which is measured with
    /// the controller's accelerometer (latency.rs): `IAudioClock` counts the time of an underrun as output.
    fn stats(&mut self) -> String {
        let ready = f64::from(self.ready.now) * 1000.0 / f64::from(RATE);
        format!("{ready:.1} ms kept ready, {} gaps, {}", self.ready.gaps, self.lates.told())
    }

    /// Description for the log.
    fn info(&self) -> String {
        let ms = |frames: u32| f64::from(frames) * 1000.0 / f64::from(RATE);
        format!(
            "{:.1} ms at a time ({}), {:.1} ms kept ready ({} gaps), room for {:.1} ms, {}",
            ms(self.ready.period),
            self.offers.map_or_else(|e| format!("others are not told: {e:#010x}"), |[least, most]| format!("it offers {:.1} to {:.1}", ms(least), ms(most))),
            ms(self.ready.now),
            self.ready.gaps,
            ms(self.buffer),
            if self.converts { "Windows converts the format" } else { "in Windows' own format" },
        )
    }
}

/// How often the playback thread was late, by delay. If it rarely is, blocks can be generated later, which reduces the
/// latency.
#[derive(Default)]
struct Lates([u32; 4]);

impl Lates {
    const MS: [f64; 4] = [2.0, 4.0, 6.0, 8.0];

    /// `since`: time since the previous turn. `period`: the expected time in frames.
    fn add(&mut self, since: Duration, period: u32) {
        let late = since.as_secs_f64() * 1000.0 - f64::from(period) * 1000.0 / f64::from(RATE);
        self.0.iter_mut().zip(Self::MS).filter(|(_, ms)| late > *ms).for_each(|(n, _)| *n += 1);
    }

    /// The counts since the previous call.
    fn told(&mut self) -> String {
        let [a, b, c, d] = std::mem::take(&mut self.0);
        format!("late by over 2, 4, 6, 8 ms: {a}, {b}, {c}, {d}x")
    }
}

/// The haptics stream in exclusive mode: no other stream can use the device, and the Windows mixer is bypassed. Samples
/// are passed to the driver in the device's native format, which reduces the latency by about 20 ms (measured), and by as much again
/// directly after another stream. Two blocks are buffered: one is output while the next one is generated.
pub(super) struct ExclusiveStream {
    writer: Com<IAudioRenderClient>,
    client: Com<IAudioClient>,
    event: Event,
    /// One block. Every turn fills it completely.
    block: Vec<[f32; 2]>,
    channels: usize,
    /// The stream starts with the first turn, as in [`Stream`].
    started: bool,
    /// When the device last requested a block, and when the last non-silent one was handed over.
    requested: Option<Instant>,
    loud: Instant,
    underruns: u32,
    lates: Lates,
    info: String,
    /// Diagnostic builds: when the stream was started, and when the driver made its first requests and got their blocks (ms after that).
    began: Option<Instant>,
    asked: Vec<[f32; 2]>,
    /// Declared last, so that it is dropped last.
    _com: Rc<Started>,
}

/// Why exclusive mode is not available: error code from Windows (0: none), and a description for the log.
pub(super) struct ExclusiveError(pub(super) i32, pub(super) String);

impl Output {
    /// The other audio sessions on the device that have not expired, of this program or another. The one of the system
    /// sounds exists on every device and is included only while it is playing. None: Windows does not provide a list.
    pub(super) fn other_sessions(&self) -> Option<Vec<AudioSession>> {
        // SAFETY (entire function): each call receives valid out pointers.
        let manager = activate::<IAudioSessionManager2>(&self.device).ok()?;
        let list = Com::<IAudioSessionEnumerator>::out(|to| unsafe { manager.GetSessionEnumerator(to) }).ok()?;
        let (mut count, process) = (0, unsafe { GetCurrentProcessId() });
        done(unsafe { list.GetCount(&mut count) }).ok()?;
        let one = |i| {
            let session = Com::<IAudioSessionControl>::out(|to| unsafe { list.GetSession(i, to) });
            let session = session.and_then(|s| s.ask::<IAudioSessionControl2>()).ok()?;
            let (mut state, mut owner) = (0, 0);
            done(unsafe { session.GetState(&mut state) }).ok()?;
            if state == AudioSessionStateExpired || own(&session) {
                return None;
            }
            let playing = state == AudioSessionStateActive;
            // 0: this is the session of the system sounds.
            if unsafe { session.IsSystemSoundsSession() } == 0 {
                return playing.then(|| AudioSession { program: "system sounds".to_owned(), internal: false, playing });
            }
            let internal = unsafe { session.GetProcessId(&mut owner) } >= 0 && owner == process;
            let program = program_name(&given(|to| unsafe { session.GetSessionIdentifier(to) }).unwrap_or_default());
            Some(AudioSession { program, internal, playing })
        };
        Some((0..count).filter_map(one).collect())
    }

    /// Opens the output in exclusive mode with blocks of `block_frames`, or longer ones if the device requires them.
    /// This disconnects every shared-mode stream on the device, so it must be called only while none of them is needed
    /// ([`DeviceUse::occupancy`]).
    pub(super) fn open_exclusive(&self, block_frames: u32) -> Result<ExclusiveStream, ExclusiveError> {
        let failed = |what: &'static str| move |e: i32| ExclusiveError(e, format!("{what}: {e:#010x}"));
        let client = activate::<IAudioClient>(&self.device).map_err(failed("IAudioClient"))?;
        let format = Format::mixed(&client).map_err(failed("GetMixFormat"))?.like(16, WHOLES);
        let (mut usual, mut least) = (0, 0);
        // SAFETY (entire function): each call receives valid out pointers; everything it reads outlives the call.
        unsafe {
            done(client.GetDevicePeriod(&mut usual, &mut least)).map_err(failed("GetDevicePeriod"))?;
            let ms = |period: i64| period as f64 / 10_000.0;
            let offers = format!("device period {:.1} ms, minimum {:.1} ms", ms(usual), ms(least));
            let takes = client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, (&raw const format.0).cast(), null_mut());
            if takes != 0 {
                return Err(ExclusiveError(takes, format!("{offers}; 16-bit format with {} channels not supported: {takes:#010x}", format.channels())));
            }
            // Buffer duration and period must be equal, and a multiple of the driver's alignment, which the first
            // attempt reports.
            let (mut each, mut frames, mut open) = (least.max(i64::from(block_frames) * 10_000_000 / i64::from(RATE)), 0, None);
            let session = GUID::from_u128(SESSION);
            for _ in 0..2 {
                let client = activate::<IAudioClient>(&self.device).map_err(failed("IAudioClient"))?;
                let told = client.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, each, each, (&raw const format.0).cast(), &session);
                if told == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED && client.GetBufferSize(&mut frames) >= 0 {
                    each = (1e7 / f64::from(RATE) * f64::from(frames) + 0.5) as i64;
                    continue;
                }
                done(told).map_err(|e| ExclusiveError(e, format!("{offers}; blocks of {:.2} ms: {e:#010x}", ms(each))))?;
                open = Some(client);
                break;
            }
            let client = open.ok_or_else(|| ExclusiveError(0, format!("{offers}; no aligned buffer size, last attempt {frames} frames")))?;
            done(client.GetBufferSize(&mut frames)).map_err(failed("GetBufferSize"))?;
            let event = Event(CreateEventW(null(), 0, 0, null()));
            done(if event.0.is_null() { E_FAIL } else { client.SetEventHandle(event.0) }).map_err(failed("SetEventHandle"))?;
            let writer = Com::<IAudioRenderClient>::out(|to| client.GetService(&IAudioRenderClient::ID, to)).map_err(failed("IAudioRenderClient"))?;
            set_session_properties(&client, &session);
            let info = format!("exclusive mode, two blocks of {:.1} ms, {} channels of 16 bits ({offers})", f64::from(frames) * 1000.0 / f64::from(RATE), format.channels());
            let (block, channels) = (vec![[0.0; 2]; frames as usize], usize::from(format.channels()));
            Ok(ExclusiveStream {
                writer, client, event, block, channels, started: false, requested: None, loud: Instant::now(),
                underruns: 0, lates: Lates::default(), info, began: None, asked: Vec::with_capacity(ASKED), _com: self._com.clone(),
            })
        }
    }
}

/// Number of requests that are noted.
const ASKED: usize = 8;

impl ExclusiveStream {
    /// Starts the stream with up to this many silent blocks queued before. Returns how many the driver has accepted.
    pub(super) fn begin(&mut self, blocks: u32) -> Result<u32, i32> {
        let (frames, mut queued) = (self.block_frames(), 0);
        self.started = true;
        // SAFETY: the buffer holds as many frames as are marked silent and is owned until it is released.
        unsafe {
            while queued < blocks {
                let mut at = null_mut();
                match self.writer.GetBuffer(frames, &mut at) {
                    AUDCLNT_E_BUFFER_TOO_LARGE if queued > 0 => break,
                    result => done(result)?,
                }
                done(self.writer.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT as u32))?;
                queued += 1;
            }
            done(self.client.Start())?;
        }
        self.began = Some(Instant::now()).filter(|_| super::measure::ON);
        Ok(queued)
    }

    /// Plays silence for about this long (ms).
    pub(super) fn runs_silent(&mut self, ms: u32) -> Result<(), i32> {
        let (blocks, since) = ((ms * RATE as u32 / 1000).div_ceil(self.block_frames()), Instant::now());
        for _ in 0..blocks {
            // A device that no longer requests blocks is recognized by the caller.
            if since.elapsed() > Duration::from_millis(u64::from(2 * ms)) {
                break;
            }
            self.turn(|_| ())?;
        }
        Ok(())
    }

    /// Waits until a block has been output (at most 200 ms) and lets `fill` generate the next one, as [`Stream::turn`].
    pub(super) fn turn(&mut self, fill: impl FnOnce(&mut [[f32; 2]])) -> Result<usize, i32> {
        if !self.started {
            self.begin(1)?;
        }
        // SAFETY: an event owned by this stream.
        match unsafe { WaitForSingleObject(self.event.0, 200) } {
            WAIT_OBJECT_0 => {}
            WAIT_FAILED => return Err(E_FAIL),
            // A removed device no longer signals the event; this call reports it.
            _ => return done(unsafe { self.client.GetCurrentPadding(&mut 0) }).map(|()| 0),
        }
        let requested = Instant::now();
        let (frames, mut at) = (self.block_frames(), null_mut());
        // SAFETY: a valid out pointer.
        match unsafe { self.writer.GetBuffer(frames, &mut at) } {
            // After a stall the event may be signalled while both blocks are still queued.
            AUDCLNT_E_BUFFER_TOO_LARGE => return Ok(0),
            result => done(result)?,
        }
        if at.is_null() {
            return Err(E_POINTER);
        }
        let previous = self.requested.replace(requested);
        self.block.fill([0.0; 2]);
        fill(&mut self.block);
        // SAFETY: the buffer holds the requested number of frames with 16-bit samples and is owned until it is
        // released.
        unsafe {
            let buffer = std::slice::from_raw_parts_mut(at.cast::<i16>(), self.block.len() * self.channels);
            for (frame, sample) in buffer.chunks_exact_mut(self.channels).zip(&self.block) {
                // The speaker channels stay silent.
                frame.fill(0);
                if let [_, _, left, right, ..] = frame {
                    [*left, *right] = sample.map(|x| (clean(x) * 32767.0) as i16);
                }
            }
            done(self.writer.ReleaseBuffer(frames, 0))?;
        }
        let now = Instant::now();
        if self.block.iter().flatten().any(|x| x.abs() > 0.0005) {
            self.loud = now;
        }
        if let Some(began) = self.began.filter(|_| self.asked.len() < ASKED) {
            self.asked.push([requested, now].map(|at| (at - began).as_secs_f32() * 1000.0));
        }
        if let Some(previous) = previous {
            self.lates.add(requested - previous, frames);
            self.underruns += u32::from(is_underrun(now - previous, frames));
        }
        Ok(self.block.len())
    }

    /// Number of underruns since the stream was opened.
    pub(super) fn underruns(&self) -> u32 {
        self.underruns
    }

    pub(super) fn block_frames(&self) -> u32 {
        self.block.len() as u32
    }

    /// Statistics for the log since the previous call.
    pub(super) fn stats(&mut self) -> String {
        let block = self.block.len() as f64 * 1000.0 / f64::from(RATE);
        let (lates, asked) = (self.lates.told(), self.asked());
        format!("exclusive mode, blocks of {block:.1} ms, {} underruns, {lates}{asked}", self.underruns)
    }

    /// Diagnostic builds: the first requests of the driver and the times at which they were met, once per stream.
    pub(super) fn asked(&mut self) -> String {
        if self.asked.len() < ASKED {
            return String::new();
        }
        self.began = None;
        let each: Vec<String> = std::mem::take(&mut self.asked).iter().map(|[asked, met]| format!("{asked:.1}-{met:.1}")).collect();
        format!("; after its start it requested blocks at (ms) {}", each.join(" "))
    }
}

/// Whether a block was handed over too late, `since` the previous one was requested: by then both have been output. A
/// time that is shorter by up to 1 ms counts as well, as that request may have been noticed late.
fn is_underrun(since: Duration, frames: u32) -> bool {
    since + Duration::from_millis(1) > Duration::from_micros(2 * u64::from(frames) * 1_000_000 / u64::from(RATE))
}

/// The haptics stream in one of the two output modes.
pub(super) enum Playback {
    Shared(Stream),
    Exclusive(ExclusiveStream),
}

impl Playback {
    pub(super) fn turn(&mut self, fill: impl FnOnce(&mut [[f32; 2]])) -> Result<usize, i32> {
        match self {
            Self::Shared(s) => s.turn(fill),
            Self::Exclusive(s) => s.turn(fill),
        }
    }

    /// Time since the last non-silent block (ms).
    pub(super) fn silent_ms(&self) -> u128 {
        match self {
            Self::Shared(s) => s.loud,
            Self::Exclusive(s) => s.loud,
        }.elapsed().as_millis()
    }

    /// Description for the log.
    pub(super) fn info(&self) -> String {
        match self {
            Self::Shared(s) => s.info(),
            Self::Exclusive(s) => s.info.clone(),
        }
    }

    /// Statistics for the log since the previous call.
    pub(super) fn stats(&mut self) -> String {
        match self {
            Self::Shared(s) => s.stats(),
            Self::Exclusive(s) => s.stats(),
        }
    }

    /// The stream, if it is in exclusive mode.
    pub(super) fn exclusive(&self) -> Option<&ExclusiveStream> {
        if let Self::Exclusive(s) = self { Some(s) } else { None }
    }
}

impl Drop for ExclusiveStream {
    fn drop(&mut self) {
        // SAFETY: an error (the device is gone) has no consequence here.
        unsafe { self.client.Stop() };
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: an error (the device is gone) has no consequence here.
        unsafe { self.client.Stop() };
    }
}

/// Limits a sample to the range from -1 to 1. NaN and infinities become silence.
fn clean(sample: f32) -> f32 {
    if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 }
}

/// Registers the thread with MMCSS as "Pro Audio" for as long as the value exists, so that it is scheduled in time
/// under a high CPU load. avrt.dll is loaded at run time instead of being imported, so that the mod loads without it as
/// well.
pub(super) struct Hurry {
    avrt: HMODULE,
    task: HANDLE,
}

impl Hurry {
    pub(super) fn new() -> Option<Self> {
        type Set = unsafe extern "system" fn(*const u16, *mut u32) -> HANDLE;
        // SAFETY: a system library, and its function with the documented signature.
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
        // SAFETY: reverts the registration made in `new`, once and on the same thread (the type is not `Send`).
        unsafe {
            if let Some(revert) = GetProcAddress(self.avrt, s!("AvRevertMmThreadCharacteristics")) {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Revert>(revert)(self.task);
            }
            FreeLibrary(self.avrt);
        }
    }
}

/// Whether a session is that of the mod's own stream: by its grouping parameter, or by the session GUID in its instance
/// identifier.
fn own(session: &Com<IAudioSessionControl2>) -> bool {
    let mut group = GUID::default();
    // SAFETY: a valid out pointer.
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
        // A DualShock 4, and a controller of another manufacturer.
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
    fn after_a_gap_more_is_kept_ready_and_in_time_less_again() {
        let mut r = Reserve::new(480, 1056);
        let calm = |r: &mut Reserve, seconds: u32| (0..seconds * 100).for_each(|_| r.turn(false, 480));
        calm(&mut r, 100);
        assert_eq!(r.now, 600, "12.5 ms");
        r.turn(true, 480);
        assert_eq!(r.now, 1056, "22 ms: all there is room for");
        calm(&mut r, 10);
        assert_eq!(r.now, 1056);
        r.turn(false, 480);
        assert_eq!(r.now, 1056 - 48, "a millisecond at a time, so nothing is left out");
        calm(&mut r, 1);
        assert_eq!(r.now, 600);
        // Repeated underruns: the larger reserve is kept longer each time, at most ten minutes. After two minutes
        // without one the initial duration applies again.
        for (seconds, quiet) in [(20, 0), (40, 100), (80, 0), (160, 110), (320, 0), (600, 0), (600, 120), (10, 0), (20, 300), (10, 0)] {
            r.turn(true, 480);
            calm(&mut r, seconds);
            assert_eq!(r.now, 1056, "{seconds}");
            calm(&mut r, 1);
            assert_eq!(r.now, 600, "{seconds}");
            calm(&mut r, quiet);
        }
        // The period is not reported: the whole buffer is used.
        assert_eq!(Reserve::new(0, 960).now, 960);
    }

    #[test]
    fn the_delays_of_the_thread_are_counted() {
        let mut lates = Lates::default();
        for ms in [10.0, 9.0, 11.9, 12.1, 14.5, 17.0, 30.0, 0.5] {
            lates.add(Duration::from_secs_f64(ms / 1000.0), 480);
        }
        assert_eq!(lates.told(), "late by over 2, 4, 6, 8 ms: 4, 3, 2, 1x");
        assert_eq!(lates.told(), "late by over 2, 4, 6, 8 ms: 0, 0, 0, 0x", "anew each time");
    }

    #[test]
    fn exclusive_mode_underrun_requires_both_blocks_to_be_played() {
        let of = |ms: f64, frames: u32| is_underrun(Duration::from_secs_f64(ms / 1000.0), frames);
        assert_eq!([5.0, 5.4, 8.8, 9.2, 30.0].map(|ms| of(ms, 240)), [false, false, false, true, true]);
        assert_eq!([10.0, 18.9, 19.2].map(|ms| of(ms, 480)), [false, false, true]);
        assert_eq!([20.0, 38.0, 41.0].map(|ms| of(ms, 960)), [false, false, true]);
    }

    #[test]
    fn a_little_late_is_no_gap() {
        let mut r = Reserve::new(480, 1056);
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.0);
        // Handed over directly after Windows took a period, the next ones 10 and 20 ms later: 12.5 ms cover the first
        // of them.
        assert_eq!([(120, 10.0), (120, 19.0), (0, 12.0), (120, 20.5)].map(|(left, since)| r.gap(left, ms(since))), [false, false, true, true]);
        // 22 ms cover two.
        r.turn(true, 480);
        assert_eq!([(576, 10.0), (96, 21.0), (96, 29.0), (0, 30.0), (96, 30.5)].map(|(left, since)| r.gap(left, ms(since))), [false, false, false, true, true]);
        // The period is not reported.
        let r = Reserve::new(0, 960);
        assert_eq!([(480, 19.0), (480, 21.0)].map(|(left, since)| r.gap(left, ms(since))), [false, true]);
    }

    #[test]
    fn the_number_of_a_session_is_read_from_its_identifier() {
        let of = |rest: &str| number(&session_of(&format!(r"{{0.0.0.00000000}}.{{394e043e-b72a-4f85-b6e5-c2928e3d76d7}}|\Device\HarddiskVolume3\a%b{{c\game.exe{rest}")));
        assert_eq!(of("%b{CB8CD124-5b7b-435e-ba62-30bd793a2c6b}"), SESSION);
        assert_eq!(of("%b{cb8cd124-5b7b-435e-ba62-30bd793a2c6b}|1%b4711"), SESSION);
        // The process's default session, and invalid identifiers.
        for none in ["%b{00000000-0000-0000-0000-000000000000}", "", "%b{1234}", "%b{zb8cd124-5b7b-435e-ba62-30bd793a2c6b}"] {
            assert_eq!(of(none), 0, "{none}");
        }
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
        // SAFETY: a complete format.
        unsafe { Format::read((&raw const whole).cast()) }
    }

    fn bytes(of: &Format) -> [u8; 40] {
        // SAFETY: a packed struct, readable as bytes.
        unsafe { std::mem::transmute::<WAVEFORMATEXTENSIBLE, [u8; 40]>(of.0) }
    }

    #[test]
    fn windows_own_format_is_played_in_where_it_will_do() {
        for own in [format(EXTENSIBLE, 4, 48_000, 32, FLOATS), format(FLOAT, 6, 48_000, 32, 0)] {
            let (played, converted) = own.ours();
            assert!(!converted && bytes(&played) == bytes(&own));
        }
        for other in [format(EXTENSIBLE, 4, 44_100, 32, FLOATS), format(EXTENSIBLE, 4, 48_000, 32, WHOLES), format(EXTENSIBLE, 4, 48_000, 16, WHOLES)] {
            let (played, converted) = other.ours();
            assert!(converted && bytes(&played) == bytes(&format(EXTENSIBLE, 4, 48_000, 32, FLOATS)));
        }
        // The device's native format, for exclusive mode.
        assert!(bytes(&format(EXTENSIBLE, 4, 44_100, 32, FLOATS).like(16, WHOLES)) == bytes(&format(EXTENSIBLE, 4, 48_000, 16, WHOLES)));
        // 1 is WAVE_FORMAT_PCM, which has no channel mask: it stays 0.
        assert_eq!({ format(1, 4, 48_000, 16, 0).ours().0.0.dwChannelMask }, 0);
    }

    /// The virtual audio device of the development environment, which sets PULSE_SERVER. None: there is none, and the
    /// functions that need it return at once.
    fn card() -> Option<(Sounds, Output)> {
        std::env::var_os("PULSE_SERVER")?;
        let sounds = Sounds::new()?;
        let output = sounds.find(0x0DF2).ok()?;
        Some((sounds, output))
    }

    /// Outputs a tone (Hz, amplitude) on each actuator for `ms`. Returns the number of turns.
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
        println!("{about}\nfelt {:?}", output.felt());
        assert!(about.contains(": 4 channels, ") && about.contains(" 32 bits float, speakers 0x33, volume "), "{about}");
        assert!(about.contains(", not Windows' default output, found by its name, "), "{about}");
        assert!(!output.is_default());
        assert!(output.theirs().is_empty(), "no other session there");
        drop(sounds);
        assert_eq!(output.about(), about, "it remains valid without `sounds`");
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

    /// Wine reports the mute and the master volume, always at 100%, and sets neither.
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

    /// The script that provides the virtual device captures each channel and evaluates it.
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

    /// Wine does not report the number of open handles, but assigns the lowest free value to a new one: the value grows
    /// with each handle that is not closed.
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
            // The first rounds allocate what remains for the whole process.
            if round == 9 {
                first = Some(in_use());
            }
        }
        assert_eq!(Some(in_use()), first, "handles, bytes");
    }
}
