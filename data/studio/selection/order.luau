-- U04 (IN3d): the order of a selection's signals and GuiState changes, on the objects and their GuiBase2d ancestors, and
-- what SelectedObject and the GuiStates read inside each handler. Moves: a script's start, the D-pad between siblings, to
-- another Frame, to another ScreenGui, the stick, a script's move, ButtonSelect's clear and pick, GuiService:Select, a
-- script's clear; a hovered new selection; a handler that moves the selection again.
local KC = Enum.KeyCode
local Offset = UDim2.fromOffset
frames(3)

VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
local g1 = screen("G1")
local P = make("Frame", g1, { Name = "P", Position = Offset(100, 100), Size = Offset(600, 160) })
local A = make("TextButton", P, { Name = "A", Position = Offset(40, 40), Size = Offset(100, 40) })
local B = make("TextButton", P, { Name = "B", Position = Offset(240, 40), Size = Offset(100, 40) })
local Q = make("Frame", g1, { Name = "Q", Position = Offset(100, 300), Size = Offset(400, 120) })
local C = make("TextButton", Q, { Name = "C", Position = Offset(240, 40), Size = Offset(100, 40) })
local g2 = screen("G2")
local D = make("TextButton", g2, { Name = "D", Position = Offset(600, 340), Size = Offset(100, 40) })
local buttons = { A, B, C, D }
local function short(o)
	return o and o.Name or "nil"
end
local function snap()
	local parts = { "sel=" .. short(GuiService.SelectedObject) }
	for _, b in buttons do
		table.insert(parts, b.Name .. string.sub(b.GuiState.Name, 1, 1))
	end
	return table.concat(parts, " ")
end
local Reselect = nil -- a handler that moves the selection again: {object, signal, target}
for _, o in { g1, P, A, B, Q, C, g2, D } do
	connect(o.SelectionChanged, function(am, prev, new)
		ev(string.format("%s.SC(%s,%s,%s) {%s}", o.Name, tostring(am), short(prev), short(new), snap()))
	end)
end
for _, b in buttons do
	connect(b.SelectionGained, function(dir)
		ev(string.format("%s.Gained(%s) {%s}", b.Name, fmt(dir), snap()))
		if Reselect and Reselect[1] == b and Reselect[2] == "Gained" then
			local target = Reselect[3]
			Reselect = nil
			GuiService.SelectedObject = target
		end
	end)
	connect(b.SelectionLost, function(dir)
		ev(string.format("%s.Lost(%s) {%s}", b.Name, fmt(dir), snap()))
	end)
	connect(b:GetPropertyChangedSignal("GuiState"), function()
		ev(string.format("%s.GuiState=%s {%s}", b.Name, b.GuiState.Name, snap()))
	end)
end
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev(string.format("GS.Selected=%s {%s}", short(GuiService.SelectedObject), snap()))
end)
local function pad(code)
	VIM:HandleGamepadButtonInput(0, code, 1)
	take(code.Name .. " down")
	VIM:HandleGamepadButtonInput(0, code, 0)
	take(code.Name .. " up")
end
frames(2)
-- a first selection (a keyboard-and-mouse client's first one is its own), then nothing selected
GuiService.SelectedObject = A
frames(2)
GuiService.SelectedObject = nil
take("warm-up")

GuiService.SelectedObject = A
ev("(after the write) {" .. snap() .. "}")
take("script nil->A")
pad(KC.DPadRight) -- A -> B (siblings in P)
pad(KC.DPadDown) -- B -> C (Q)
pad(KC.DPadRight) -- C -> D (G2)
GuiService.SelectedObject = A
ev("(after the write) {" .. snap() .. "}")
take("script D->A")
VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 1, 0, 0)
take("stick right A->B")
VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 0, 0, 0)
take("stick rest")
GuiService.SelectedObject = A
ev("(after the write) {" .. snap() .. "}")
take("script B->A")
pad(KC.ButtonSelect) -- clear
pad(KC.ButtonSelect) -- pick
GuiService.SelectedObject = nil
ev("(after the write) {" .. snap() .. "}")
take("script ->nil")
GuiService:Select(Q)
ev("(after the call) {" .. snap() .. "}")
take("Select(Q)")
-- a hovered new selection: the mouse over B, then the D-pad from A to B
GuiService.SelectedObject = A
take("script ->A")
VIM:SendMouseMoveEvent(340, 160, game)
take("mouse over B")
pad(KC.DPadRight)
VIM:SendMouseMoveEvent(780, 580, game)
take("mouse away")
-- a SelectionGained handler that moves the selection on (B's Gained selects C)
GuiService.SelectedObject = A
take("script ->A again")
Reselect = { B, "Gained", C }
pad(KC.DPadRight)
take("after the handler's move")
GuiService.SelectedObject = nil
take("end")
return finish()
