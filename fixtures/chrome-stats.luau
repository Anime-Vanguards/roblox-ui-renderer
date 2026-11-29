-- Roblox's player list with leaderstats a game limits (compare with --mode play): an IntConstrainedValue past its MaxValue,
-- a DoubleConstrainedValue and an IntValue give columns as an IntValue does, a Vector3Value gives none. Measured rules:
-- docs/render.md "Roblox's own GUI".
-- compare: --viewport 900x500 --time 1 --background 20,20,26 --mode play
return function(Target)
	local player = game:GetService("Players").LocalPlayer

	local stats = Instance.new("Folder")
	stats.Name = "leaderstats"
	for _, spec in { { "IntConstrainedValue", "Coins", 1500 }, { "DoubleConstrainedValue", "Share", 12.5 }, { "IntValue", "Kills", 7 }, { "Vector3Value", "Place" } } do
		local stat = Instance.new(spec[1])
		stat.Name = spec[2]
		if spec[1] == "IntConstrainedValue" or spec[1] == "DoubleConstrainedValue" then
			stat.MaxValue = 1000
		end
		if spec[3] then
			stat.Value = spec[3]
		end
		stat.Parent = stats
	end
	stats.Parent = player

	local Panel = Instance.new("Frame")
	Panel.Name = "Panel"
	Panel.Size = UDim2.new(1, 0, 0, 180)
	Panel.BackgroundColor3 = Color3.fromRGB(60, 120, 170)
	Panel.BorderSizePixel = 0
	Panel.Parent = Target

	return function()
		stats:Destroy()
	end
end
