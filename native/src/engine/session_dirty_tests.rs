//! A session's dirty filter (session.rs `DirtyRule`): a change strictly inside the 3D world or a ScreenGui the screen does
//! not draw leaves the screen GUI's scene clean, and what the export reads of the world (a ViewportFrame's camera) still
//! marks it. The filtered session must send the same scene, frame after frame, as one that builds after every change.

use mlua::prelude::*;

use super::session::{DirtyRule, Session};
use super::story;

/// A story whose world moves every frame while its GUI changes now and then: a label's text, a hidden frame's spinning
/// image, a ViewportFrame whose camera lives in Workspace and moves, and instances moved between the world and the GUI;
/// beside it a disabled ScreenGui's image spins every frame, then the ScreenGui is enabled and disabled again, and a
/// hidden frame that sizes itself to its label's text sees the text change; Lighting changes every frame, and a frame
/// outside the DataModel changes until it is parented into the GUI.
const STORY: &str = r#"
return function(Target)
    local Frame = Instance.new("Frame")
    Frame.Size = UDim2.fromOffset(200, 160)
    Frame.Parent = Target
    local Label = Instance.new("TextLabel")
    Label.Text = "0"
    Label.Size = UDim2.fromOffset(100, 20)
    Label.Parent = Frame
    local Hidden = Instance.new("Frame")
    Hidden.Visible = false
    Hidden.Size = UDim2.fromOffset(40, 40)
    Hidden.Parent = Target
    local Throbber = Instance.new("ImageLabel")
    Throbber.Size = UDim2.fromOffset(20, 20)
    Throbber.Parent = Hidden
    local Parts = {}
    for Index = 1, 6 do
        local Part = Instance.new("Part")
        Part.Anchored = true
        Part.Position = Vector3.new(Index * 4, 0, 0)
        Part.Parent = workspace
        Parts[Index] = Part
    end
    local Folder = Instance.new("Folder")
    Folder.Parent = workspace
    local Viewport = Instance.new("ViewportFrame")
    Viewport.Size = UDim2.fromOffset(100, 100)
    Viewport.Position = UDim2.fromOffset(0, 30)
    Viewport.Parent = Frame
    local Camera = Instance.new("Camera")
    Camera.CFrame = CFrame.new(0, 0, 10)
    Camera.Parent = workspace
    Viewport.CurrentCamera = Camera
    local Shown = Instance.new("Part")
    Shown.Parent = Viewport
    local Off = Instance.new("ScreenGui")
    Off.Enabled = false
    local Spinner = Instance.new("ImageLabel")
    Spinner.Size = UDim2.fromOffset(20, 20)
    Spinner.Parent = Off
    Off.Parent = Target:FindFirstAncestorWhichIsA("LayerCollector").Parent
    local Lighting = game:GetService("Lighting")
    local Loose = Instance.new("Frame")
    Loose.Size = UDim2.fromOffset(10, 10)
    local Grown = Instance.new("Frame")
    Grown.Visible = false
    Grown.AutomaticSize = Enum.AutomaticSize.XY
    Grown.Parent = Target
    local GrownLabel = Instance.new("TextLabel")
    GrownLabel.AutomaticSize = Enum.AutomaticSize.XY
    GrownLabel.Text = "a"
    GrownLabel.Parent = Grown
    -- (the world moves on every Heartbeat, four a frame in edit mode; the GUI's schedule counts the frames, 60ths of a
    -- second, each the test's frame)
    local Beats, Elapsed, Count = 0, 0, 0
    local function Tick()
        Spinner.Rotation = Count * 3
        if Count % 7 == 0 then
            GrownLabel.Text = string.rep("a", 1 + Count % 5)
        end
        Lighting.ClockTime = (Count * 0.05) % 24
        if Count < 120 then
            Loose.Size = UDim2.fromOffset(10 + Count % 30, 10)
        elseif Count == 120 then
            Loose.Parent = Frame
        end
        if Count == 100 then
            Off.Enabled = true
        end
        if Count == 110 then
            Off.Enabled = false
        end
        if Count % 4 == 0 then
            Throbber.Rotation = Count * 6
        end
        if Count % 9 == 0 then
            Label.Text = tostring(Count)
        end
        if Count % 5 == 0 then
            Camera.CFrame = CFrame.new(0, Count / 20, 10 + Count / 10)
        end
        if Count == 20 then
            Parts[1].Parent = Viewport
        end
        if Count == 30 then
            Label.Parent = Folder
        end
        if Count == 33 then
            Label.Text = "in the world"
        end
        if Count == 40 then
            Label.Parent = Frame
        end
        if Count == 50 then
            Parts[2].Parent = Folder
        end
        if Count == 55 then
            Viewport.CurrentCamera = nil
        end
        if Count == 58 then
            Camera.CFrame = CFrame.new(5, 5, 5)
        end
        if Count == 60 then
            Hidden.Visible = true
        end
        if Count == 70 then
            Camera:Destroy()
        end
    end
    game:GetService("RunService").Heartbeat:Connect(function(Delta)
        Beats += 1
        for Index, Part in Parts do
            if Part.Parent == workspace then
                Part.Position = Vector3.new(Index * 4, math.sin(Beats / 40 + Index), 0)
            end
        end
        Elapsed += Delta
        while Count < math.floor(Elapsed * 60 + 0.001) do
            Count += 1
            Tick()
        end
    end)
end
"#;

fn mount(fixture: &std::path::Path, rule: DirtyRule) -> (Lua, Session) {
    let engine = crate::engine::new_engine(crate::engine::options()).expect("engine");
    let lua = Lua::new();
    let project = story::mount_project(&lua, &engine, &story::ProjectSpec::default(), std::time::Instant::now()).unwrap();
    let source = story::Source { kind: story::SourceKind::Fixture, path: fixture.to_string_lossy().into_owned() };
    let mounted = story::mount(&lua, &engine, &project, Some(&source), 0.0, (800.0, 600.0), None).unwrap();
    let mut session = Session::new(&engine, project, mounted, [0.2, 0.2, 0.2], true);
    session.rule = rule;
    (lua, session)
}

#[test]
fn filtered_session_dirty_matches_unfiltered_screen_gui_export() {
    let fixture = std::env::temp_dir().join(format!("r-interface-session-dirty-test-{}.luau", std::process::id()));
    std::fs::write(&fixture, STORY).unwrap();
    let (filtered_lua, mut filtered) = mount(&fixture, DirtyRule::World);
    let (all_lua, mut all) = mount(&fixture, DirtyRule::All);
    let (mut filtered_store, mut all_store) = (crate::scene::SceneStore::default(), crate::scene::SceneStore::default());
    filtered_store.apply_owned(&mut filtered.ready(&filtered_lua).unwrap()).unwrap();
    all_store.apply_owned(&mut all.ready(&all_lua).unwrap()).unwrap();
    let (mut skipped, mut changed) = (0, 0);
    for frame in 0..200 {
        let cadence = if frame % 3 == 0 { Some("display") } else { None };
        let mut filtered_reply = filtered.frame(&filtered_lua, 1.0 / 60.0, cadence, &[]);
        let mut all_reply = all.frame(&all_lua, 1.0 / 60.0, cadence, &[]);
        assert_eq!(filtered_reply["type"], "frame", "{filtered_reply}");
        assert_eq!(all_reply["type"], "frame", "{all_reply}");
        let filtered_clean = filtered_reply["unchanged"] == true;
        if filtered_clean && all_reply["unchanged"] != true {
            skipped += 1;
        }
        if !filtered_clean {
            changed += 1;
        }
        filtered_store.apply_owned(&mut filtered_reply).unwrap();
        all_store.apply_owned(&mut all_reply).unwrap();
        let (held, wanted) = (filtered_store.to_value(), all_store.to_value());
        for key in ["nodes", "layers", "viewport", "background", "status", "images", "fonts"] {
            assert_eq!(held[key], wanted[key], "frame {frame}: {key}");
        }
    }
    // (the world moved every frame and the GUI only now and then: the filter left frames clean, and built the others)
    assert!(skipped > 50, "the filter left only {skipped} frames clean that the unfiltered session built");
    assert!(changed > 20, "the filtered session built only {changed} frames");
    drop((filtered, all));
    drop((filtered_lua, all_lua));
    let _ = std::fs::remove_file(fixture);
}
