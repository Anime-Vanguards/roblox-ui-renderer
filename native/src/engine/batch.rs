//! `r-interface engine-batch --threads N`: the batch runner's jobs side by side on N threads of one
//! process (cli.rs [`batch`](super::cli::batch) runs them one after another).
//!
//! Each job still has an engine and a Luau VM of its own, made, run and freed on one thread. What the
//! jobs only read is held once for all of them instead of once per worker process: the reflection
//! database, module sources and their bytecode with one module store (flushed as a serial worker's is,
//! and at the end), the project's listings, parsed fonts and their hinted metrics, the host module's
//! bytecode. A golden check over a whole project ran twelve worker processes, each with its own copy of
//! all that.
//!
//! The protocol is the serial runner's with every line naming its job, since lines of different jobs
//! now come in any order:
//!
//! - a job is a line on stdin, `{"id": n, "argv": [...], "env": {"R_INTERFACE_…": value}, "inline"?, "commands"?,
//!   "dedupScenes"?, "digest"?, "timeout"?: seconds}`; `id` is required to tell the answers apart;
//! - an inline scene is `@@R-INTERFACE-SCENE <id> <scene JSON>`, a session reply `@@R-INTERFACE#<id> <reply JSON>`
//!   (the serial runner's `@@R-INTERFACE <reply JSON>`), the answer `@@R-INTERFACE-BATCH {"id": n, "code": ...}`.
//!
//! A job's `R_INTERFACE_*` variables are its own (env.rs): the ones this crate reads are held for the job's
//! thread, and the ones only the process environment can give must be this process's. A job that
//! names another value for one of those is not run: its answer is code [`CODE_ENVIRONMENT`] with
//! `"environment": [names]`, and the caller sends it to a runner started with those variables
//! (tools/engine/golden.mjs keeps one runner per such set). `r-interface engine-batch --describe` prints
//! which names are which, so a caller can sort its jobs before it starts a runner.
//!
//! A scene job that asks for the digest of its scene and for the scene to be kept (`"digest": {...,
//! "keep": true}`, golden.rs) is answered with the digest and `"kept": true`, and the runner holds the
//! scene until the caller, which has compared the digest by then, says what becomes of it with a line
//! of its own on stdin: `{"release": id}` drops it, `{"send": id}` writes it as the job's inline scene
//! would have been, followed by an answer `{"id": id, "code": 0, "sent": true}`. So a scene that is not
//! the recorded one costs what it always did, a scene sent, and not a second run.
//!
//! A session job with `"digest": {...}` has each `scene` reply answered with the digest of that scene
//! (`{"type":"scene","digest":hex}`) and its last scene sent once at the end (`"last": true`): see
//! session.rs `SceneDigests`. The caller runs the session again without it when the digests are not
//! the recorded ones, for the scenes themselves.
//!
//! `timeout`: a job still running after that many seconds is stopped where its Luau next reaches a
//! safepoint, every script erroring from then on, and answered with code [`CODE_TIMEOUT`] and
//! `"timeout": true`; the other jobs go on. (A serial worker was killed instead, which is still what
//! ends a job stuck outside Luau: the caller kills the runner a while after the limit.)

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    io::{BufRead, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use mlua::ffi::{lua_Callbacks, lua_State};
use serde_json::{Value as Json, json};

use super::{cli, env};

/// The answer code of a job whose `R_INTERFACE_*` variables this process cannot give it (see the module comment)
pub const CODE_ENVIRONMENT: i32 = 3;
/// The answer code of a job stopped at its time limit
pub const CODE_TIMEOUT: i32 = 124;

/// A worker thread's stack: the engine recurses over instance trees and Luau calls, as the render
/// service's and a sequence's threads do with the same reservation (untouched pages are not committed)
const STACK: usize = 64 * 1024 * 1024;

/// What a session reply line starts with on a threaded job's stdout, before its id
pub const SESSION_TAG: &str = "@@R-INTERFACE#";

/// `r-interface engine-batch --describe`: what this runner offers, for a caller that sorts its jobs
/// before it starts one. `jobScoped` and `given` are the `R_INTERFACE_*` names a threaded job may set freely;
/// any other must be the runner's own (env.rs). `digest`: an inline scene job may ask for the golden
/// check's digest of its scene instead of the scene (golden.rs); `keep`: and for the scene to be kept;
/// `sessionDigest`: a session job may ask for the digests of its scenes (session.rs `SceneDigests`).
pub fn describe() -> Json {
    json!({ "protocol": 2, "threads": true, "digest": true, "keep": true, "sessionDigest": true, "jobScoped": env::JOB_SCOPED, "given": env::GIVEN })
}

#[derive(Default)]
struct Queue {
    state: Mutex<(VecDeque<String>, bool)>,
    ready: Condvar,
}

impl Queue {
    fn push(&self, line: String) {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).0.push_back(line);
        self.ready.notify_one();
    }

    /// No more jobs will come: the workers end once the queue is empty.
    fn close(&self) {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).1 = true;
        self.ready.notify_all();
    }

    /// The next job's line, or None once the queue is closed and empty.
    fn take(&self) -> Option<String> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(line) = state.0.pop_front() {
                return Some(line);
            }
            if state.1 {
                return None;
            }
            state = self.ready.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

