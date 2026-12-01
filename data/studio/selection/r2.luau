-- U04 (IN3 residue "R2 selecting the hovered element"): what ButtonR2 (and L2, R1, ButtonX) does to the selection with the
-- mouse over a button, over a frame, over nothing, with and without something selected; gameProcessed.
local KC = Enum.KeyCode
local Offset = UDim2.fromOffset
frames(3)
log("device", UIS.GamepadEnabled, UIS.KeyboardEnabled, UIS.MouseEnabled, UIS.TouchEnabled)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
watchUIS()
local g = screen("R2")
local A = make("TextButton", g, { Name = "A", Position = Offset(100, 100), Size = Offset(100, 40) })
local B = make("TextButton", g, { Name = "B", Position = Offset(400, 100), Size = Offset(100, 40) })
local F = make("Frame", g, { Name = "F", Position = Offset(100, 300), Size = Offset(200, 100) })
local SF = make("Frame", g, { Name = "SF", Position = Offset(400, 300), Size = Offset(200, 100), Selectable = true })
local function short(o)
	return o and o.Name or "nil"
end
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("GS.Selected=" .. short(GuiService.SelectedObject))
end)
for _, o in { A, B, F, SF } do
	connect(o.SelectionGained, function(dir)
		ev(o.Name .. ".Gained(" .. dir.Name .. ")")
	end)
	connect(o.SelectionLost, function(dir)
		ev(o.Name .. ".Lost(" .. dir.Name .. ")")
	end)
end
for _, b in { A, B } do
	connect(b.Activated, function()
		ev(b.Name .. ".Activated")
	end)
end
local function pad(label, code)
	VIM:HandleGamepadButtonInput(0, code, 1)
	take(label .. " " .. code.Name .. " down")
	VIM:HandleGamepadButtonInput(0, code, 0)
	take(label .. " " .. code.Name .. " up")
	log("  sel=" .. short(GuiService.SelectedObject))
end
local function at(x, y)
	VIM:SendMouseMoveEvent(x, y, game)
	frames(3)
	table.clear(Events)
end
for _, code in { KC.ButtonR2, KC.ButtonL2, KC.ButtonR1, KC.ButtonX } do
	GuiService.SelectedObject = nil
	at(150, 120)
	pad("over A, nothing selected", code)
	GuiService.SelectedObject = nil
	at(500, 350)
	pad("over SF (selectable frame), nothing selected", code)
	GuiService.SelectedObject = nil
	at(200, 350)
	pad("over F (frame), nothing selected", code)
	GuiService.SelectedObject = nil
	at(700, 550)
	pad("over nothing, nothing selected", code)
	GuiService.SelectedObject = A
	at(450, 120)
	pad("over B, A selected", code)
	GuiService.SelectedObject = A
	at(700, 550)
	pad("over nothing, A selected", code)
end
GuiService.SelectedObject = nil
return finish()
