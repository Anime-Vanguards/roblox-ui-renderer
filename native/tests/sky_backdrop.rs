//! The Sky backdrop (`--background sky`; the storybook's Device control, Backdrop: Sky): the storybook's preview in Play
//! with the Sky backdrop is the picture `r-interface render --mode play --background sky` draws, pixel for pixel. With
//! Roblox Studio's content on this machine both hold the sky; without it both keep the grey fill, and the render names
//! the sky in its manifest's images with why (missingImages).
//!
//! The storybook's window is opened off the screen through the app's test captures (src/app/capture.rs). It needs a
//! desktop session and a GPU; on Linux without a display the test says so and passes. CI doesn't run this target.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// How long a run may take (a cold engine and r-object start under a busy machine included)
const PATIENCE: Duration = Duration::from_secs(240);

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn fixtures() -> PathBuf {
    repo().join("native/tests/fixtures")
}

/// The options both runs share: the story, its project, the screen
fn shared(command: &mut Command) {
    command
        .current_dir(repo())
        .arg("--repo")
        .arg(repo())
        // (a project of its own: the checkout's default is the game beside it, which a scratch checkout doesn't have)
        .arg("--project")
        .arg(fixtures())
        .arg("--roots")
        .arg(fixtures())
        .arg("--story")
        .arg(fixtures().join("ReplicatedStorage/Backdrop.story.luau"))
        .args(["--offline", "--no-snapshots", "--viewport", "480x300", "--scale", "1"]);
}

/// Runs `command` to its end within PATIENCE (killed past it), its stderr in `log`
fn finish(mut command: Command, log: &Path, what: &str) {
    let mut child = command.stdout(Stdio::null()).stderr(std::fs::File::create(log).unwrap()).spawn().expect("r-interface starts");
    let deadline = Instant::now() + PATIENCE;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what} did not end within {PATIENCE:?}:\n{}", std::fs::read_to_string(log).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "{what} failed ({status}):\n{}", std::fs::read_to_string(log).unwrap_or_default());
}

fn pixels(path: &Path) -> image::RgbaImage {
    image::open(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())).to_rgba8()
}

#[test]
fn the_sky_preview_is_the_sky_render() {
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("no display: the storybook's window can't open here, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("r-interface-sky-backdrop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // The render
    let out = dir.join("render");
    let mut render = Command::new(env!("CARGO_BIN_EXE_r-interface"));
    render.arg("render");
    shared(&mut render);
    render.args(["--mode", "play", "--background", "sky", "--time", "0", "--dir"]).arg(&out);
    finish(render, &dir.join("render.txt"), "the render");
    let manifest: Value = serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
    let failed: Vec<&str> = manifest["images"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(uri, entry)| uri.starts_with("r-interface-sky://") && entry["error"].is_string())
        .filter_map(|(_, entry)| entry["error"].as_str())
        .collect();
    let scene: Value = serde_json::from_slice(&std::fs::read(out.join("scene.json")).unwrap()).unwrap();
    assert_eq!(scene["sky"]["version"], 1, "the scene carries the sky it was drawn with");

    // The preview: Play and Sky in the Device control, then the preview's pixels once the story (and its sky) settled
    let preview = dir.join("preview.png");
    let script = json!([
        { "t": 0.0, "device": { "mode": "play", "backdrop": "sky" } },
        { "t": 0.1, "settle": true },
        { "t": 0.2, "png": preview.to_string_lossy() },
    ]);
    let script_file = dir.join("script.json");
    std::fs::write(&script_file, serde_json::to_vec(&script).unwrap()).unwrap();
    let mut storybook = Command::new(env!("CARGO_BIN_EXE_r-interface"));
    shared(&mut storybook);
    storybook
        .arg("--out")
        .arg(dir.join("out"))
        .env("R_INTERFACE_TEST_UI", &script_file)
        .env("R_INTERFACE_TEST_WINDOW", "900x640@1")
        .env("R_INTERFACE_NO_ACTIVATE", "1");
    finish(storybook, &dir.join("storybook.txt"), "the storybook");

    let (drawn, shown) = (pixels(&out.join("render.png")), pixels(&preview));
    assert_eq!(drawn.dimensions(), (480, 300));
    assert_eq!(drawn.dimensions(), shown.dimensions());
    let differing = drawn.pixels().zip(shown.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "the preview differs from the render in {differing} pixels ({})", dir.display());
    // Above the bar's half-transparent fill and beside the card: the sky, else the grey fill
    let corner = drawn.get_pixel(4, 296).0;
    if failed.is_empty() {
        assert_ne!(corner, [46, 46, 46, 255], "the sky was drawn: {corner:?}");
        assert!(corner[2] > corner[0], "a day sky is blue: {corner:?}");
    } else {
        eprintln!("no sky here ({}): both keep the grey fill", failed.join("; "));
        assert_eq!(corner, [46, 46, 46, 255]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
