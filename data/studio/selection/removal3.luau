-- U04 (target removal, third part): when a client re-checks its selection. Two changes in one step, an unrelated
-- property before the hide, a frame between, the hide's place in the deferred queue (marks fired before and after the
-- write, SelectedObject read or not), ancestors hidden then a D-pad press.
local Offset = UDim2.fromOffset
local KC = Enum.KeyCode
frames(3)
VIM:HandleGamepadConnect(0)
frames(3)
GuiService.SelectedObject = nil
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
	local g = screen("Rm")
	local made = { G = g }
	for _, spec in list do
		local parent = spec[7] and made[spec[7]] or g
		local o = make(spec[8] or "TextButton", parent, { Name = spec[1], Position = Offset(spec[2], spec[3]), Size = Offset(spec[4] or 100, spec[5] or 40) })
		for k, v in spec[6] or {} do
			o[k] = v
		end
		if o:IsA("GuiButton") then
			connect(o.SelectionGained, function()
				ev(o.Name .. ".Gained")
			end)
			connect(o.SelectionLost, function()
				ev(o.Name .. ".Lost")
			end)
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
	table.clear(Events)
	act(made.S, made)
	frames(3)
	log(label .. " -> " .. short(GuiService.SelectedObject) .. " | " .. table.concat(Events, ", "))
	table.clear(Events)
	GuiService.SelectedObject = nil
	frames(1)
	made.G:Destroy()
	frames(2)
	table.clear(Events)
end
local LR = { { "S", 350, 280 }, { "L", 0, 280 }, { "R", 480, 280 }, { "R2", 610, 280 }, { "Dn", 350, 440 } }
-- the hide's place in the deferred queue
case("marks around a hide, no read", LR, function(s)
	Mark:Fire("before")
	s.Visible = false
	Mark:Fire("after")
end)
case("marks around a hide, read after", LR, function(s)
	Mark:Fire("before")
	s.Visible = false
	Mark:Fire("after")
	ev("read " .. short(GuiService.SelectedObject))
	Mark:Fire("after read")
end)
-- two changes in one step
case("move on screen then unselectable", LR, function(s)
	s.Position = Offset(20, 200)
	s.Selectable = false
end)
case("move on screen, a frame, unselectable", LR, function(s)
	s.Position = Offset(20, 200)
	frames(1)
	s.Selectable = false
end)
case("unselectable then move", LR, function(s)
	s.Selectable = false
	s.Position = Offset(20, 200)
end)
case("Name then hide", LR, function(s)
	s.Name = "S1"
	s.Visible = false
end)
case("colour then hide", LR, function(s)
	s.BackgroundColor3 = Color3.new(1, 0, 0)
	s.Visible = false
end)
case("another's Name then hide", LR, function(s, made)
	made.Dn.Name = "Dn1"
	s.Visible = false
end)
case("hide then show", LR, function(s)
	s.Visible = false
	s.Visible = true
end)
case("hide S then R, a frame between", LR, function(s, made)
	s.Visible = false
	frames(1)
	made.R.Visible = false
end)
case("hide S then R at once", LR, function(s, made)
	s.Visible = false
	made.R.Visible = false
end)
case("hide S, read, then R", LR, function(s, made)
	s.Visible = false
	ev("read " .. short(GuiService.SelectedObject))
	made.R.Visible = false
end)
case("destroy S then hide R at once", LR, function(s, made)
	s:Destroy()
	made.R.Visible = false
end)
case("script select R then hide R at once", LR, function(s, made)
	GuiService.SelectedObject = made.R
	made.R.Visible = false
end)
case("script select R, a frame, hide R", LR, function(s, made)
	GuiService.SelectedObject = made.R
	frames(1)
	made.R.Visible = false
end)
-- ancestors: hidden, then a D-pad press; the ScreenGui disabled, then a press
local nested = { { "P", 300, 200, 300, 200, nil, nil, "Frame" }, { "S", 50, 80, nil, nil, nil, "P" }, { "Sib", 180, 80, nil, nil, nil, "P" }, { "Out", 650, 280 }, { "Lft", 20, 280 } }
case("parent hidden, then DPadRight", nested, function(s, made)
	made.P.Visible = false
	frames(2)
	ev("held " .. short(GuiService.SelectedObject))
	VIM:HandleGamepadButtonInput(0, KC.DPadRight, 1)
	frames(2)
	VIM:HandleGamepadButtonInput(0, KC.DPadRight, 0)
end)
case("parent hidden, then DPadLeft", nested, function(s, made)
	made.P.Visible = false
	frames(2)
	VIM:HandleGamepadButtonInput(0, KC.DPadLeft, 1)
	frames(2)
	VIM:HandleGamepadButtonInput(0, KC.DPadLeft, 0)
end)
case("parent hidden then shown", nested, function(s, made)
	made.P.Visible = false
	frames(2)
	made.P.Visible = true
end)
case("ScreenGui disabled, then DPadRight", { { "S", 350, 280 }, { "In", 480, 280 } }, function(s, made)
	made.G.Enabled = false
	frames(2)
	VIM:HandleGamepadButtonInput(0, KC.DPadRight, 1)
	frames(2)
	VIM:HandleGamepadButtonInput(0, KC.DPadRight, 0)
end)
case("parent moved off screen", nested, function(s, made)
	made.P.Position = Offset(-600, 200)
end)
case("parent destroyed, R2 alone", nested, function(s, made)
	made.P:Destroy()
end)
return finish()
