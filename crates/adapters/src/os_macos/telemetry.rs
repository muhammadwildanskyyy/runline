use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::Mutex;

use async_trait::async_trait;
use runline_domain::entities::{MemoryPressureLevel, SystemTelemetry};
use runline_domain::ports::SystemTelemetryPort;
use runline_domain::{DomainError, DomainResult};

const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFAllocatorRef = *const c_void;
type IOPMAssertionID = u32;
type IOReturn = i32;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    fn IOPMAssertionCreateWithName(
        assertion_type: CFStringRef,
        assertion_level: u32,
        assertion_name: CFStringRef,
        assertion_id: *mut IOPMAssertionID,
    ) -> IOReturn;
    fn IOPMAssertionRelease(assertion_id: IOPMAssertionID) -> IOReturn;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const libc::c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringCompare(
        the_string1: CFStringRef,
        the_string2: CFStringRef,
        compare_options: usize,
    ) -> isize;
    fn CFRelease(cf: CFTypeRef);
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// Native macOS telemetry (memory pressure, SSD swap, battery status) and IOKit Caffeinate adapter.
#[derive(Debug, Default)]
pub struct MacOsTelemetryAdapter {
    assertion_id: Mutex<Option<IOPMAssertionID>>,
}

impl Drop for MacOsTelemetryAdapter {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.assertion_id.lock() {
            if let Some(id) = guard.take() {
                release_assertion(id);
            }
        }
    }
}

#[async_trait]
impl SystemTelemetryPort for MacOsTelemetryAdapter {
    async fn read_telemetry(&self) -> DomainResult<SystemTelemetry> {
        let memory_pressure = read_memory_pressure_level();
        let (swap_used_bytes, swap_total_bytes) = read_swap_usage();
        let on_battery = is_running_on_battery();
        let caffeinate_active = self
            .assertion_id
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false);

        Ok(SystemTelemetry {
            memory_pressure,
            swap_used_bytes,
            swap_total_bytes,
            on_battery,
            caffeinate_active,
        })
    }

    async fn set_caffeinate(&self, active: bool, reason: &str) -> DomainResult<()> {
        let mut guard = self
            .assertion_id
            .lock()
            .map_err(|err| DomainError::Telemetry(format!("caffeinate mutex poisoned: {err}")))?;

        if active {
            if guard.is_some() {
                return Ok(());
            }
            let id = create_assertion(reason)?;
            *guard = Some(id);
        } else if let Some(id) = guard.take() {
            release_assertion(id);
        }

        Ok(())
    }
}

#[allow(unsafe_code)]
fn read_memory_pressure_level() -> MemoryPressureLevel {
    let mut level: libc::c_int = 1;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: `sysctlbyname` writes a single `c_int` into `level` with `size` bounded to `size_of::<c_int>()`.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&mut level as *mut libc::c_int).cast::<c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return MemoryPressureLevel::Green;
    }
    match level {
        1 => MemoryPressureLevel::Green,
        2 => MemoryPressureLevel::Yellow,
        4.. => MemoryPressureLevel::Red,
        _ => MemoryPressureLevel::Green,
    }
}

#[allow(unsafe_code)]
fn read_swap_usage() -> (u64, u64) {
    // SAFETY: `xsw_usage` is a plain C struct safely zero-initialized and populated by `sysctlbyname`.
    unsafe {
        let mut usage: libc::xsw_usage = zeroed();
        let mut size = size_of::<libc::xsw_usage>();
        let rc = libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            (&mut usage as *mut libc::xsw_usage).cast::<c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        );
        if rc != 0 {
            return (0, 0);
        }
        (usage.xsu_used, usage.xsu_total)
    }
}

#[allow(unsafe_code)]
fn is_running_on_battery() -> bool {
    // SAFETY: CoreFoundation/IOKit references are checked for null and released before returning.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return false;
        }
        let source_type = IOPSGetProvidingPowerSourceType(info);
        let battery_str = CFStringCreateWithCString(
            std::ptr::null(),
            c"Battery Power".as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );

        let on_battery = if !source_type.is_null() && !battery_str.is_null() {
            CFStringCompare(source_type, battery_str, 0) == 0
        } else {
            false
        };

        if !battery_str.is_null() {
            CFRelease(battery_str);
        }
        CFRelease(info);
        on_battery
    }
}

#[allow(unsafe_code)]
fn create_assertion(reason: &str) -> DomainResult<IOPMAssertionID> {
    let reason_c = std::ffi::CString::new(reason)
        .unwrap_or_else(|_| std::ffi::CString::new("Runline Active Build").unwrap_or_default());

    // SAFETY: `CFStringCreateWithCString` creates temporary CoreFoundation strings freed before return.
    unsafe {
        let assertion_type = CFStringCreateWithCString(
            std::ptr::null(),
            c"PreventUserIdleSystemSleep".as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        let assertion_name = CFStringCreateWithCString(
            std::ptr::null(),
            reason_c.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        if assertion_type.is_null() || assertion_name.is_null() {
            if !assertion_type.is_null() {
                CFRelease(assertion_type);
            }
            if !assertion_name.is_null() {
                CFRelease(assertion_name);
            }
            return Err(DomainError::Telemetry(
                "failed to allocate CFString for IOPMAssertion".to_string(),
            ));
        }

        let mut assertion_id: IOPMAssertionID = 0;
        let rc = IOPMAssertionCreateWithName(
            assertion_type,
            K_IOPM_ASSERTION_LEVEL_ON,
            assertion_name,
            &mut assertion_id,
        );
        CFRelease(assertion_type);
        CFRelease(assertion_name);

        if rc != 0 {
            return Err(DomainError::Telemetry(format!(
                "IOPMAssertionCreateWithName failed with IOReturn {rc}"
            )));
        }
        Ok(assertion_id)
    }
}

#[allow(unsafe_code)]
fn release_assertion(id: IOPMAssertionID) {
    // SAFETY: `id` was returned by `IOPMAssertionCreateWithName` and is released at most once.
    unsafe {
        let _ = IOPMAssertionRelease(id);
    }
}
