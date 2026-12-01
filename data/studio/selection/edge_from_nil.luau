-- U04: the nearest search's screen edge (candidates partly off the screen), and which objects a script's selection made
-- from nothing does not keep (a TextLabel moved to its nearest neighbour in a4 / a5; a Frame and an unselectable button
-- stayed).
local Offset = UDim2.fromOffset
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
local function short(o)
	return o and o.Name or "nil"
end
local function scene(list)
	local g = screen("Ed")
	local made = { G = g }
	for _, spec in list do
		local o = make(spec[8] or "TextButton", g, { Name = spec[1], Position = Offset(spec[2], spec[3]), Size = Offset(spec[4] or 100, spec[5] or 40) })
		for k, v in spec[6] or {} do
			o[k] = v
		end
		made[spec[1]] = o
	end
	return made
end
local function hide(label, list)
	local made = scene(list)
	frames(2)
	GuiService.SelectedObject = made.S
	frames(3)
	made.S.Visible = false
	log(label .. " -> " .. short(GuiService.SelectedObject))
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	frames(2)
end
local S, Far = { "S", 350, 280 }, { "Far", 350, 520 }
hide("edge: centre 770 (720..820) vs Far", { S, { "E", 720, 280 }, Far })
hide("edge: centre 799 (749..849) vs Far", { S, { "E", 749, 280 }, Far })
hide("edge: centre 800 (750..850) vs Far", { S, { "E", 750, 280 }, Far })
hide("edge: whole 690..790 vs Far", { S, { "E", 690, 280 }, Far })
hide("edge: centre y 599 (579..619) vs Far", { S, { "E", 350, 579 }, { "Far", 100, 120 } })
hide("edge: left centre 1 (-49..51) vs Far", { S, { "E", -49, 280 }, Far })
hide("edge: left centre 0 (-50..50) vs Far", { S, { "E", -50, 280 }, Far })
-- from nothing: which classes a script's selection keeps (X near S; S the nearest valid button)
local function pick(label, spec)
	local made = scene({ { "S", 350, 280 }, spec })
	frames(2)
	GuiService.SelectedObject = made.X
	local now = short(GuiService.SelectedObject)
	frames(3)
	log(label .. " -> " .. now .. " (then " .. short(GuiService.SelectedObject) .. ", X.GuiState " .. made.X.GuiState.Name .. ")")
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	frames(2)
end
pick("from nil: TextLabel", { "X", 350, 420, nil, nil, nil, nil, "TextLabel" })
pick("from nil: TextLabel Selectable", { "X", 350, 420, nil, nil, { Selectable = true }, nil, "TextLabel" })
pick("from nil: ImageLabel", { "X", 350, 420, nil, nil, nil, nil, "ImageLabel" })
pick("from nil: Frame", { "X", 350, 420, nil, nil, nil, nil, "Frame" })
pick("from nil: Frame Active", { "X", 350, 420, nil, nil, { Active = true }, nil, "Frame" })
pick("from nil: TextBox unselectable", { "X", 350, 420, nil, nil, { Selectable = false }, nil, "TextBox" })
pick("from nil: ImageButton unselectable", { "X", 350, 420, nil, nil, { Selectable = false }, nil, "ImageButton" })
pick("from nil: TextButton unselectable", { "X", 350, 420, nil, nil, { Selectable = false }, nil, "TextButton" })
pick("from nil: TextLabel hidden", { "X", 350, 420, nil, nil, { Visible = false }, nil, "TextLabel" })
pick("from nil: TextLabel far", { "X", 650, 80, nil, nil, nil, nil, "TextLabel" })
return finish()