/// Runs the jobs read from stdin on `threads` worker threads until stdin ends; the exit code.
pub fn run(frozen: bool, threads: usize) -> i32 {
    let _caches = cli::SharedCaches::keep(frozen);
    let queue = Arc::new(Queue::default());
    let watchdog = match Watchdog::start() {
        Ok(watchdog) => watchdog,
        Err(error) => {
            eprintln!("r-interface engine-batch: the time limit watchdog did not start: {error}");
            return 1;
        }
    };
    let done = Arc::new(AtomicU64::new(0));
    // Past this working set a worker has the allocator hand back what is free (after_job)
    let ceiling = (1024 + 128 * threads as u64) * 1024 * 1024;
    let mut workers = Vec::with_capacity(threads);
    for index in 0..threads {
        let (queue, watchdog, done) = (queue.clone(), watchdog.clone(), done.clone());
        let worker = std::thread::Builder::new().name(format!("r-interface-batch-{index}")).stack_size(STACK).spawn(move || {
            while let Some(line) = queue.take() {
                let answer = job(&line, &watchdog);
                cli::after_job(done.fetch_add(1, Ordering::Relaxed) + 1, ceiling);
                let _ = std::io::stderr().flush();
                let _ = write_lines(format!("{}{answer}\n", cli::BATCH_ANSWER).as_bytes());
            }
        });
        match worker {
            Ok(worker) => workers.push(worker),
            Err(error) => {
                eprintln!("r-interface engine-batch: worker thread {index} did not start: {error}");
                break;
            }
        }
    }
    if workers.is_empty() {
        return 1;
    }
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        // What becomes of a scene kept for the caller is answered here at once, whatever the workers are at
        match kept_scene_request(&line) {
            Some((id, true)) => send_kept_scene(id),
            Some((id, false)) => drop(take_kept_scene(id)),
            None => queue.push(line),
        }
    }
    queue.close();
    let mut exit_code = 0;
    for (index, worker) in workers.into_iter().enumerate() {
        if let Err(payload) = worker.join() {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("non-string panic payload");
            eprintln!("r-interface engine-batch: worker thread {index} panicked: {msg}");
            exit_code = 1;
        }
    }
    watchdog.stop();
    exit_code
}

/// One job's answer (with its id), whatever becomes of the run.
fn job(line: &str, watchdog: &Watchdog) -> Json {
    let job = match serde_json::from_str::<Json>(line) {
        Ok(job) => job,
        Err(error) => return json!({"code": 2, "error": format!("unreadable job: {error}")}),
    };
    let id = job.get("id").and_then(Json::as_u64);
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(&job, id, watchdog)))
        .unwrap_or_else(|_| json!({"code": 101, "error": "the run panicked"}));
    cli::attach_job_id(answer, id)
}

