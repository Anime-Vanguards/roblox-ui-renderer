//! Several players' screens in one loopback run (roster.rs): a `--client-profile` roster's clients, each with its own GUI,
//! input and viewport, driven by one `--actions` timeline, and the screen `--render-client` picks.

use serde_json::Value as Json;

use crate::engine::cli::{Args, SceneOutput, own_fonts, parse, run_once, run_once_with_fonts};

/// Every client builds a `Pad` with a `Go` button in its bottom-right corner (so it sits elsewhere on each viewport); a press
/// and its release print on that client, and an activation tells the server, which prints who pressed. The client of user 93
/// fails late when the context asks it to.
const HARNESS: &str = r##"
local Players = game:GetService("Players")
local Storage = game:GetService("ReplicatedStorage")
return {
	Server = function(Context)
		print("server up")
		local Pressed = Instance.new("RemoteEvent")
		Pressed.Name = "Pressed"
		Pressed.Parent = Storage
		Pressed.OnServerEvent:Connect(function(Player, What)
			print("server heard", Player.UserId, What)
		end)
	end,
	Client = function(Context)
		local Me = Players.LocalPlayer
		local Gui = Instance.new("ScreenGui")
		Gui.Name = "Pad"
		Gui.IgnoreGuiInset = true
		local Go = Instance.new("TextButton")
		Go.Name = "Go"
		Go.AnchorPoint = Vector2.new(1, 1)
		Go.Position = UDim2.fromScale(1, 1)
		Go.Size = UDim2.fromOffset(100, 50)
		Go.Text = "Go " .. Me.UserId
		Go.Parent = Gui
		Gui.Parent = Me:WaitForChild("PlayerGui")
		Go.MouseButton1Down:Connect(function()
			print("down", Me.UserId)
		end)
		Go.MouseButton1Up:Connect(function()
			print("up", Me.UserId)
		end)
		Go.Activated:Connect(function()
			Storage:WaitForChild("Pressed"):FireServer("Go")
		end)
		print("ready", Me.UserId, Gui.AbsoluteSize.X)
		task.wait(0.3)
		if Me.UserId == 93 and Storage:FindFirstChild("FailLate") then
			error("late on 93")
		end
	end,
}
"##;

/// The story on the first client: a label
const FIXTURE: &str = "return function(Target)\n\tlocal Label = Instance.new(\"TextLabel\")\n\tLabel.Name = \"Story\"\n\tLabel.Size = UDim2.fromOffset(200, 40)\n\tLabel.Text = \"story\"\n\tLabel.Parent = Target\nend\n";

const ROSTER: &str = r#"[{"identity":{"userId":41},"device":{"viewport":[800,600]}},{"identity":{"userId":93},"device":{"viewport":[400,300]}}]"#;

struct Setup {
    directory: std::path::PathBuf,
    fonts: crate::engine::text::FontPaths,
    harness: String,
    fixture: String,
    root: String,
    repo: String,
}

