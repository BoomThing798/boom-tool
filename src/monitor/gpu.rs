//! NVML is optional. Keep the library and its device handle on the sampling thread.
use std::ffi::c_void;
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::w,
};
type Device = *mut c_void;
#[repr(C)]
#[derive(Default)]
struct Util {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[derive(Default, Debug)]
pub struct Reading {
    pub load: Option<u32>,
    pub memory: Option<(u64, u64)>,
    pub temperature: Option<u32>,
}
pub struct Gpu {
    module: HMODULE,
    device: Device,
    started: bool,
}
macro_rules! symbol {
    ($m:expr,$name:literal,$ty:ty) => {
        unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(GetProcAddress(
                $m,
                concat!($name, "\0").as_ptr(),
            )?)
        }
    };
}
impl Gpu {
    pub fn open() -> Option<Self> {
        let module = unsafe {
            LoadLibraryExW(
                w!("nvml.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        let mut gpu = Self {
            module,
            device: std::ptr::null_mut(),
            started: false,
        };
        let init = symbol!(module, "nvmlInit_v2", unsafe extern "C" fn() -> i32);
        let get = symbol!(
            module,
            "nvmlDeviceGetHandleByIndex_v2",
            unsafe extern "C" fn(u32, *mut Device) -> i32
        );
        if unsafe { init() } != 0 {
            return None;
        }
        gpu.started = true;
        if unsafe { get(0, &mut gpu.device) } != 0 {
            return None;
        }
        Some(gpu)
    }
    pub fn read(&self, mask: u32) -> Reading {
        let mut result = Reading::default();
        if mask & 4 != 0 {
            result.load = (|| {
                let call = symbol!(
                    self.module,
                    "nvmlDeviceGetUtilizationRates",
                    unsafe extern "C" fn(Device, *mut Util) -> i32
                );
                let mut v = Util::default();
                (unsafe { call(self.device, &mut v) } == 0 && v.gpu <= 100).then_some(v.gpu)
            })();
        }
        if mask & 8 != 0 {
            result.memory = (|| {
                let call = symbol!(
                    self.module,
                    "nvmlDeviceGetMemoryInfo",
                    unsafe extern "C" fn(Device, *mut Memory) -> i32
                );
                let mut v = Memory::default();
                (unsafe { call(self.device, &mut v) } == 0 && v.total > 0 && v.used <= v.total)
                    .then_some((v.used, v.total))
            })();
        }
        if mask & 16 != 0 {
            result.temperature = (|| {
                let call = symbol!(
                    self.module,
                    "nvmlDeviceGetTemperature",
                    unsafe extern "C" fn(Device, u32, *mut u32) -> i32
                );
                let mut v = 0;
                (unsafe { call(self.device, 0, &mut v) } == 0 && v < 150).then_some(v)
            })();
        }
        result
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        if self.started {
            let _ = (|| {
                let shutdown = symbol!(self.module, "nvmlShutdown", unsafe extern "C" fn() -> i32);
                Some(unsafe { shutdown() })
            })();
        }
        unsafe {
            FreeLibrary(self.module);
        }
    }
}
