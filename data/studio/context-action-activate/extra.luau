--! common
-- E10 extra: what a bound key's activation is made of (a second walk of the bindings, the GUI under the mouse, the legacy Mouse),
-- its sinks, duplicates, a pad's, and which tool after Character writes
local character = rig("XChar")
player.Character = character
local Mouse = player:GetMouse()
for _, s in { "Button1Down", "Button1Up", "KeyDown", "KeyUp" } do
	connect(Mouse[s], function(a)
		ev("Mouse." .. s .. (if type(a) == "string" then " " .. string.format("%q", a) else ""))
	end)
end
connect(UIS.LastInputTypeChanged, function(t) ev("LastInputType " .. t.Name) end)
local A = tool("A")
A.Parent = character
local g = screen("X")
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
	connect(o.InputBegan, function(io) ev(name .. ".InputBegan " .. io.UserInputType.Name .. " " .. io.KeyCode.Name) end)
	connect(o.InputEnded, function(io) ev(name .. ".InputEnded " .. io.UserInputType.Name .. " " .. io.KeyCode.Name) end)
	return o
end
obj("Frame", "Frame", 0, { Active = false })
obj("TextButton", "Button", 300, {})
frames(5)
watchUIS()
local function io(tag, result)
	return function(_, state, o)
		ev(`{tag}:{state.Name} {o.UserInputType.Name} {o.KeyCode.Name} {o.UserInputState.Name}`)
		return result
	end
end
move(400, 500) frames(2)
CAS:BindActivate(T.Keyboard, KC.F)
table.clear(Events)
-- 1. the second walk's InputObject, a binding of F alone and one of MouseButton1 alone
CAS:BindAction("KF", io("KF", Pass), false, KC.F)
CAS:BindAction("MB", io("MB", Pass), false, T.MouseButton1)
take("bound")
press("F, two bindings", KC.F)
-- 2. pressed held: the mouse buttons a script reads
key(true, KC.F) frames(2)
ev(`held: IsMouseButtonPressed(MB1) {UIS:IsMouseButtonPressed(T.MouseButton1)} buttons {#UIS:GetMouseButtonsPressed()} keys {#UIS:GetKeysPressed()}`)
clean() take("F held")
key(false, KC.F) frames(2) clean() take("F released")
-- 3. the MouseButton1 binding sinks
CAS:BindAction("MB", io("MB", Sink), false, T.MouseButton1)
press("F, MouseButton1 sunk", KC.F)
CAS:BindAction("MB", io("MB", Pass), false, T.MouseButton1)
-- 4. over a plain Frame and over a button, with both bindings
move(40, 140) frames(2) table.clear(Events)
press("F over Frame", KC.F)
move(340, 140) frames(2) table.clear(Events)
press("F over Button", KC.F)
click("MB1 over Button", 0, 340, 140)
move(400, 500) frames(2) table.clear(Events)
CAS:UnbindAction("KF")
CAS:UnbindAction("MB")
take("unbound")
-- 5. F bound twice in one call: each binding activates
CAS:BindActivate(T.Keyboard, KC.F, KC.F)
press("F twice", KC.F)
move(340, 140) frames(2) table.clear(Events)
press("F twice over Button", KC.F)
move(400, 500) frames(2) table.clear(Events)
CAS:UnbindAllActions()
-- 6. a pad's bound button over the button and over nothing
VIM:HandleGamepadConnect(0)
frames(5)
CAS:BindActivate(T.Gamepad1, KC.ButtonX)
table.clear(Events)
padTry("X", { KC.ButtonX })
move(340, 140) frames(2) table.clear(Events)
padTry("X over Button", { KC.ButtonX })
move(400, 500) frames(2) table.clear(Events)
CAS:UnbindAllActions()
CAS:BindActivate(T.Keyboard, KC.F)
-- 7. Character written away and back with the tool still in the first character
player.Character = nil frames(2) take("Character nil")
try("Character nil", { KC.F })
player.Character = character frames(2) take("Character back")
try("Character back", { KC.F })
A.Parent = nil frames(2) A.Parent = character frames(2) take("A out and in")
local other = rig("XOther")
player.Character = other frames(2) take("Character = XOther")
player.Character = character frames(2) take("Character back")
try("after XOther, A untouched", { KC.F })
-- 8. the tool's own Activate while a bound key holds it
key(true, KC.F) frames(2) clean() take("F down")
A:Deactivate() A:Activate() frames(2) take("Deactivate, Activate in script")
key(false, KC.F) frames(2) clean() take("F up")
CAS:UnbindActivate(T.Keyboard, KC.F)
player.Character = nil
return finish()