fn setup(name: &str) -> Setup {
    let directory = std::env::temp_dir().join(format!("rur-roster-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let root = directory.join("root");
    std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
    let (harness, fixture) = (directory.join("harness.luau"), directory.join("story.luau"));
    std::fs::write(&harness, HARNESS).unwrap();
    std::fs::write(&fixture, FIXTURE).unwrap();
    let repo = crate::engine::default_repo();
    let fonts = own_fonts(&directory, &repo);
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    Setup { fonts, harness: text(&harness), fixture: text(&fixture), root: text(&root), repo: text(&repo), directory }
}

impl Setup {
    fn args(&self, extra: &[&str]) -> Args {
        let mut list: Vec<String> = [
            "--repo", &self.repo, "--roots", &self.root, "--fixture", &self.fixture, "--no-snapshots", "--mode", "play", "--run-context", "loopback",
            "--server-harness", &self.harness, "--time", "0.6", "--all-layers", "1",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        list.extend(extra.iter().map(|arg| arg.to_string()));
        parse(&list).unwrap()
    }

    fn run(&self, extra: &[&str]) -> SceneOutput {
        run_once_with_fonts(&self.args(extra), &self.fonts).unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A scene's output lines as `side[userId] kind: message @time`
fn lines(output: &SceneOutput) -> Vec<String> {
    output.scene["diagnostics"]["output"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|line| {
            let user = line["userId"].as_i64().map_or(String::new(), |id| format!("[{id}]"));
            format!("{}{user} {}: {} @{}", line["side"].as_str().unwrap_or("-"), line["kind"].as_str().unwrap_or("?"), line["message"].as_str().unwrap_or(""), line["time"])
        })
        .collect()
}

/// The position of the first line that starts with `wanted`
fn at(lines: &[String], wanted: &str) -> usize {
    lines.iter().position(|line| line.starts_with(wanted)).unwrap_or_else(|| panic!("no line {wanted:?} in {lines:#?}"))
}

/// A scene without its wall-clock timings
fn timeless(scene: &Json) -> Json {
    let mut scene = scene.clone();
    if let Some(diagnostics) = scene.get_mut("diagnostics").and_then(Json::as_object_mut) {
        diagnostics.remove("timings");
    }
    scene
}

/// The same path on two viewports: a click names `Pad.Go`, and each client's finds its own button (bottom right of an 800x600
/// and of a 400x300 screen); untagged actions go to the first client. Each client's lines carry its user id, the server's its
/// side, all in the order written.
#[test]
fn a_click_finds_the_node_in_its_own_clients_layout() {
    let setup = setup("paths");
    let actions = r#"[{"t":0.1,"type":"click","node":"Pad.Go"},{"t":0.2,"type":"click","client":93,"node":"Pad.Go"}]"#;
    let output = setup.run(&["--client-profile", ROSTER, "--actions", actions]);
    let lines = lines(&output);
    assert_eq!(output.status, "ok", "{lines:#?}");
    assert!(at(&lines, "client[93] print: ready 93 400") < at(&lines, "client[41] print: ready 41 800"), "the others' Client first: {lines:#?}");
    assert!(at(&lines, "client[41] print: down 41") < at(&lines, "client[93] print: down 93"), "{lines:#?}");
    assert!(at(&lines, "client[93] print: down 93") < at(&lines, "client[93] print: up 93"), "{lines:#?}");
    at(&lines, "server print: server heard 41 Go");
    at(&lines, "server print: server heard 93 Go");
    // (the first client's view: its own viewport)
    assert_eq!(output.scene["viewport"]["width"].as_f64(), Some(800.0), "{}", output.scene["viewport"]);
    let _ = setup;
}

/// A press held on one client goes on while another client clicks: each client has input of its own. Actions at the same
/// moment go in list order.
#[test]
fn a_held_press_lasts_through_another_clients_click() {
    let setup = setup("held");
    let actions = r#"[
        {"t":0.1,"type":"click","node":"Pad.Go","hold":0.3},
        {"t":0.2,"type":"click","client":93,"node":"Pad.Go"},
        {"t":0.2,"type":"key","client":41,"key":"A"}
    ]"#;
    let output = setup.run(&["--client-profile", ROSTER, "--actions", actions]);
    let lines = lines(&output);
    assert_eq!(output.status, "ok", "{lines:#?}");
    let (down_a, down_b, up_b, up_a) = (at(&lines, "client[41] print: down 41"), at(&lines, "client[93] print: down 93"), at(&lines, "client[93] print: up 93"), at(&lines, "client[41] print: up 41"));
    assert!(down_a < down_b && down_b < up_b && up_b < up_a, "41's press holds across 93's click: {lines:#?}");
    let time: f64 = lines[up_a].rsplit('@').next().unwrap().parse().unwrap();
    assert!((time - 0.4).abs() < 0.02, "41's release at its hold's end: {}", lines[up_a]);
    let _ = setup;
}

/// A harness entry that fails after a yield on another client (a late assertion on B's screen) fails the run, its error line
/// on that client's side
#[test]
fn a_late_failure_on_another_client_fails_the_run() {
    let setup = setup("late");
    std::fs::write(std::path::Path::new(&setup.root).join("ReplicatedStorage").join("FailLate.luau"), "return true").unwrap();
    let output = setup.run(&["--client-profile", ROSTER]);
    let lines = lines(&output);
    assert_eq!(output.status, "error", "{lines:#?}");
    assert!(output.scene["failure"].as_str().is_some_and(|failure| failure.contains("late on 93")), "{}", output.scene["failure"]);
    assert!(lines[at(&lines, "client[93] error: ")].contains("late on 93"), "{lines:#?}");
}

/// `--render-client` picks whose screen the scene shows: each view is the same run after run, and another client's is its own
/// (its viewport, its Pad), with the session's output all the same
#[test]
fn each_clients_view_is_repeatable() {
    let setup = setup("views");
    let view = |id: &str| setup.run(&["--client-profile", ROSTER, "--render-client", id]);
    let (first, again) = (view("41"), view("41"));
    assert_eq!(timeless(&first.scene), timeless(&again.scene), "the first client's view twice");
    let (other, other_again) = (view("93"), view("93"));
    assert_eq!(timeless(&other.scene), timeless(&other_again.scene), "the other client's view twice");
    assert_eq!(other.scene["viewport"]["width"].as_f64(), Some(400.0), "{}", other.scene["viewport"]);
    let paths: Vec<&str> = other.scene["nodes"].as_array().into_iter().flatten().filter_map(|node| node["path"].as_str()).collect();
    assert!(paths.iter().any(|path| path.ends_with("Pad.Go")), "{paths:?}");
    assert!(!paths.iter().any(|path| path.ends_with("Story")), "the story is the first client's: {paths:?}");
    assert_eq!(first.scene["diagnostics"]["output"], other.scene["diagnostics"]["output"], "one session's output either way");
    let default = setup.run(&["--client-profile", ROSTER]);
    assert_eq!(timeless(&first.scene), timeless(&default.scene), "the first client by default");
}

/// A client id the run has not is refused before anything runs, naming the option or action, the id and the run's clients;
/// both selectors need a loopback run
#[test]
fn unknown_clients_are_refused_before_the_run() {
    let setup = setup("unknown");
    let refused = |extra: &[&str]| run_once(&setup.args(extra)).map(|_| ()).unwrap_err();
    let error = refused(&["--client-profile", ROSTER, "--render-client", "5"]);
    assert_eq!(error, "--render-client: no client of the run is user 5 (its clients: 41, 93)");
    let error = refused(&["--client-profile", ROSTER, "--actions", r#"[{"type":"key","key":"A"},{"type":"click","client":5,"node":"Pad.Go"}]"#]);
    assert_eq!(error, "--actions[1] (click) client: no client of the run is user 5 (its clients: 41, 93)");
    let error = refused(&["--actions", r#"[{"type":"key","key":"A","client":1.5}]"#]);
    assert!(error.contains("--actions[0] (key): `client` must be a user id"), "{error}");
    // (without a roster the run's one client is user 1)
    let error = refused(&["--render-client", "2"]);
    assert_eq!(error, "--render-client: no client of the run is user 2 (its clients: 1)");
    let mut edit = setup.args(&["--render-client", "1"]);
    edit.run_context = None;
    assert!(run_once(&edit).map(|_| ()).unwrap_err().contains("--render-client picks a client of a loopback run"));
    let mut edit = setup.args(&["--actions", r#"[{"type":"key","key":"A","client":1}]"#]);
    edit.run_context = None;
    assert!(run_once(&edit).map(|_| ()).unwrap_err().contains("`client` picks a client of a loopback run"));
}

/// A run of one client stays as it was, a roster of one included: the same scene (but its wall-clock timings), no `side` or
/// `userId` in its output, and a selector naming that client changes nothing
#[test]
fn a_roster_of_one_runs_as_one_client_does() {
    let setup = setup("one");
    let actions = r#"[{"t":0.1,"type":"click","node":"Story"}]"#;
    let alone = setup.run(&["--actions", actions]);
    let roster = setup.run(&["--actions", actions, "--client-profile", "[{}]"]);
    let named = setup.run(&["--actions", r#"[{"t":0.1,"type":"click","client":1,"node":"Story"}]"#, "--client-profile", r#"[{"identity":{"userId":1}}]"#, "--render-client", "1"]);
    assert_eq!(timeless(&alone.scene), timeless(&roster.scene));
    assert_eq!(timeless(&alone.scene), timeless(&named.scene));
    let output = alone.scene["diagnostics"]["output"].as_array().unwrap();
    assert!(!output.is_empty() && output.iter().all(|line| line.get("side").is_none() && line.get("userId").is_none()), "{output:?}");
}