fn run_job(job: &Json, id: Option<u64>, watchdog: &Watchdog) -> Json {
    let argv = cli::job_arguments(job);
    let variables = Arc::new(env::JobEnv::from_job(job["env"].as_object()));
    let unmet = if crate::paths::is_standalone() {
        // Refused before any work starts for an unusable path, as the serial runner refuses it
        if let Err(error) = crate::paths::validate_arguments(&argv) {
            return json!({"code": 2, "error": error});
        }
        // A release build's runner chose its state directory and repo at startup and put them in its
        // environment: a job is this process's when it names the runner's variables as it has them now
        // or as it started (a job need not repeat the two), as in a serial batch, and its `--repo`, if
        // it names one, is the runner's
        if !crate::paths::batch_repo_matches(&argv) {
            vec!["R_INTERFACE_REPO".to_string()]
        } else {
            let unmet = variables.unmet();
            match crate::paths::batch_startup_variables() {
                Some(started) if !unmet.is_empty() && variables.unmet_among(started).is_empty() => Vec::new(),
                _ => unmet,
            }
        }
    } else {
        variables.unmet()
    };
    if !unmet.is_empty() {
        let error = format!("this runner's environment differs from the job's in {}: the job needs a runner started with them", unmet.join(", "));
        return json!({"code": CODE_ENVIRONMENT, "error": error, "environment": unmet});
    }
    let _variables = env::enter(variables);
    let limit = job.get("timeout").and_then(Json::as_f64).filter(|seconds| seconds.is_finite() && *seconds > 0.0);
    let cancel = limit.map(|seconds| watchdog.arm(Duration::from_secs_f64(seconds)));
    let _threaded = Threaded::enter(JobThread { id, cancel: cancel.clone() });
    let inline = job["inline"].as_bool().unwrap_or(false);
    let commands = job["commands"].as_array().map(Vec::as_slice);
    let dedup_scenes = job["dedupScenes"].as_bool().unwrap_or(false);
    let answer = cli::run_batch_job(&argv, inline, commands, dedup_scenes, id, job.get("digest"));
    match cancel {
        Some(cancel) => {
            watchdog.disarm(&cancel);
            if cancel.fired() { json!({"code": CODE_TIMEOUT, "error": "the job ran past its time limit", "timeout": true}) } else { answer }
        }
        None => answer,
    }
}

/// The scenes kept for the caller, by job id (see the module comment)
static KEPT: Mutex<Option<HashMap<u64, Json>>> = Mutex::new(None);

/// No more scenes than this are kept at once: a caller answers each as it reads the job's answer, so
/// more means it does not, and the scenes after that are not kept (it runs those jobs again)
const KEPT_AT_ONCE: usize = 256;

/// Keeps `scene` (taking it) for the caller of the threaded job this thread runs. Whether it was kept:
/// not outside such a job (a serial batch answers one job at a time and reads no requests between).
pub fn keep_scene(scene: &mut Json) -> bool {
    let Some(id) = JOB.with(|slot| slot.borrow().as_ref().and_then(|job| job.id)) else { return false };
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = kept.get_or_insert_with(HashMap::new);
    if kept.len() >= KEPT_AT_ONCE {
        return false;
    }
    kept.insert(id, std::mem::take(scene));
    true
}

fn take_kept_scene(id: u64) -> Option<Json> {
    KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut()?.remove(&id)
}

/// `{"release": id}` or `{"send": id}` on a line of stdin: the job, and whether its scene is to be sent
fn kept_scene_request(line: &str) -> Option<(u64, bool)> {
    let line = line.trim();
    let send = line.starts_with("{\"send\":");
    if !send && !line.starts_with("{\"release\":") {
        return None;
    }
    let request = serde_json::from_str::<Json>(line).ok()?;
    request[if send { "send" } else { "release" }].as_u64().map(|id| (id, send))
}

