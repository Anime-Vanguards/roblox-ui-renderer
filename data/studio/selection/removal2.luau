-- U04 (target removal, second part): which object a client selects when the selected one goes: the distance it uses
-- (centres or edges), ties, where it measures from, what it skips, other ScreenGuis, ancestors hidden or disabled.
local Offset = UDim2.fromOffset
frames(3)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
local function short(o)
	return o and o.Name or "nil"
end
-- a scene: {name, x, y, w, h, props, parent}; parent names a made object or "G2" for a second ScreenGui
local function scene(list)
	local g = screen("Rm")
	local g2 = screen("Rm2")
	local made = { G = g, G2 = g2 }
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
local function case(label, list, act)
	local made = scene(list)
	frames(2)
	GuiService.SelectedObject = made.S
	frames(3)
	local before = short(GuiService.SelectedObject)
	act(made.S, made)
	local now = short(GuiService.SelectedObject)
	frames(3)
	log(label .. " -> " .. now .. " (then " .. short(GuiService.SelectedObject) .. ", selected " .. before .. ")")
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	made.G2:Destroy()
	frames(2)
end
local Destroy = function(s)
	s:Destroy()
end
local Hide = function(s)
	s.Visible = false
end
local S = { "S", 350, 280 }
-- centres or edges: W's edge is 143 px away, its centre 292; N's edge 160, centre 200
case("wide W vs N", { S, { "W", 480, 100, 300, 40 }, { "N", 350, 480 } }, Destroy)
case("N vs wide W", { S, { "N", 350, 480 }, { "W", 480, 100, 300, 40 } }, Destroy)
-- ties: left and right 150 px, up and down 150 px, in both creation orders
case("tie L R", { S, { "L", 200, 280 }, { "R", 500, 280 } }, Destroy)
case("tie R L", { S, { "R", 500, 280 }, { "L", 200, 280 } }, Destroy)
case("tie U D", { S, { "U", 350, 130 }, { "D", 350, 430 } }, Destroy)
case("tie D U", { S, { "D", 350, 430 }, { "U", 350, 130 } }, Destroy)
case("tie L U", { S, { "L", 200, 280 }, { "U", 350, 130 } }, Destroy)
case("tie U L", { S, { "U", 350, 130 }, { "L", 200, 280 } }, Destroy)
-- diagonal 150 x 150 (212) vs straight 200
case("diag vs straight", { S, { "DG", 500, 430 }, { "R", 550, 280 } }, Destroy)
-- diagonal 100 x 100 (141) vs straight 150
case("diag2 vs straight", { S, { "DG", 450, 380 }, { "R", 500, 280 } }, Destroy)
-- where it measures from: S moved off screen to the left; L near the new place, R near the old one
case("moved off screen", { S, { "L", 0, 280 }, { "R", 480, 280 } }, function(s)
	s.Position = Offset(-500, 280)
end)
-- S moved within the screen and made unselectable in the same step
case("moved then unselectable", { S, { "L", 0, 280 }, { "R", 480, 280 } }, function(s)
	s.Position = Offset(20, 200)
	s.Selectable = false
end)
-- what it skips: a nearer hidden, unselectable, non-interactable, covered, off-screen, clipped one
case("skip hidden", { S, { "N1", 480, 280, nil, nil, { Visible = false } }, { "F", 650, 280 } }, Destroy)
case("skip unselectable", { S, { "N1", 480, 280, nil, nil, { Selectable = false } }, { "F", 650, 280 } }, Destroy)
case("skip non-interactable", { S, { "N1", 480, 280, nil, nil, { Interactable = false } }, { "F", 650, 280 } }, Destroy)
case("covered N1", { S, { "N1", 480, 280 }, { "Cov", 470, 270, 120, 60, { ZIndex = 5, Selectable = false } }, { "F", 650, 280 } }, Destroy)
case("off-screen N1", { S, { "N1", 810, 280 }, { "F", 350, 520 } }, Destroy)
case("selectable frame vs button", { S, { "SF", 480, 280, nil, nil, { Selectable = true }, nil, "Frame" }, { "F", 650, 280 } }, Destroy)
case("label vs button", { S, { "TL", 480, 280, nil, nil, nil, nil, "TextLabel" }, { "F", 650, 280 } }, Destroy)
-- another ScreenGui: a nearer one there vs a farther one in S's
case("other ScreenGui nearer", { S, { "O", 480, 280, nil, nil, nil, "G2" }, { "F", 650, 280 } }, Destroy)
-- inside a SelectionGroup: a farther one in the group vs a nearer one outside
case("group", { { "Grp", 300, 200, 500, 300, { SelectionGroup = true }, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "Grp" }, { "In", 380, 250, nil, nil, nil, "Grp" }, { "Out", 150, 280 } }, Destroy)
-- ancestors: the parent hidden, the ScreenGui disabled, the parent destroyed
case("parent hidden", { { "P", 300, 200, 300, 200, nil, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "P" }, { "Sib", 180, 80, nil, nil, nil, "P" }, { "Out", 650, 280 } }, function(s, made)
	made.P.Visible = false
end)
case("parent destroyed", { { "P", 300, 200, 300, 200, nil, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "P" }, { "Sib", 180, 80, nil, nil, nil, "P" }, { "Out", 650, 280 } }, function(s, made)
	made.P:Destroy()
end)
case("ScreenGui disabled", { S, { "In", 480, 280 }, { "O", 650, 280, nil, nil, nil, "G2" } }, function(s, made)
	made.G.Enabled = false
end)
-- a chain: S hidden (to R), then R hidden at once (from R's place or S's?)
local first = "?"
case("chain: hide S then R", { S, { "R", 480, 280 }, { "R2", 610, 280 }, { "Dn", 350, 440 } }, function(s, made)
	s.Visible = false
	first = short(GuiService.SelectedObject)
	made.R.Visible = false
end)
log("  chain's first pick " .. first)
return finish()
