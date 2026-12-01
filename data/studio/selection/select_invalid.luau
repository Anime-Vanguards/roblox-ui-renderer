-- U04: a script's selection of something that cannot be selected (does it hold, go to a neighbour, or to nil, and when),
-- GuiState read right after a removal's reselection, and whether that reselection sends the navigation's Cancels.
local Offset = UDim2.fromOffset
local KC = Enum.KeyCode
frames(3)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
-- (a session's first selection is its own: one made and cleared first)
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
local function short(o)
	return o and o.Name or "nil"
end
local Mark = Instance.new("BindableEvent")
connect(Mark.Event, function(tag)
	ev("mark " .. tag)
end)
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("GS.Selected=" .. short(GuiService.SelectedObject))
end)
local function scene(list)
	local g = screen("Si")
	local g2 = screen("Si2")
	g2.Enabled = false
	local made = { G = g, G2 = g2 }
	for _, spec in list do
		local parent = spec[7] and made[spec[7]] or g
		local o = make(spec[8] or "TextButton", parent, { Name = spec[1], Position = Offset(spec[2], spec[3]), Size = Offset(spec[4] or 100, spec[5] or 40) })
		for k, v in spec[6] or {} do
			o[k] = v
		end
		connect(o.SelectionGained, function()
			ev(o.Name .. ".Gained")
		end)
		connect(o.SelectionLost, function()
			ev(o.Name .. ".Lost")
		end)
		made[spec[1]] = o
	end
	return made
end
local function case(label, list, start, act)
	local made = scene(list)
	frames(2)
	GuiService.SelectedObject = start and made[start] or nil
	frames(3)
	table.clear(Events)
	Mark:Fire("before")
	act(made)
	local now = short(GuiService.SelectedObject)
	Mark:Fire("after")
	frames(3)
	log(label .. " -> " .. now .. " (then " .. short(GuiService.SelectedObject) .. ") | " .. table.concat(Events, ", "))
	table.clear(Events)
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	made.G2:Destroy()
	frames(2)
	table.clear(Events)
end
local function pick(name)
	return function(made)
		GuiService.SelectedObject = made[name]
	end
end
local base = { { "S", 350, 280 }, { "R", 480, 280 } }
local function with(spec)
	local list = { { "S", 350, 280 }, { "R", 480, 280 } }
	table.insert(list, spec)
	return list
end
for _, start in { false, "S" } do
	local tag = start and "from S" or "from nil"
	case(tag .. ": a TextLabel", with({ "X", 350, 420, nil, nil, nil, nil, "TextLabel" }), start, pick("X"))
	case(tag .. ": an unselectable button", with({ "X", 350, 420, nil, nil, { Selectable = false } }), start, pick("X"))
	case(tag .. ": a hidden button", with({ "X", 350, 420, nil, nil, { Visible = false } }), start, pick("X"))
	case(tag .. ": a non-interactable button", with({ "X", 350, 420, nil, nil, { Interactable = false } }), start, pick("X"))
	case(tag .. ": an off-screen button", with({ "X", 900, 280 }), start, pick("X"))
	case(tag .. ": a button in a disabled ScreenGui", with({ "X", 350, 420, nil, nil, nil, "G2" }), start, pick("X"))
	case(tag .. ": a Frame", with({ "X", 350, 420, nil, nil, nil, nil, "Frame" }), start, pick("X"))
	case(tag .. ": a button made this step", base, start, function(made)
		local b = make("TextButton", made.G, { Name = "New", Position = Offset(350, 420), Size = Offset(100, 40) })
		GuiService.SelectedObject = b
	end)
end
case("GuiState read after a removal", base, "S", function(made)
	made.S.Visible = false
	ev("R.GuiState " .. made.R.GuiState.Name .. ", S.GuiState " .. made.S.GuiState.Name)
end)
-- the navigation's Cancels: a binding of DPadUp and ButtonA (Pass), S destroyed (to R), S hidden, then a script's nil and a pick
local function h(name, state)
	if state == Enum.UserInputState.Cancel then
		ev("CAS." .. name .. ":Cancel sel=" .. short(GuiService.SelectedObject))
	end
	return Enum.ContextActionResult.Pass
end
CAS:BindAction("DPadUp", h, false, KC.DPadUp)
CAS:BindAction("ButtonA", h, false, KC.ButtonA)
case("cancels: destroy S (to R)", base, "S", function(made)
	made.S:Destroy()
end)
case("cancels: hide S (to R)", base, "S", function(made)
	made.S.Visible = false
end)
case("cancels: destroy S alone (to nil)", { { "S", 350, 280 } }, "S", function(made)
	made.S:Destroy()
end)
case("cancels: script nil then R", base, "S", function(made)
	GuiService.SelectedObject = nil
	GuiService.SelectedObject = made.R
end)
CAS:UnbindAllActions()
return finish()
