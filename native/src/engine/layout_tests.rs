//! Layout tests through the script API of what r-interface's text engine lays out: the layout is the engine's
//! (r-engine's gui::layout, its own tests cover what needs no font), the text this crate's (GuiLayer gives
//! the layout its text engine). Expected values were recorded from the Luau runtime (the reference) running the same
//! script as a fixture (`node cli/r-interface.mjs render --fixture ...`) or from a Roblox client's captures (data/studio); the
//! golden corpus (`tools/engine/golden.mjs`) covers the stories.

use std::rc::Rc;

use mlua::prelude::*;

use crate::engine::{
    Engine, Options,
    lua::{self as engine_lua, globals::CallOutcome},
    scheduler,
};

fn start(pixel_scale: f64) -> (Lua, Rc<Engine>) {
    start_in(pixel_scale, None)
}

/// [`start`] with the viewport `viewport` (logical px) instead of the default one.
fn start_in(pixel_scale: f64, viewport: Option<(f64, f64)>) -> (Lua, Rc<Engine>) {
    let mut options = Options { pixel_scale, ..crate::engine::options() };
    if viewport.is_some() {
        options.profile.device.viewport = viewport;
    }
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    engine_lua::start(&lua, &engine).expect("start");
    (lua, engine)
}

/// Runs `source` (a chunk returning `function(Target)`) against a full-viewport Target frame in a
/// CoreGui ScreenGui, runs virtual time to `until`, and returns the output lines.
fn run(source: &str, pixel_scale: f64, until: f64) -> Vec<String> {
    run_with_fonts(source, pixel_scale, until, None)
}

/// [`run`], its text engine reading `fonts` (a test's own font set, engine::cli `own_fonts`) instead of the machine's
fn run_with_fonts(source: &str, pixel_scale: f64, until: f64, fonts: Option<&crate::engine::text::FontPaths>) -> Vec<String> {
    run_in(source, pixel_scale, until, fonts, None)
}

/// [`run_with_fonts`] in the viewport `viewport` (logical px).
fn run_in(source: &str, pixel_scale: f64, until: f64, fonts: Option<&crate::engine::text::FontPaths>, viewport: Option<(f64, f64)>) -> Vec<String> {
    let (lua, engine) = start_in(pixel_scale, viewport);
    if let Some(fonts) = fonts {
        use crate::engine::GuiEngine;
        *engine.text().borrow_mut() = Some(crate::engine::text::TextEngine::new(fonts.clone()));
    }
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    let wrapper = format!(
        "local Story = (function() {source} end)()\n\
         local Gui = Instance.new('ScreenGui') Gui.Name = 'Story' Gui.Parent = game:GetService('CoreGui')\n\
         local Target = Instance.new('Frame') Target.Name = 'StoryTarget' Target.Size = UDim2.fromScale(1, 1)\n\
         Target.BackgroundTransparency = 1 Target.Parent = Gui\n\
         Story(Target)"
    );
    let function = lua.load(wrapper).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("test script failed: {message}");
    }
    scheduler::run_until(&lua, &engine, until).expect("frames");
    let lines = engine.state.borrow().output.entries.iter().map(|e| format!("{}: {}", e.kind, e.message)).collect();
    drop(lua);
    lines
}

/// A wrapped AutomaticSize Y label in an AutomaticSize Y frame keeps every line it was measured with. The frame's
/// height comes back from the label's bounds through float32 local units and the UIScale; the final pass lays the
/// label out again in that height, a few float32 roundings below the line it was measured to hold (87 px of text
/// against an 86.9999974 px box at DPI 1.3333 under UIScale 810 / 806), and the 1e-6 px slack of the line test cut
/// the last line: the label was sized for two of its three lines while its frame kept three. Each label is
/// checked against the same label in a fixed frame.
#[test]
fn an_automatic_label_keeps_the_lines_its_automatic_frame_was_sized_for() {
    let script = r#"
        return function(Target)
            local function Label(Parent, Lines)
                local Label = Instance.new("TextLabel")
                Label.AutomaticSize = Enum.AutomaticSize.Y
                Label.FontFace = Font.new("rbxasset://fonts/families/FredokaOne.json")
                Label.Size = UDim2.fromOffset(179, 0)
                Label.Text = string.rep("Line\n", Lines - 1) .. "Line"
                Label.TextSize = 22
                Label.TextWrapped = true
                Label.Parent = Parent
                return Label
            end
            local Cases = {}
            local Scales = { 810 / 806 }
            for Percent = 70, 130 do
                table.insert(Scales, Percent / 100)
            end
            for Index, Value in Scales do
                for Lines = 1, 4 do
                    local Card = Instance.new("Frame")
                    Card.Size = UDim2.fromOffset(400, 300)
                    Card.Position = UDim2.fromOffset(Lines * 10, Index * 2)
                    local Scale = Instance.new("UIScale")
                    Scale.Scale = Value
                    Scale.Parent = Card
                    Card.Parent = Target
                    local Holder = Instance.new("Frame")
                    Holder.AutomaticSize = Enum.AutomaticSize.Y
                    Holder.Size = UDim2.fromOffset(190, 0)
                    Holder.Parent = Card
                    local Fixed = Instance.new("Frame")
                    Fixed.Position = UDim2.fromOffset(200, 0)
                    Fixed.Size = UDim2.fromOffset(190, 300)
                    Fixed.Parent = Card
                    table.insert(Cases, { Value, Lines, Label(Holder, Lines), Holder, Label(Fixed, Lines) })
                end
            end
            local Short = 0
            local Unfit = 0
            for _, Case in Cases do
                local Value, Lines, Inner, Holder, Reference = table.unpack(Case)
                local Kept = math.abs(Inner.TextBounds.Y - Reference.TextBounds.Y) < 0.01
                local Filled = math.abs(Inner.AbsoluteSize.Y - Holder.AbsoluteSize.Y) < 0.01
                if not (Kept and Filled) then
                    Short += 1
                    print(`short {Value} x{Lines}: bounds {Inner.TextBounds.Y} of {Reference.TextBounds.Y}, label {Inner.AbsoluteSize.Y} in {Holder.AbsoluteSize.Y}`)
                end
                if not Inner.TextFits then
                    Unfit += 1
                    print(`unfit {Value} x{Lines}: bounds {Inner.TextBounds.Y}, size {Inner.AbsoluteSize.Y}`)
                end
            end
            print(`checked {#Cases}, short {Short}, unfit {Unfit}`)
        end
    "#;
    for pixel_scale in [1.0, 1.25, 1.3333, 1.5, 2.0] {
        let lines = run(script, pixel_scale, 0.1);
        assert_eq!(lines.last().map(String::as_str), Some("print: checked 248, short 0, unfit 0"), "DPI {pixel_scale}: {lines:#?}");
    }
}

/// TextBounds, an automatic label's size and TextService's sizes are the text's logical size rounded up to a whole
/// logical px (FFlagTextBoundsRoundUpToLogicalPixels, on in production clients): a Roblox 0.747 client at 1.5x
/// reports these (text/measure.rs text_bounds; unrounded, "Max Players" is 79.333 px, under UIScale 0.9 72.667).
/// The client's widths are Source Sans Pro's, so they are checked where Studio's fonts are; without them (CI) the
/// test font stands in for Source Sans, and the same lines must come out with its widths, each a whole px.
#[test]
fn text_bounds_round_up_to_whole_logical_pixels() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    let script = r#"
        return function(Target)
            local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
            local function Label(Parent, Rich, Automatic)
                local L = Instance.new("TextLabel")
                L.FontFace = Face
                L.TextSize = 20
                L.RichText = Rich
                L.Text = "Max Players"
                if Automatic then
                    L.AutomaticSize = Enum.AutomaticSize.XY
                    L.Size = UDim2.new()
                else
                    L.Size = UDim2.fromOffset(280, 100)
                end
                L.Parent = Parent
                return L
            end
            local Scaled = Instance.new("Frame")
            Scaled.Size = UDim2.fromOffset(300, 200)
            Scaled.Parent = Target
            local UIScale = Instance.new("UIScale")
            UIScale.Scale = 0.9
            UIScale.Parent = Scaled
            local Cases = { plain = Label(Target, false, false), rich = Label(Target, true, false), auto = Label(Target, false, true), scaled = Label(Scaled, true, false), scaledAuto = Label(Scaled, true, true) }
            task.spawn(function()
                task.wait(0.05)
                for _, Name in { "plain", "rich", "auto", "scaled", "scaledAuto" } do
                    local L = Cases[Name]
                    print(string.format("%s %.3f %.3f %.3f %.3f", Name, L.TextBounds.X, L.TextBounds.Y, L.AbsoluteSize.X, L.AbsoluteSize.Y))
                end
                local Size = game:GetService("TextService"):GetTextSize("Hello world", 17, Enum.Font.SourceSans, Vector2.new(1000, 1000))
                print(string.format("GetTextSize %.3f %.3f", Size.X, Size.Y))
            end)
        end
    "#;
    // (the widths: "Max Players" at 20, under UIScale 0.9, "Hello world" at 17)
    let expected = |plain: &str, scaled: &str, service: &str| {
        vec![
            format!("plain {plain} 20.000 280.000 100.000"),
            format!("rich {plain} 20.000 280.000 100.000"),
            format!("auto {plain} 20.000 {plain} 20.000"),
            format!("scaled {scaled} 18.000 252.000 90.000"),
            format!("scaledAuto {scaled} 18.000 {scaled} 18.000"),
            format!("GetTextSize {service} 17.000"),
        ]
    };
    if crate::engine::text::fonts::discover_content_root().is_some() {
        let lines = run(script, 1.5, 0.2);
        let printed: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: ")).collect();
        assert_eq!(printed, expected("80.000", "73.000", "65.000"), "{lines:#?}");
        return;
    }
    if crate::assets::tests::test_font().is_none() {
        eprintln!("skipped: no Studio content root and no test font (set R_INTERFACE_TEST_FONT)");
        return;
    }
    let directory = crate::test_dirs::unique("r-interface-text-bounds");
    std::fs::create_dir_all(&directory).unwrap();
    let fonts = crate::engine::cli::own_fonts(&directory, &crate::engine::default_repo());
    let lines = run_with_fonts(script, 1.5, 0.2, Some(&fonts));
    std::fs::remove_dir_all(&directory).unwrap();
    let printed: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: ")).collect();
    let width = |line: usize| printed.get(line).and_then(|line| line.split(' ').nth(1)).unwrap_or_default();
    let (plain, scaled, service) = (width(0), width(3), width(5));
    for value in [plain, scaled, service] {
        let whole = value.parse::<f64>().is_ok_and(|value| value > 0.0 && value.fract() == 0.0);
        assert!(whole, "the test font's widths are whole px: {lines:#?}");
    }
    assert_eq!(printed, expected(plain, scaled, service), "{lines:#?}");
}

