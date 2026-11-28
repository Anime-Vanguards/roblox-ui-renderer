-- Roblox's own GUI takes the mouse (compare with --mode play): a full-screen button of the game's under it counts what it
-- gets while the mouse goes to the menu button (a click there too), the corner past its disc, the list's dismiss button
-- and the Unibar's first item (its hover disc stays at the end). Measured rules: docs/render.md "Roblox's own GUI".
-- compare: --viewport 900x500 --time 1.4 --background 20,20,26 --mode play
return function(Target)
	local UserInputService = game:GetService("UserInputService")

	local Game = Instance.new("TextButton")
	Game.Name = "Game"
	Game.Size = UDim2.fromScale(1, 1)
	Game.BackgroundColor3 = Color3.fromRGB(60, 120, 170)
	Game.BorderSizePixel = 0
	Game.AutoButtonColor = false
	Game.Text = ""
	Game.Parent = Target

	local Label = Instance.new("TextLabel")
	Label.Name = "Counts"
	Label.Position = UDim2.fromOffset(20, 250)
	Label.Size = UDim2.fromOffset(860, 30)
	Label.BackgroundTransparency = 1
	Label.TextColor3 = Color3.new(1, 1, 1)
	Label.TextSize = 16
	Label.TextXAlignment = Enum.TextXAlignment.Left
	Label.Text = ""
	Label.ZIndex = 2
	Label.Parent = Game

	local counts = { enter = 0, leave = 0, down = 0, up = 0, click = 0, menugp = 0 }
	local function show()
		Label.Text = string.format("enter %d leave %d down %d up %d click %d menu gp %d", counts.enter, counts.leave, counts.down, counts.up, counts.click, counts.menugp)
	end
	local connections = {
		Game.MouseEnter:Connect(function()
			counts.enter += 1
			show()
		end),
		Game.MouseLeave:Connect(function()
			counts.leave += 1
			show()
		end),
		Game.MouseButton1Down:Connect(function()
			counts.down += 1
			show()
		end),
		Game.MouseButton1Up:Connect(function()
			counts.up += 1
			show()
		end),
		Game.MouseButton1Click:Connect(function()
			counts.click += 1
			show()
		end),
		UserInputService.InputBegan:Connect(function(input, processed)
			if input.UserInputType == Enum.UserInputType.MouseButton1 and processed then
				counts.menugp += 1
				show()
			end
		end),
	}
	show()
	return function()
		for _, connection in connections do
			connection:Disconnect()
		end
	end
end