/// Writes the scene kept for job `id` as its inline scene line, then the answer to the request
fn send_kept_scene(id: u64) {
    let lines = match take_kept_scene(id).map(|scene| serde_json::to_string(&scene)) {
        Some(Ok(text)) => format!("{}{id} {text}\n{}{}\n", cli::BATCH_SCENE, cli::BATCH_ANSWER, json!({"id": id, "code": 0, "sent": true})),
        Some(Err(error)) => format!("{}{}\n", cli::BATCH_ANSWER, json!({"id": id, "code": 1, "error": error.to_string()})),
        None => format!("{}{}\n", cli::BATCH_ANSWER, json!({"id": id, "code": 2, "error": "no scene is kept for this job"})),
    };
    let _ = write_lines(lines.as_bytes());
}

/// What the thread of a threaded job knows of it
struct JobThread {
    id: Option<u64>,
    cancel: Option<Arc<Cancel>>,
}

thread_local! {
    static JOB: RefCell<Option<JobThread>> = const { RefCell::new(None) };
}

struct Threaded;

impl Threaded {
    fn enter(job: JobThread) -> Threaded {
        JOB.with(|slot| *slot.borrow_mut() = Some(job));
        Threaded
    }
}

impl Drop for Threaded {
    fn drop(&mut self) {
        JOB.with(|slot| *slot.borrow_mut() = None);
    }
}

/// The id session reply lines carry when this thread runs a threaded job: `Some(None)` for a job
/// without an id, None on any other thread (a serial batch, a one-shot run).
pub fn session_tag() -> Option<Option<u64>> {
    JOB.with(|slot| slot.borrow().as_ref().map(|job| job.id))
}

/// A job's VM while its time limit may stop it: the watchdog writes the VM's interrupt while this
/// lives and never after.
///
/// It holds a handle to the VM of its own, and an mlua VM is closed only when its last handle goes, so
/// the VM outlives the callbacks pointer the watchdog is given whatever the caller drops first; one
/// that is leaked leaks the VM with it instead of leaving the watchdog a pointer into a freed one.
#[must_use = "the job's time limit stops the VM only while this lives"]
pub struct WatchedVm {
    watched: Option<(Arc<Cancel>, mlua::Lua)>,
}

impl WatchedVm {
    /// Lets `cancel`, when there is one, stop `lua`
    fn new(cancel: Option<Arc<Cancel>>, lua: &mlua::Lua) -> WatchedVm {
        let Some(cancel) = cancel else { return WatchedVm { watched: None } };
        // (the VM's handle is ours before its callbacks are the watchdog's)
        let lua = lua.clone();
        let mut callbacks = std::ptr::null_mut();
        // SAFETY: reads the VM's callbacks pointer, as the emulator's script timeout does
        unsafe {
            let _ = lua.exec_raw::<()>((), |state| callbacks = mlua::ffi::lua_callbacks(state));
        }
        {
            let mut vm = cancel.vm.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            vm.0 = callbacks;
            // (a limit that fired before the VM was made stops it from its first safepoint)
            if cancel.fired()
                && let Some(slot) = vm.interrupt()
            {
                slot.store(stop_scripts as *const () as usize, Ordering::Release);
            }
        }
        WatchedVm { watched: Some((cancel, lua)) }
    }
}

impl Drop for WatchedVm {
    fn drop(&mut self) {
        if let Some((cancel, _)) = &self.watched {
            // The watchdog lets go of the VM's callbacks before our handle of the VM goes with the fields
            cancel.vm.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).0 = std::ptr::null_mut();
        }
    }
}

/// Lets a threaded job's time limit stop `lua` (the job's VM, just made). Nothing on any other thread.
pub fn watch_vm(lua: &mlua::Lua) -> WatchedVm {
    WatchedVm::new(JOB.with(|slot| slot.borrow().as_ref().and_then(|job| job.cancel.clone())), lua)
}

/// A job's time limit: whether it passed, and the job's VM to stop when it does.
pub struct Cancel {
    fired: AtomicBool,
    /// The callbacks of the job's VM while it is watched ([`WatchedVm`]), null before and after: the
    /// watchdog writes their interrupt under this lock, and the watch takes the pointer back under it
    /// before it lets the VM go, so the write never reaches a freed VM
    vm: Mutex<Callbacks>,
}