use crate::parity_record::{fixture, record, Miss};

/// AutomaticSize with UIPadding and UISizeConstraint against a Roblox 0.747 client's rects
/// (data/studio/whole/autosize-constraint.json): on an automatic axis the constraint bounds the content inside the
/// padding offsets (MinSize 22 and 6 + 6 px of padding make a label holding 8 px of text 34 wide), MaxSize then caps
/// the object but its children still push it past the cap, an automatic parent measures a capped child at the size
/// its content asked for, and a MinSize above MaxSize switches the constraint off. Automatic labels take their
/// TextBounds rounded up to whole logical px (text/measure.rs text_bounds), as the client does. The client's text
/// widths are its fonts': without Studio's fonts (CI) only the cells holding no text are compared.
#[test]
fn automatic_size_constraints_bound_the_content_inside_the_padding() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    let fonts = crate::engine::text::fonts::discover_content_root().is_some();
    let studio: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/whole/autosize-constraint.json")).expect("measurements");
    let fixtures = [
        ("layout-autosize-constraint", include_str!("../../../fixtures/layout-autosize-constraint.luau")),
        ("layout-autosize-constraint2", include_str!("../../../fixtures/layout-autosize-constraint2.luau")),
    ];
    let (mut compared, mut misses, mut differ) = (0, Vec::new(), Vec::new());
    for (name, source) in fixtures {
        let script = format!(
            r#"
            local Fixture = (function() {source} end)()
            return function(Target)
                Fixture(Target)
                task.spawn(function()
                    task.wait(0.1)
                    local Rects = {{}}
                    for _, Cell in Target:GetChildren() do
                        local function Visit(Node, Path)
                            for _, Child in Node:GetChildren() do
                                if Child:IsA("GuiObject") then
                                    local At = Path .. "/" .. Child.Name
                                    local Rect = {{ Child.AbsolutePosition.X - Cell.AbsolutePosition.X, Child.AbsolutePosition.Y - Cell.AbsolutePosition.Y, Child.AbsoluteSize.X, Child.AbsoluteSize.Y }}
                                    if Child:IsA("TextLabel") or Child:IsA("TextButton") or Child:IsA("TextBox") then
                                        table.insert(Rect, Child.TextBounds.X)
                                        table.insert(Rect, Child.TextBounds.Y)
                                    end
                                    Rects[At] = Rect
                                    Visit(Child, At)
                                end
                            end
                        end
                        Visit(Cell, "/" .. Cell.Name)
                    end
                    print(game:GetService("HttpService"):JSONEncode(Rects))
                end)
            end
            "#
        );
        let lines = run(&script, 1.5, 0.5);
        let json = lines.iter().find_map(|line| line.strip_prefix("print: {").map(|rest| format!("{{{rest}"))).unwrap_or_else(|| panic!("{name}: no rects: {lines:#?}"));
        let ours: serde_json::Value = serde_json::from_str(&json).unwrap();
        let expected = studio["fixtures"][name].as_object().unwrap();
        let values = |value: &serde_json::Value| -> Vec<f64> { value.as_array().map(|items| items.iter().filter_map(|v| v.as_f64()).collect()).unwrap_or_default() };
        let cell_of = |path: &str| path.split('/').nth(1).unwrap_or("").to_string();
        // (cells with a text object: their rects follow the text's width)
        let text_cells: std::collections::HashSet<String> = expected.iter().filter(|(_, want)| values(want).len() == 6).map(|(path, _)| cell_of(path)).collect();
        for (path, want) in expected {
            if !fonts && text_cells.contains(&cell_of(path)) {
                continue;
            }
            let (want, got) = (values(want), values(&ours[path]));
            compared += 1;
            // (rect, then TextBounds for text objects)
            let same = got.len() == want.len() && (0..want.len()).all(|k| (want[k] - got[k]).abs() < 0.01);
            if same {
                continue;
            }
            misses.push(format!("{name} {path}: Studio {want:?}, ours {got:?}"));
            differ.push(Miss::new(format!("{name} {path}"), fixture(name)));
        }
    }
    record("layout-autosize-constraint", compared, &differ);
    assert!(misses.is_empty(), "{} of {compared} rects differ from Studio's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared > if fonts { 260 } else { 220 }, "only {compared} rects compared");
}

/// Every GuiObject below each cell (a child of the target) of the fixture `source` as path -> [x, y, w, h] relative
/// to its cell, text objects with [.., tbx, tby], read through the script API after the layout settled.
fn cell_rects(source: &str, pixel_scale: f64) -> serde_json::Value {
    let script = format!(
        r#"
        local Fixture = (function() {source} end)()
        return function(Target)
            Fixture(Target)
            task.spawn(function()
                task.wait(0.1)
                local Rects = {{}}
                for _, Cell in Target:GetChildren() do
                    local function Visit(Node, Path)
                        for _, Child in Node:GetChildren() do
                            if Child:IsA("GuiObject") then
                                local At = Path .. "/" .. Child.Name
                                local Rect = {{ Child.AbsolutePosition.X - Cell.AbsolutePosition.X, Child.AbsolutePosition.Y - Cell.AbsolutePosition.Y, Child.AbsoluteSize.X, Child.AbsoluteSize.Y }}
                                if Child:IsA("TextLabel") or Child:IsA("TextButton") or Child:IsA("TextBox") then
                                    table.insert(Rect, Child.TextBounds.X)
                                    table.insert(Rect, Child.TextBounds.Y)
                                end
                                Rects[At] = Rect
                                Visit(Child, At)
                            end
                        end
                    end
                    Visit(Cell, "/" .. Cell.Name)
                end
                print(game:GetService("HttpService"):JSONEncode(Rects))
            end)
        end
        "#
    );
    let lines = run(&script, pixel_scale, 0.5);
    let json = lines.iter().find_map(|line| line.strip_prefix("print: {").map(|rest| format!("{{{rest}"))).unwrap_or_else(|| panic!("no rects: {lines:#?}"));
    serde_json::from_str(&json).unwrap()
}

fn rect_values(value: &serde_json::Value) -> Vec<f64> {
    value.as_array().map(|items| items.iter().filter_map(|v| v.as_f64()).collect()).unwrap_or_default()
}

/// The client's measurements of the AutomaticSize measure fixtures (data/studio/whole/autosize-measure.json).
fn measured() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../data/studio/whole/autosize-measure.json")).expect("measurements")
}

