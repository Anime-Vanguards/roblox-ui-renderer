-- (the parity backlog's probe R100-LAYOUT-2 job coregui_layout, as a 0.747 client ran it at script identity 8:
-- client.json; r-interface's layout test new_screen_guis_lay_out_at_the_frames_layout_point replays its PlayerGui part)
-- COREGUI-FRAME-LAYOUT: does a client's frame layout lay out a ScreenGui a script makes in CoreGui (and one in the
-- PlayerGui) with nothing reading it? Each gui holds a label (AutomaticSize X, Text "Hello"), a frame sized by scale
-- and a label of fixed size; their AbsoluteSize / TextBounds Changed signals log when they fire (frame and phase), with no
-- reads for three frames; then a write (Text, Size) and three more frames; then the values are read.
local CoreGui = game:GetService("CoreGui")
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")

local Frame = 0
local Phase = "--"
local Log = {}
local Conns = {}
local function log(Text)
	table.insert(Log, "f" .. Frame .. " " .. Phase .. " " .. Text)
end
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Frame += 1
	Phase = "HB"
end))
table.insert(Conns, RunService.Stepped:Connect(function()
	Phase = "SS"
end))
table.insert(Conns, RunService.RenderStepped:Connect(function()
	Phase = "RS"
end))
table.insert(Conns, RunService.PreRender:Connect(function()
	Phase = "PR"
end))
RunService:BindToRenderStep("R100L2First", Enum.RenderPriority.First.Value, function()
	Phase = "B1"
end)
RunService:BindToRenderStep("R100L2Last", Enum.RenderPriority.Last.Value, function()
	Phase = "BL"
end)

local function build(Parent, Tag)
	local Gui = Instance.new("ScreenGui")
	Gui.Name = "R100L2_" .. Tag
	Gui.ResetOnSpawn = false
	local Auto = Instance.new("TextLabel")
	Auto.Name = "Auto"
	Auto.Size = UDim2.fromOffset(0, 30)
	Auto.AutomaticSize = Enum.AutomaticSize.X
	Auto.FontFace = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	Auto.TextSize = 20
	Auto.Text = "Hello"
	Auto.Parent = Gui
	local Scaled = Instance.new("Frame")
	Scaled.Name = "Scaled"
	Scaled.Size = UDim2.fromScale(0.25, 0.125)
	Scaled.Position = UDim2.fromOffset(0, 40)
	Scaled.Parent = Gui
	local Fixed = Instance.new("TextLabel")
	Fixed.Name = "Fixed"
	Fixed.Size = UDim2.fromOffset(200, 30)
	Fixed.Position = UDim2.fromOffset(0, 200)
	Fixed.FontFace = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	Fixed.TextSize = 20
	Fixed.Text = "World"
	Fixed.Parent = Gui
	for _, Object in { Auto, Scaled, Fixed } do
		for _, Name in { "AbsoluteSize", "AbsolutePosition", "TextBounds" } do
			if Name == "TextBounds" and not Object:IsA("TextLabel") then
				continue
			end
			table.insert(Conns, Object:GetPropertyChangedSignal(Name):Connect(function()
				log(Tag .. " " .. Object.Name .. "." .. Name)
			end))
		end
	end
	Gui.Parent = Parent
	return Gui, Auto, Scaled, Fixed
end

local function frames(N)
	for _ = 1, N do
		RunService.Heartbeat:Wait()
	end
end
local Out = {}
local Parents = { { "core", CoreGui } }
local PlayerGui = Players.LocalPlayer and Players.LocalPlayer:FindFirstChildOfClass("PlayerGui")
if PlayerGui then
	table.insert(Parents, { "player", PlayerGui })
end
for _, Where in Parents do
	local Tag, Parent = Where[1], Where[2]
	table.clear(Log)
	frames(1)
	log("-- build " .. Tag)
	local Gui, Auto, Scaled, Fixed = build(Parent, Tag)
	frames(3)
	log("-- write " .. Tag)
	Auto.Text = "Hello World"
	Scaled.Size = UDim2.fromScale(0.3, 0.125)
	Fixed.Text = "World World"
	frames(3)
	local function V(v)
		return string.format("%g,%g", v.X, v.Y)
	end
	log(string.format("-- read %s Auto %s/%s Scaled %s Fixed %s", Tag, V(Auto.AbsoluteSize), V(Auto.TextBounds), V(Scaled.AbsoluteSize), V(Fixed.TextBounds)))
	table.insert(Out, table.concat(Log, " | "))
	Gui:Destroy()
end
RunService:UnbindFromRenderStep("R100L2First")
RunService:UnbindFromRenderStep("R100L2Last")
for _, Connection in Conns do
	Connection:Disconnect()
end
return table.concat(Out, "\n")
