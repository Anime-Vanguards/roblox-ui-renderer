use clap::Parser;
use rur_native::NativeOptions;

/// mimalloc instead of the system heap: the same results, faster allocation-heavy story code. What a
/// warm worker or service keeps across runs goes to a heap of its own (roblox_engine_emulator::alloc).
#[cfg(not(feature = "memtrace"))]
#[global_allocator]
static GLOBAL: Allocator = Allocator;

#[cfg(not(feature = "memtrace"))]
struct Allocator;

#[cfg(not(feature = "memtrace"))]
mod heap {
    use std::ffi::c_void;

    pub use libmimalloc_sys::{
        mi_collect, mi_free, mi_heap_malloc_aligned, mi_heap_realloc_aligned, mi_heap_zalloc_aligned,
        mi_malloc, mi_malloc_aligned, mi_option_set, mi_option_set_default,
        mi_option_set_enabled_default, mi_realloc, mi_realloc_aligned, mi_zalloc,
        mi_zalloc_aligned,
    };

    /// `libmimalloc-sys` 0.1.49 omits `mi_option_eager_commit` (3) and `mi_option_purge_delay` (15)
    /// from its `extended.rs` bindings, though both occupy the same enum positions in mimalloc v2
    /// and v3 (`mimalloc.h`): right after `mi_option_verbose` (2) and right before
    /// `mi_option_use_numa_nodes` (16). Anchor them to the crate's named constants so an upstream
    /// enum shift fails compilation.
    const _: () = {
        assert!(libmimalloc_sys::mi_option_verbose == 2);
        assert!(libmimalloc_sys::mi_option_large_os_pages == 6);
        assert!(libmimalloc_sys::mi_option_use_numa_nodes == 16);
    };
    pub const MI_OPTION_EAGER_COMMIT: libmimalloc_sys::mi_option_t =
        libmimalloc_sys::mi_option_verbose + 1;
    pub const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t =
        libmimalloc_sys::mi_option_use_numa_nodes - 1;

    /// What the engine's idle collection asks of the allocator, done by mimalloc
    pub fn controls() -> roblox_engine_emulator::alloc::Controls {
        roblox_engine_emulator::alloc::Controls {
            collect: || unsafe { mi_collect(true) },
            set_purge_delay: |milliseconds| unsafe { mi_option_set(MI_OPTION_PURGE_DELAY, milliseconds as std::ffi::c_long) },
        }
    }

    thread_local! {
        static HEAP: std::cell::Cell<*mut libmimalloc_sys::mi_heap_t> = const { std::cell::Cell::new(std::ptr::null_mut()) };
    }

    /// This thread's long-lived heap (mimalloc's heaps belong to the thread that made them; any
    /// thread frees their blocks), made on first use
    pub fn long_lived() -> *mut libmimalloc_sys::mi_heap_t {
        HEAP.with(|heap| {
            if heap.get().is_null() {
                heap.set(unsafe { libmimalloc_sys::mi_heap_new() });
            }
            heap.get()
        })
    }

    /// Whether mimalloc's plain functions give this alignment (as the mimalloc crate decides)
    #[inline]
    pub fn plain(size: usize, align: usize) -> bool {
        align <= 16 && align <= size
    }

    #[allow(dead_code)]
    const _KEEP_VOID: *mut c_void = std::ptr::null_mut();
}