/// AutomaticSize measures against a Roblox 0.747 client's rects (data/studio/whole/autosize-measure.json): while an
/// automatic frame is measured, its childless children size against its own Size (the scale part resolved against
/// the space it can grow into, capped by its MaxSize, less its padding), as do a list's scale gaps; the second pass
/// resolves the gaps against the box less the padding and lets them grow the frame; deeper down, a plain
/// container's childless children size against its Size resolved against its measured box; an object its
/// children pushed past its box resolves its padding's scale against that box.
#[test]
fn automatic_frames_measure_against_their_own_size() {
    let studio = measured();
    let fixtures = [
        ("layout-autosize-constraint3", include_str!("../../../fixtures/layout-autosize-constraint3.luau")),
        ("layout-autolist-scalepad", include_str!("../../../fixtures/layout-autolist-scalepad.luau")),
        ("layout-autonested-scalepos", include_str!("../../../fixtures/layout-autonested-scalepos.luau")),
    ];
    let (mut compared, mut misses, mut differ) = (0, Vec::new(), Vec::new());
    for (name, source) in fixtures {
        let ours = cell_rects(source, 1.5);
        for (path, want) in studio["fixtures"][name].as_object().unwrap() {
            let (want, got) = (rect_values(want), rect_values(&ours[path]));
            compared += 1;
            if !(got.len() >= 4 && (0..4).all(|k| (want[k] - got[k]).abs() < 0.01)) {
                misses.push(format!("{name} {path}: client {:?}, ours {got:?}", &want[..4]));
                differ.push(Miss::new(format!("{name} {path}"), fixture(name)));
            }
        }
    }
    record("layout-autosize-measure", compared, &differ);
    assert!(misses.is_empty(), "{} of {compared} rects differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared > 560, "only {compared} rects compared");
}

/// Text measures against a Roblox 0.747 client (data/studio/whole/autosize-measure.json): wrapped AutomaticSize XY
/// text with less room than its box takes its height from the text laid out in that room (a (0.5, 30) label in a
/// 0 px wide frame is 100 tall, one glyph per line), unwrapped AutomaticSize X text drops its last space run only
/// where that fits its room, and wrapped AutomaticSize Y labels keep a line their box ends float32 roundings short
/// of (UIScale sweep). The client reports TextBounds in whole px, so every value is compared within 1 px.
#[test]
fn automatic_text_measures_in_the_room_it_has() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        eprintln!("skipped: no Studio content root (the cases need Studio's fonts)");
        return;
    }
    let studio = measured();
    let fixtures = [
        ("layout-autotext-matrix", include_str!("../../../fixtures/layout-autotext-matrix.luau"), 1.5),
        ("layout-autotext-linefit", include_str!("../../../fixtures/layout-autotext-linefit.luau"), 1.5),
        ("layout-autotext-linefit@1x", include_str!("../../../fixtures/layout-autotext-linefit.luau"), 1.0),
    ];
    let (mut compared, mut misses) = (0, Vec::new());
    for (name, source, pixel_scale) in fixtures {
        let ours = cell_rects(source, pixel_scale);
        for (path, want) in studio["fixtures"][name].as_object().unwrap() {
            let (want, got) = (rect_values(want), rect_values(&ours[path]));
            compared += 1;
            // (within the client's whole-px TextBounds, which move automatic sizes and list rows by less than a px; a
            // line kept or cut moves them by a whole line)
            if !(got.len() == want.len() && (0..want.len()).all(|k| (want[k] - got[k]).abs() < 1.0)) {
                misses.push(format!("{name} {path}: client {want:?}, ours {got:?}"));
            }
        }
    }
    assert!(misses.is_empty(), "{} of {compared} rects differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared > 1500, "only {compared} rects compared");
}

/// Every GuiObject's AbsolutePosition and AbsoluteSize below the target, from the target's origin (`%.9g`: each value
/// reads back to its float32), and the Text of the labels named T, as the fixture `source` leaves them in `viewport` at
/// device scale `pixel_scale`.
fn float32_rects_at(source: &str, viewport: (f64, f64), pixel_scale: f64) -> (std::collections::HashMap<String, [f32; 4]>, std::collections::HashMap<String, String>) {
    let script = format!(
        r#"
        local Fixture = (function() {source} end)()
        return function(Target)
            Fixture(Target)
            task.spawn(function()
                task.wait(0.1)
                local function Visit(Node, Path)
                    for _, Child in Node:GetChildren() do
                        local At = Path .. "/" .. Child.Name
                        if Child:IsA("GuiBase2d") then
                            local P, S = Child.AbsolutePosition - Target.AbsolutePosition, Child.AbsoluteSize
                            print(string.format("rect %s %.9g %.9g %.9g %.9g", At, P.X, P.Y, S.X, S.Y))
                            if (Child.Name == "T" or string.sub(Child.Name, 1, 2) == "U_") and Child:IsA("TextLabel") then
                                print(string.format("text %s %s", At, Child.Text))
                            end
                        end
                        if Child:IsA("GuiObject") or Child:IsA("ScreenGui") or Child:IsA("Folder") then
                            Visit(Child, At)
                        end
                    end
                end
                Visit(Target, "")
            end)
        end
        "#
    );
    let lines = run_in(&script, pixel_scale, 0.5, None, Some(viewport));
    let (mut rects, mut texts) = (std::collections::HashMap::new(), std::collections::HashMap::new());
    for line in &lines {
        if let Some(rest) = line.strip_prefix("print: rect ") {
            let parts: Vec<&str> = rest.split(' ').collect();
            let value = |k: usize| parts[k].parse::<f64>().unwrap() as f32;
            rects.insert(parts[0].to_string(), [value(1), value(2), value(3), value(4)]);
        } else if let Some(rest) = line.strip_prefix("print: text ") {
            let (path, text) = rest.split_once(' ').unwrap_or((rest, ""));
            texts.insert(path.to_string(), text.to_string());
        }
    }
    assert!(!rects.is_empty(), "no rects: {lines:#?}");
    (rects, texts)
}

/// The list, grid and canvas fixtures a client was measured on in float32 (data/studio/whole/layout-f32.json), with
/// their viewports.
const FLOAT32_FIXTURES: [(&str, &str, (f64, f64)); 11] = [
    ("layout-f32-lists", include_str!("../../../fixtures/layout-f32-lists.luau"), (1200.0, 900.0)),
    ("layout-f32-grids", include_str!("../../../fixtures/layout-f32-grids.luau"), (2160.0, 1270.0)),
    ("layout-f32-lists2", include_str!("../../../fixtures/layout-f32-lists2.luau"), (2160.0, 1270.0)),
    ("layout-canvas-unparented", include_str!("../../../fixtures/layout-canvas-unparented.luau"), (1600.0, 880.0)),
    ("layout-nested-screengui", include_str!("../../../fixtures/layout-nested-screengui.luau"), (1600.0, 1000.0)),
    ("layout-canvas-basis", include_str!("../../../fixtures/layout-canvas-basis.luau"), (2160.0, 1270.0)),
    ("layout-canvas-basis2", include_str!("../../../fixtures/layout-canvas-basis2.luau"), (2160.0, 1270.0)),
    ("layout-canvas-window", include_str!("../../../fixtures/layout-canvas-window.luau"), (1600.0, 1000.0)),
    ("layout-canvas-rescroll", include_str!("../../../fixtures/layout-canvas-rescroll.luau"), (1600.0, 1000.0)),
    ("layout-canvas-padding", include_str!("../../../fixtures/layout-canvas-padding.luau"), (1600.0, 1000.0)),
    ("layout-canvas-window2", include_str!("../../../fixtures/layout-canvas-window2.luau"), (2200.0, 1300.0)),
];

/// Not reproduced yet (r-interface.md CANVAS-PADDING-ORIGIN): the children of one padded canvas (UIScale 0.885, a 0.029 scale top
/// padding, scrolled 22 px), placed an ulp above the client's on Y at every device scale. Each must still differ: one that
/// matches is taken out.
const FLOAT32_KNOWN_RECTS: [(&str, &str); 5] = [
    ("layout-canvas-padding", "/p15/H/S/C1"),
    ("layout-canvas-padding", "/p15/H/S/C2"),
    ("layout-canvas-padding", "/p15/H/S/C3"),
    ("layout-canvas-padding", "/p15/H/S/C4"),
    ("layout-canvas-padding", "/p15/H/S/C5"),
];

