-- Roblox's health bar after the character goes (compare with --mode play): a character hurt to 50 %, then
-- Players.LocalPlayer.Character = nil, then its Humanoid down to 30 %: a client keeps following that Humanoid, so the
-- bar shows 30 % (a new character would take over). Measured rules: docs/render.md "Roblox's own GUI".
-- compare: --viewport 900x500 --time 1 --background 20,20,26 --mode play
return function(Target)
	local Players = game:GetService("Players")
	local RunService = game:GetService("RunService")
	local player = Players.LocalPlayer

	local model = Instance.new("Model")
	model.Name = player.Name
	local root = Instance.new("Part")
	root.Name = "HumanoidRootPart"
	root.Anchored = true
	root.Size = Vector3.new(2, 2, 1)
	root.Parent = model
	local humanoid = Instance.new("Humanoid")
	humanoid.Parent = model
	model.PrimaryPart = root
	model.Parent = workspace
	player.Character = model
	humanoid.Health = 50

	local Panel = Instance.new("Frame")
	Panel.Name = "Panel"
	Panel.Size = UDim2.new(1, 0, 0, 70)
	Panel.BackgroundColor3 = Color3.fromRGB(60, 120, 170)
	Panel.BorderSizePixel = 0
	Panel.Parent = Target

	local frame = 0
	local connection = RunService.Heartbeat:Connect(function()
		frame += 1
		if frame == 10 then
			player.Character = nil
		elseif frame == 20 then
			humanoid.Health = 30
		end
	end)

	return function()
		connection:Disconnect()
		-- (a client keeps showing the last character's bar: leave it full)
		humanoid.Health = 100
		player.Character = nil
		model:Destroy()
	end
end
