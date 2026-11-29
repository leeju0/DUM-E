use serde::Serialize;
use tauri::AppHandle;

#[cfg(target_os = "macos")]
use {crate::model::ModelState, std::mem::MaybeUninit, tauri::Manager};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SystemMemory {
    used_bytes: u64,
    total_bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStats {
    system: Option<SystemMemory>,
    model_bytes: Option<u64>,
}

#[tauri::command]
pub fn memory_stats(app: AppHandle) -> MemoryStats {
    #[cfg(target_os = "macos")]
    {
        let pids = app.state::<ModelState>().process_ids();
        MemoryStats { system: system_memory(), model_bytes: model_memory(pids) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        MemoryStats { system: None, model_bytes: None }
    }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn mach_host_self() -> libc::mach_port_t;
    static mut mach_task_self_: libc::mach_port_t;
    fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::kern_return_t;
}

#[cfg(target_os = "macos")]
fn system_memory() -> Option<SystemMemory> {
    let mut capacity: u64 = 0;
    let mut length = std::mem::size_of_val(&capacity);
    let mut mib = [libc::CTL_HW, libc::HW_MEMSIZE];
    let mut statistics = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;

    // Darwin fills the supplied buffers and grants a host port send right for this call.
    let (page_size, stat_result) = unsafe {
        let capacity_result = libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            (&mut capacity as *mut u64).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        );
        let page_size = libc::sysconf(libc::_SC_PAGESIZE);
        if capacity_result != 0 || capacity == 0 || page_size <= 0 {
            return None;
        }
        let host = mach_host_self();
        let result = libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            statistics.as_mut_ptr().cast(),
            &mut count,
        );
        mach_port_deallocate(mach_task_self_, host);
        (page_size, result)
    };
    if stat_result != libc::KERN_SUCCESS {
        return None;
    }

    let statistics = unsafe { statistics.assume_init() };
    let used_pages = u64::from(statistics.internal_page_count)
        .saturating_sub(u64::from(statistics.purgeable_count))
        + u64::from(statistics.wire_count)
        + u64::from(statistics.compressor_page_count);
    Some(SystemMemory {
        used_bytes: (used_pages * page_size as u64).min(capacity),
        total_bytes: capacity,
    })
}

#[cfg(target_os = "macos")]
fn model_memory(pids: [u32; 2]) -> Option<u64> {
    pids.into_iter().filter(|pid| *pid != 0).try_fold(0, |total, pid| {
        let mut usage = MaybeUninit::<libc::rusage_info_v0>::zeroed();
        // RUSAGE_INFO_V0 fills a rusage_info_v0 buffer, including physical footprint.
        let result = unsafe {
            libc::proc_pid_rusage(pid as libc::c_int, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast())
        };
        if result == 0 {
            Some(total + unsafe { usage.assume_init() }.ri_phys_footprint)
        } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            Some(total)
        } else {
            None
        }
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn system_sample_is_within_physical_capacity() {
        let memory = system_memory().expect("macOS memory sample");
        assert!(memory.total_bytes > 0);
        assert!(memory.used_bytes > 0);
        assert!(memory.used_bytes <= memory.total_bytes);
    }

    #[test]
    fn untracked_models_use_zero_bytes_and_live_processes_have_a_footprint() {
        assert_eq!(model_memory([0, 0]), Some(0));
        let bytes = model_memory([std::process::id(), 0]).expect("current process footprint");
        assert!(bytes > 0);
    }
}