/// Compares the float32 fixtures' rects and reads at device scale `scale` with the client's `studio` measurements; returns
/// (rects compared, reads compared, misses), and records every rect and read for the parity page as `id`, the known
/// differences above among its misses.
fn float32_compare(studio: &serde_json::Value, scale: f64, id: &str) -> (usize, usize, Vec<String>) {
    // (without Studio's fonts the automatic labels of layout-f32-lists, `H1_T`.., measure 0 px: CI checks the rest)
    let fonts = crate::engine::text::fonts::discover_content_root().is_some();
    let (mut compared, mut misses, mut texts_compared, mut differ) = (0, Vec::new(), 0, Vec::new());
    for (name, source, viewport) in FLOAT32_FIXTURES {
        let Some(expected) = studio["fixtures"].get(name) else { continue };
        let (rects, texts) = float32_rects_at(source, viewport, scale);
        for (path, want) in expected["rects"].as_object().unwrap() {
            if !fonts && path.ends_with("_T") {
                continue;
            }
            let want: Vec<f32> = rect_values(want).iter().map(|v| *v as f32).collect();
            let got = rects.get(path).unwrap_or_else(|| panic!("{name} {path} missing"));
            compared += 1;
            let same = (0..4).all(|k| want[k].to_bits() == got[k].to_bits());
            if !same {
                differ.push(Miss::new(format!("{name} {path}"), fixture(name)));
            }
            if FLOAT32_KNOWN_RECTS.contains(&(name, path.as_str())) {
                assert!(!same, "{name} {path} at {scale}x now lays out as the client's: take it out of FLOAT32_KNOWN_RECTS");
            } else if !same {
                misses.push(format!("{name} {path} at {scale}x: client {want:?}, ours {got:?}"));
            }
        }
        for (path, want) in expected["texts"].as_object().unwrap() {
            let got = texts.get(path).map(String::as_str).unwrap_or("");
            texts_compared += 1;
            if got != want.as_str().unwrap() {
                differ.push(Miss::new(format!("{name} {path} (read)"), fixture(name)));
                misses.push(format!("{name} {path} at {scale}x: client reads {want}, ours {got}"));
            }
        }
    }
    record(id, compared + texts_compared, &differ);
    (compared, texts_compared, misses)
}

/// UIListLayout, UIGridLayout and a ScrollingFrame's canvas against a Roblox 0.747 client bit for bit (float32;
/// data/studio/whole/layout-f32.json): lists walk their items in float32 local units (the next item at
/// f32(f32(cursor + size) + gap)), grids size each item f32(f32(cell + pad) - pad) and place it by its cell's centre
/// with an AnchorPoint of 0.5, AbsoluteCellSize is unscaled, AbsoluteContentSize is f32(content x UIScale), and
/// AbsoluteCanvasSize reads back through the canvas's far corner. P4d: a ScrollingFrame with no GUI above it takes its
/// CanvasSize's scale against its own size (so a CanvasPosition written before parenting clamps there), a negative
/// AbsoluteWindowSize reads as its size, the canvas scrolls by the float32 CanvasPosition rounded to device pixels
/// (layout-canvas-unparented); a ScreenGui inside a GuiObject is laid out over the whole screen, unclipped, unturned and
/// unscaled by what holds it (layout-nested-screengui).
#[test]
fn lists_grids_and_canvases_lay_out_in_a_clients_float32() {
    let studio: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/whole/layout-f32.json")).expect("measurements");
    let (compared, texts_compared, misses) = float32_compare(&studio, 1.5, "layout-float32");
    assert!(misses.is_empty(), "{} of {compared} rects and {texts_compared} reads differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared >= 2400 && texts_compared >= 120, "only {compared} rects and {texts_compared} reads compared");
}

/// A ScrollingFrame's children size against the canvas as a 0.747 client keeps it, by its insets from the frame's edges
/// (pass.rs `canvas_basis`): f32(f32(W + o) - f32(W - f32(C - o))) for the frame's own size W, the scroll offset o and the
/// canvas C in its local units (o and C times f32(1 / UIScale)), wherever the frame is, and are placed from the canvas at
/// f32(x - f32(o x UIScale)) (`canvas_offset`) (fixtures/layout-canvas-basis.luau, -basis2.luau, -window.luau;
/// data/studio/whole/layout-f32.json at 1.5x and layout-f32-1x.json at 1x: a (1, 0, 1, 0) child reads the basis
/// directly). The old basis, the canvas itself, missed 48 of 512 rects at 1x and 100 at 1.5x; under a UIScale, W / s,
/// o / s and C / s missed 18 of 96 sizes.
#[test]
fn canvas_children_size_against_the_frames_insets() {
    let studio: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/whole/layout-f32-1x.json")).expect("measurements");
    let (compared, texts_compared, misses) = float32_compare(&studio, 1.0, "layout-canvas-1x");
    assert!(misses.is_empty(), "{} of {compared} rects and {texts_compared} reads differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared >= 1500, "only {compared} rects compared");
}

/// The canvas rules above at device scale 2, a phone's (fixtures/layout-canvas-window.luau, data/studio/whole/layout-f32-2x.json:
/// UIScale 0.6 to 1.45, bars 5, 7 and 12 px, five scrolls, each a whole number of device px).
#[test]
fn canvas_children_lay_out_alike_at_device_scale_2() {
    let studio: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/whole/layout-f32-2x.json")).expect("measurements");
    let (compared, texts_compared, misses) = float32_compare(&studio, 2.0, "layout-canvas-2x");
    assert!(misses.is_empty(), "{} of {compared} rects and {texts_compared} reads differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared >= 370 && texts_compared >= 40, "only {compared} rects and {texts_compared} reads compared");
}

/// Rich TextScaled whose start size fits its box (TM1): the start is laid out at S0 x DPI drawn through the UIScale
/// unfloored, so under UIScale 1.062 an odd TextSize whose start no longer fits the box (sized for floor(S0 x 1.5) px
/// drawn) takes the fallback search and one size less, as a 0.747 client does (P5d's held-out probe at 1.5x: FredokaOne
/// labels a quarter or three quarters of a device px taller than that line; 408 of 408, 352 before). Needs Studio's fonts.
#[test]
fn a_rich_scaled_start_is_drawn_through_the_uiscale_unfloored() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        return;
    }
    // (UIScale, text, TextSize, extra quarter px: the client's TextBounds)
    let cases = [
        (1.0, "Locked", 9, 1, (27.0, 10.0)),
        (1.0, "Mystery", 41, 1, (138.0, 42.0)),
        (1.062, "Locked", 9, 1, (27.0, 9.0)),
        (1.062, "Locked", 9, 2, (27.0, 9.0)),
        (1.062, "Locked", 13, 1, (41.0, 14.0)),
        (1.062, "Hi", 11, 1, (10.0, 11.0)),
        (1.062, "Mystery", 17, 2, (60.0, 18.0)),
        (1.062, "Mystery", 41, 1, (143.0, 43.0)),
    ];
    let mut source = String::from("return function(Target)\nlocal Face = Font.new('rbxasset://fonts/families/FredokaOne.json')\nlocal Labels = {}\n");
    for (index, (scale, text, size, extra, _)) in cases.iter().enumerate() {
        source.push_str(&format!(
            "do local Holder = Instance.new('Frame') Holder.Size = UDim2.fromOffset(1000, 1000) Holder.BackgroundTransparency = 1 Holder.Parent = Target\n\
             if {scale} ~= 1 then local U = Instance.new('UIScale') U.Scale = {scale} U.Parent = Holder end\n\
             local Px = math.floor((math.floor({size} * 1.5) / 1.5) * {scale} * 1.5)\n\
             local L = Instance.new('TextLabel') L.Size = UDim2.new(0.4, 0, (Px + {quarter}) / 1.5 / {scale} / 1000, 0)\n\
             L.BackgroundTransparency = 1 L.FontFace = Face L.RichText = true L.Text = '{text}' L.TextSize = {size}\n\
             L.TextScaled = true L.TextWrapped = true L.Parent = Holder Labels[{index}] = L end\n",
            quarter = if *extra == 1 { 0.25 } else { 0.75 },
            index = index + 1,
        ));
    }
    source.push_str("task.delay(0.1, function() for I, L in Labels do print(string.format('bounds %d %g %g', I, L.TextBounds.X, L.TextBounds.Y)) end end)\nend");
    let lines = run_in(&source, 1.5, 1.0, None, Some((1200.0, 900.0)));
    let got: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: bounds ")).collect();
    let want: Vec<String> = cases.iter().enumerate().map(|(index, case)| format!("{} {} {}", index + 1, case.4.0, case.4.1)).collect();
    assert_eq!(got, want);
}

/// The fixtures of TextScaled sizes, text a UIScale shrinks below 1 px and rich TextScaled with `<font size>` runs, every
/// label's TextBounds against a 0.747 client's at device scales 1, 1.5 and 3 (data/studio/text-scaled-sizes.json, exact
/// values rounded up as TextBounds are): plain TextScaled searches whole sizes drawn from 3 up and otherwise takes a 1 px
/// line (measure.rs), a size a UIScale floors to 0 is 0 (layout.rs `scaled_text_size`), a rich search runs on its largest
/// run and scales the others by their share (richtext.rs `scaled_run`), runs clamp to a UITextSizeConstraint. The labels
/// `OPEN` names are known differences (notes/text.md "TextScaled sizes and sized runs (U09)"). Needs Studio's fonts.
#[test]
fn text_scaled_sizes_match_a_client() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        return;
    }
    // rich TextScaled in boxes under 2 px (RICH-SCALED-TINY), wrapped lines ending in a larger sized run's spaces
    // (RICH-WRAP-SPACE), and the share of a sized run one device px off (RICH-RUN-SHARE)
    const OPEN: [(&str, &str); 9] = [
        ("text-probe-tiny", "/C_SSP_h"),
        ("text-probe-tiny", "/E_r_"),
        ("text-probe-richscaled-runs", "/wrap40_"),
        ("text-probe-richscaled-runs", "/glyph12_scaled/"),
        ("text-probe-richscaled-runs", "/space40ts48_scaled/"),
        ("text-probe-richscaled-runs", "/space40narrow_scaled/"),
        ("text-probe-richscaled-runs", "/tab40_scaled/"),
        ("text-probe-richscaled-runs2", "/W"),
        ("text-probe-richscaled-runs2", "/G_"),
    ];
    let fixtures = [
        ("text-probe-tiny", include_str!("../../../fixtures/text-probe-tiny.luau")),
        ("text-probe-scaled-steps", include_str!("../../../fixtures/text-probe-scaled-steps.luau")),
        ("text-probe-richscaled-runs", include_str!("../../../fixtures/text-probe-richscaled-runs.luau")),
        ("text-probe-richscaled-runs2", include_str!("../../../fixtures/text-probe-richscaled-runs2.luau")),
    ];
    let data: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/text-scaled-sizes.json")).expect("measurements");
    let (mut compared, mut misses, mut open) = (0, Vec::new(), 0);
    for (scale, sets) in data["scales"].as_object().unwrap() {
        for (name, source) in fixtures {
            let Some(want) = sets.get(name).and_then(|want| want.as_object()) else { continue };
            let probe = format!(
                "local Fixture = (function() {source} end)()\n\
                 return function(Target)\n\
                 Fixture(Target)\n\
                 task.delay(0.1, function()\n\
                 for _, Object in Target:GetDescendants() do\n\
                 if Object:IsA('TextLabel') then\n\
                 local Path, At = '', Object\n\
                 while At ~= Target do Path = '/' .. At.Name .. Path At = At.Parent end\n\
                 print(string.format('bounds %s %.9g %.9g', Path, Object.TextBounds.X, Object.TextBounds.Y))\n\
                 end end end) end"
            );
            let lines = run_in(&probe, scale.parse().unwrap(), 1.0, None, Some((1200.0, 900.0)));
            let got: std::collections::HashMap<&str, (f64, f64)> = lines
                .iter()
                .filter_map(|line| line.strip_prefix("print: bounds "))
                .filter_map(|line| {
                    let mut parts = line.split(' ');
                    Some((parts.next()?, (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)))
                })
                .collect();
            for (path, bounds) in want {
                let client = [bounds[0].as_f64().unwrap(), bounds[1].as_f64().unwrap()].map(|v| (v - 1e-4).ceil());
                let ours = got.get(path.as_str()).unwrap_or_else(|| panic!("{name} {path} not printed at {scale}x"));
                compared += 1;
                if client != [ours.0, ours.1] {
                    if OPEN.iter().any(|(fixture, prefix)| *fixture == name && path.starts_with(prefix)) {
                        open += 1;
                    } else {
                        misses.push(format!("{name} {path} at {scale}x: client {client:?}, ours {ours:?}"));
                    }
                }
            }
        }
    }
    assert!(misses.is_empty(), "{} of {compared} TextBounds differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared >= 2900 && open <= 120, "{compared} compared, {open} open");
}

