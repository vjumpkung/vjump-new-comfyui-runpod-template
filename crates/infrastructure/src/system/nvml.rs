//! The NVIDIA driver library is optional in the container, so load it at runtime.
//!
//! NVML is loaded and initialized once per process and never shut down, because the driver leaks
//! an eventfd on every init/shutdown cycle.

use std::{
    ffi::{c_char, c_int, c_uint, c_void},
    ptr,
    sync::OnceLock,
};

use libloading::Library;

use super::{Gpu, GpuSample};

const NVML_SUCCESS: c_int = 0;
type Device = *mut c_void;
type Init = unsafe extern "C" fn() -> c_int;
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

static NVML: OnceLock<Option<Nvml>> = OnceLock::new();

struct Nvml {
    // The library is never dropped, so the copied function pointers below stay valid.
    _library: Library,
    device_count: DeviceCount,
    device_handle: DeviceHandle,
    device_name: DeviceName,
    memory_info: MemoryInfo,
    driver_version: DriverVersion,
    // The `_v2` symbol first, then the original one.
    cuda_driver_versions: [Option<CudaDriverVersion>; 2],
}

pub(super) fn probe() -> Option<GpuSample> {
    NVML.get_or_init(Nvml::load).as_ref()?.sample()
}

impl Nvml {
    fn load() -> Option<Self> {
        // SAFETY: the library is the Linux NVIDIA NVML driver library.
        let library = unsafe { Library::new("libnvidia-ml.so.1") }.ok()?;
        // SAFETY: each symbol has the declared signature in the NVML ABI. The function pointers
        // are copied out of the symbols and stay valid because the library is kept loaded.
        let (device_count, device_handle, device_name, memory_info, driver_version) = unsafe {
            (
                *library.get::<DeviceCount>(b"nvmlDeviceGetCount_v2").ok()?,
                *library
                    .get::<DeviceHandle>(b"nvmlDeviceGetHandleByIndex_v2")
                    .ok()?,
                *library.get::<DeviceName>(b"nvmlDeviceGetName").ok()?,
                *library.get::<MemoryInfo>(b"nvmlDeviceGetMemoryInfo").ok()?,
                *library
                    .get::<DriverVersion>(b"nvmlSystemGetDriverVersion")
                    .ok()?,
            )
        };
        // SAFETY: both NVML CUDA version functions have the same ABI; either may be missing.
        let cuda_driver_versions = unsafe {
            [
                b"nvmlSystemGetCudaDriverVersion_v2".as_slice(),
                b"nvmlSystemGetCudaDriverVersion".as_slice(),
            ]
            .map(|name| {
                library
                    .get::<CudaDriverVersion>(name)
                    .ok()
                    .map(|symbol| *symbol)
            })
        };
        // SAFETY: nvmlInit_v2 has this signature in the NVML ABI. It runs last, once per process.
        let init = *unsafe { library.get::<Init>(b"nvmlInit_v2") }.ok()?;
        ok(unsafe { init() })?;
        Some(Self {
            _library: library,
            device_count,
            device_handle,
            device_name,
            memory_info,
            driver_version,
            cuda_driver_versions,
        })
    }

    fn sample(&self) -> Option<GpuSample> {
        let mut count = 0;
        // SAFETY: NVML is initialized and count is a writable unsigned int.
        ok(unsafe { (self.device_count)(&mut count) })?;

        let gpus = if count == 0 {
            Vec::new()
        } else {
            self.read_gpus(count)?
        };
        let cuda_driver = if gpus.is_empty() {
            None
        } else {
            self.cuda_driver_versions
                .iter()
                .flatten()
                .find_map(|&read_version| cuda_driver_version(read_version))
        };
        Some(GpuSample {
            gpus,
            cuda_driver,
            from_nvml: true,
        })
    }

    fn read_gpus(&self, count: c_uint) -> Option<Vec<Gpu>> {
        // SAFETY: the callback receives writable storage of the given length.
        let driver = read_string(|buffer, len| unsafe { (self.driver_version)(buffer, len) })?;
        (0..count)
            .map(|index| {
                let mut device = ptr::null_mut();
                let mut memory = Memory::default();
                // SAFETY: the index is in range and device is a writable handle pointer.
                ok(unsafe { (self.device_handle)(index, &mut device) })?;
                // SAFETY: device was acquired through NVML and memory matches nvmlMemory_t.
                ok(unsafe { (self.memory_info)(device, &mut memory) })?;
                // SAFETY: the callback receives writable storage of the given length.
                let name =
                    read_string(|buffer, len| unsafe { (self.device_name)(device, buffer, len) })?;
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

fn cuda_driver_version(read_version: CudaDriverVersion) -> Option<String> {
    let mut version = 0;
    // SAFETY: both NVML CUDA version functions have the same ABI and receive a writable int.
    ok(unsafe { read_version(&mut version) })?;
    (version > 0).then(|| format!("{}.{}", version / 1000, version % 1000 / 10))
}
