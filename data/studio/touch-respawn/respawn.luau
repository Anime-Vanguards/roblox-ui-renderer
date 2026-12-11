-- The touch-respawn probe as an r-interface fixture (input::tests::touch_buttons_stay_through_respawns_like_a_client): a 0.747 touch
-- client ran the same job (parity-backlog probe U16 jobs/respawn.luau, made with the backlog's torur.mjs --slim); its lines, normalized, are
-- data/studio/touch-respawn.json.
return function(Target)
	task.spawn(function()
		local ok, result = pcall(function()
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local RunService = game:GetService("RunService")
local CoreGui = game:GetService("CoreGui")
local LogService = game:GetService("LogService")
local player = Players.LocalPlayer
local PlayerGui = player:WaitForChild("PlayerGui")
local Frame = 0
local Log = {}
local Conns = {}
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Frame += 1
end))
local function fmt(v)
	local k = typeof(v)
	if k == "Vector2" then
		return string.format("(%g,%g)", v.X, v.Y)
	elseif k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		return v:GetFullName()
	elseif k == "UDim2" then
		return string.format("{%g,%g,%g,%g}", v.X.Scale, v.X.Offset, v.Y.Scale, v.Y.Offset)
	elseif k == "Color3" then
		return string.format("rgb(%d,%d,%d)", math.round(v.R * 255), math.round(v.G * 255), math.round(v.B * 255))
	end
	return tostring(v)
end
local function log(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Log, "f" .. Frame .. " " .. table.concat(parts, " "))
end
local function frames(n)
	for _ = 1, n or 1 do
		RunService.Heartbeat:Wait()
	end
end
local function finish()
	for _, c in Conns do
		c:Disconnect()
	end
	return Log
end

-- U16 helpers: the server's remote, instance ids, the touch buttons' state and the character script's log
local RS = game:GetService("ReplicatedStorage")
local CAS = game:GetService("ContextActionService")
local VIM = nil
local function server(op, ...)
	return RS:WaitForChild("U16", 30):InvokeServer(op, ...)
end
table.insert(Conns, RunService.Heartbeat:Connect(function()
	player:SetAttribute("U16Frame", Frame)
end))
-- a number per instance, in the order the job first sees them
local Ids, NextId = {}, 0
local function id(o)
	if o == nil then
		return "nil"
	end
	if not Ids[o] then
		NextId += 1
		Ids[o] = NextId
	end
	return "#" .. Ids[o]
end
-- the character script's lines since the last call
local LogSeen = 0
local function charLog()
	local folder = player:FindFirstChild("U16Log")
	if not folder then
		return
	end
	local kids = folder:GetChildren()
	table.sort(kids, function(a, b)
		return a.Name < b.Name
	end)
	for i = LogSeen + 1, #kids do
		table.insert(Log, "  [char] " .. kids[i].Value)
	end
	LogSeen = #kids
end
-- the PlayerGui's ScreenGuis in child order, the touch frame and its buttons (slot position, size, image, title, the action
-- GetButton gives it), each with its id
local Actions = {}
local function bound(name)
	Actions[name] = true