/// The first TextBounds read after a write that lays a label's text out again (pass.rs `holds_text_bounds`), every line of
/// fixtures/text-probe-first-read.luau against a 0.747 client's at device scales 1, 1.5 and 2 (data/studio/text-first-read.json).
/// The widths decide which reads are stale, so it needs Studio's fonts.
#[test]
fn text_bounds_first_read_matches_a_client() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        return;
    }
    let data: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/text-first-read.json")).expect("measurements");
    let source = include_str!("../../../fixtures/text-probe-first-read.luau");
    let mut misses = Vec::new();
    for (scale, want) in data["scales"].as_object().unwrap() {
        let lines = run_in(source, scale.parse().unwrap(), 3.0, None, Some((1200.0, 900.0)));
        let got: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: first-read ")).collect();
        let want: Vec<&str> = want.as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
        assert_eq!(got.len(), want.len(), "{scale}x: {} lines, the client {}", got.len(), want.len());
        for (got, want) in got.iter().zip(&want) {
            // (a rich empty text in LegacyArial reads TextBounds.Y 14, its TextSize, in the client and its line height, 21, here:
            // not reproduced yet; only the reads compare)
            let (got, want) = if want.starts_with("pairs rich LegacyArial") { (got.split(" stale=").nth(1).unwrap_or(""), want.split(" stale=").nth(1).unwrap_or("")) } else { (*got, *want) };
            if got != want {
                misses.push(format!("{scale}x\n  client {want}\n  ours   {got}"));
            }
        }
    }
    assert!(misses.is_empty(), "{} lines differ from the client's:\n{}", misses.len(), misses.join("\n"));
}

/// The client's measurements of the AutomaticSize + UIAspectRatioConstraint fixtures
/// (data/studio/whole/autosize-aspect.json).
fn aspect_measured() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../data/studio/whole/autosize-aspect.json")).expect("measurements")
}

/// The AutomaticSize + UIAspectRatioConstraint fixtures the client was measured on.
const ASPECT_FIXTURES: [(&str, &str); 15] = [
    ("layout-autosize-aspect", include_str!("../../../fixtures/layout-autosize-aspect.luau")),
    ("layout-autosize-aspect2", include_str!("../../../fixtures/layout-autosize-aspect2.luau")),
    ("layout-autosize-aspect3", include_str!("../../../fixtures/layout-autosize-aspect3.luau")),
    ("layout-autosize-aspect4", include_str!("../../../fixtures/layout-autosize-aspect4.luau")),
    ("layout-autosize-aspect5", include_str!("../../../fixtures/layout-autosize-aspect5.luau")),
    ("layout-autosize-aspect-probes", include_str!("../../../fixtures/layout-autosize-aspect-probes.luau")),
    ("layout-autosize-aspect-panels", include_str!("../../../fixtures/layout-autosize-aspect-panels.luau")),
    ("layout-autosize-prompt", include_str!("../../../fixtures/layout-autosize-prompt.luau")),
    ("layout-autosize-aspect-view", include_str!("../../../fixtures/layout-autosize-aspect-view.luau")),
    ("layout-autosize-aspect6", include_str!("../../../fixtures/layout-autosize-aspect6.luau")),
    ("layout-autosize-aspect7", include_str!("../../../fixtures/layout-autosize-aspect7.luau")),
    ("layout-autosize-aspect8", include_str!("../../../fixtures/layout-autosize-aspect8.luau")),
    ("layout-autosize-aspect9", include_str!("../../../fixtures/layout-autosize-aspect9.luau")),
    ("layout-autosize-aspect10", include_str!("../../../fixtures/layout-autosize-aspect10.luau")),
    ("layout-autosize-aspect11", include_str!("../../../fixtures/layout-autosize-aspect11.luau")),
];

/// Rects the renderer does not reproduce yet (none since LA9d, 2026-11-28).
const ASPECT_KNOWN: [&str; 0] = [];