#[cfg(not(feature = "memtrace"))]
unsafe impl std::alloc::GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let (size, align) = (layout.size(), layout.align());
        unsafe {
            if roblox_engine_emulator::alloc::in_long_lived() {
                heap::mi_heap_malloc_aligned(heap::long_lived(), size, align).cast()
            } else if heap::plain(size, align) {
                heap::mi_malloc(size).cast()
            } else {
                heap::mi_malloc_aligned(size, align).cast()
            }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let (size, align) = (layout.size(), layout.align());
        unsafe {
            if roblox_engine_emulator::alloc::in_long_lived() {
                heap::mi_heap_zalloc_aligned(heap::long_lived(), size, align).cast()
            } else if heap::plain(size, align) {
                heap::mi_zalloc(size).cast()
            } else {
                heap::mi_zalloc_aligned(size, align).cast()
            }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: std::alloc::Layout) {
        unsafe { heap::mi_free(ptr.cast()) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let align = layout.align();
        unsafe {
            if roblox_engine_emulator::alloc::in_long_lived() {
                heap::mi_heap_realloc_aligned(heap::long_lived(), ptr.cast(), new_size, align).cast()
            } else if heap::plain(new_size, align) {
                heap::mi_realloc(ptr.cast(), new_size).cast()
            } else {
                heap::mi_realloc_aligned(ptr.cast(), new_size, align).cast()
            }
        }
    }
}

/// With feature `memtrace`: the same allocator, counting live bytes per phase (src/memtrace.rs)
#[cfg(feature = "memtrace")]
#[global_allocator]
static GLOBAL: rur_native::memtrace::Tracing = rur_native::memtrace::Tracing(mimalloc::MiMalloc);

extern crate mimalloc;

/// A release batch runner reads its child's answer from stdout, so a child that cannot start (no
/// usable state directory, say) answers its job with the error and exits. Any other process
/// returns the error for `main` to report.
fn answer_batch_job_startup_error(error: anyhow::Error) -> anyhow::Error {
    let is_batch_job = std::env::args().nth(1).as_deref() == Some(rur_native::engine::cli::BATCH_JOB_COMMAND);
    if rur_native::paths::is_standalone() && is_batch_job {
        let answer = serde_json::json!({"code": 1, "error": error.to_string()});
        println!("{}{answer}", rur_native::engine::cli::BATCH_ANSWER);
        std::process::exit(1);
    }
    error
}

#[cfg(all(windows, target_env = "msvc"))]
unsafe extern "C" {
    fn rur_mimalloc_cpp_new_init();
}

fn main() -> anyhow::Result<()> {
    // Ensure MSVC C++ operator new/delete overrides are linked and eager_commit = false is set
    // synchronously before any threads start.
    #[cfg(all(windows, target_env = "msvc"))]
    unsafe {
        rur_mimalloc_cpp_new_init();
    }
    // Commit mimalloc segments page by page instead of 32 MiB at once and retain freed pages briefly
    // between runs (MIMALLOC_EAGER_COMMIT / MIMALLOC_PURGE_DELAY still override these defaults). A batch
    // runner (`engine-batch`: the golden check's) keeps them 5 s: its next job, an engine and a VM of
    // the same size as the last, starts at once and takes the same pages again, where the short delay
    // had every job fault them in anew. Measured on the whole golden check in one threaded runner
    // (2088 entries on 12 job slots, medians of 3 runs): 3.13 million page faults and 10.0 s of kernel
    // time at 100 ms, 0.89 million and 8.0 s at 5 s, for 260 MB more in the runner's peak working set
    // (840 MB to 1.10 GB; at 1 s: 1.22 million, 8.2 s, 974 MB). On 12 runners side by side
    // (tools/resources "batch-stress", held to 4 CPUs, medians of 6 runs; page faults, the runners' peak
    // working sets and private bytes summed): 1.13 million, 1,068 MB, 1,571 MB at 100 ms; 0.68 million,
    // 1,134 MB, 1,612 MB at 1 s; 0.51 million, 1,178 MB, 1,634 MB at 2 s; 0.47 million, 1,190 MB, 1,653 MB
    // at 5 s. Faults fall as memory rises all the way: no delay keeps the 5 s faults for less memory. A
    // service, the app and a one-shot run keep the short delay: they sit idle between runs, or exit.
    #[cfg(not(feature = "memtrace"))]
    unsafe {
        let batch_runner = std::env::args().nth(1).as_deref() == Some("engine-batch");
        heap::mi_option_set_enabled_default(heap::MI_OPTION_EAGER_COMMIT, false);
        heap::mi_option_set_default(heap::MI_OPTION_PURGE_DELAY, if batch_runner { 5000 } else { 100 });
    }
    #[cfg(not(feature = "memtrace"))]
    let _ = roblox_engine_emulator::alloc::set_controls(heap::controls());
    // Before anything else, so asking for the version works anywhere and creates no state directory
    if std::env::args().nth(1).as_deref().is_some_and(|arg| arg == "--version" || arg == "-V") {
        println!("rur-native {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // Release builds fix their repo, state directory and Vulkan loader defaults for this process, its
    // threads and its children. This is the only place they change the environment: on Linux and macOS
    // that must happen before any other thread can read it (see the `paths` module comment). The Open
    // Cloud API key leaves the environment here too, so no child process inherits it (download.rs).
    // SAFETY: nothing above started a thread, and no engine or GPU library has been loaded yet
    unsafe {
        rur_native::download::take_api_key_from_environment();
        if let Err(error) = rur_native::paths::initialize() {
            return Err(answer_batch_job_startup_error(error));
        }
        rur_native::render::gpu::initialize_loader_environment();
    }
    rur_native::process::configure_rayon();
    let argv: Vec<String> = std::env::args().collect();
    if let Some(command @ ("engine" | "engine-batch" | "engine-batch-job")) = argv.get(1).map(String::as_str) {
        rur_native::process::watch_parent(command);
    }
    // `rur-native engine ...`: the engine CLI every Node host spawns (engine/cli.rs)
    if let Some(code) = rur_native::engine::cli::dispatch() {
        std::process::exit(code);
    }
    // `rur-native render ...`: one `rur render` output directory (story_render.rs)
    match argv.get(1).map(String::as_str) {
        Some("render") => {
            rur_native::process::watch_parent("render");
            std::process::exit(rur_native::story_render::cli(&argv[2..]));
        }
        // `rur-native assets fetch <uri>... | account`: the asset cache and downloads, for the Node CLI (download.rs)
        Some("assets") => {
            rur_native::process::watch_parent("assets");
            std::process::exit(rur_native::download::cli(&argv[2..]));
        }
        // `rur-native play [<place>] ...`: a place played live in a window, or headless over a session (play/)
        Some("play") => std::process::exit(rur_native::play::cli(&argv[2..])),
        // `rur-native doctor [--json]`: what this install uses and is missing, with how to fix it (doctor.rs)
        Some("doctor") => std::process::exit(rur_native::doctor::cli(&argv[2..])),
        // `rur-native debug-report [<story>...]`: every story rendered on its own, written up to share (report.rs)
        Some("debug-report") => {
            rur_native::process::watch_parent("debug-report");
            std::process::exit(rur_native::report::cli(&argv[2..]));
        }
        // `rur-native rojo-mounts <file.project.json>`: the mounts a Rojo project gives a run (rojo.rs)
        Some("rojo-mounts") => {
            rur_native::process::watch_parent("rojo-mounts");
            std::process::exit(rur_native::rojo::mounts_cli(&argv[2..]));
        }
        // `rur-native sequence ...`: a story captured frame by frame (sequence.rs)
        Some("sequence") => {
            rur_native::process::watch_parent("sequence");
            std::process::exit(rur_native::story_render::sequence_cli(&argv[2..]));
        }
        // `rur-native sweep ...` / `diff ...`: every story rendered and reported on (sweep.rs), a source rendered at a git
        // ref and in the working tree and compared (diff.rs); `rur sweep` and `rur diff` forward to them
        Some("sweep") => {
            rur_native::process::watch_parent("sweep");
            std::process::exit(rur_native::sweep::cli(&argv[2..]));
        }
        Some("diff") => {
            rur_native::process::watch_parent("diff");
            std::process::exit(rur_native::diff::cli(&argv[2..]));
        }
        // `rur-native cost ...`: deterministic Roblox UI cost accounting and A/B diff (cost.rs); `rur cost` forwards here
        Some("cost") => {
            rur_native::process::watch_parent("cost");
            std::process::exit(rur_native::cost::cli(&argv[2..]));
        }
        // `rur-native git-ref ...`: a run's sources extracted at a git ref, for `rur render --git-ref` (gitref.rs)
        Some("git-ref") => {
            rur_native::process::watch_parent("git-ref");
            std::process::exit(rur_native::gitref::cli(&argv[2..]));
        }
        // `rur-native serve ...`: the render service cli/client.mjs starts (serve.rs)
        Some("serve") => std::process::exit(rur_native::serve::cli(&argv[2..])),
        // `rur-native record ...`: a harness run recorded as a 3D scene and a playback: the emulator's
        // recorder (`ree record`) with rur's engines (the GUI layer installed)
        Some("record") => {
            rur_native::process::watch_parent("record");
            let args = rur_native::engine::cli::with_rojo_project(&argv[2..]).and_then(|args| rur_native::paths::record_arguments(&args)).map_err(anyhow::Error::msg)?;
            std::process::exit(rur_native::engine::record::run::cli(&args, &rur_native::engine::host(), true));
        }
        // `rur-native profile diff <before> <after> | report <dir> | view <dir> [<dir2>] | render ...`: the emulator's
        // `ree profile` on the profiles render, sequence and record write (`--profile`); view and render are its profile
        // viewer (the terminal UI, and its screens as PNG, SVG or text). A play window's profiles (play/profile/):
        // `report <dir>` of one, `replay <dir>` and `compare <a> <b>`
        Some("profile") => std::process::exit(match argv.get(2).map(String::as_str) {
            Some("diff") => rur_native::profile_cli::diff(&argv[3..]),
            Some("report") if argv.get(3).is_some_and(|dir| rur_native::play::profile::is_play_profile(std::path::Path::new(dir))) => rur_native::play::profile::report_cli(&argv[3..]),
            Some("report") => rur_native::profile_cli::report(&argv[3..]),
            Some("replay") => {
                rur_native::process::watch_parent("profile replay");
                rur_native::play::profile::replay_cli(&argv[3..])
            }
            Some("compare") => rur_native::play::profile::compare_cli(&argv[3..]),
            Some("view" | "render") => ree_profile_view::main("rur profile", &argv[2..]),
            _ => {
                eprintln!(
                    "usage: rur-native profile diff <before dir> <after dir> [--out <dir>] [--top <n>] | report <profile dir>\n       rur-native profile view <dir> [<dir2>] | render <dir> [<dir2>] --view <name|all> --out <file|dir|->\n       a play window's profile: rur-native profile report <dir> | replay <dir> [--frames ...] [--time] [--exe <exe>] | compare <a> <b>"
                );
                2
            }
        }),
        _ => {}
    }
    let options = NativeOptions::parse().resolve()?;
    if options.headless {
        rur_native::process::watch_parent("headless");
        rur_native::headless::run(options)
    } else {
        rur_native::app::run(options)
    }
}
