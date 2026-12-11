-- Roblox's player list as a game changes it (run with --mode play; the golden check draws it at 1 s, frame 60). Measured
-- on Roblox 0.747 clients frame by frame (rules: docs/render.md "Roblox's own GUI"):
--   - a stat that comes in a PreSimulation handler shows in the next frame: Kills, made in the 60th, shows;
--   - one that comes in a Heartbeat handler shows a frame later: Rank, made in the 60th, does not show yet;
--   - a value written shows at once: Coins, 12 from the 60th Heartbeat;
--   - teams the client's own scripts make show in the order they came: Zeta at the start, Alpha later, Lime and Mid in one
--     frame after it (a client orders teams made in one frame its own way; r-interface keeps the order they came in).
return function(Target)
	local Players = game:GetService("Players")
	local RunService = game:GetService("RunService")
	local Teams = game:GetService("Teams")
	local player = Players.LocalPlayer

	local stats = Instance.new("Folder")
	stats.Name = "leaderstats"
	local coins = Instance.new("IntValue")
	coins.Name = "Coins"
	coins.Value = 5
	coins.Parent = stats
	stats.Parent = player

	local made = {}
	local function team(name, color)
		local t = Instance.new("Team")
		t.Name = name
		t.TeamColor = BrickColor.new(color)
		t.AutoAssignable = false
		t.Parent = Teams
		table.insert(made, t)
	end
	team("Zeta", "Bright red")

	local Panel = Instance.new("Frame")
	Panel.Name = "Panel"
	Panel.Size = UDim2.new(1, 0, 0, 180)
	Panel.BackgroundColor3 = Color3.fromRGB(60, 120, 170)
	Panel.BorderSizePixel = 0
	Panel.Parent = Target

	local function stat(name, value)
		local v = Instance.new("IntValue")
		v.Name = name
		v.Value = value
		v.Parent = stats
	end
	local beats, steps = 0, 0
	local heartbeat = RunService.Heartbeat:Connect(function()
		beats += 1
		if beats == 20 then
			team("Alpha", "Bright blue")
		elseif beats == 30 then
			team("Lime", "Lime green")
			team("Mid", "Bright yellow")
		elseif beats == 60 then
			coins.Value = 12
			stat("Rank", 3)
		end
	end)
	local presimulation = RunService.PreSimulation:Connect(function()
		steps += 1
		if steps == 60 then
			stat("Kills", 7)
		end
	end)

	return function()
		heartbeat:Disconnect()
		presimulation:Disconnect()
		stats:Destroy()
		for _, t in made do
			t:Destroy()
		end
	end
end
