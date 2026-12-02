local CAS = game:GetService("ContextActionService")
local player = game:GetService("Players").LocalPlayer
local log = player:FindFirstChild("U16Log")
if not log then
	log = Instance.new("Folder")
	log.Name = "U16Log"
	log.Parent = player
end
local function note(s)
	local v = Instance.new("StringValue")
	v.Name = string.format("%05d", #log:GetChildren() + 1)
	v.Value = "f" .. tostring(player:GetAttribute("U16Frame")) .. " " .. s
	v.Parent = log
end
local n = (player:GetAttribute("U16CharN") or 0) + 1
player:SetAttribute("U16CharN", n)
local mode = player:GetAttribute("U16Mode") or "bind"
note("char script " .. n .. " starts, mode " .. mode .. ", parent " .. script.Parent:GetFullName())
script.Destroying:Connect(function()
	note("char script " .. n .. " destroying")
end)
-- (its Heartbeats, counted in LocalPlayer's attribute U16Beat<n>: whether it still runs)
game:GetService("RunService").Heartbeat:Connect(function()
	player:SetAttribute("U16Beat" .. n, (player:GetAttribute("U16Beat" .. n) or 0) + 1)
end)
if mode == "bind" then
	CAS:BindAction("CharAct", function(_, state)
		note("handler CharAct of script " .. n .. " " .. state.Name)
		return Enum.ContextActionResult.Sink
	end, true, Enum.KeyCode.E)
	CAS:SetTitle("CharAct", "C" .. n)
	note("char script " .. n .. " bound CharAct")
end
