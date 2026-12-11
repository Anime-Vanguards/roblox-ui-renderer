//! What the PC was doing while a profile recorded (`pc.jsonl`), so a hitch the app made reads apart from one the PC
//! made: four times a second the machine's CPU load, this process's, free memory, this process's page faults and the
//! GPU's clocks, load, temperature, power and why its clocks are held down (NVIDIA's `nvml.dll` where the driver has
//! it), and the GPU memory this process uses with the budget the system gives it (`vram`, Vulkan's
//! VK_EXT_memory_budget: past it the world's assets are left out); once a second the busiest other processes; and, when `--play-profile-pc-status` names one, a JSON file another
//! program keeps current about the PC, whenever it changed (at most every 2 s). A thread of its own; `R_INTERFACE_PROFILE_PC=0`
//! turns it off.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// The PC's samples (one JSON object each) to `send`, until stopped or dropped.
pub struct Sampler {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// How often the machine's load is sampled, and the busiest processes and the status file
const TICK: Duration = Duration::from_millis(250);
const TOP_EVERY: u32 = 4;
const STATUS_EVERY: u32 = 8;

impl Sampler {
    /// Starts sampling; `epoch` is the profile's start (each sample's `w`: seconds since it); `gpu`: the device whose
    /// memory is read.
    pub fn start(send: impl Fn(Value) + Send + 'static, status: Option<PathBuf>, epoch: Instant, gpu: Option<Arc<r_object::render::gpu::Gpu>>) -> Option<Sampler> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new()
            .name("r-interface-profile-pc".into())
            .spawn(move || {
                let mut machine = Machine::new();
                let mut last_status = String::new();
                let mut tick = 0u32;
                while !stopping.load(Ordering::Relaxed) {
                    let mut sample = machine.sample();
                    sample.insert("w".into(), json!(round3(epoch.elapsed().as_secs_f64())));
                    if let Some(vram) = gpu.as_ref().and_then(|gpu| gpu.vram()) {
                        sample.insert("vram".into(), json!({"usedMB": vram.usage >> 20, "budgetMB": vram.budget >> 20}));
                    }
                    if tick.is_multiple_of(TOP_EVERY) {
                        sample.insert("top".into(), machine.top(5));
                    }
                    if tick.is_multiple_of(STATUS_EVERY)
                        && let Some(file) = &status
                        && let Ok(text) = std::fs::read_to_string(file)
                        && text != last_status
                        && let Ok(value) = serde_json::from_str::<Value>(&text)
                    {
                        sample.insert("status".into(), value);
                        last_status = text;
                    }
                    send(Value::Object(sample));
                    tick = tick.wrapping_add(1);
                    std::thread::sleep(TICK);
                }
            })
            .ok()?;
        Some(Sampler { stop, thread: Some(thread) })
    }

    /// Stops sampling and waits for the thread.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.halt();
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

#[cfg(windows)]
use windows::Machine;

#[cfg(not(windows))]
struct Machine;

#[cfg(not(windows))]
impl Machine {
    fn new() -> Self {
        Machine
    }

    fn sample(&mut self) -> serde_json::Map<String, Value> {
        serde_json::Map::new()
    }

    fn top(&mut self, _: usize) -> Value {
        Value::Array(Vec::new())
    }
}

#[cfg(windows)]
mod windows {
    use std::{collections::HashMap, ffi::c_void, time::Instant};

    use serde_json::{Map, Value, json};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };

    use super::round1;

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    fn zero() -> FILETIME {
        FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }
    }

    /// The machine's counters at the last sample, to take the next one's deltas against.
    pub(super) struct Machine {
        at: Instant,
        system: Option<(u64, u64)>,
        own: Option<u64>,
        faults: Option<u32>,
        top_at: Instant,
        processes: HashMap<u32, u64>,
        gpu: Option<Nvml>,
        own_pid: u32,
    }

    impl Machine {
        pub(super) fn new() -> Self {
            Machine {
                at: Instant::now(),
                system: None,
                own: None,
                faults: None,
                top_at: Instant::now(),
                processes: HashMap::new(),
                gpu: Nvml::load(),
                own_pid: unsafe { GetCurrentProcessId() },
            }
        }

