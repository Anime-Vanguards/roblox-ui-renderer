-- (the parity backlog's probe U03 job style_late, as a 0.747 client ran it: client.json; r-interface's layout test
-- style_queries_take_the_sizes_written_before_the_frames_layout_point replays it)
-- U03 STYLE-QUERY-LATE-WRITES: when a client's StyleQuery takes a size written at each point of the frame.
-- A frame F (100 x 50) holds a StyleQuery "Wide" (MinSize 150 x 0); a rule "@Wide" sets F's BackgroundTransparency 0.5.
-- Each case writes F.Size = 160 x 50 (or grows it another way) once, at one point of a frame, and logs, per frame and
-- phase, the write, IsActive's value polled at every phase, IsActive's Changed signal and F's StyledPropertiesChanged.
-- Frames are counted by the first Heartbeat handler (f<n>); phases: SS Stepped, PS PostSimulation, HB Heartbeat (after
-- the counter), B1 a First-priority binding, BL a Last-priority one, RS RenderStepped, PR PreRender.
local RunService = game:GetService("RunService")
local Players = game:GetService("Players")
local TweenService = game:GetService("TweenService")
local LogService = game:GetService("LogService")
local Root = Players.LocalPlayer:WaitForChild("PlayerGui")

local Frame = 0
local Phase = "--"
local Log = {}
local Conns = {}
local function log(Text)
	table.insert(Log, "f" .. Frame .. " " .. Phase .. " " .. Text)
end
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Frame += 1
end))

local Gui = Instance.new("ScreenGui")
Gui.Name = "U03Style"
Gui.ResetOnSpawn = false
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = Gui
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = Gui
local Rule = Instance.new("StyleRule")
Rule.Selector = "@Wide"
Rule:SetProperty("BackgroundTransparency", 0.5)
Rule.Parent = Sheet
local Holder = Instance.new("Frame")
Holder.Name = "Holder"
Holder.Size = UDim2.fromOffset(400, 300)
Holder.BackgroundTransparency = 1
Holder.Parent = Gui
local Scale = Instance.new("UIScale")
Scale.Parent = Holder
local F = Instance.new("Frame")
F.Name = "F"
F.Size = UDim2.fromOffset(100, 50)
F.BackgroundTransparency = 0
F.Parent = Holder
local Q = Instance.new("StyleQuery")
Q.Name = "Wide"
Q:SetCondition("MinSize", Vector2.new(150, 0))
Q.Parent = F
Gui.Parent = Root

local Watching = false
local LastActive = nil
local function poll()
	if not Watching then
		return
	end
	local Active = Q.IsActive
	if Active ~= LastActive then
		log("poll IsActive=" .. tostring(Active) .. " bt=" .. string.format("%.2f", F:GetStyled("BackgroundTransparency")))
		LastActive = Active
	end
end
table.insert(Conns, Q:GetPropertyChangedSignal("IsActive"):Connect(function()
	if Watching then
		log("signal IsActive=" .. tostring(Q.IsActive))
	end
end))
table.insert(Conns, F.StyledPropertiesChanged:Connect(function()
	if Watching then
		log("styled bt=" .. string.format("%.2f", F:GetStyled("BackgroundTransparency")))
	end
end))

-- the write of the current case, made once at its point
local Pending = nil
local Grow = nil
local function at(Point)
	if Pending == Point then
		Pending = nil
		log("write " .. Point)
		Grow()
	end
end
local function phase(Name, Point)
	return function()
		Phase = Name
		poll()
		at(Point)
	end
end
table.insert(Conns, RunService.Stepped:Connect(phase("SS", "stepped")))
table.insert(Conns, RunService.PostSimulation:Connect(phase("PS", "postsim")))
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Phase = "HB"
	poll()
	at("hb")
	if Pending == "hbdefer" then
		Pending = nil
		task.defer(function()
			log("write hbdefer")
			Grow()
		end)
	end
	if Pending == "logout" then
		Pending = "logout-armed"
		print("U03 late write")
	end
end))
table.insert(Conns, LogService.MessageOut:Connect(function(Message)
	if Pending == "logout-armed" and Message == "U03 late write" then
		Pending = nil
		log("write logout")
		Grow()
	end
end))
RunService:BindToRenderStep("U03First", Enum.RenderPriority.First.Value, phase("B1", "bindfirst"))
RunService:BindToRenderStep("U03Last", Enum.RenderPriority.Last.Value, phase("BL", "bindlast"))
table.insert(Conns, RunService.RenderStepped:Connect(phase("RS", "rstep")))
table.insert(Conns, RunService.PreRender:Connect(function()
	Phase = "PR"
	poll()
	at("prerender")
	if Pending == "prerenderdefer" then
		Pending = nil
		task.defer(function()
			log("write prerenderdefer")
			Grow()
		end)
	end
end))

local function frames(N)
	for _ = 1, N do
		RunService.Heartbeat:Wait()
	end
end
local function reset()
	Watching = false
	Scale.Scale = 1
	Holder.Size = UDim2.fromOffset(400, 300)
	F.Size = UDim2.fromOffset(100, 50)
	frames(6)
	LastActive = Q.IsActive
end

local Growers = {
	size = function()
		F.Size = UDim2.fromOffset(160, 50)
	end,
	uiscale = function()
		Scale.Scale = 1.6
	end,
	tween = function()
		TweenService:Create(F, TweenInfo.new(0), { Size = UDim2.fromOffset(160, 50) }):Play()
	end,
}

local Out = {}
local Points = { "taskwait", "hbwait", "stepped", "postsim", "hb", "hbdefer", "logout", "bindfirst", "bindlast", "rstep", "prerender", "prerenderdefer" }
local Cases = {}
for _, Point in Points do
	table.insert(Cases, { Point, "size" })
end
for _, Point in { "taskwait", "hb", "prerender" } do
	table.insert(Cases, { Point, "uiscale" })
	table.insert(Cases, { Point, "tween" })
end
for _, Case in Cases do
	local Point, How = Case[1], Case[2]
	reset()
	Grow = Growers[How]
	table.clear(Log)
	Watching = true
	frames(1)
	log("-- case " .. Point .. " " .. How)
	if Point == "taskwait" then
		task.wait()
		log("write taskwait")
		Grow()
	elseif Point == "hbwait" then
		log("write hbwait")
		Grow()
	else
		Pending = Point
	end
	frames(5)
	Watching = false
	table.insert(Out, table.concat(Log, " | "))
end
reset()
RunService:UnbindFromRenderStep("U03First")
RunService:UnbindFromRenderStep("U03Last")
for _, Connection in Conns do
	Connection:Disconnect()
end
Gui:Destroy()
return table.concat(Out, "\n")
