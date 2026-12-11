//! What the tests that compare r-interface with a Roblox client's recorded answers found, for the parity page
//! (tools/parity-page/README.md). Each such test calls [`record`] with every case it compared and the ones that
//! differ, known differences included, before it asserts. When `R_INTERFACE_PARITY_RECORDS` names a folder (CI sets it), the
//! record is written there as `<id>.json`; otherwise nothing is written. A test that skips its cases (no Studio fonts)
//! records nothing, so the page never counts a skipped case as a match.

/// A case that differs from the client: what it is, and the repository file that holds it (its fixture or capture).
pub(crate) struct Miss {
    pub name: String,
    pub path: String,
}

impl Miss {
    pub(crate) fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        Miss { name: name.into(), path: path.into() }
    }
}

/// Records `total` cases of the group `id` (tools/parity-page/collect.mjs says what each group is), of which `misses`
/// differ from the client.
pub(crate) fn record(id: &str, total: usize, misses: &[Miss]) {
    let Some(dir) = std::env::var_os("R_INTERFACE_PARITY_RECORDS") else { return };
    assert!(misses.len() <= total, "{id}: {} misses of {total} cases", misses.len());
    let failing: Vec<serde_json::Value> = misses.iter().map(|m| serde_json::json!({ "name": m.name, "path": m.path })).collect();
    let body = serde_json::json!({ "id": id, "total": total, "match": total - misses.len(), "failing": failing });
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("parity records folder");
    std::fs::write(dir.join(format!("{id}.json")), serde_json::to_string_pretty(&body).expect("record")).expect("parity record");
}

/// The fixture file of a fixture name as the capture files key them (`layout-f32-lists`, `name@1x`)
pub(crate) fn fixture(name: &str) -> String {
    format!("fixtures/{}.luau", name.split('@').next().unwrap_or(name))
}