        /// `cpu`: the machine's load (%), `selfCores`: the cores this process kept busy, `ramFreeMB`, `faults`: this
        /// process's page faults a second, `wsMB`: its working set, `gpu`: the GPU's state.
        pub(super) fn sample(&mut self) -> Map<String, Value> {
            let mut sample = Map::new();
            let now = Instant::now();
            let seconds = now.duration_since(self.at).as_secs_f64().max(1e-6);
            self.at = now;
            let (mut idle, mut kernel, mut user) = (zero(), zero(), zero());
            if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
                let (busy_total, idle_total) = (ticks(kernel) + ticks(user), ticks(idle));
                if let Some((last_total, last_idle)) = self.system.replace((busy_total, idle_total)) {
                    let total = busy_total.saturating_sub(last_total) as f64;
                    if total > 0.0 {
                        sample.insert("cpu".into(), json!(round1(100.0 * (1.0 - idle_total.saturating_sub(last_idle) as f64 / total))));
                    }
                }
            }
            let process = unsafe { GetCurrentProcess() };
            let (mut created, mut exited) = (zero(), zero());
            if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } != 0 {
                let spent = ticks(kernel) + ticks(user);
                if let Some(last) = self.own.replace(spent) {
                    sample.insert("selfCores".into(), json!(round1(spent.saturating_sub(last) as f64 / 1e7 / seconds)));
                }
            }
            let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
            memory.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if unsafe { GetProcessMemoryInfo(process, &mut memory, memory.cb) } != 0 {
                if let Some(last) = self.faults.replace(memory.PageFaultCount) {
                    sample.insert("faults".into(), json!((f64::from(memory.PageFaultCount.wrapping_sub(last)) / seconds).round()));
                }
                sample.insert("wsMB".into(), json!(memory.WorkingSetSize / (1 << 20)));
            }
            let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
            status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
                sample.insert("ramFreeMB".into(), json!(status.ullAvailPhys / (1 << 20)));
            }
            if let Some(gpu) = &self.gpu {
                sample.insert("gpu".into(), gpu.sample());
            }
            sample
        }

        /// The busiest other processes since the last call: `[name, cores]`, most first, those above 0.05 of a core.
        pub(super) fn top(&mut self, count: usize) -> Value {
            let now = Instant::now();
            let seconds = now.duration_since(self.top_at).as_secs_f64().max(1e-6);
            self.top_at = now;
            let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if snapshot == INVALID_HANDLE_VALUE {
                return Value::Array(Vec::new());
            }
            let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut busy: Vec<(String, f64)> = Vec::new();
            let mut seen = HashMap::with_capacity(self.processes.len());
            let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
            while more {
                let pid = entry.th32ProcessID;
                if pid != 0 && pid != self.own_pid {
                    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                    if !handle.is_null() {
                        let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
                        if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0 {
                            let spent = ticks(kernel) + ticks(user);
                            if let Some(last) = self.processes.get(&pid) {
                                let cores = spent.saturating_sub(*last) as f64 / 1e7 / seconds;
                                if cores >= 0.05 {
                                    let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                                    busy.push((String::from_utf16_lossy(&entry.szExeFile[..length]), cores));
                                }
                            }
                            seen.insert(pid, spent);
                        }
                        unsafe { CloseHandle(handle) };
                    }
                }
                more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
            }
            unsafe { CloseHandle(snapshot) };
            self.processes = seen;
            busy.sort_by(|a, b| b.1.total_cmp(&a.1));
            Value::Array(busy.into_iter().take(count).map(|(name, cores)| json!([name, round1(cores)])).collect())
        }
    }

    type GetClock = unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32;
    type GetUtilization = unsafe extern "system" fn(*mut c_void, *mut [u32; 2]) -> i32;
    type GetU32 = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type GetTemperature = unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32;
    type GetReasons = unsafe extern "system" fn(*mut c_void, *mut u64) -> i32;

    /// NVIDIA's management library, loaded from the driver's `nvml.dll` (none on other GPUs): the first GPU's state.
    struct Nvml {
        device: *mut c_void,
        clock: GetClock,
        utilization: GetUtilization,
        temperature: Option<GetTemperature>,
        power: Option<GetU32>,
        reasons: Option<GetReasons>,
    }

    // (the library's handles are process-wide; the sampler's thread is the only one that uses them)
    unsafe impl Send for Nvml {}

    impl Nvml {
        fn load() -> Option<Nvml> {
            if std::env::var("R_INTERFACE_PROFILE_GPU").as_deref() == Ok("0") {
                return None;
            }
            let name: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            let library = unsafe { LoadLibraryW(name.as_ptr()) };
            if library.is_null() {
                return None;
            }
            let function = |name: &str| {
                let name = format!("{name}\0");
                unsafe { GetProcAddress(library, name.as_ptr()) }
            };
            type Proc = unsafe extern "system" fn() -> isize;
            type Init = unsafe extern "system" fn() -> i32;
            type Handle = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
            // SAFETY: each pointer is NVML's export of that name, whose C signature the type above spells
            unsafe {
                let init = std::mem::transmute::<Proc, Init>(function("nvmlInit_v2")?);
                let handle = std::mem::transmute::<Proc, Handle>(function("nvmlDeviceGetHandleByIndex_v2")?);
                if init() != 0 {
                    return None;
                }
                let mut device = std::ptr::null_mut();
                if handle(0, &mut device) != 0 {
                    return None;
                }
                Some(Nvml {
                    device,
                    clock: std::mem::transmute::<Proc, GetClock>(function("nvmlDeviceGetClockInfo")?),
                    utilization: std::mem::transmute::<Proc, GetUtilization>(function("nvmlDeviceGetUtilizationRates")?),
                    temperature: function("nvmlDeviceGetTemperature").map(|f| std::mem::transmute::<Proc, GetTemperature>(f)),
                    power: function("nvmlDeviceGetPowerUsage").map(|f| std::mem::transmute::<Proc, GetU32>(f)),
                    reasons: function("nvmlDeviceGetCurrentClocksEventReasons")
                        .or_else(|| function("nvmlDeviceGetCurrentClocksThrottleReasons"))
                        .map(|f| std::mem::transmute::<Proc, GetReasons>(f)),
                })
            }
        }

        /// `mhz` (graphics clock), `memMhz`, `util` (%), `memUtil` (%), `tempC`, `watts`, `reasons` (NVML's clock event
        /// reasons: 0x4 power cap, 0x8 hardware slowdown, 0x20 / 0x40 thermal, 0x80 power brake; 0x1 idle).
        fn sample(&self) -> Value {
            let mut gpu = Map::new();
            let (mut graphics, mut memory, mut rates) = (0u32, 0u32, [0u32; 2]);
            // SAFETY: the device handle NVML gave, and out-pointers of the types NVML writes
            unsafe {
                if (self.clock)(self.device, 0, &mut graphics) == 0 {
                    gpu.insert("mhz".into(), json!(graphics));
                }
                if (self.clock)(self.device, 2, &mut memory) == 0 {
                    gpu.insert("memMhz".into(), json!(memory));
                }
                if (self.utilization)(self.device, &mut rates) == 0 {
                    gpu.insert("util".into(), json!(rates[0]));
                    gpu.insert("memUtil".into(), json!(rates[1]));
                }
                let mut value = 0u32;
                if let Some(temperature) = self.temperature
                    && temperature(self.device, 0, &mut value) == 0
                {
                    gpu.insert("tempC".into(), json!(value));
                }
                if let Some(power) = self.power
                    && power(self.device, &mut value) == 0
                {
                    gpu.insert("watts".into(), json!(round1(f64::from(value) / 1000.0)));
                }
                let mut reasons = 0u64;
                if let Some(read) = self.reasons
                    && read(self.device, &mut reasons) == 0
                {
                    gpu.insert("reasons".into(), json!(format!("{reasons:#x}")));
                }
            }
            Value::Object(gpu)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_come_with_their_moment_and_stop_when_asked() {
        let samples = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = samples.clone();
        let status = std::env::temp_dir().join(format!("r-interface-profile-pc-status-{}.json", std::process::id()));
        std::fs::write(&status, r#"{"mode":"active"}"#).unwrap();
        let sampler = Sampler::start(move |sample| kept.lock().unwrap().push(sample), Some(status.clone()), Instant::now(), None).unwrap();
        // (two samples, however long a busy machine takes to the first: its GPU query alone can take a third of a second)
        let deadline = Instant::now() + Duration::from_secs(10);
        while samples.lock().unwrap().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        sampler.stop();
        let samples = samples.lock().unwrap();
        assert!(samples.len() >= 2, "{samples:?}");
        assert!(samples.iter().all(|sample| sample["w"].is_number()));
        assert_eq!(samples[0]["status"]["mode"], "active");
        // (the status file is copied again only when it changed)
        assert!(samples[1].get("status").is_none());
        let _ = std::fs::remove_file(&status);
        #[cfg(windows)]
        assert!(samples[1]["cpu"].is_number() && samples[1]["ramFreeMB"].is_number(), "{:?}", samples[1]);
    }
}