/// The `lua_callbacks` of a watched VM, or null
struct Callbacks(*mut lua_Callbacks);

// SAFETY: the pointer is only dereferenced through `Callbacks::interrupt`, under `Cancel::vm`'s lock,
// while the VM it belongs to lives (see there)
unsafe impl Send for Callbacks {}

impl Callbacks {
    /// The VM's interrupt slot as the atomic it is written through from the watchdog's thread (a function
    /// pointer or null; the VM reads it at every safepoint), as the emulator's script timeout writes it.
    /// None while no VM is watched. Borrowed from `Cancel::vm`'s lock, so it is never used once the lock is
    /// let go, after which the watch may take the pointer back and the VM may go.
    fn interrupt(&self) -> Option<&AtomicUsize> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: a pointer here is `&global->cb` of a VM that lives until the pointer is taken back: only
        // `WatchedVm::new` stores one, from a VM it holds a handle of, and its drop nulls it under this lock
        // before that handle goes; a VM's global state is allocated once by lua_newstate and never moves until
        // lua_close. The slot (`Option` of a function pointer) has a usize's size and alignment.
        Some(unsafe { AtomicUsize::from_ptr(std::ptr::addr_of_mut!((*self.0).interrupt).cast::<usize>()) })
    }
}

impl Cancel {
    fn fired(&self) -> bool {
        self.fired.load(Ordering::Acquire)
    }

    fn fire(&self) {
        let vm = self.vm.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        self.fired.store(true, Ordering::Release);
        if let Some(slot) = vm.interrupt() {
            slot.store(stop_scripts as *const () as usize, Ordering::Release);
        }
    }
}

const STOPPED: &str = "r-interface: the batch job ran past its time limit";

/// The interrupt of a VM whose job ran past its limit: every safepoint raises, so each script ends
/// where it next loops or calls, and the run's frame loop finds nothing left to resume.
unsafe extern "C-unwind" fn stop_scripts(state: *mut lua_State, gc: std::ffi::c_int) {
    // never raise from a GC interrupt (as mlua and the emulator's script timeout)
    if gc >= 0 {
        return;
    }
    unsafe {
        mlua::ffi::lua_rawcheckstack(state, 1);
        mlua::ffi::lua_pushlstring(state, STOPPED.as_ptr().cast(), STOPPED.len());
        mlua::ffi::lua_error(state);
    }
}

/// One thread that fires the time limits of the jobs running now.
#[derive(Clone)]
struct Watchdog(Arc<Watched>);

#[derive(Default)]
struct Watched {
    jobs: Mutex<Vec<(Instant, Arc<Cancel>)>>,
    wake: Condvar,
    stopped: AtomicBool,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Watchdog {
    fn start() -> std::io::Result<Watchdog> {
        let watchdog = Watchdog(Arc::new(Watched::default()));
        let watched = watchdog.0.clone();
        let handle = std::thread::Builder::new().name("r-interface-batch-watchdog".into()).spawn(move || {
            let mut jobs = watched.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            while !watched.stopped.load(Ordering::Acquire) {
                let now = Instant::now();
                let mut next: Option<Instant> = None;
                jobs.retain(|(deadline, cancel)| {
                    if *deadline <= now {
                        cancel.fire();
                        return false;
                    }
                    next = Some(next.map_or(*deadline, |earliest| earliest.min(*deadline)));
                    true
                });
                jobs = match next {
                    Some(deadline) => watched.wake.wait_timeout(jobs, deadline.saturating_duration_since(now)).unwrap_or_else(|poisoned| poisoned.into_inner()).0,
                    None => watched.wake.wait(jobs).unwrap_or_else(|poisoned| poisoned.into_inner()),
                };
            }
        })?;
        *watchdog.0.handle.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
        Ok(watchdog)
    }

    fn arm(&self, limit: Duration) -> Arc<Cancel> {
        let cancel = Arc::new(Cancel { fired: AtomicBool::new(false), vm: Mutex::new(Callbacks(std::ptr::null_mut())) });
        self.0.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((Instant::now() + limit, cancel.clone()));
        self.0.wake.notify_one();
        cancel
    }

    fn disarm(&self, cancel: &Arc<Cancel>) {
        self.0.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|(_, other)| !Arc::ptr_eq(other, cancel));
    }

