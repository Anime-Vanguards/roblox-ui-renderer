-- U04 (IN3 target removal, r-interface SELECTION-DESTROY-RESELECT): what a client selects when the selected object is destroyed,
-- unparented, hidden, made unselectable or non-interactable, with neighbours in different places; when (inside the write,
-- or later in the frame), with which signals and directions; with and without a gamepad connected.
local Offset = UDim2.fromOffset
frames(3)

GuiService.SelectedObject = nil
local function short(o)
	return o and o.Name or "nil"
end
local Marks = false
connect(RunService.RenderStepped, function()
	if Marks then
		ev("RS")
	end
end)
connect(RunService.Heartbeat, function()
	if Marks then
		ev("HB")
	end
end)
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("GS.Selected=" .. short(GuiService.SelectedObject))
end)
-- a scene: the selected S and the named neighbours {name, x, y, w, h, props}
local function scene(list)
	local g = screen("Rm")
	local made = {}
	for _, spec in list do
		local b = make("TextButton", g, { Name = spec[1], Position = Offset(spec[2], spec[3]), Size = Offset(spec[4] or 100, spec[5] or 40) })
		for k, v in spec[6] or {} do
			b[k] = v
		end
		connect(b.SelectionGained, function(dir)
			ev(b.Name .. ".Gained(" .. dir.Name .. ") sel=" .. short(GuiService.SelectedObject))
		end)
		connect(b.SelectionLost, function(dir)
			ev(b.Name .. ".Lost(" .. dir.Name .. ") sel=" .. short(GuiService.SelectedObject))
		end)
		connect(b:GetPropertyChangedSignal("GuiState"), function()
			ev(b.Name .. ".GuiState=" .. b.GuiState.Name)
		end)
		made[spec[1]] = b
	end
	connect(g.SelectionChanged, function(am, prev, new)
		ev(string.format("Rm.SC(%s,%s,%s)", tostring(am), short(prev), short(new)))
	end)
	return g, made
end
local function case(label, list, act)
	local g, made = scene(list)
	frames(2)
	GuiService.SelectedObject = made.S
	frames(3)
	table.clear(Events)
	Marks = true
	act(made.S, made)
	ev("(after) sel=" .. short(GuiService.SelectedObject))
	frames(3)
	Marks = false
	log(label .. " -> " .. short(GuiService.SelectedObject) .. " | " .. table.concat(Events, ", "))
	table.clear(Events)
	GuiService.SelectedObject = nil
	frames(1)
	g:Destroy()
	frames(2)
	table.clear(Events)
end
local Destroy = function(s)
	s:Destroy()
end
local Unparent = function(s)
	s.Parent = nil
end
local Hide = function(s)
	s.Visible = false
end
local Unselectable = function(s)
	s.Selectable = false
end
local NonInteractable = function(s)
	s.Interactable = false
end
local Offscreen = function(s)
	s.Position = Offset(-500, 280)
end
local function cases(tag)
	-- one neighbour each side, near and far
	local R = { { "S", 350, 280 }, { "R", 550, 280 } }
	case(tag .. " destroy, R beside", R, Destroy)
	case(tag .. " unparent, R beside", R, Unparent)
	case(tag .. " hide, R beside", R, Hide)
	case(tag .. " unselectable, R beside", R, Unselectable)
	case(tag .. " non-interactable, R beside", R, NonInteractable)
	case(tag .. " off screen, R beside", R, Offscreen)
	case(tag .. " destroy, alone", { { "S", 350, 280 } }, Destroy)
	case(tag .. " hide, alone", { { "S", 350, 280 } }, Hide)
	-- which neighbour: nearest, top-left, SelectionOrder, creation order, direction
	local four = { { "S", 350, 280 }, { "TL", 20, 20 }, { "R", 480, 280 }, { "Dn", 350, 420 }, { "BR", 680, 540 } }
	case(tag .. " destroy, four around", four, Destroy)
	case(tag .. " hide, four around", four, Hide)
	local ordered = { { "S", 350, 280 }, { "TL", 20, 20 }, { "R", 480, 280 }, { "BR", 680, 540, nil, nil, { SelectionOrder = -1 } } }
	case(tag .. " destroy, BR SelectionOrder -1", ordered, Destroy)
	local left = { { "S", 350, 280 }, { "L", 150, 280 }, { "Far", 700, 500 } }
	case(tag .. " destroy, L beside, Far", left, Destroy)
	local up = { { "S", 350, 280 }, { "U", 350, 140 }, { "Dn", 350, 400 } }
	case(tag .. " destroy, U above (140), Dn below (120)", up, Destroy)
	local up2 = { { "Dn", 350, 400 }, { "S", 350, 280 }, { "U", 350, 140 } }
	case(tag .. " destroy, Dn made first", up2, Destroy)
	-- the selected object's NextSelection target, and a SelectionGroup sibling
	local nexts = { { "S", 350, 280 }, { "R", 480, 280 }, { "N", 20, 500 } }
	case(tag .. " destroy, NextSelectionRight N", nexts, function(s, made)
		s.NextSelectionRight = made.N
		frames(1)
		table.clear(Events)
		s:Destroy()
	end)
end
cases("kbm")
VIM:HandleGamepadConnect(0)
frames(3)
cases("pad")
return finish()
