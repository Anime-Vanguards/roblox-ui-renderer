//! A batch job's `R_INTERFACE_*` variables, held for the thread that runs the job.
//!
//! `r-interface engine-batch` gives every job the `R_INTERFACE_*` environment a process of its own would have
//! (cli.rs [`batch`](super::cli::batch)). One job at a time, a checkout build does that by changing the
//! process environment between jobs. Jobs that run side by side on threads (`engine-batch --threads N`)
//! cannot share one environment, and a release build never changes its environment once threads exist
//! (the `paths` module comment). So a threaded job's variables live here: [`enter`] installs them for
//! the job's thread, and [`var`] / [`var_os`] read them.
//!
//! Three kinds of `R_INTERFACE_*` variable, for a job that runs on a thread:
//!
//! - **Job-scoped** ([`JOB_SCOPED`]): read through [`var`] when the job's engine is made or its story
//!   runs. The job's value is the only one that counts: a variable the job does not name is unset for
//!   it, whatever the process has.
//! - **Given another way** ([`GIVEN`]): the pinned engine reads these from the process environment, and
//!   each has an exact equivalent this crate applies itself when the process has no such variable
//!   ([`recorded_clock`], [`player_layer`], cli.rs `prepare`).
//! - **The process's** (every other name): the pinned engine, a helper process or a library reads them
//!   from the process environment at a moment this crate does not control (the wall clock's start, the
//!   state directory). A threaded job runs here only when the process has exactly the job's value for
//!   each of them ([`JobEnv::unmet`]); the caller starts a runner with those variables for the others.
//!   The engine reads `R_INTERFACE_EPOCH` so today (its scheduler keeps whether the start is pinned to itself);
//!   an environment hook in the engine would let it move to the first kind.
//!
//! With no job installed (a one-shot `engine` run, the render service, the app, a serial batch),
//! [`var`] is `std::env::var`.

use std::{cell::RefCell, collections::BTreeMap, ffi::OsString, sync::Arc};

use serde_json::{Value as Json, json};

/// Read through [`var`] by this crate, on the job's thread, when the job's engine is made or runs.
pub const JOB_SCOPED: &[&str] = &["R_INTERFACE_FONT_ROOT", "R_INTERFACE_LAYOUT_STATS", "R_INTERFACE_ORDER", "R_INTERFACE_ROBLOX_CONTENT", "R_INTERFACE_TEXT_SUBPIXEL", "R_INTERFACE_VIEWPORT_QUALITY"];

/// Read by the pinned engine from the process environment, and applied by this crate for a threaded job
/// whose process has no such variable: the recorded Studio clock after the engine is made
/// ([`recorded_clock`]), the player as the client profile's layer the engine makes of it
/// ([`player_layer`]), the other two as the options they stand in for (cli.rs `prepare`).
pub const GIVEN: &[&str] = &["R_INTERFACE_CLOCK", "R_INTERFACE_PLAYER", "R_INTERFACE_PLAYER_DISPLAY", "R_INTERFACE_PLAYER_ID", "R_INTERFACE_ROTATION_CLIPPING", "R_INTERFACE_VERBOSE"];

/// The player's variables and the client profile field each writes, in the engine's order (its
/// `launch::PROFILE_VARIABLES`; the place id, camera and device of that list stay the process's)
const PLAYER: [(&str, &str); 3] = [("R_INTERFACE_PLAYER", "identity.name"), ("R_INTERFACE_PLAYER_ID", "identity.userId"), ("R_INTERFACE_PLAYER_DISPLAY", "identity.displayName")];

/// The `R_INTERFACE_*` variables of one batch job: every one it names, and nothing else.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct JobEnv {
    variables: BTreeMap<String, String>,
}

impl JobEnv {
    /// The `R_INTERFACE_*` entries of a job's `env` object; other names are ignored, as [`batch`](super::cli::batch) says.
    pub fn from_job(env: Option<&serde_json::Map<String, serde_json::Value>>) -> JobEnv {
        let variables = env
            .into_iter()
            .flatten()
            .filter(|(name, _)| name.starts_with("R_INTERFACE_"))
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
            .collect();
        JobEnv { variables }
    }

