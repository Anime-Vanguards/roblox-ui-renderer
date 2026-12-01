--! common
-- E10 gui: a click or a bound key over GUI objects with a tool equipped
local character = rig("GuiChar")
player.Character = character
local A = tool("A")
A.Parent = character
local g = screen("E10")
local function obj(class, name, x, props)
	local o = make(class, g, { Name = name, Position = UDim2.fromOffset(x, 100), Size = UDim2.fromOffset(80, 80) })
	for k, v in props or {} do
		o[k] = v
	end
	for _, s in { "MouseButton1Down", "MouseButton1Up", "MouseButton1Click", "Activated" } do
		local ok, signal = pcall(function() return o[s] end)
		if ok and typeof(signal) == "RBXScriptSignal" then
			connect(signal, function()
				ev(name .. "." .. s)
			end)
		end
	end
	return o
end
obj("Frame", "Frame", 0, { Active = false })
obj("Frame", "ActiveFrame", 100, { Active = true })
obj("TextLabel", "Label", 200, {})
obj("TextButton", "Button", 300, {})
obj("TextButton", "InactiveButton", 400, { Active = false })
obj("ImageButton", "Image", 500, {})
obj("Frame", "Hidden", 600, { Active = true, Visible = false })
frames(5)
watchUIS()
CAS:BindActivate(T.Keyboard, KC.F)
for _, at in { { "Frame", 40 }, { "ActiveFrame", 140 }, { "Label", 240 }, { "Button", 340 }, { "InactiveButton", 440 }, { "Image", 540 }, { "Hidden", 640 }, { "nothing", 740 } } do
	move(at[2], 140) frames(2) table.clear(Events)
	click("MB1 over " .. at[1], 0, at[2], 140)
	press("F over " .. at[1], KC.F)
end
CAS:UnbindActivate(T.Keyboard, KC.F)
player.Character = nil
return finish()
