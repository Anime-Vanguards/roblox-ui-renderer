-- U04: what a client's selection check counts as invalid when the selected object's change sets it off (here a Name
-- change a frame after the condition): a hidden ancestor, a disabled ScreenGui, a non-interactable ancestor, a centre
-- outside a clipping Frame, a centre on the screen's edge, a covered centre; and which candidates the nearest search
-- skips: inside a clipping Frame but clipped, in a ScrollingFrame scrolled away, under a non-interactable ancestor.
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
	local g = screen("Va")
	local made = { G = g }
	for _, spec in list do
		local parent = spec[7] and made[spec[7]] or g
		local o = make(spec[8] or "TextButton", parent, { Name = spec[1], Position = Offset(spec[2], spec[3]), Size = Offset(spec[4] or 100, spec[5] or 40) })
		for k, v in spec[6] or {} do
			o[k] = v
		end
		made[spec[1]] = o
	end
	return made
end
-- set up, select S, apply `condition` and wait a frame, then change S's Name (the check)
local function case(label, list, condition)
	local made = scene(list)
	frames(2)
	GuiService.SelectedObject = made.S
	frames(3)
	condition(made)
	frames(2)
	local held = short(GuiService.SelectedObject)
	made.S.Name = "S1"
	local now = short(GuiService.SelectedObject)
	frames(2)
	log(label .. " -> held " .. held .. ", after the Name " .. now .. " (then " .. short(GuiService.SelectedObject) .. ")")
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	frames(2)
end
local nested = { { "P", 300, 200, 300, 200, nil, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "P" }, { "Out", 650, 280 } }
case("parent hidden", nested, function(made)
	made.P.Visible = false
end)
case("parent non-interactable", nested, function(made)
	made.P.Interactable = false
end)
case("ScreenGui disabled", { { "S", 350, 280 }, { "In", 480, 280 } }, function(made)
	made.G.Enabled = false
end)
case("centre outside a clipping parent", { { "P", 300, 200, 300, 200, { ClipsDescendants = true }, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "P" }, { "Out", 650, 280 } }, function(made)
	made.S.Position = Offset(260, 80)
end)
case("centre on the right edge", { { "S", 350, 280 }, { "L", 100, 280 } }, function(made)
	made.S.Position = Offset(750, 280)
end)
case("centre just off the right edge", { { "S", 350, 280 }, { "L", 100, 280 } }, function(made)
	made.S.Position = Offset(751, 280)
end)
case("centre covered by a button", { { "S", 350, 280 }, { "Cov", 340, 270, 120, 60, { ZIndex = 5, Selectable = false } }, { "L", 100, 280 } }, function(made) end)
-- the nearest search's candidates (S hidden after a frame: its own change)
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
hide("candidates: clipped Near vs Far", { { "S", 350, 280 }, { "P", 460, 260, 60, 80, { ClipsDescendants = true }, nil, "Frame" }, { "Near", 70, 20, nil, nil, nil, "P" }, { "Far", 350, 480 } })
hide("candidates: scrolled-away Near vs Far", { { "S", 350, 280 }, { "SF", 460, 200, 120, 200, { CanvasSize = UDim2.fromOffset(0, 800), CanvasPosition = Vector2.new(0, 300) }, nil, "ScrollingFrame" }, { "Near", 10, 100, nil, nil, nil, "SF" }, { "Far", 350, 480 } })
hide("candidates: under a non-interactable Near vs Far", { { "S", 350, 280 }, { "P", 460, 260, 200, 80, { Interactable = false }, nil, "Frame" }, { "Near", 10, 20, nil, nil, nil, "P" }, { "Far", 350, 480 } })
hide("candidates: under a hidden Near vs Far", { { "S", 350, 280 }, { "P", 460, 260, 200, 80, { Visible = false }, nil, "Frame" }, { "Near", 10, 20, nil, nil, nil, "P" }, { "Far", 350, 480 } })
hide("candidates: centre on the edge vs Far", { { "S", 350, 280 }, { "Edge", 750, 280 }, { "Far", 350, 520 } })
return finish()