    /// A render service request's `R_INTERFACE_*` environment: every non-engine `R_INTERFACE_*` variable from the
    /// service's own process (such as `R_INTERFACE_STATE_DIR`) plus the request's `ENGINE_ENV` values.
    pub fn for_service_request(request: &BTreeMap<String, String>, engine_env: &[&str]) -> JobEnv {
        let mut variables: BTreeMap<String, String> = std::env::vars()
            .filter(|(name, value)| name.starts_with("R_INTERFACE_") && !value.is_empty() && !engine_env.contains(&name.as_str()))
            .collect();
        for (name, value) in request {
            if name.starts_with("R_INTERFACE_") && !value.is_empty() {
                variables.insert(name.clone(), value.clone());
            }
        }
        JobEnv { variables }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.variables.get(name).map(String::as_str)
    }

    /// The names of the variables this job cannot have on a thread of this process: every `R_INTERFACE_*`
    /// variable that is neither job-scoped nor given another way must be the process's own, and one
    /// given another way must be the process's or absent from it. Empty when the job can run here.
    pub fn unmet(&self) -> Vec<String> {
        self.unmet_with(&|name| std::env::var(name).ok(), &process_names())
    }

    /// [`unmet`](Self::unmet) with `variables` in place of the process environment: a release build's
    /// runner as it was started (paths.rs). Startup adds the state directory and repo it chose to the
    /// environment, and a job need not repeat them, as in a serial batch.
    pub fn unmet_among(&self, variables: &crate::paths::RInterfaceVariables) -> Vec<String> {
        let names: Vec<String> = variables.keys().filter_map(|name| name.to_str().map(str::to_string)).collect();
        self.unmet_with(&|name| variables.get(std::ffi::OsStr::new(name)).and_then(|value| value.to_str().map(str::to_string)), &names)
    }

    fn unmet_with(&self, process: &dyn Fn(&str) -> Option<String>, process_names: &[String]) -> Vec<String> {
        let mut unmet = Vec::new();
        for name in self.variables.keys().chain(process_names.iter().filter(|name| !self.variables.contains_key(*name))) {
            if JOB_SCOPED.contains(&name.as_str()) {
                continue;
            }
            let (job, here) = (self.get(name), process(name));
            let given = GIVEN.contains(&name.as_str()) && here.is_none();
            if !given && job != here.as_deref() {
                unmet.push(name.clone());
            }
        }
        // A player the engine would refuse (a user id that is no whole number) is the process's to
        // report, in the engine's words: such a job goes to a runner started with the variables
        let given = |name: &str| self.get(name).filter(|_| process(name).is_none()).map(str::to_string);
        if profile_layer(&given).is_some_and(|layer| super::client_profile::Layers::default().add(layer, "").is_err()) {
            let refused: Vec<String> = PLAYER.iter().filter(|(name, _)| given(name).is_some() && !unmet.iter().any(|other| other == name)).map(|(name, _)| name.to_string()).collect();
            unmet.extend(refused);
        }
        unmet.sort();
        unmet
    }
}

/// The client profile layer the engine makes of the player's variables (its `launch::client_profile`,
/// step for step: an empty variable is unset, a user id that is no number is left out, each value
/// goes to its field by merge patch), from `variable`; None when it names none.
fn profile_layer(variable: &dyn Fn(&str) -> Option<String>) -> Option<Json> {
    let mut layer = Json::Object(Default::default());
    let mut named = false;
    for (name, path) in PLAYER {
        let Some(value) = variable(name).filter(|value| !value.is_empty()) else { continue };
        let value = match name {
            "R_INTERFACE_PLAYER_ID" => match value.trim().parse::<f64>() {
                Ok(number) => json!(number),
                Err(_) => continue,
            },
            _ => json!(value),
        };
        let patch = path.rsplit('.').fold(value, |inner, key| json!({ key: inner }));
        super::client_profile::merge_patch(&mut layer, &patch);
        named = true;
    }
    named.then_some(layer)
}

/// The names of this process's `R_INTERFACE_*` variables.
fn process_names() -> Vec<String> {
    std::env::vars_os().filter_map(|(name, _)| name.into_string().ok()).filter(|name| name.starts_with("R_INTERFACE_")).collect()
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<JobEnv>>> = const { RefCell::new(None) };
}

/// Restores the thread's earlier job environment when dropped.
pub struct Scope(Option<Arc<JobEnv>>);