    fn stop(&self) {
        self.0.stopped.store(true, Ordering::Release);
        // (under the lock, so the watchdog is either before its check or waiting)
        {
            let _jobs = self.0.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            self.0.wake.notify_all();
        }
        if let Some(handle) = self.0.handle.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
            if let Err(payload) = handle.join() {
                let msg = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("non-string panic payload");
                eprintln!("r-interface engine-batch: watchdog thread panicked: {msg}");
            }
        }
    }
}

/// Whole lines written to stdout in one piece, so lines of jobs on other threads never start inside them.
pub fn write_lines(lines: &[u8]) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(lines)?;
    out.flush()
}

/// A threaded job's session replies: each line the session writes (`@@R-INTERFACE <reply>`, one whole line a
/// call) gets the job's id (`@@R-INTERFACE#<id> <reply>`), and lines go to stdout in pieces of whole lines.
pub struct SessionLines {
    tag: Vec<u8>,
    pending: Vec<u8>,
}

impl SessionLines {
    pub fn new(id: Option<u64>) -> SessionLines {
        let tag = match id {
            Some(id) => format!("{SESSION_TAG}{id} "),
            None => super::session::PREFIX.to_string(),
        };
        SessionLines { tag: tag.into_bytes(), pending: Vec::with_capacity(64 * 1024) }
    }
}

impl Write for SessionLines {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        match line.strip_prefix(super::session::PREFIX.as_bytes()) {
            Some(reply) => {
                self.pending.extend_from_slice(&self.tag);
                self.pending.extend_from_slice(reply);
            }
            None => self.pending.extend_from_slice(line),
        }
        if self.pending.len() >= 64 * 1024 {
            self.flush()?;
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let written = write_lines(&self.pending);
        self.pending.clear();
        written
    }
}

impl Drop for SessionLines {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_queue_gives_its_lines_then_ends() {
        let queue = Arc::new(Queue::default());
        queue.push("a".into());
        queue.push("b".into());
        let taker = {
            let queue = queue.clone();
            std::thread::spawn(move || std::iter::from_fn(|| queue.take()).collect::<Vec<_>>())
        };
        queue.push("c".into());
        queue.close();
        assert_eq!(taker.join().unwrap(), ["a", "b", "c"]);
        assert_eq!(queue.take(), None);
    }

    /// A VM past its job's limit raises at its next safepoint, in a loop that never yields too, and
    /// keeps raising: nothing a script catches lets it go on.
    #[test]
    fn a_fired_limit_stops_a_loop_that_never_yields() {
        let watchdog = Watchdog::start().expect("watchdog thread starts");
        let cancel = watchdog.arm(Duration::from_millis(50));
        let lua = mlua::Lua::new();
        let watched = WatchedVm::new(Some(cancel.clone()), &lua);
        let started = Instant::now();
        let error = lua.load("while true do end").exec().unwrap_err().to_string();
        assert!(error.contains(STOPPED), "{error}");
        assert!(started.elapsed() < Duration::from_secs(20), "the loop ran {:?}", started.elapsed());
        assert!(cancel.fired());
        let caught: bool = lua.load("local ok = pcall(function() while true do end end) return ok").eval().unwrap_or(false);
        assert!(!caught, "a script went on after its job's limit");
        drop(watched);
        watchdog.disarm(&cancel);
        // (a limit that fires with no VM watched touches nothing)
        let late = watchdog.arm(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(60));
        assert!(late.fired());
        let watched = WatchedVm::new(Some(late.clone()), &lua);
        assert!(lua.load("for i = 1, 10 do end").exec().is_err());
        drop(watched);
        drop(lua);
        watchdog.stop();
    }

