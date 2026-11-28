-- Roblox's top bar as chat goes off and on (compare with --mode play): a TopbarSafeInsets ScreenGui's band starts at the
-- Unibar's right edge, which steps from 164 to 120 over eight frames after StarterGui:SetCoreGuiEnabled(Chat, false)
-- and back over 22 after true, a frame later when the call is a Heartbeat handler's; the labels list the band's start
-- each Heartbeat from the call's frame. Measured rules:
-- docs/render.md "Roblox's own GUI".
-- compare-unstable: in 2 of 5 captures the client starts the PreSimulation call's move back a frame late
-- compare: --viewport 900x500 --time 2.4 --background 20,20,26 --mode play
return function(Target)
	local StarterGui = game:GetService("StarterGui")
	local RunService = game:GetService("RunService")
	local Players = game:GetService("Players")

	local Band = Instance.new("ScreenGui")
	Band.Name = "Band"
	Band.ScreenInsets = Enum.ScreenInsets.TopbarSafeInsets
	Band.ResetOnSpawn = false
	local Edge = Instance.new("Frame")
	Edge.Name = "Edge"
	Edge.Size = UDim2.new(0, 12, 1, 0)
	Edge.BackgroundColor3 = Color3.fromRGB(230, 60, 60)
	Edge.BorderSizePixel = 0
	Edge.Parent = Band
	Band.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")

	local function label(name, y)
		local Label = Instance.new("TextLabel")
		Label.Name = name
		Label.Position = UDim2.fromOffset(20, y)
		Label.Size = UDim2.fromOffset(860, 30)
		Label.BackgroundTransparency = 1
		Label.TextColor3 = Color3.new(1, 1, 1)
		Label.TextSize = 14
		Label.TextXAlignment = Enum.TextXAlignment.Left
		Label.Text = ""
		Label.Parent = Target
		return Label
	end
	local labels = {
		PreSimulationOff = label("PreSimulationOff", 200),
		PreSimulationOn = label("PreSimulationOn", 230),
		HeartbeatOff = label("HeartbeatOff", 260),
		HeartbeatOn = label("HeartbeatOn", 290),
	}

	-- (chat turned off and on from PreSimulation, then from a Heartbeat handler; the band read each Heartbeat)
	local plan = {
		{ 10, "PreSimulation", "Off", false },
		{ 35, "PreSimulation", "On", true },
		{ 65, "Heartbeat", "Off", false },
		{ 95, "Heartbeat", "On", true },
	}
	local current
	local frame = 0
	local function call(phase)
		for _, step in plan do
			if step[1] == frame and step[2] == phase then
				current = { name = step[2] .. step[3], seen = {} }
				StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, step[4])
			end
		end
	end
	local connections = {
		RunService.PreSimulation:Connect(function()
			frame += 1
			call("PreSimulation")
		end),
		RunService.Heartbeat:Connect(function()
			call("Heartbeat")
			if current and #current.seen < 24 then
				table.insert(current.seen, tostring(Edge.AbsolutePosition.X))
				labels[current.name].Text = current.name .. " " .. table.concat(current.seen, " ")
			end
		end),
	}

	return function()
		for _, connection in connections do
			connection:Disconnect()
		end
		Band:Destroy()
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.All, true)
	end
end
