-- U04: a selected object's GuiState and the mouse: selected first then hovered and left (the input probe's E), hovered then
-- selected and left (order.luau's B), left twice, reselected after the leave, and the D-pad moving away while hovered.
local Offset = UDim2.fromOffset
local KC = Enum.KeyCode
frames(3)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
do
	local w = make("TextButton", screen("Warm"), { Size = UDim2.fromOffset(50, 50) })
	frames(2)
	GuiService.SelectedObject = w
	frames(2)
	GuiService.SelectedObject = nil
	frames(2)
	w.Parent:Destroy()
	frames(2)
end
local g = screen("Hv")
local A = make("TextButton", g, { Name = "A", Position = Offset(100, 100), Size = Offset(200, 60) })
local B = make("TextButton", g, { Name = "B", Position = Offset(400, 100), Size = Offset(200, 60) })
for _, b in { A, B } do
	connect(b:GetPropertyChangedSignal("GuiState"), function()
		ev(b.Name .. ".GuiState=" .. b.GuiState.Name)
	end)
end
local function at(x, y, label)
	VIM:SendMouseMoveEvent(x, y, game)
	take(label .. " (A " .. A.GuiState.Name .. ", B " .. B.GuiState.Name .. ")")
end
at(700, 500, "away")
GuiService.SelectedObject = A
take("select A")
at(200, 130, "onto A")
at(700, 500, "off A")
at(200, 130, "onto A again")
at(700, 500, "off A again")
take("later (A " .. A.GuiState.Name .. ")")
GuiService.SelectedObject = nil
take("clear")
GuiService.SelectedObject = A
take("select A again (A " .. A.GuiState.Name .. ")")
at(200, 130, "onto A")
VIM:HandleGamepadButtonInput(0, KC.DPadRight, 1)
take("DPadRight A->B while on A")
VIM:HandleGamepadButtonInput(0, KC.DPadRight, 0)
take("up")
at(500, 130, "onto B")
at(700, 500, "off B")
VIM:HandleGamepadButtonInput(0, KC.DPadLeft, 1)
take("DPadLeft B->A")
VIM:HandleGamepadButtonInput(0, KC.DPadLeft, 0)
take("up")
VIM:HandleGamepadButtonInput(0, KC.DPadRight, 1)
take("DPadRight A->B (B was left)")
VIM:HandleGamepadButtonInput(0, KC.DPadRight, 0)
take("up (A " .. A.GuiState.Name .. ", B " .. B.GuiState.Name .. ")")
GuiService.SelectedObject = nil
take("end")
return finish()
