-- BindActivate / UnbindActivate: which input activates the local tool
local T = Enum.UserInputType
local K = Enum.KeyCode
watchUIS()
local character = Instance.new("Model")
make("Humanoid", character, {})
make("Part", character, { Name = "HumanoidRootPart", Anchored = true })
character.Parent = workspace
table.insert(Guis, character)
player.Character = character
local tool = make("Tool", nil, { Name = "Tool", RequiresHandle = false })
connect(tool.Activated, function() ev("Activated") end)
connect(tool.Deactivated, function() ev("Deactivated") end)
tool.Parent = character
move(400, 500)
frames(10)
table.clear(Events)
local function clean()
	for i = #Events, 1, -1 do
		if string.find(Events[i], "^UIS.InputChanged") then
			table.remove(Events, i)
		else
			Events[i] = string.gsub(Events[i], "IO%[(%w+) (%w+) (%w+) .-%]", "%1 %2 %3")
		end
	end
end
local function press(label, code)
	key(true, code) frames(2) clean() take(label .. " down")
	key(false, code) frames(2) clean() take(label .. " up")
end
local function click(label, b)
	button(true, 400, 500, b) frames(2) clean() take(`{label} {b} down`)
	button(false, 400, 500, b) frames(2) clean() take(`{label} {b} up`)
end
click("default", 0)
click("default", 1)
press("default F", K.F)
press("default Space", K.Space)
CAS:UnbindActivate(T.MouseButton1)
click("MouseButton1 unbound", 0)
CAS:BindActivate(T.MouseButton1)
click("MouseButton1 bound", 0)
CAS:BindActivate(T.MouseButton2)
click("MouseButton2 bound", 1)
CAS:UnbindActivate(T.MouseButton2)
click("MouseButton2 unbound", 1)
CAS:BindActivate(T.Keyboard, K.F, K.G)
press("F of F, G", K.F)
press("G of F, G", K.G)
press("H of F, G", K.H)
CAS:UnbindActivate(T.Keyboard, K.F)
press("F, F unbound", K.F)
press("G, F unbound", K.G)
CAS:UnbindActivate(T.Keyboard)
press("G, Keyboard unbound", K.G)
CAS:UnbindActivate(T.Keyboard, K.G)
CAS:BindActivate(T.Keyboard)
press("F, Keyboard bound", K.F)
CAS:UnbindActivate(T.Keyboard)
CAS:BindActivate(T.Keyboard, K.F)
CAS:BindActivate(T.Keyboard, K.F)
CAS:UnbindActivate(T.Keyboard, K.F)
press("F bound twice, unbound once", K.F)
CAS:UnbindActivate(T.Keyboard, K.F)
CAS:BindActivate(T.Gamepad1, K.F)
press("F bound as a gamepad's", K.F)
CAS:UnbindActivate(T.Gamepad1, K.F)
CAS:BindActivate(T.Keyboard, K.F)
-- with actions
CAS:BindAction("S", handler("S", Sink), false, K.F)
press("F, an action sinks it", K.F)
CAS:BindAction("S", handler("S", Pass), false, K.F)
press("F, an action passes it", K.F)
CAS:UnbindAction("S")
CAS:UnbindAllActions()
press("F after UnbindAllActions", K.F)
table.clear(Events)
-- held while unbound, the tool put away while held
key(true, K.F) frames(2) clean() take("held")
CAS:UnbindActivate(T.Keyboard, K.F) take("unbound while held")
key(false, K.F) frames(2) clean() take("released")
CAS:BindActivate(T.Keyboard, K.F)
key(true, K.F) frames(2) clean() take("held")
tool.Parent = nil take("tool put away while held")
key(false, K.F) frames(2) clean() take("released")
press("no tool", K.F)
tool.Parent = character
frames(3)
tool.Enabled = false
press("disabled", K.F)
tool.Enabled = true
tool.ManualActivationOnly = true
press("ManualActivationOnly", K.F)
click("ManualActivationOnly", 0)
tool.ManualActivationOnly = false
tool.RequiresHandle = true
press("needs a handle", K.F)
tool.RequiresHandle = false
tool.Parent = nil
frames(2)
tool.Parent = character
frames(2)
table.clear(Events)
-- a second tool
local second = make("Tool", nil, { Name = "Second", RequiresHandle = false })
connect(second.Activated, function() ev("Second.Activated") end)
second.Parent = character
frames(2)
press("two tools", K.F)
tool.Parent = nil
frames(2)
press("the second alone", K.F)
second.Parent = nil
tool.Parent = character
frames(2)
-- a character that is not in the Workspace
character.Parent = nil
press("no Workspace", K.F)
character.Parent = workspace
frames(2)
-- a GUI's press
local g = screen("A")
local b = make("TextButton", g, { Name = "Btn", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100) })
frames(3)
move(150, 150) frames(2) table.clear(Events)
button(true, 150, 150, 0) frames(2) clean() take("over a button down")
button(false, 150, 150, 0) frames(2) clean() take("over a button up")
local box = make("TextBox", g, { Name = "Box", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100) })
box:CaptureFocus()
frames(2)
table.clear(Events)
press("focused box", K.F)
box:ReleaseFocus()
frames(2)
CAS:UnbindActivate(T.Keyboard, K.F)
tool.Parent = nil
player.Character = nil
return finish()
