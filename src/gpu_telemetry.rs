//! Native per-process GPU VRAM & Shared GPU Memory telemetry (Phase 0.4.1).
//!
//! Uses Windows DXGI `IDXGIAdapter3::QueryVideoMemoryInfo` via dynamic loading of
//! `dxgi.dll` (zero additional Cargo dependencies, works reliably inside the sandbox
//! without touching `HKEY_PERFORMANCE_DATA`). Always reports ONLY this process's own
//! GPU video memory usage — never system-wide totals.

use serde::Serialize;

/// Per-process GPU memory snapshot reported by the OS graphics adapter.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProcessGpuMemory {
    pub adapter_name: String,
    pub dedicated_vram_bytes: u64,
    pub dedicated_vram_mib: f64,
    pub dedicated_budget_mib: f64,
    pub shared_gpu_bytes: u64,
    pub shared_gpu_mib: f64,
    pub shared_budget_mib: f64,
    pub source: &'static str,
}

/// Queries this process's own Dedicated VRAM and Shared GPU Memory usage.
/// Returns `None` on platforms or environments without DXGI adapter support.
pub fn query_process_gpu_memory() -> Option<ProcessGpuMemory> {
    #[cfg(windows)]
    {
        win_dxgi::query()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
mod win_dxgi {
    use std::ffi::{CString, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

    use super::ProcessGpuMemory;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // IID_IDXGIFactory1: {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_IDXGIFACTORY1: Guid = Guid {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    // IID_IDXGIAdapter3: {645967a4-1392-4310-a798-8053ce3e93fd}
    const IID_IDXGIADAPTER3: Guid = Guid {
        data1: 0x6459_67a4,
        data2: 0x1392,
        data3: 0x4310,
        data4: [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd],
    };

    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const DXGI_MEMORY_SEGMENT_GROUP_LOCAL: u32 = 0;
    const DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL: u32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: Luid,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct DxgiQueryVideoMemoryInfo {
        budget: u64,
        current_usage: u64,
        available_for_reservation: u64,
        current_reservation: u64,
    }

    type CreateDxgiFactory1Fn =
        unsafe extern "system" fn(riid: *const Guid, pp_factory: *mut *mut c_void) -> i32;
    type QueryInterfaceFn = unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
    type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;
    type EnumAdapters1Fn = unsafe extern "system" fn(
        this: *mut c_void,
        adapter: u32,
        pp_adapter: *mut *mut c_void,
    ) -> i32;
    type GetDesc1Fn = unsafe extern "system" fn(
        this: *mut c_void,
        p_desc: *mut DxgiAdapterDesc1,
    ) -> i32;
    type QueryVideoMemoryInfoFn = unsafe extern "system" fn(
        this: *mut c_void,
        node_index: u32,
        memory_segment_group: u32,
        p_video_memory_info: *mut DxgiQueryVideoMemoryInfo,
    ) -> i32;

    unsafe fn vtable_entry(obj: *mut c_void, index: usize) -> *const c_void {
        unsafe {
            let vtbl = *(obj as *const *const *const c_void);
            *vtbl.add(index)
        }
    }

    unsafe fn com_release(obj: *mut c_void) {
        if !obj.is_null() {
            unsafe {
                let release: ReleaseFn = std::mem::transmute(vtable_entry(obj, 2));
                release(obj);
            }
        }
    }

    static CREATE_DXGI_FACTORY1: OnceLock<Option<CreateDxgiFactory1Fn>> = OnceLock::new();

    fn load_create_factory() -> Option<CreateDxgiFactory1Fn> {
        *CREATE_DXGI_FACTORY1.get_or_init(|| unsafe {
            let lib_name: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
            let module = LoadLibraryExW(
                lib_name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            let proc_name = CString::new("CreateDXGIFactory1").ok()?;
            let raw_fn = GetProcAddress(module, proc_name.as_ptr().cast::<u8>())?;
            Some(std::mem::transmute::<*const c_void, CreateDxgiFactory1Fn>(
                raw_fn as *const c_void,
            ))
        })
    }

    pub fn query() -> Option<ProcessGpuMemory> {
        let create_factory = load_create_factory()?;
        unsafe { query_with_factory_fn(create_factory) }
    }

    unsafe fn query_with_factory_fn(
        create_factory: CreateDxgiFactory1Fn,
    ) -> Option<ProcessGpuMemory> {
        unsafe {
            let mut factory: *mut c_void = ptr::null_mut();
            if create_factory(&IID_IDXGIFACTORY1, &mut factory) < 0 || factory.is_null() {
                return None;
            }

            // IDXGIFactory1 vtable:
            // 0: QueryInterface, 1: AddRef, 2: Release,
            // 3..=6: IDXGIObject (SetPrivateData, SetPrivateDataInterface, GetPrivateData, GetParent),
            // 7..=11: IDXGIFactory (EnumAdapters, MakeWindowAssociation, GetWindowAssociation, CreateSwapChain, CreateSoftwareAdapter),
            // 12: EnumAdapters1
            let enum_adapters1: EnumAdapters1Fn = std::mem::transmute(vtable_entry(factory, 12));

            let mut best: Option<ProcessGpuMemory> = None;
            let mut idx = 0u32;
            loop {
                let mut adapter1: *mut c_void = ptr::null_mut();
                let hr = enum_adapters1(factory, idx, &mut adapter1);
                if hr < 0 || adapter1.is_null() {
                    break;
                }
                idx += 1;

                // IDXGIAdapter1 vtable:
                // 0..=2 IUnknown, 3..=6 IDXGIObject, 7 EnumOutputs, 8 GetDesc, 9 CheckInterfaceSupport, 10 GetDesc1
                let get_desc1: GetDesc1Fn = std::mem::transmute(vtable_entry(adapter1, 10));
                let mut desc: DxgiAdapterDesc1 = std::mem::zeroed();
                let desc_ok = get_desc1(adapter1, &mut desc) >= 0;

                if desc_ok && (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) == 0 {
                    let qi: QueryInterfaceFn = std::mem::transmute(vtable_entry(adapter1, 0));
                    let mut adapter3: *mut c_void = ptr::null_mut();
                    if qi(adapter1, &IID_IDXGIADAPTER3, &mut adapter3) >= 0 && !adapter3.is_null() {
                        // IDXGIAdapter3 vtable:
                        // 0..=10 IDXGIAdapter1, 11 GetDesc2 (IDXGIAdapter2),
                        // 12 RegisterHardwareContentProtectionTeardownStatusEvent,
                        // 13 UnregisterHardwareContentProtectionTeardownStatus,
                        // 14 QueryVideoMemoryInfo
                        let query_vm: QueryVideoMemoryInfoFn =
                            std::mem::transmute(vtable_entry(adapter3, 14));
                        let mut local = DxgiQueryVideoMemoryInfo::default();
                        let mut non_local = DxgiQueryVideoMemoryInfo::default();
                        let ok_local =
                            query_vm(adapter3, 0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local) >= 0;
                        let ok_non_local = query_vm(
                            adapter3,
                            0,
                            DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
                            &mut non_local,
                        ) >= 0;

                        if ok_local || ok_non_local {
                            let nul_pos = desc
                                .description
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(desc.description.len());
                            let name = String::from_utf16_lossy(&desc.description[..nul_pos]);
                            let mib = |b: u64| ((b as f64 / (1024.0 * 1024.0)) * 100.0).round() / 100.0;
                            let candidate = ProcessGpuMemory {
                                adapter_name: name,
                                dedicated_vram_bytes: local.current_usage,
                                dedicated_vram_mib: mib(local.current_usage),
                                dedicated_budget_mib: mib(local.budget),
                                shared_gpu_bytes: non_local.current_usage,
                                shared_gpu_mib: mib(non_local.current_usage),
                                shared_budget_mib: mib(non_local.budget),
                                source: "dxgi_adapter3_per_process",
                            };
                            let replace = match &best {
                                None => true,
                                Some(prev) => {
                                    (candidate.dedicated_vram_bytes + candidate.shared_gpu_bytes)
                                        > (prev.dedicated_vram_bytes + prev.shared_gpu_bytes)
                                }
                            };
                            if replace {
                                best = Some(candidate);
                            }
                        }
                        com_release(adapter3);
                    }
                }
                com_release(adapter1);
                if idx > 16 {
                    break;
                }
            }

            com_release(factory);
            best
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxgi_query_is_safe_and_returns_valid_bounds() {
        if let Some(mem) = query_process_gpu_memory() {
            assert!(!mem.adapter_name.is_empty());
            assert!(mem.dedicated_vram_mib >= 0.0);
            assert!(mem.shared_gpu_mib >= 0.0);
            assert_eq!(mem.source, "dxgi_adapter3_per_process");
        }
    }
}
