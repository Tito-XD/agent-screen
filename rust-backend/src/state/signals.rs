use crate::common::{number, read_json, write_json};
use serde_json::{json, Value};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn command(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(1024 * 1024).read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(1);
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let data = reader.join().ok()?;
    if ok {
        Some(data)
    } else {
        None
    }
}
#[cfg(target_os = "macos")]
mod native {
    use std::ffi::{c_char, c_void};
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
        fn CGEventSourceSecondsSinceLastEventType(state: u32, event: u32) -> f64;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            text: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFGetTypeID(value: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(value: *const c_void) -> u8;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegistryGetRootEntry(main_port: u32) -> u32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: *const c_void,
            allocator: *const c_void,
            options: u32,
        ) -> *const c_void;
        fn IOObjectRelease(object: u32) -> i32;
    }
    unsafe extern "C" {
        fn mach_host_self() -> u32;
        fn host_statistics(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
        static mach_task_self_: u32;
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> i32;
    }
    pub fn idle() -> Option<f64> {
        unsafe {
            let session = CGSessionCopyCurrentDictionary();
            if session.is_null() {
                return None;
            }
            let idle = CGEventSourceSecondsSinceLastEventType(0, u32::MAX);
            CFRelease(session);
            if idle.is_finite() && idle >= 0. {
                Some(idle)
            } else {
                None
            }
        }
    }
    pub fn locked() -> Option<bool> {
        unsafe {
            let root = IORegistryGetRootEntry(0);
            if root == 0 {
                return None;
            }
            let key = CFStringCreateWithCString(
                std::ptr::null(),
                c"IOConsoleLocked".as_ptr(),
                0x08000100,
            );
            if key.is_null() {
                IOObjectRelease(root);
                return None;
            }
            let value = IORegistryEntryCreateCFProperty(root, key, std::ptr::null(), 0);
            CFRelease(key);
            IOObjectRelease(root);
            if value.is_null() {
                return None;
            }
            let result = if CFGetTypeID(value) == CFBooleanGetTypeID() {
                Some(CFBooleanGetValue(value) != 0)
            } else {
                None
            };
            CFRelease(value);
            result
        }
    }
    pub fn ticks() -> Option<[u64; 4]> {
        unsafe {
            let host = mach_host_self();
            let mut values = [0i32; 4];
            let mut count = 4u32;
            let result = host_statistics(host, 3, values.as_mut_ptr(), &mut count);
            mach_port_deallocate(mach_task_self_, host);
            if result == 0 && count == 4 {
                Some(values.map(|n| n as u32 as u64))
            } else {
                None
            }
        }
    }
    pub fn physical() -> Option<u64> {
        unsafe {
            let mut bytes = 0u64;
            let mut length = 8usize;
            let result = sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut bytes as *mut u64).cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            );
            if result == 0 && bytes > 0 {
                Some(bytes)
            } else {
                None
            }
        }
    }
}
#[cfg(not(target_os = "macos"))]
mod native {
    pub fn idle() -> Option<f64> {
        None
    }
    pub fn locked() -> Option<bool> {
        None
    }
    pub fn ticks() -> Option<[u64; 4]> {
        None
    }
    pub fn physical() -> Option<u64> {
        None
    }
}
pub(super) fn presence(now: f64) -> Value {
    let idle = native::idle();
    let lock = native::locked();
    let available = idle.is_some() && lock.is_some();
    let mut v = json!({"idle_seconds":idle,"locked":lock,"away":lock==Some(true)||idle.is_some_and(|n|n>=300.),"available":available,"checked_at":now});
    if !available {
        v["error"] = json!("系统未提供完整的锁屏或闲置状态");
    }
    v
}
fn memory() -> Option<f64> {
    let physical = native::physical()? as f64;
    let bytes = command("/usr/bin/vm_stat", &[])?;
    parse_memory(std::str::from_utf8(&bytes).ok()?, physical)
}
fn parse_memory(text: &str, physical: f64) -> Option<f64> {
    let re = regex::Regex::new(r"page size of (\d+) bytes").ok()?;
    let page = re.captures(text)?.get(1)?.as_str().parse::<f64>().ok()?;
    let mut reclaimed = 0.;
    let mut found = 0;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if ["Pages free", "Pages inactive", "Pages speculative"].contains(&k) {
                reclaimed += v.trim().trim_end_matches('.').parse::<f64>().ok()?;
                found += 1;
            }
        }
    }
    if found != 3 || physical <= 0. {
        return None;
    }
    Some(((100. * (1. - reclaimed * page / physical)).clamp(0., 100.) * 10.).round() / 10.)
}
fn percent(v: &Value) -> Value {
    v.as_f64()
        .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
        .map(|n| json!(n))
        .unwrap_or(Value::Null)
}
fn cpu(previous: &Value, current: Option<[u64; 4]>) -> Option<f64> {
    let cur = current?;
    let prev = previous.as_array().filter(|a| a.len() == 4)?;
    let mut delta = [0.; 4];
    for i in 0..4 {
        let p = prev[i].as_f64().filter(|n| n.is_finite() && *n >= 0.)?;
        delta[i] = cur[i] as f64 - p;
        if delta[i] < 0. {
            return None;
        }
    }
    let total: f64 = delta.iter().sum();
    if total <= 0. {
        return None;
    }
    Some((1000. * (1. - delta[2] / total)).round() / 10.)
}
pub(super) fn metrics(runtime: &Path, now: f64) -> Value {
    let path = runtime.join("telemetry-state.json");
    let data = read_json(&path);
    let mut history: Vec<_> = data["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            let at = number(&r["at"], -1.);
            at >= now - 180. && at <= now
        })
        .map(|r| json!({"at":r["at"],"cpu":percent(&r["cpu"]),"memory":percent(&r["memory"])}))
        .collect();
    if data["version"] == 1 && (0.0..5.0).contains(&(now - number(&data["checked_at"], 0.))) {
        return json!({"cpu":percent(&data["cpu"]),"memory":percent(&data["memory"]),"history":history});
    }
    let ticks = native::ticks();
    let cpu = cpu(&data["ticks"], ticks);
    let memory = memory();
    history.push(json!({"at":now,"cpu":cpu,"memory":memory}));
    let value = json!({"version":1,"checked_at":now,"ticks":ticks,"cpu":cpu,"memory":memory,"history":history});
    if write_json(&path, &value).is_err() {
        json!({"cpu":null,"memory":null,"history":[]})
    } else {
        json!({"cpu":cpu,"memory":memory,"history":history})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_requires_real_delta() {
        assert_eq!(cpu(&Value::Null, Some([10, 20, 30, 40])), None);
        assert_eq!(
            cpu(&json!([10, 20, 30, 40]), Some([20, 30, 50, 40])),
            Some(50.)
        );
        assert_eq!(cpu(&json!([10, 20, 30, 40]), Some([1, 2, 3, 4])), None);
    }
    #[test]
    fn memory_uses_reclaimable_pages() {
        assert_eq!(parse_memory("Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 2.\nPages inactive: 2.\nPages speculative: 1.\n",163840.),Some(50.));
    }
}