/// Automatic frames with a UIAspectRatioConstraint against a Roblox 0.747 client's rects
/// (data/studio/whole/autosize-aspect.json): the content's natural size inside the padding, fitted to the ratio, plus
/// the top and bottom padding, times the ratio is the width, at least the base Size fitted to the ratio and, on an
/// axis that is not automatic, at most the base Size; the height follows the width; the children lay out in that box
/// and push the automatic axes further. Automatic children grow into the box the ratio makes of the base width and
/// the room the frame has. On an automatic axis scale children size against the box less the padding or what the
/// content holds up to the box; a frame's own UIListLayout or UIGridLayout content counts as what it holds. Cells
/// without text (the text cells need Studio's fonts, see the next test).
#[test]
fn aspect_constrained_automatic_frames_fit_their_base_size_first() {
    let studio = aspect_measured();
    let (mut compared, mut misses, mut known, mut differ) = (0, Vec::new(), 0, Vec::new());
    for (name, source) in ASPECT_FIXTURES {
        let ours = cell_rects(source, 1.5);
        let expected = studio["fixtures"][name].as_object().unwrap();
        let cell_of = |path: &str| path.split('/').nth(1).unwrap_or("").to_string();
        let text_cells: std::collections::HashSet<String> = expected.iter().filter(|(_, want)| rect_values(want).len() == 6).map(|(path, _)| cell_of(path)).collect();
        for (path, want) in expected {
            if text_cells.contains(&cell_of(path)) {
                continue;
            }
            let (want, got) = (rect_values(want), rect_values(&ours[path]));
            compared += 1;
            let same = got.len() >= 4 && (0..4).all(|k| (want[k] - got[k]).abs() < 0.01);
            if !same {
                differ.push(Miss::new(format!("{name} {path}"), fixture(name)));
            }
            if ASPECT_KNOWN.contains(&path.as_str()) {
                assert!(!same, "{name} {path} now matches the client: take it out of ASPECT_KNOWN");
                known += 1;
            } else if !same {
                misses.push(format!("{name} {path}: client {:?}, ours {got:?}", &want[..4]));
            }
        }
    }
    record("layout-autosize-aspect", compared, &differ);
    assert!(misses.is_empty(), "{} of {compared} rects differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert_eq!(known, ASPECT_KNOWN.len());
    assert!(compared >= 615, "only {compared} rects compared");
}

/// Wrapped labels in automatic frames with a UIAspectRatioConstraint against a Roblox 0.747 client
/// (data/studio/whole/autosize-aspect.json): on the axis that is not automatic a label measures against the frame's
/// base Size, so a (1, -20) label in a 240 x 60 frame of ratio 3 keeps the two lines it has at 220 px while the frame
/// is 180 wide. Rects and TextBounds within the client's whole-px TextBounds.
#[test]
fn aspect_constrained_automatic_frames_measure_text_against_their_base_size() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        eprintln!("skipped: no Studio content root (the cases need Studio's fonts)");
        return;
    }
    let studio = aspect_measured();
    let (mut compared, mut misses) = (0, Vec::new());
    for (name, source) in ASPECT_FIXTURES {
        let expected = studio["fixtures"][name].as_object().unwrap();
        let cell_of = |path: &str| path.split('/').nth(1).unwrap_or("").to_string();
        let text_cells: std::collections::HashSet<String> = expected.iter().filter(|(_, want)| rect_values(want).len() == 6).map(|(path, _)| cell_of(path)).collect();
        if text_cells.is_empty() {
            continue;
        }
        let ours = cell_rects(source, 1.5);
        for (path, want) in expected {
            if !text_cells.contains(&cell_of(path)) {
                continue;
            }
            let (want, got) = (rect_values(want), rect_values(&ours[path]));
            compared += 1;
            if !(got.len() == want.len() && (0..want.len()).all(|k| (want[k] - got[k]).abs() < 1.0)) {
                misses.push(format!("{name} {path}: client {want:?}, ours {got:?}"));
            }
        }
    }
    assert!(misses.is_empty(), "{} of {compared} rects differ from the client's:\n{}", misses.len(), misses.join("\n"));
    assert!(compared >= 79, "only {compared} rects compared");
}


/// Moving a non-scroll parent shifts its same-shape subtree via `store` -> `moved(id, false)` ->
/// `shift_children(id, false)`. Every shifted record must count under `stats.moved`, never
/// `stats.scroll_moved` or `stats.scroll_passes`, so `desktop_layout_cpu_ms` does not charge
/// a second (scroll) pass.
#[test]
fn non_scroll_parent_move_counts_moved_descendants_not_scroll_moved() {
    let (lua, engine) = start(1.0);
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    let exports = lua.create_table().expect("exports");
    env.set("Exports", exports.clone()).expect("set Exports");
    let source = r#"
        local Gui = Instance.new("ScreenGui")
        Gui.Name = "Story"
        Gui.Parent = game:GetService("CoreGui")
        local Target = Instance.new("Frame")
        Target.Size = UDim2.fromScale(1, 1)
        Target.Parent = Gui
        local Panel = Instance.new("Frame")
        Panel.Size = UDim2.fromOffset(200, 200)
        Panel.Position = UDim2.fromOffset(0, 0)
        Panel.Parent = Target
        local Wrapper = Instance.new("Frame")
        Wrapper.Size = UDim2.fromOffset(180, 180)
        Wrapper.Position = UDim2.fromOffset(10, 10)
        Wrapper.Parent = Panel
        for I = 1, 20 do
            local Child = Instance.new("Frame")
            Child.Size = UDim2.fromOffset(40, 20)
            Child.Position = UDim2.fromOffset(0, (I - 1) * 8)
            Child.Parent = Wrapper
        end
        Exports.move_panel = function(X, Y)
            Panel.Position = UDim2.fromOffset(X, Y)
        end
    "#;
    let setup = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, setup, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("setup failed: {message}");
    }
    let move_panel: LuaFunction = exports.get("move_panel").expect("move_panel fn");
    scheduler::run_until(&lua, &engine, 0.1).expect("initial layout");

    let before = super::layout::stats_snapshot(&engine);
    let call = engine_lua::globals::call(
        &lua,
        &engine,
        move_panel,
        LuaMultiValue::from_vec(vec![LuaValue::Number(40.0), LuaValue::Number(25.0)]),
    )
    .expect("move");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("move_panel failed: {message}");
    }
    super::layout::update_all(&engine);
    let after = super::layout::stats_snapshot(&engine);
    let delta = after.delta_since(&before);

    assert_eq!(delta.passes, 1, "expected 1 layout pass: {delta:?}");
    assert_eq!(delta.scroll_moved, 0, "non-scroll parent move must not increment scroll_moved: {delta:?}");
    assert_eq!(delta.scroll_passes, 0, "non-scroll parent move must not increment scroll_passes: {delta:?}");
    assert_eq!(delta.moved, 22, "expected Panel + Wrapper + 20 children moved via same_shape/shift_children: {delta:?}");
    let ms = crate::cost::desktop_layout_cpu_ms(delta);
    let expected = crate::cost::CLIENT_LAYOUT_PASS_MS + delta.stored as f64 * crate::cost::CLIENT_LAYOUT_STORED_MS + 22.0 * crate::cost::CLIENT_LAYOUT_MOVED_MS;
    assert!(
        (ms - expected).abs() < 1e-12,
        "non-scroll parent move must price one pass, its stored records and 22 moved records ({expected} ms), not a second scroll pass: got {ms} ms ({delta:?})"
    );
    drop(lua);
}

/// The objects a client lays out again although they did not change (P11b, measured in a 0.747 client, notes/cost-calibration.md
/// "Re-laid objects"): after a geometry write its whole tree (the unchanged children of every object the pass lays out, and
/// what is under them; `relaid`, `relaidUnder`), the written object's own siblings for a script's read (`relaid_near`); a Text
/// write in a fixed box, LayoutOrder without a layout object and another ScreenGui's tree none; a ZIndex write sorts the tree's
/// records again (`resorted`) without a pass.
#[test]
fn a_geometry_write_relays_its_tree_and_a_text_write_does_not() {
    let (lua, engine) = start(1.0);
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    let exports = lua.create_table().expect("exports");
    env.set("Exports", exports.clone()).expect("set Exports");
    let source = r#"
        local Gui = Instance.new("ScreenGui")
        Gui.Name = "Story"
        Gui.Parent = game:GetService("CoreGui")
        local Target = Instance.new("Frame")
        Target.Size = UDim2.fromScale(1, 1)
        Target.Parent = Gui
        local C = Instance.new("Frame")
        C.Size = UDim2.fromScale(1, 1)
        C.Parent = Target
        local Kids = {}
        for I = 1, 50 do
            local F = Instance.new("Frame")
            F.Size = UDim2.fromOffset(10, 10)
            F.Position = UDim2.fromOffset((I % 10) * 12, (I // 10) * 12)
            F.Parent = C
            Kids[I] = F
        end
        for J = 1, 4 do
            local G = Instance.new("Frame")
            G.Size = UDim2.fromScale(0.5, 0.5)
            G.Parent = Kids[2]
        end
        local Label = Instance.new("TextLabel")
        Label.Size = UDim2.fromOffset(60, 20)
        Label.Text = "A"
        Label.Parent = C
        local Grid = Instance.new("Frame")
        Grid.Size = UDim2.fromOffset(300, 300)
        Grid.Parent = Target
        Instance.new("UIGridLayout").Parent = Grid
        local Cells = {}
        for I = 1, 6 do
            local F = Instance.new("Frame")
            F.LayoutOrder = I
            F.Parent = Grid
            Cells[I] = F
        end
        local Other = Instance.new("ScreenGui")
        Other.Parent = game:GetService("CoreGui")
        for I = 1, 30 do
            Instance.new("Frame").Parent = Other
        end
        local R = 0
        Exports.resize = function() R += 1 Kids[1].Size = UDim2.fromOffset(10 + R, 10) end
        Exports.text = function() R += 1 Label.Text = "A" .. R end
        Exports.zindex = function() R += 1 Kids[3].ZIndex = 1 + R end
        Exports.order = function() R += 1 Kids[1].LayoutOrder = R end
        Exports.cellorder = function() R += 1 Cells[1].LayoutOrder = Cells[1].LayoutOrder == 1 and 0 or 1 end
    "#;
    let setup = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, setup, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("setup failed: {message}");
    }
    scheduler::run_until(&lua, &engine, 0.1).expect("initial layout");
    let step = |name: &str| {
        let f: LuaFunction = exports.get(name).expect("export");
        let before = super::layout::stats_snapshot(&engine);
        let call = engine_lua::globals::call(&lua, &engine, f, LuaMultiValue::new()).expect("call");
        if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
            panic!("{name} failed: {message}");
        }
        super::layout::update_all(&engine);
        super::layout::stats_snapshot(&engine).delta_since(&before)
    };
    // A child resized among 49 frames and a label: they are re-laid, with the 4 frames under one of them, and the grid beside
    // the container (with its 6 cells); the other ScreenGui is not
    let resize = step("resize");
    assert_eq!(resize.passes, 1, "{resize:?}");
    assert_eq!(resize.relaid, 51, "the resized frame's 50 siblings and the grid beside its container: {resize:?}");
    assert_eq!(resize.relaid_under, 4 + 6, "the frames under a sibling and the grid's cells: {resize:?}");
    assert_eq!(resize.relaid_near, 50, "a read lays out the written frame's siblings: {resize:?}");
    let ms = crate::cost::desktop_layout_cpu_ms(resize);
    let without = crate::cost::desktop_layout_cpu_ms(super::layout::Stats { relaid: 0, relaid_under: 0, ..resize });
    let priced = 51.0 * crate::cost::CLIENT_LAYOUT_RELAID_MS + 10.0 * crate::cost::CLIENT_LAYOUT_RELAID_UNDER_MS;
    assert!((ms - without - priced).abs() < 1e-12, "re-laid records are priced: {ms} vs {without} + {priced}");
    // A Text write in a fixed box: a pass, nothing re-laid
    let text = step("text");
    assert_eq!((text.passes, text.texts, text.relaid, text.relaid_under), (1, 1, 0, 0), "{text:?}");
    // LayoutOrder without a layout object: nothing re-laid; beside a UIGridLayout: the grid's other cells and the tree
    let order = step("order");
    assert_eq!(order.relaid, 0, "{order:?}");
    let cell = step("cellorder");
    assert!(cell.relaid >= 5, "a grid cell's LayoutOrder re-lays its siblings: {cell:?}");
    // A ZIndex write: no pass, the tree's records sorted again (the ScreenGui, Target, the container, 50 frames, 4 under one,
    // the label, the grid and its 6 cells)
    let z = step("zindex");
    assert_eq!(z.passes, 0, "{z:?}");
    assert_eq!(z.resorted, 1 + 1 + 1 + 50 + 4 + 1 + 1 + 6, "{z:?}");
    drop(lua);
}