impl Drop for Scope {
    fn drop(&mut self) {
        let earlier = self.0.take();
        CURRENT.with(|current| *current.borrow_mut() = earlier);
    }
}

/// Installs `env` as this thread's job environment until the returned scope is dropped.
pub fn enter(env: Arc<JobEnv>) -> Scope {
    // (the text module reads its variables through here from now on: it is also built without this one)
    let _ = super::text::VARIABLE.set(var);
    Scope(CURRENT.with(|current| current.borrow_mut().replace(env)))
}

/// Whole-pixel text (`R_INTERFACE_TEXT_SUBPIXEL=off`) for this thread's engines until dropped, the process's other
/// variables as they are: for tests against client data measured with Roblox's text flag off (2026-11-12 to 2026-12-02,
/// docs/text.md "Text modes").
#[cfg(test)]
pub fn whole_pixel_text() -> Scope {
    let off = BTreeMap::from([("R_INTERFACE_TEXT_SUBPIXEL".to_string(), "off".to_string())]);
    enter(Arc::new(JobEnv::for_service_request(&off, &[])))
}

/// This thread's job environment, if a threaded batch job runs on it.
pub fn current() -> Option<Arc<JobEnv>> {
    CURRENT.with(|current| current.borrow().clone())
}

/// The variable `name` as the run on this thread has it: a threaded job's own `R_INTERFACE_*` value (unset when
/// the job does not name it), else the process's.
pub fn var(name: &str) -> Option<String> {
    match current() {
        Some(job) if name.starts_with("R_INTERFACE_") => job.get(name).map(str::to_string),
        _ => std::env::var(name).ok(),
    }
}

/// [`var`] as an `OsString`, for a path.
pub fn var_os(name: &str) -> Option<OsString> {
    match current() {
        Some(job) if name.starts_with("R_INTERFACE_") => job.get(name).map(OsString::from),
        _ => std::env::var_os(name),
    }
}

/// A variable of [`GIVEN`] that this crate must apply itself: the threaded job's value when the process
/// has none (the engine reads the process's own otherwise, and [`JobEnv::unmet`] made sure it is the
/// job's). None outside a threaded job.
pub fn given(name: &str) -> Option<String> {
    debug_assert!(GIVEN.contains(&name));
    let job = current()?;
    if std::env::var_os(name).is_some() {
        return None;
    }
    job.get(name).map(str::to_string)
}

/// `R_INTERFACE_PLAYER`, `R_INTERFACE_PLAYER_ID` and `R_INTERFACE_PLAYER_DISPLAY` for a threaded job whose process has none
/// of them: the client profile layer the engine would make of the process's variables
/// ([`profile_layer`]), as the inline JSON of a `--client-profile` to put before the job's own, where
/// it lies as the variables' layer does: over `R_ENGINE_CLIENT_PROFILE`, under every layer and flag of the
/// command line. `named_by_flag`: the command line has `--player`, which sets the name over any layer
/// and which the engine lets disagree with a variable but not with a `--client-profile`, so the layer
/// leaves the name to it. Two things the engine tells apart remain for the caller (cli.rs `prepare`):
/// a variable is no source of the profile and does not make the command line name the player.
pub fn player_layer(named_by_flag: bool) -> Option<String> {
    let job = current()?;
    let variable = |name: &str| {
        if std::env::var_os(name).is_some() || (named_by_flag && name == "R_INTERFACE_PLAYER") {
            return None;
        }
        job.get(name).map(str::to_string)
    };
    profile_layer(&variable).map(|layer| layer.to_string())
}

