//! The NVIDIA driver library is optional in the container, so load it at runtime.

use std::{
    ffi::{c_char, c_int, c_uint, c_void},
    ptr,
};

use libloading::{Library, Symbol};

use super::{Gpu, GpuSample};

const NVML_SUCCESS: c_int = 0;
type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> c_int;
type DeviceCount = unsafe extern "C" fn(*mut c_uint) -> c_int;
type DeviceHandle = unsafe extern "C" fn(c_uint, *mut Device) -> c_int;
type DeviceName = unsafe extern "C" fn(Device, *mut c_char, c_uint) -> c_int;
type MemoryInfo = unsafe extern "C" fn(Device, *mut Memory) -> c_int;
type DriverVersion = unsafe extern "C" fn(*mut c_char, c_uint) -> c_int;
type CudaDriverVersion = unsafe extern "C" fn(*mut c_int) -> c_int;

#[derive(Default)]
#[repr(C)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

struct Session<'a>(Symbol<'a, Lifecycle>);

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: the session exists only after a successful nvmlInit_v2 call.
        unsafe { (self.0)() };
    }
}

pub(super) fn probe() -> Option<GpuSample> {
    // SAFETY: these symbols and signatures are from the Linux NVIDIA NVML ABI.
    // Symbols and the session are dropped before the driver library is unloaded.
    let library = unsafe { Library::new("libnvidia-ml.so.1") }.ok()?;
    let init = unsafe { library.get::<Lifecycle>(b"nvmlInit_v2") }.ok()?;
    let shutdown = unsafe { library.get::<Lifecycle>(b"nvmlShutdown") }.ok()?;
    ok(unsafe { init() })?;
    let _session = Session(shutdown);
    let count_gpus = unsafe { library.get::<DeviceCount>(b"nvmlDeviceGetCount_v2") }.ok()?;
    let mut count = 0;
    // SAFETY: NVML is initialized and count is a writable unsigned int.
    ok(unsafe { count_gpus(&mut count) })?;

    let gpus = if count == 0 {
        Vec::new()
    } else {
        read_gpus(&library, count)?
    };
    let cuda_driver = if gpus.is_empty() {
        None
    } else {
        cuda_driver_version(&library, b"nvmlSystemGetCudaDriverVersion_v2")
            .or_else(|| cuda_driver_version(&library, b"nvmlSystemGetCudaDriverVersion"))
    };
    Some(GpuSample {
        gpus,
        cuda_driver,
        from_nvml: true,
    })
}

fn read_gpus(library: &Library, count: c_uint) -> Option<Vec<Gpu>> {
    // SAFETY: each symbol has the declared signature in the NVML ABI.
    let (device_handle, device_name, memory_info, driver_version) = unsafe {
        (
            library
                .get::<DeviceHandle>(b"nvmlDeviceGetHandleByIndex_v2")
                .ok()?,
            library.get::<DeviceName>(b"nvmlDeviceGetName").ok()?,
            library.get::<MemoryInfo>(b"nvmlDeviceGetMemoryInfo").ok()?,
            library
                .get::<DriverVersion>(b"nvmlSystemGetDriverVersion")
                .ok()?,
        )
    };
    // SAFETY: the callback receives writable storage of the given length.
    let driver = read_string(|buffer, len| unsafe { driver_version(buffer, len) })?;
    (0..count)
        .map(|index| {
            let mut device = ptr::null_mut();
            let mut memory = Memory::default();
            // SAFETY: the index is in range and device is a writable handle pointer.
            ok(unsafe { device_handle(index, &mut device) })?;
            // SAFETY: device was acquired through NVML and memory matches nvmlMemory_t.
            ok(unsafe { memory_info(device, &mut memory) })?;
            // SAFETY: the callback receives writable storage of the given length.
            let name = read_string(|buffer, len| unsafe { device_name(device, buffer, len) })?;
            Some(Gpu {
                index,
                name,
                vram_total: memory.total,
                vram_used: memory.used,
                driver: driver.clone(),
            })
        })
        .collect()
}

fn ok(status: c_int) -> Option<()> {
    (status == NVML_SUCCESS).then_some(())
}

fn read_string(read: impl FnOnce(*mut c_char, c_uint) -> c_int) -> Option<String> {
    const CAPACITY: c_uint = 128;
    let mut buffer = [0_u8; CAPACITY as usize];
    ok(read(buffer.as_mut_ptr().cast(), CAPACITY))?;
    let end = buffer.iter().position(|&byte| byte == 0)?;
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

fn cuda_driver_version(library: &Library, symbol: &[u8]) -> Option<String> {
    // SAFETY: both NVML CUDA version functions have the same ABI and receive a writable int.
    let read_version = unsafe { library.get::<CudaDriverVersion>(symbol) }.ok()?;
    let mut version = 0;
    ok(unsafe { read_version(&mut version) })?;
    (version > 0).then(|| format!("{}.{}", version / 1000, version % 1000 / 10))
}