/// Runs `job` (a sim job's body: `emit` prints, its result printed as `RESULT`) as a playing client's script at device
/// scale `pixel_scale` for `seconds` of frames; returns the output lines.
fn run_play_job(job: &str, pixel_scale: f64, seconds: f64) -> Vec<String> {
    run_play_job_in(job, pixel_scale, seconds, (1200.0, 900.0))
}

/// [`run_play_job`] on a screen of `viewport` logical px.
fn run_play_job_in(job: &str, pixel_scale: f64, seconds: f64, viewport: (f64, f64)) -> Vec<String> {
    let mut options = Options { mode: "play".into(), pixel_scale, ..crate::engine::options() };
    options.profile.device.viewport = Some(viewport);
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    engine_lua::start(&lua, &engine).expect("start");
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    let source = format!(
        "task.spawn(function()\n local function emit(Value) print('EMIT ' .. tostring(Value)) end\n local Result = (function()\n{job}\n end)()\n print('RESULT ' .. tostring(Result))\nend)"
    );
    let function = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("job failed: {message}");
    }
    scheduler::run_until(&lua, &engine, seconds).expect("frames");
    let lines = engine.state.borrow().output.entries.iter().map(|e| format!("{}: {}", e.kind, e.message)).collect();
    drop(lua);
    lines
}

/// StyleQueries take the sizes written before the frame's layout point, where a playing client's style pass runs (after the
/// render step's bindings and the tween step): a Size, UIScale or 0-length tween written in Stepped, PostSimulation,
/// Heartbeat, deferred work or after a task.wait reads IsActive true at the next RenderStepped, one in a binding at its own
/// render step's, one in RenderStepped, PreRender or a MessageOut handler (after the style pass) a render step later (a
/// 0.747 client, data/studio/style-query-late: every line of the 18 cases).
#[test]
fn style_queries_take_the_sizes_written_before_the_frames_layout_point() {
    let client: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/style-query-late/client.json")).expect("measurements");
    let lines = run_play_job(include_str!("../../../data/studio/style-query-late/probe.luau"), 1.0, 5.0);
    let result = lines.iter().find_map(|line| line.strip_prefix("print: RESULT ")).unwrap_or_else(|| panic!("no result: {lines:#?}"));
    let got: Vec<&str> = result.split('\n').collect();
    let want: Vec<&str> = client["lines"].as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
    let misses: Vec<String> = want.iter().zip(&got).filter(|(want, got)| want != got).map(|(want, got)| format!("client {want}\nours   {got}")).collect();
    assert_eq!(got.len(), want.len(), "{} cases, the client {}: {got:#?}", got.len(), want.len());
    assert!(misses.is_empty(), "{} of {} cases differ:\n{}", misses.len(), want.len(), misses.join("\n"));
}

/// A ScreenGui a script makes is laid out at the next frame's layout point, read or not: its objects' AbsolutePosition,
/// AbsoluteSize and TextBounds Changed fire at that frame's PreRender, an AutomaticSize label's TextBounds before its
/// AbsoluteSize, and again after a write (a 0.747 client, data/studio/gui-frame-layout: a ScreenGui in CoreGui, made at
/// script identity 8, and one in the PlayerGui log alike). A game script reaches no CoreGui, in r-interface as in a client, so the
/// PlayerGui part is replayed.
#[test]
fn new_screen_guis_lay_out_at_the_frames_layout_point() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        eprintln!("skipped: needs Studio's fonts (the labels' sizes)");
        return;
    }
    let client: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/gui-frame-layout/client.json")).expect("measurements");
    let want: Vec<&str> = client["lines"].as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
    // (the CoreGui part logs as the PlayerGui part does)
    assert_eq!(want[0].replace(" core", " player").split(" | ").skip(1).map(|e| e.split_once(' ').unwrap().1.to_string()).collect::<Vec<_>>(),
        want[1].split(" | ").skip(1).map(|e| e.split_once(' ').unwrap().1.to_string()).collect::<Vec<_>>());
    let lines = run_play_job_in(include_str!("../../../data/studio/gui-frame-layout/probe.luau"), 1.0, 3.0, (2200.0, 1300.0));
    let result = lines.iter().find_map(|line| line.strip_prefix("print: RESULT ")).unwrap_or_else(|| panic!("no result: {lines:#?}"));
    // (its CoreGui part ran with no CoreGui, unparented: laid out by its reads, its signals after them, in the next part's log)
    let player = result.split('\n').find(|line| line.contains("-- build player")).unwrap_or_else(|| panic!("no PlayerGui part: {result}"));
    let player = player.split(" | ").filter(|entry| !entry.contains(" core ")).collect::<Vec<_>>().join(" | ");
    assert_eq!(player, want[1], "the PlayerGui part");
}

/// The first TextBounds read after a write counts the whitespace run on the text's last line (`holds_text_bounds`): of two
/// runs on one line the last ("ab " -> "a b\t" is stale by the tab), and in a label wrapped at 30 px a run a wrap ends an
/// earlier line with does not count ("a  b" -> " a b" reads fresh). Every stale pair of 18 texts with two runs, in four faces,
/// unwrapped and wrapped at 300 and 30 px, at 1x and 1.5x, as a 0.747 client (data/studio/text-first-read-runs; its gui
/// moved from CoreGui to the PlayerGui, which r-interface's game scripts reach). Needs Studio's fonts.
#[test]
fn text_bounds_first_read_counts_the_last_lines_run() {
    let _whole = crate::engine::env::whole_pixel_text(); // (the client's text flag was off)
    if crate::engine::text::fonts::discover_content_root().is_none() {
        eprintln!("skipped: needs Studio's fonts");
        return;
    }
    let client: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/text-first-read-runs/client.json")).expect("measurements");
    let job = include_str!("../../../data/studio/text-first-read-runs/probe.luau")
        .replace("Gui.Parent = CoreGui", "Gui.Parent = game:GetService(\"Players\").LocalPlayer:WaitForChild(\"PlayerGui\")");
    let mut misses = Vec::new();
    for (scale, want) in client["scales"].as_object().unwrap() {
        let lines = run_play_job(&job, scale.parse().unwrap(), 6.0);
        let got: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: EMIT ")).flat_map(|chunk| chunk.split('\n')).collect();
        let want: Vec<&str> = want.as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
        assert_eq!(got.len(), want.len(), "{scale}x: {} lines, the client {}: {lines:#?}", got.len(), want.len());
        for (got, want) in got.iter().zip(&want) {
            if got != want {
                misses.push(format!("{scale}x\n  client {want}\n  ours   {got}"));
            }
        }
    }
    assert!(misses.is_empty(), "{} lines differ from the client's:\n{}", misses.len(), misses.join("\n"));
}