    /// The watchdog's thread never writes into a freed VM: a watched VM stays while it is watched, even
    /// when the run lets its own handle go first, and once the watch goes a limit that fires touches nothing
    #[test]
    fn a_watched_vm_lives_until_its_watch_goes() {
        let cancel = Arc::new(Cancel { fired: AtomicBool::new(false), vm: Mutex::new(Callbacks(std::ptr::null_mut())) });
        let job = Threaded::enter(JobThread { id: None, cancel: Some(cancel.clone()) });
        let lua = mlua::Lua::new();
        let vm = lua.weak();
        let watched = watch_vm(&lua);
        drop(job);
        drop(lua);
        assert!(vm.try_upgrade().is_some(), "the VM went while the watchdog could still write into it");
        // the limit fires on another thread, as the watchdog's, into the VM only the watch holds now
        let fire = {
            let cancel = cancel.clone();
            std::thread::spawn(move || cancel.fire())
        };
        fire.join().expect("the limit fires");
        let lua = vm.try_upgrade().expect("the watched VM is there");
        let error = lua.load("while true do end").exec().unwrap_err().to_string();
        assert!(error.contains(STOPPED), "{error}");
        drop(lua);
        drop(watched);
        assert!(vm.try_upgrade().is_none(), "the VM goes with its watch");
        assert!(cancel.vm.lock().unwrap().0.is_null());
        cancel.fire();
        // a run outside a threaded job with a time limit is not watched and keeps no handle
        let lua = mlua::Lua::new();
        let vm = lua.weak();
        let unwatched = watch_vm(&lua);
        drop(lua);
        assert!(vm.try_upgrade().is_none());
        drop(unwatched);
    }

    #[test]
    fn a_disarmed_limit_never_fires() {
        let watchdog = Watchdog::start().expect("watchdog thread starts");
        let cancel = watchdog.arm(Duration::from_millis(30));
        watchdog.disarm(&cancel);
        std::thread::sleep(Duration::from_millis(90));
        assert!(!cancel.fired());
        watchdog.stop();
    }

    /// A kept scene is the job's until the caller releases it or has it sent; only the two requests are
    /// read as such
    #[test]
    fn a_kept_scene_waits_for_its_callers_request() {
        assert_eq!(kept_scene_request(r#"{"release":12}"#), Some((12, false)));
        assert_eq!(kept_scene_request(r#" {"send":7} "#), Some((7, true)));
        assert_eq!(kept_scene_request(r#"{"id":7,"argv":["--fixture","{\"send\":1}"]}"#), None);
        assert_eq!(kept_scene_request(r#"{"send":"7"}"#), None);
        // (ids no runner of this test process gives a job)
        let mut scene = json!({"status": "ok"});
        assert!(!keep_scene(&mut scene), "no threaded job runs on this thread");
        let _job = Threaded::enter(JobThread { id: Some(u64::MAX - 3), cancel: None });
        assert!(keep_scene(&mut scene));
        assert_eq!(scene, Json::Null, "the scene is the runner's now");
        assert_eq!(take_kept_scene(u64::MAX - 3), Some(json!({"status": "ok"})));
        assert_eq!(take_kept_scene(u64::MAX - 3), None);
    }

    #[test]
    fn session_lines_carry_the_jobs_id() {
        let mut lines = SessionLines::new(Some(7));
        lines.write_all(b"@@R-INTERFACE {\"type\":\"ready\"}\n").unwrap();
        lines.write_all(b"@@R-INTERFACE {\"type\":\"scene\",\"same\":true}\n").unwrap();
        assert_eq!(std::mem::take(&mut lines.pending), b"@@R-INTERFACE#7 {\"type\":\"ready\"}\n@@R-INTERFACE#7 {\"type\":\"scene\",\"same\":true}\n");
        let mut untagged = SessionLines::new(None);
        untagged.write_all(b"@@R-INTERFACE {}\n").unwrap();
        assert_eq!(std::mem::take(&mut untagged.pending), b"@@R-INTERFACE {}\n");
    }
}