end
local function touchState(tag)
	charLog()
	local guis = {}
	for _, c in PlayerGui:GetChildren() do
		table.insert(guis, c.Name .. id(c))
	end
	log(tag, "PlayerGui:", table.concat(guis, " "))
	local beats = {}
	for name, value in player:GetAttributes() do
		local n = string.match(name, "^U16Beat(%d+)$")
		if n then
			table.insert(beats, { tonumber(n), value })
		end
	end
	table.sort(beats, function(a, b)
		return a[1] < b[1]
	end)
	for i, b in beats do
		beats[i] = "s" .. b[1] .. "=" .. b[2]
	end
	if #beats > 0 then
		log(tag, "beats:", table.concat(beats, " "))
	end
	local gui = PlayerGui:FindFirstChild("ContextActionGui")
	local frame = gui and gui:FindFirstChild("ContextButtonFrame")
	if not frame then
		log(tag, "no ContextButtonFrame", gui and id(gui) or "")
		return
	end
	local byButton = {}
	local names = {}
	for name in Actions do
		table.insert(names, name)
	end
	table.sort(names)
	for _, name in names do
		local ok, b = pcall(function()
			return CAS:GetButton(name)
		end)
		if ok and b then
			byButton[b] = (byButton[b] and byButton[b] .. "," or "") .. name
		end
	end
	log(tag, "gui", id(gui), "reset", tostring(gui.ResetOnSpawn), "frame", id(frame), "visible", tostring(frame.Visible), "n", #frame:GetChildren())
	for i, b in frame:GetChildren() do
		local title = b:FindFirstChild("ActionTitle")
		log(tag, " ", i, b.ClassName, b.Name .. id(b), "pos", b.Position, "size", b.Size, "img", string.match(b.Image, "%d+$") or b.Image,
			"title", title and ("'" .. title.Text .. "'") or "-", "for", byButton[b] or "-", "vis", tostring(b.Visible))
	end
end
local function handler(tag)
	return function(name, state)
		log("handler", tag, name, state.Name)
		return Enum.ContextActionResult.Sink
	end
end
local function waitCharacter(old, limit)
	local t0 = os.clock()
	while (player.Character == nil or player.Character == old) and os.clock() - t0 < (limit or 20) do
		frames(1)
	end
	return player.Character
end
local function waitTouchScript()
	local t0 = os.clock()
	while not CoreGui.RobloxGui:FindFirstChild("CoreScripts/ContextActionTouch") and os.clock() - t0 < 30 do
		frames(1)
	end
	log("ContextActionTouch running", CoreGui.RobloxGui:FindFirstChild("CoreScripts/ContextActionTouch") ~= nil, "touch screen",
		tostring(UIS.TouchScreenEnabled), "preferred", tostring(UIS.PreferredInput))
end

waitTouchScript = function()
	log("ContextActionTouch running", "r-interface", "touch", tostring(UIS.TouchEnabled), "preferred", tostring(UIS.PreferredInput))
end
-- Touch buttons around a respawn (a touch client running ContextActionTouch from StarterScript): a job's buttons, the
-- character script's button, rebinding in CharacterRemoving / CharacterAdded, a death, a character removed without a new one
waitTouchScript()
frames(30)
table.insert(Conns, player.CharacterAdded:Connect(function(c)
	log("CharacterAdded", id(c))
	touchState("  at added")
end))
table.insert(Conns, player.CharacterRemoving:Connect(function(c)
	log("CharacterRemoving", id(c))
	touchState("  at removing")
end))
table.insert(Conns, PlayerGui.ChildAdded:Connect(function(c)
	log("PlayerGui added", c.Name .. id(c))
end))
table.insert(Conns, PlayerGui.ChildRemoved:Connect(function(c)
	log("PlayerGui removed", c.Name .. id(c))
end))
bound("JobA")
bound("JobB")
bound("CharAct")
log("-- 1. JobA before any character")
CAS:BindAction("JobA", handler("A"), true, Enum.KeyCode.Q)
CAS:SetTitle("JobA", "A")
frames(2)
touchState("bound A")
log("-- 2. first character (LoadCharacter)")
server("load")
local c1 = waitCharacter(nil)
frames(30)
touchState("char1")
log("-- 3. JobB")
CAS:BindAction("JobB", handler("B"), true, Enum.KeyCode.R)
CAS:SetTitle("JobB", "B")
frames(2)
touchState("bound B")
log("-- 4. respawn by LoadCharacter")
server("load")
local c2 = waitCharacter(c1)
for i = 1, 4 do
	touchState("after load +" .. i - 1)
	frames(1)
end
frames(30)
touchState("char2 settled")
log("-- 5. death, then LoadCharacter")
server("kill")
frames(60)
touchState("dead 60")
server("load")
local c3 = waitCharacter(c2)
frames(30)
touchState("char3 settled")
log("-- 6. JobA rebound around the respawn (unbound in CharacterRemoving, bound in CharacterAdded)")
local r1 = player.CharacterRemoving:Connect(function()
	CAS:UnbindAction("JobA")
	log("unbound JobA in CharacterRemoving")
end)
local r2 = player.CharacterAdded:Connect(function()
	CAS:BindAction("JobA", handler("A2"), true, Enum.KeyCode.Q)
	CAS:SetTitle("JobA", "A2")
	log("bound JobA in CharacterAdded")
end)
server("load")
local c4 = waitCharacter(c3)
frames(30)
touchState("char4 settled")
r1:Disconnect()
r2:Disconnect()
log("-- 7. the character script does not bind (mode none), respawn")
player:SetAttribute("U16Mode", "none")
server("load")
local c5 = waitCharacter(c4)
frames(30)
touchState("char5 settled")
log("-- 8. the character removed without a new one")
player:SetAttribute("U16Mode", "bind")
server("remove")
frames(30)
touchState("removed 30")
server("load")
waitCharacter(nil)
frames(30)
touchState("char6 settled")
log("-- 9. GetBoundActionInfo")
for _, name in { "JobA", "JobB", "CharAct" } do
	local info = CAS:GetBoundActionInfo(name)
	local keys = {}
	for k, v in info do
		table.insert(keys, k .. "=" .. tostring(v))
	end
	table.sort(keys)
	log("info", name, table.concat(keys, " "))
end
CAS:UnbindAction("JobA")
CAS:UnbindAction("JobB")
CAS:UnbindAction("CharAct")
frames(2)
touchState("all unbound")
log("-- 10. the game destroys ContextActionGui, then binds JobC")
bound("JobC")
local old = PlayerGui:FindFirstChild("ContextActionGui")
if old then
	old:Destroy()
end
frames(2)
CAS:BindAction("JobC", handler("C"), true, Enum.KeyCode.T)
CAS:SetTitle("JobC", "Cc")
frames(2)
touchState("bound C after destroy")
local ok, b = pcall(function()
	return CAS:GetButton("JobC")
end)
log("GetButton JobC", ok, b and id(b) or "nil", b and b:GetFullName() or "-", b and tostring(b.Parent) or "-")
CAS:UnbindAction("JobC")
frames(2)
touchState("C unbound")
return finish()

		end)
		if ok then
			for _, line in result do
				print("U16|" .. line)
			end
		else
			print("U16|error " .. tostring(result))
		end
		print("U16|done")
	end)
end