/// `R_INTERFACE_CLOCK` for a threaded job: the recorded Studio clock the engine's scheduler would have read
/// from the process environment as the last step of its construction, applied to the scheduler of the
/// engine just made, the same way (the emulator's `Scheduler::new`: the file decoded as Lune decodes
/// JSON, `use_recorded_clock`, no reseed pending; a file that cannot be read is reported and the ideal
/// clock stays). Nothing reads the scheduler between its construction and here.
pub fn recorded_clock(engine: &super::Engine) {
    let Some(path) = given("R_INTERFACE_CLOCK").filter(|path| !path.is_empty()) else { return };
    match std::fs::read_to_string(&path).map_err(|error| error.to_string()).and_then(|text| super::lune_json::decode(&text)) {
        Ok(clock) => {
            let mut state = engine.state.borrow_mut();
            state.sched.use_recorded_clock(Some(&clock));
            state.sched.reseed_pending = false;
        }
        Err(error) => eprintln!("r-interface: R_INTERFACE_CLOCK {path}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(pairs: &[(&str, &str)]) -> JobEnv {
        JobEnv { variables: pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect() }
    }

    fn unmet(job: &JobEnv, process: &[(&str, &str)]) -> Vec<String> {
        let names: Vec<String> = process.iter().map(|(name, _)| name.to_string()).collect();
        let lookup = |name: &str| process.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string());
        job.unmet_with(&lookup, &names)
    }

    #[test]
    fn only_r_interface_string_variables_are_a_jobs() {
        let env = serde_json::json!({ "R_INTERFACE_ORDER": "a.json", "PATH": "x", "R_INTERFACE_NUMBER": 3, "R_INTERFACE_EPOCH": "1" });
        let job = JobEnv::from_job(env.as_object());
        assert_eq!(job.get("R_INTERFACE_ORDER"), Some("a.json"));
        assert_eq!(job.get("R_INTERFACE_EPOCH"), Some("1"));
        assert_eq!(job.get("PATH"), None);
        assert_eq!(job.get("R_INTERFACE_NUMBER"), None);
    }

    #[test]
    fn job_scoped_variables_never_need_the_process() {
        let job = job(&[("R_INTERFACE_FONT_ROOT", "fonts"), ("R_INTERFACE_TEXT_SUBPIXEL", "on"), ("R_INTERFACE_ORDER", "order.json")]);
        assert!(unmet(&job, &[]).is_empty());
        // (nor does a value the process has and the job lacks or names otherwise)
        assert!(unmet(&job, &[("R_INTERFACE_FONT_ROOT", "other"), ("R_INTERFACE_ROBLOX_CONTENT", "content")]).is_empty());
    }

    #[test]
    fn the_engines_variables_must_be_the_processs() {
        let job = job(&[("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_PLACE_ID", "7")]);
        assert_eq!(unmet(&job, &[]), ["R_INTERFACE_EPOCH", "R_INTERFACE_PLACE_ID"]);
        assert_eq!(unmet(&job, &[("R_INTERFACE_EPOCH", "1790460000")]), ["R_INTERFACE_PLACE_ID"]);
        assert_eq!(unmet(&job, &[("R_INTERFACE_EPOCH", "5"), ("R_INTERFACE_PLACE_ID", "7")]), ["R_INTERFACE_EPOCH"]);
        assert!(unmet(&job, &[("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_PLACE_ID", "7")]).is_empty());
        // A variable the process has and the job does not would reach the job's engine
        assert_eq!(unmet(&job, &[("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_PLACE_ID", "7"), ("R_INTERFACE_CAMERA", "800x600")]), ["R_INTERFACE_CAMERA"]);
    }

    /// The player's variables are the job's when the process has none, the process's otherwise
    #[test]
    fn a_jobs_player_needs_no_variable_of_the_process() {
        let named = job(&[("R_INTERFACE_PLAYER", "Someone"), ("R_INTERFACE_PLAYER_ID", "12"), ("R_INTERFACE_PLAYER_DISPLAY", "Some One")]);
        assert!(unmet(&named, &[]).is_empty());
        assert!(unmet(&named, &[("R_INTERFACE_PLAYER", "Someone")]).is_empty());
        assert_eq!(unmet(&named, &[("R_INTERFACE_PLAYER", "Other")]), ["R_INTERFACE_PLAYER"]);
        assert_eq!(unmet(&JobEnv::default(), &[("R_INTERFACE_PLAYER_ID", "12")]), ["R_INTERFACE_PLAYER_ID"]);
        // A user id the engine refuses is for a process to report
        let refused = job(&[("R_INTERFACE_PLAYER", "Someone"), ("R_INTERFACE_PLAYER_ID", "1.5")]);
        assert_eq!(unmet(&refused, &[]), ["R_INTERFACE_PLAYER", "R_INTERFACE_PLAYER_ID"]);
        assert!(unmet(&refused, &[("R_INTERFACE_PLAYER", "Someone"), ("R_INTERFACE_PLAYER_ID", "1.5")]).is_empty());
    }

    /// The layer is the one the engine makes of the variables: an empty one is unset, an id that is no
    /// number is left out, a number is a number however it is spelled
    #[test]
    fn the_players_layer_is_the_engines_layer_of_the_variables() {
        let layer = |pairs: &[(&str, &str)]| {
            let lookup = |name: &str| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string());
            profile_layer(&lookup)
        };
        assert_eq!(layer(&[]), None);
        assert_eq!(layer(&[("R_INTERFACE_PLAYER", ""), ("R_INTERFACE_PLAYER_ID", "soon")]), None);
        assert_eq!(
            layer(&[("R_INTERFACE_PLAYER", "Someone"), ("R_INTERFACE_PLAYER_ID", " 12 "), ("R_INTERFACE_PLAYER_DISPLAY", "Some; {One}")]),
            Some(json!({"identity": {"name": "Someone", "userId": 12.0, "displayName": "Some; {One}"}}))
        );
        assert_eq!(layer(&[("R_INTERFACE_PLAYER_ID", "nan")]), Some(json!({"identity": {}})));
        // As the inline JSON of a --client-profile it reads back as the same layer, whatever the name holds
        let written = layer(&[("R_INTERFACE_PLAYER", "a;b\"{c}"), ("R_INTERFACE_PLAYER_ID", "9007199254740993")]).unwrap();
        let read = crate::engine::client_profile::read_spec(&written.to_string()).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].0, written);
    }

    #[test]
    fn a_given_variable_is_the_processs_or_absent_from_it() {
        let job = job(&[("R_INTERFACE_CLOCK", "clock.json")]);
        assert!(unmet(&job, &[]).is_empty());
        assert!(unmet(&job, &[("R_INTERFACE_CLOCK", "clock.json")]).is_empty());
        assert_eq!(unmet(&job, &[("R_INTERFACE_CLOCK", "other.json")]), ["R_INTERFACE_CLOCK"]);
        // The process's clock would be read by a job that names none
        assert_eq!(unmet(&JobEnv::default(), &[("R_INTERFACE_CLOCK", "other.json")]), ["R_INTERFACE_CLOCK"]);
    }

    /// A release build's runner as it started: a job names those variables and its own job-scoped ones
    #[test]
    fn a_job_may_name_the_variables_its_runner_started_with() {
        let started: crate::paths::RInterfaceVariables = [("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_ROBLOX_CONTENT", "content")].iter().map(|(name, value)| (OsString::from(name), OsString::from(value))).collect();
        let named = job(&[("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_FONT_ROOT", "fonts"), ("R_INTERFACE_CLOCK", "clock.json")]);
        assert!(named.unmet_among(&started).is_empty());
        assert_eq!(job(&[("R_INTERFACE_EPOCH", "5")]).unmet_among(&started), ["R_INTERFACE_EPOCH"]);
        assert_eq!(job(&[("R_INTERFACE_EPOCH", "1790460000"), ("R_INTERFACE_STATE_DIR", "state")]).unmet_among(&started), ["R_INTERFACE_STATE_DIR"]);
        assert_eq!(JobEnv::default().unmet_among(&started), ["R_INTERFACE_EPOCH"]);
    }

    #[test]
    fn a_threads_job_answers_for_every_r_interface_variable() {
        // (a name no process sets)
        let name = "R_INTERFACE_ENV_TEST_UNSET_VARIABLE";
        assert_eq!(var(name), None);
        {
            let _scope = enter(Arc::new(job(&[(name, "here"), ("R_INTERFACE_ORDER", "o.json")])));
            assert_eq!(var(name).as_deref(), Some("here"));
            assert_eq!(var_os("R_INTERFACE_ORDER"), Some(OsString::from("o.json")));
            // unset for the job, whatever the process has
            assert_eq!(var("R_INTERFACE_FONT_ROOT"), None);
            // other variables are the process's
            assert_eq!(var("PATH"), std::env::var("PATH").ok());
            let inner = enter(Arc::new(JobEnv::default()));
            assert_eq!(var(name), None);
            drop(inner);
            assert_eq!(var(name).as_deref(), Some("here"));
        }
        assert_eq!(var(name), None);
        assert!(current().is_none());
    }
}