/// A joiner (ZWJ, ZWNJ) is one grapheme cluster with the character before it, and the cluster takes a face that has
/// both: in SourceSans, which has no joiner, "A\u{200D}" measures as Arimo's "A", "A\u{200C}B" as "A\u{200D}B", and the B
/// after a joiner stays SourceSans' (a Roblox 0.747 client, fixtures/text-probe-zwj.luau). Needs Studio's fonts.
#[test]
fn a_joiner_takes_the_character_before_it_into_a_face_that_has_both() {
    if crate::engine::text::fonts::discover_content_root().is_none() {
        eprintln!("skipped: needs Studio's fonts (SourceSans without a joiner, Arimo with one)");
        return;
    }
    let script = r#"
        return function(Target)
            local TextService = game:GetService("TextService")
            local function Width(Text, Family)
                local L = Instance.new("TextLabel")
                L.FontFace = Font.new("rbxasset://fonts/families/" .. Family .. ".json")
                L.TextSize = 32
                L.Size = UDim2.fromOffset(400, 50)
                L.Text = Text
                L.Parent = Target
                return L.TextBounds.X
            end
            print(Width("A\u{200D}", "SourceSansPro"), Width("A", "Arimo"))
            print(Width("A\u{200C}B", "SourceSansPro"), Width("A\u{200D}B", "SourceSansPro"))
            print(Width("\u{200D}B", "SourceSansPro"), Width("B", "SourceSansPro"))
            print(Width("A", "SourceSansPro") ~= Width("A", "Arimo"))
        end
    "#;
    let lines = run(script, 1.5, 0.2);
    let printed: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: ")).collect();
    assert_eq!(printed.len(), 4, "{lines:#?}");
    for pair in &printed[..3] {
        let values: Vec<&str> = pair.split(' ').collect();
        assert_eq!(values[0], values[1], "{lines:#?}");
    }
    assert_eq!(printed[3], "true", "the two faces' A differ, so the first line is not vacuous: {lines:#?}");
}

/// A UIScale in a ScreenGui scales the ScreenGui's content, its texts' TextBounds included, as a client does (a 0.747 client
/// through the sim: a 200 x 100 frame reads 300 x 150 under a ScreenGui's UIScale 1.5, a wrapped AutomaticSize Y label's
/// TextBounds 280 x 169.56 where unscaled it is 189 x 113.04, pass.rs `layout_root`). A window whose UIScale follows the
/// screen holds a UIListLayout column of wrapped AutomaticSize Y labels and of blocks sized as a game sizes its notes
/// (TextBounds over the UIScale above, again on each TextBounds change): no text runs into the block below it, at the start
/// and after the screen is resized (a window's resize, layout::resize_screen). r-interface ignored a ScreenGui's UIScale: TextBounds
/// stayed unscaled, so those blocks came out shorter than their text by the scale and the text below drew over it.
#[test]
fn a_screen_guis_ui_scale_scales_its_text_and_wrapped_blocks_keep_their_height() {
    let script = r#"
        return function(Target)
            local Gui = Instance.new("ScreenGui")
            Gui.Name = "Notes"
            Gui.IgnoreGuiInset = true
            local Scale = Instance.new("UIScale")
            Scale.Parent = Gui
            local function Fit()
                if Gui.AbsoluteSize.Y > 0 then
                    Scale.Scale = Gui.AbsoluteSize.Y / 400
                end
            end
            Gui:GetPropertyChangedSignal("AbsoluteSize"):Connect(Fit)
            local Column = Instance.new("Frame")
            Column.Size = UDim2.new(0, 300, 1, 0)
            Column.Parent = Gui
            local List = Instance.new("UIListLayout")
            List.SortOrder = Enum.SortOrder.LayoutOrder
            List.Parent = Column
            local Box = Instance.new("Frame")
            Box.Name = "Box"
            Box.Size = UDim2.fromOffset(100, 10)
            Box.LayoutOrder = 0
            Box.Parent = Column
            local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
            local function Label(Name, Words)
                local L = Instance.new("TextLabel")
                L.Name = Name
                L.FontFace = Face
                L.TextSize = 18
                L.LineHeight = 1.32
                L.TextWrapped = true
                L.TextXAlignment = Enum.TextXAlignment.Left
                L.TextYAlignment = Enum.TextYAlignment.Top
                -- (a line break in each line: lines without a font too, which wrapping adds to where one measures)
                L.Text = string.rep("words of a long paragraph\n", Words)
                return L
            end
            local Items = { Box }
            for Index = 1, 3 do
                local L = Label("Auto" .. Index, Index * 5)
                L.AutomaticSize = Enum.AutomaticSize.Y
                L.Size = UDim2.new(1, 0, 0, 0)
                L.LayoutOrder = Index
                L.Parent = Column
                table.insert(Items, L)
            end
            for Index = 4, 5 do
                local Block = Instance.new("Frame")
                Block.Name = "Block" .. Index
                Block.LayoutOrder = Index
                Block.Size = UDim2.new(1, 0, 0, 0)
                Block.Parent = Column
                -- (rich, as the game's notes: its TextBounds is the whole text's however short the box starts)
                local L = Label("Text", Index * 4)
                L.RichText = true
                L.Size = UDim2.new(1, 0, 0, 0)
                local function Resize()
                    local Height = math.ceil(L.TextBounds.Y / Scale.Scale)
                    L.Size = UDim2.new(1, 0, 0, Height)
                    Block.Size = UDim2.new(1, 0, 0, Height)
                end
                L:GetPropertyChangedSignal("TextBounds"):Connect(Resize)
                L.Parent = Block
                Resize()
                table.insert(Items, Block)
            end
            Fit()
            Gui.Parent = Target:FindFirstAncestorOfClass("ScreenGui").Parent
            local function Report(Phase)
                local Overlaps, Short = 0, 0
                for Index, Item in Items do
                    local L = if Item:IsA("TextLabel") then Item else Item:FindFirstChild("Text")
                    if L then
                        if L.AbsoluteSize.Y < L.TextBounds.Y - 0.01 then
                            Short += 1
                        end
                        local Next = Items[Index + 1]
                        if Next and L.AbsolutePosition.Y + L.TextBounds.Y > Next.AbsolutePosition.Y + 0.01 then
                            Overlaps += 1
                        end
                    end
                end
                local Last = Items[#Items]:FindFirstChild("Text")
                print(string.format("%s scale %.2f box %.2f overlaps %d short %d", Phase, Scale.Scale, Box.AbsoluteSize.X, Overlaps, Short))
                print(string.format("%s text %.2f", Phase, Last.TextBounds.Y / Scale.Scale))
            end
            task.spawn(function()
                task.wait(0.1)
                Report("start")
                task.wait(0.2)
                Report("resized")
            end)
        end
    "#;
    let directory = crate::test_dirs::unique("r-interface-screen-uiscale");
    let fonts = (crate::engine::text::fonts::discover_content_root().is_none() && crate::assets::tests::test_font().is_some()).then(|| {
        std::fs::create_dir_all(&directory).unwrap();
        crate::engine::cli::own_fonts(&directory, &crate::engine::default_repo())
    });
    let (lua, engine) = start_in(1.5, Some((800.0, 600.0)));
    if let Some(fonts) = &fonts {
        use crate::engine::GuiEngine;
        *engine.text().borrow_mut() = Some(crate::engine::text::TextEngine::new(fonts.clone()));
    }
    let module = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, module).expect("environment");
    let wrapper = format!(
        "local Story = (function() {script} end)()\n\
         local Gui = Instance.new('ScreenGui') Gui.Name = 'Story' Gui.Parent = game:GetService('CoreGui')\n\
         local Target = Instance.new('Frame') Target.Name = 'StoryTarget' Target.Size = UDim2.fromScale(1, 1)\n\
         Target.BackgroundTransparency = 1 Target.Parent = Gui\n\
         Story(Target)"
    );
    let function = lua.load(wrapper).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("test script failed: {message}");
    }
    scheduler::run_until(&lua, &engine, 0.2).expect("frames");
    super::layout::resize_screen(&engine, 1000.0, 500.0);
    scheduler::run_until(&lua, &engine, 0.5).expect("frames");
    let lines: Vec<String> = engine.state.borrow().output.entries.iter().map(|e| format!("{}: {}", e.kind, e.message)).collect();
    drop(lua);
    let _ = std::fs::remove_dir_all(&directory);
    let printed: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("print: ")).collect();
    let checks: Vec<&str> = printed.iter().copied().filter(|line| !line.contains(" text ")).collect();
    assert_eq!(checks, ["start scale 1.50 box 150.00 overlaps 0 short 0", "resized scale 1.25 box 125.00 overlaps 0 short 0"], "{lines:#?}");
    // (the last block holds its 20 lines: TextBounds measured them, in local px 18 + 19 x 18 x 1.32 or more)
    let text = |phase: &str| printed.iter().find_map(|line| line.strip_prefix(phase)?.strip_prefix(" text ")?.parse::<f64>().ok()).unwrap_or(0.0);
    assert!(text("start") > 400.0 && text("resized") > 400.0, "{lines:#?}");
}
