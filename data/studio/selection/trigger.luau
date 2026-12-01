-- U04 (pad/analog residue): the triggers ButtonL2 / ButtonR2 going down and up: UserInputService's events, a GuiObject
-- under the mouse, a ContextActionService binding passing or sinking, the legacy Mouse, against ButtonR1 / ButtonA.
local KC = Enum.KeyCode
local Offset = UDim2.fromOffset
frames(3)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
watchUIS()
local g = screen("Tr")
local A = make("TextButton", g, { Name = "A", Position = Offset(100, 100), Size = Offset(200, 100) })
local F = make("Frame", g, { Name = "F", Position = Offset(400, 100), Size = Offset(200, 100) })
for _, o in { A, F } do
	for _, s in { "InputBegan", "InputChanged", "InputEnded" } do
		connect(o[s], function(io)
			if io.UserInputType ~= Enum.UserInputType.MouseMovement then
				ev(o.Name .. "." .. s, io)
			end
		end)
	end
end
local Mouse = player:GetMouse()
for _, s in { "KeyDown", "KeyUp" } do
	connect(Mouse[s], function(k)
		ev("Mouse." .. s .. " " .. string.byte(k))
	end)
end
local function pad(label, code)
	VIM:HandleGamepadButtonInput(0, code, 1)
	take(label .. " " .. code.Name .. " down")
	VIM:HandleGamepadButtonInput(0, code, 0)
	take(label .. " " .. code.Name .. " up")
end
local function at(x, y)
	VIM:SendMouseMoveEvent(x, y, game)
	frames(3)
	table.clear(Events)
end
local function bind(result)
	CAS:UnbindAllActions()
	if result then
		for _, code in { KC.ButtonL2, KC.ButtonR2, KC.ButtonR1 } do
			CAS:BindAction("b" .. code.Name, function(name, state, io)
				ev("CAS." .. name .. ":" .. state.Name, io)
				return result
			end, false, code)
		end
	end
	frames(2)
	table.clear(Events)
end
for _, result in { false, Pass, Sink } do
	local tag = if result == Pass then "pass" elseif result == Sink then "sink" else "unbound"
	bind(result)
	at(200, 150)
	for _, code in { KC.ButtonR2, KC.ButtonL2, KC.ButtonR1 } do
		pad(tag .. " over A", code)
	end
	at(500, 150)
	pad(tag .. " over F", KC.ButtonR2)
	at(790, 590)
	pad(tag .. " over nothing", KC.ButtonR2)
end
CAS:UnbindAllActions()
-- a trigger held while another goes down; R2 down twice
at(790, 590)
VIM:HandleGamepadButtonInput(0, KC.ButtonR2, 1)
VIM:HandleGamepadButtonInput(0, KC.ButtonL2, 1)
take("R2 and L2 down in a frame")
VIM:HandleGamepadButtonInput(0, KC.ButtonR2, 1)
take("R2 down again")
VIM:HandleGamepadButtonInput(0, KC.ButtonR2, 0)
VIM:HandleGamepadButtonInput(0, KC.ButtonL2, 0)
take("both up")
-- a selected button: ButtonR2 with A selected and the mouse elsewhere
GuiService.SelectedObject = A
frames(2)
table.clear(Events)
pad("A selected", KC.ButtonR2)
GuiService.SelectedObject = nil
frames(2)
-- control: other pad buttons and a keyboard key over the hovered A and F, nothing selected
at(200, 150)
for _, code in { KC.ButtonB, KC.ButtonX, KC.DPadLeft, KC.ButtonA } do
	pad("over A", code)
end
VIM:SendKeyEvent(true, KC.K, false, game)
take("over A K down")
VIM:SendKeyEvent(false, KC.K, false, game)
take("over A K up")
at(500, 150)
pad("over F", KC.ButtonB)
VIM:SendKeyEvent(true, KC.K, false, game)
take("over F K down")
VIM:SendKeyEvent(false, KC.K, false, game)
take("over F K up")
return finish()
